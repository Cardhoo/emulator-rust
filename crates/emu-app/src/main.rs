use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use clap::{Parser, Subcommand, ValueEnum};
use emu_adb::{AdbClient, AdbError, AdbServerClient};
use emu_audio::{
    list_output_devices, spawn_tcp_audio_source, spawn_test_tone_source, AudioControl, AudioOutput,
    AudioRingBuffer, PcmFormat,
};
use emu_core::{
    apply_process_affinity, parse_core_list, process_rss_mb, HypervisorBackendKind, InstanceConfig,
};
use emu_gfx::{
    run_preview_window, spawn_adb_screencap_source, spawn_raw_tcp_source, spawn_synthetic_source,
    FrameRingBuffer, PresentModePref, PreviewConfig,
};
use emu_input::{
    encode_virtio_touch, HostInputEvent, KeymapEngine, KeymapProfile, RecordingSink,
};
use emu_vmm::{
    detect_android_sdk, find_emulator_binary, list_avds, probe_host, AvdBackend,
    InstanceController, QemuBackend,
};
use tracing::{error, info};

#[derive(Debug, Parser)]
#[command(
    name = "emu-app",
    version,
    about = "Lightweight clean-room Android emulator host runtime"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PreviewSourceArg {
    Synthetic,
    Tcp,
    Adb,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PresentModeArg {
    Mailbox,
    Immediate,
    Fifo,
}

impl From<PresentModeArg> for PresentModePref {
    fn from(arg: PresentModeArg) -> Self {
        match arg {
            PresentModeArg::Mailbox => PresentModePref::Mailbox,
            PresentModeArg::Immediate => PresentModePref::Immediate,
            PresentModeArg::Fifo => PresentModePref::Fifo,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Inspect host CPU, memory, and hypervisor (WHPX) capabilities
    Probe,

    /// Write a default TOML instance configuration file
    InitConfig {
        #[arg(default_value = "instance.toml")]
        path: PathBuf,
    },

    /// Validate a TOML instance configuration file
    Validate {
        path: PathBuf,
        #[arg(long)]
        check_paths: bool,
    },

    /// Launch a configured AOSP x86_64 guest instance
    Run {
        path: PathBuf,
        /// Optional comma-separated logical CPU cores to pin (e.g. "0,1,2,3")
        #[arg(long)]
        pin_cores: Option<String>,
    },

    /// Open the low-latency wgpu framebuffer preview window
    Preview {
        #[arg(long, value_enum, default_value_t = PreviewSourceArg::Synthetic)]
        source: PreviewSourceArg,

        #[arg(long, default_value = "127.0.0.1:5566")]
        addr: String,

        #[arg(long, default_value_t = 1280)]
        width: u32,

        #[arg(long, default_value_t = 720)]
        height: u32,

        #[arg(long, default_value_t = 120)]
        fps: u32,

        #[arg(long, value_enum, default_value_t = PresentModeArg::Mailbox)]
        present_mode: PresentModeArg,

        #[arg(long)]
        no_overlay: bool,

        /// Show the minimal right-hand control sidebar (toggleable via F4)
        #[arg(long)]
        sidebar: bool,

        /// Optional comma-separated logical CPU cores to pin (e.g. "0,1")
        #[arg(long)]
        pin_cores: Option<String>,

        /// Boost render thread priority above normal for smoother pacing
        #[arg(long)]
        high_priority: bool,

        /// Optional TOML keymapping profile for live keyboard/mouse capture
        #[arg(long)]
        keymap: Option<PathBuf>,

        /// Open the interactive Controls Editor panel on startup (toggleable via F6)
        #[arg(long)]
        editor: bool,

        /// Optional EIN1 TCP virtio-input endpoint to forward touch events to
        #[arg(long)]
        input_addr: Option<String>,

        /// Optional EAU1 TCP audio endpoint to play PCM audio from
        #[arg(long)]
        audio_addr: Option<String>,

        /// Initial audio volume percentage (0..=200)
        #[arg(long, default_value_t = 100)]
        volume: u32,

        #[arg(long)]
        max_frames: Option<u64>,
    },

    /// Start a unified emulator session (VM + EFR1 video + EIN1 input + EAU1 audio + UI)
    Session {
        /// Path to the TOML instance configuration
        path: PathBuf,

        /// Optional TOML keymapping profile
        #[arg(long)]
        keymap: Option<PathBuf>,

        /// Open the interactive Controls Editor panel on startup (toggleable via F6)
        #[arg(long)]
        editor: bool,

        /// Optional EFR1 raw TCP framebuffer endpoint (defaults to synthetic when --no-vm)
        #[arg(long)]
        frame_addr: Option<String>,

        /// Optional EIN1 TCP virtio-input endpoint
        #[arg(long)]
        input_addr: Option<String>,

        /// Optional EAU1 TCP audio endpoint
        #[arg(long)]
        audio_addr: Option<String>,

        /// Skip launching the guest VM process (useful for testing host subsystems)
        #[arg(long)]
        no_vm: bool,

        /// Disable host audio output initialization
        #[arg(long)]
        no_audio: bool,

        /// Initial audio volume percentage (0..=200)
        #[arg(long, default_value_t = 100)]
        volume: u32,

        /// Show the right-hand control sidebar on startup (toggleable via F4)
        #[arg(long)]
        sidebar: bool,

        /// Optional comma-separated logical CPU cores to pin
        #[arg(long)]
        pin_cores: Option<String>,

        /// Boost render thread priority above normal
        #[arg(long)]
        high_priority: bool,

        #[arg(long)]
        max_frames: Option<u64>,
    },

    /// Run a shell command against an ADB TCP endpoint
    AdbShell {
        #[arg(long, default_value = "127.0.0.1:5555")]
        addr: String,
        command: String,
    },

    /// Read a system property via ADB TCP
    AdbGetprop {
        #[arg(long, default_value = "127.0.0.1:5555")]
        addr: String,
        property: String,
    },

    /// Capture a PNG screenshot via ADB TCP
    AdbScreencap {
        #[arg(long, default_value = "127.0.0.1:5555")]
        addr: String,
        #[arg(long, default_value = "screen.png")]
        output: PathBuf,
    },

    /// Push and install an APK on an Android guest via ADB TCP
    AdbInstall {
        #[arg(long, default_value = "127.0.0.1:5555")]
        addr: String,
        apk: PathBuf,
    },

    /// Launch an installed Android app package via ADB TCP
    AdbLaunch {
        #[arg(long, default_value = "127.0.0.1:5555")]
        addr: String,
        package: String,
    },

    /// Inject a touch tap event via ADB TCP
    AdbTap {
        #[arg(long, default_value = "127.0.0.1:5555")]
        addr: String,
        x: u32,
        y: u32,
    },

    /// List authenticated devices reported by the host ADB server (127.0.0.1:5037)
    AdbDevices,

    /// Set guest display size and DPI live via ADB (e.g. 1600x900 @ 240dpi)
    AdbDisplay {
        #[arg(long, default_value = "127.0.0.1:5555")]
        addr: String,
        #[arg(long)]
        width: u32,
        #[arg(long)]
        height: u32,
        #[arg(long)]
        dpi: u32,
    },

    /// Detect local Android SDK, emulator binary, and configured AVDs
    AvdList,

    /// Validate a TOML keymapping profile
    KeymapValidate { path: PathBuf },

    /// Replay synthetic gaming input events and report dispatch latency
    BenchInput {
        #[arg(long, default_value = "configs/default-keymap.toml")]
        profile: PathBuf,

        #[arg(long, default_value_t = 50_000)]
        events: usize,
    },

    /// List available host audio output devices
    AudioDevices,

    /// Play a short low-volume sine wave through the host audio ring buffer
    AudioTest {
        #[arg(long, default_value_t = 440.0)]
        freq: f32,

        #[arg(long, default_value_t = 1)]
        seconds: u64,

        #[arg(long, default_value_t = 20)]
        volume: u32,
    },
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| {
                    tracing_subscriber::EnvFilter::new("info,wgpu_core=warn,wgpu_hal=warn,naga=warn")
                }),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    if let Err(err) = dispatch(cli) {
        error!("{err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_async<F: std::future::Future<Output = Result<(), Box<dyn std::error::Error>>>>(
    fut: F,
) -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(fut)
}

fn dispatch(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Command::Probe => {
            let caps = probe_host();
            println!("OS:             {} ({})", caps.os, caps.arch);
            println!("Logical CPUs:   {}", caps.logical_cpus);
            if let Some(total) = caps.total_memory_mb {
                println!("Total RAM:      {total} MiB");
            }
            if let Some(avail) = caps.available_memory_mb {
                println!("Available RAM:  {avail} MiB");
            }
            println!("WHPX Status:    {}", caps.whpx);
            let sdk = detect_android_sdk();
            let avds = list_avds();
            println!("Android SDK:    {}", if sdk.is_some() { "detected" } else { "not found" });
            println!("AVDs Found:     {}", avds.len());
        }
        Command::InitConfig { path } => {
            let cfg = InstanceConfig::default();
            cfg.to_toml_file(&path)?;
            println!("Wrote default instance config to {}", path.display());
        }
        Command::Validate { path, check_paths } => {
            let cfg = InstanceConfig::from_toml_file(&path)?;
            if check_paths {
                cfg.validate_host_paths()?;
            }
            println!(
                "Config '{}' is valid (abi={:?}, cpus={}, memory_mb={}, {}x{}@{}dpi, adb_port={})",
                cfg.name,
                cfg.abi,
                cfg.cpus,
                cfg.memory_mb,
                cfg.width,
                cfg.height,
                cfg.dpi,
                cfg.adb_port
            );
        }
        Command::Run { path, pin_cores } => run_async(async move {
            if let Some(spec) = pin_cores {
                let cores = parse_core_list(&spec)?;
                let mask = apply_process_affinity(&cores)?;
                info!(cores = ?cores, mask = format!("0x{mask:X}"), "process CPU affinity applied");
            }
            let cfg = InstanceConfig::from_toml_file(&path)?;
            match cfg.hypervisor.backend {
                HypervisorBackendKind::Qemu => {
                    let mut controller = InstanceController::new(cfg, QemuBackend::new())?;
                    controller.start().await?;
                    info!(
                        backend = controller.backend_name(),
                        pid = ?controller.pid(),
                        boot_ms = controller
                            .metrics()
                            .vm_boot_duration()
                            .map(|d| d.as_millis())
                            .unwrap_or(0),
                        "instance started; press Ctrl+C to stop"
                    );
                    tokio::signal::ctrl_c().await?;
                    info!("shutting down instance");
                    controller.stop().await?;
                }
                HypervisorBackendKind::Avd => {
                    let mut controller = InstanceController::new(cfg, AvdBackend::new())?;
                    controller.start().await?;
                    info!(
                        backend = controller.backend_name(),
                        pid = ?controller.pid(),
                        boot_ms = controller
                            .metrics()
                            .vm_boot_duration()
                            .map(|d| d.as_millis())
                            .unwrap_or(0),
                        "AVD instance started; press Ctrl+C to stop"
                    );
                    tokio::signal::ctrl_c().await?;
                    info!("shutting down AVD instance");
                    controller.stop().await?;
                }
                HypervisorBackendKind::NativeWhpx => {
                    return Err(
                        "native WHPX backend is not implemented yet; set hypervisor.backend = \"qemu\" or \"avd\""
                            .into(),
                    );
                }
            }
            Ok(())
        })?,
        Command::Preview {
            source,
            addr,
            width,
            height,
            fps,
            present_mode,
            no_overlay,
            sidebar,
            pin_cores,
            high_priority,
            keymap,
            editor,
            input_addr,
            audio_addr,
            volume,
            max_frames,
        } => {
            let parsed_cores = match pin_cores {
                Some(spec) => Some(parse_core_list(&spec)?),
                None => None,
            };
            let keymap_path = keymap.clone();
            let keymap_engine = match keymap {
                Some(path) => {
                    let profile = KeymapProfile::from_toml_file(&path)?;
                    Some(KeymapEngine::new(profile)?)
                }
                None => None,
            };
            let target_fps = Arc::new(AtomicU32::new(fps.clamp(1, 240)));
            let ring = FrameRingBuffer::new(3);
            let stop = Arc::new(AtomicBool::new(false));
            let (audio_control, audio_ring, _audio_out, audio_worker) =
                start_audio_pipeline(audio_addr, volume, false, Arc::clone(&stop));

            let (source_label, worker) = match source {
                PreviewSourceArg::Synthetic => (
                    "synthetic".to_owned(),
                    spawn_synthetic_source(
                        width,
                        height,
                        Arc::clone(&target_fps),
                        ring.clone(),
                        Arc::clone(&stop),
                    ),
                ),
                PreviewSourceArg::Tcp => (
                    format!("tcp:{addr}"),
                    spawn_raw_tcp_source(addr, ring.clone(), Arc::clone(&stop)),
                ),
                PreviewSourceArg::Adb => (
                    format!("adb:{addr}"),
                    spawn_adb_screencap_source(addr, fps, ring.clone(), Arc::clone(&stop)),
                ),
            };

            let preview_cfg = PreviewConfig {
                title: format!("emulator-rust [{source_label}]"),
                width,
                height,
                present_mode: present_mode.into(),
                show_overlay: !no_overlay,
                show_sidebar: sidebar,
                source_label,
                max_frames,
                target_fps,
                pin_cores: parsed_cores,
                high_priority,
                keymap_engine,
                keymap_path,
                open_editor: editor,
                input_tcp_addr: input_addr,
                audio_control,
                audio_ring,
            };

            let res = run_preview_window(preview_cfg, ring, Arc::clone(&stop));
            stop.store(true, Ordering::Relaxed);
            let _ = worker.join();
            if let Some(aw) = audio_worker {
                let _ = aw.join();
            }
            res?;
        }
        Command::Session {
            path,
            keymap,
            editor,
            frame_addr,
            input_addr,
            audio_addr,
            no_vm,
            no_audio,
            volume,
            sidebar,
            pin_cores,
            high_priority,
            max_frames,
        } => {
            let cfg = InstanceConfig::from_toml_file(&path)?;
            let parsed_cores = match pin_cores {
                Some(spec) => {
                    let cores = parse_core_list(&spec)?;
                    let mask = apply_process_affinity(&cores)?;
                    info!(cores = ?cores, mask = format!("0x{mask:X}"), "session CPU affinity applied");
                    Some(cores)
                }
                None => None,
            };
            let keymap_path = keymap.clone();
            let keymap_engine = match keymap {
                Some(kp) => {
                    let profile = KeymapProfile::from_toml_file(&kp)?;
                    Some(KeymapEngine::new(profile)?)
                }
                None => None,
            };

            let stop = Arc::new(AtomicBool::new(false));
            let vm_thread = if no_vm {
                None
            } else {
                if cfg.hypervisor.backend == HypervisorBackendKind::NativeWhpx {
                    return Err(
                        "native WHPX backend is not implemented yet; set hypervisor.backend = \"qemu\" or \"avd\""
                            .into(),
                    );
                }
                let vm_cfg = cfg.clone();
                let vm_stop = Arc::clone(&stop);
                Some(std::thread::Builder::new()
                    .name("emu-session-vm".to_owned())
                    .spawn(move || {
                        let rt = match tokio::runtime::Builder::new_multi_thread()
                            .worker_threads(2)
                            .enable_all()
                            .build()
                        {
                            Ok(r) => r,
                            Err(err) => {
                                error!("failed to build VM runtime: {err}");
                                return;
                            }
                        };
                        rt.block_on(async move {
                            match vm_cfg.hypervisor.backend {
                                HypervisorBackendKind::Qemu => {
                                    let mut controller =
                                        match InstanceController::new(vm_cfg, QemuBackend::new()) {
                                            Ok(c) => c,
                                            Err(err) => {
                                                error!("invalid VM controller config: {err}");
                                                return;
                                            }
                                        };
                                    if let Err(err) = controller.start().await {
                                        error!("failed to launch VM guest: {err}");
                                        return;
                                    }
                                    info!(backend = controller.backend_name(), pid = ?controller.pid(), "session VM started");
                                    while !vm_stop.load(Ordering::Relaxed) {
                                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                                    }
                                    let _ = controller.stop().await;
                                    info!("session VM stopped");
                                }
                                HypervisorBackendKind::Avd => {
                                    let mut controller =
                                        match InstanceController::new(vm_cfg, AvdBackend::new()) {
                                            Ok(c) => c,
                                            Err(err) => {
                                                error!("invalid AVD controller config: {err}");
                                                return;
                                            }
                                        };
                                    if let Err(err) = controller.start().await {
                                        error!("failed to launch AVD emulator: {err}");
                                        return;
                                    }
                                    info!(backend = controller.backend_name(), pid = ?controller.pid(), "session AVD started");
                                    while !vm_stop.load(Ordering::Relaxed) {
                                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                                    }
                                    let _ = controller.stop().await;
                                    info!("session AVD stopped");
                                }
                                HypervisorBackendKind::NativeWhpx => {}
                            }
                        });
                    })?)
            };

            let target_fps = Arc::new(AtomicU32::new(cfg.max_fps.clamp(1, 240)));
            let ring = FrameRingBuffer::new(3);
            let (source_label, video_worker) = match frame_addr {
                Some(addr) => (
                    format!("tcp:{addr}"),
                    spawn_raw_tcp_source(addr, ring.clone(), Arc::clone(&stop)),
                ),
                None if no_vm => (
                    "synthetic".to_owned(),
                    spawn_synthetic_source(
                        cfg.width,
                        cfg.height,
                        Arc::clone(&target_fps),
                        ring.clone(),
                        Arc::clone(&stop),
                    ),
                ),
                None => (
                    format!("adb:127.0.0.1:{}", cfg.adb_port),
                    spawn_adb_screencap_source(
                        format!("127.0.0.1:{}", cfg.adb_port),
                        10,
                        ring.clone(),
                        Arc::clone(&stop),
                    ),
                ),
            };

            let (audio_control, audio_ring, _audio_out, audio_worker) =
                start_audio_pipeline(audio_addr, volume, no_audio, Arc::clone(&stop));

            let preview_cfg = PreviewConfig {
                title: format!("emulator-rust — {} [{source_label}]", cfg.name),
                width: cfg.width,
                height: cfg.height,
                present_mode: PresentModePref::Mailbox,
                show_overlay: true,
                show_sidebar: sidebar,
                source_label,
                max_frames,
                target_fps,
                pin_cores: parsed_cores,
                high_priority,
                keymap_engine,
                keymap_path,
                open_editor: editor,
                input_tcp_addr: input_addr,
                audio_control,
                audio_ring,
            };

            let res = run_preview_window(preview_cfg, ring, Arc::clone(&stop));
            stop.store(true, Ordering::Relaxed);
            let _ = video_worker.join();
            if let Some(aw) = audio_worker {
                let _ = aw.join();
            }
            if let Some(vw) = vm_thread {
                let _ = vw.join();
            }
            res?;
        }
        Command::AdbShell { addr, command } => run_async(async move {
            let out = match AdbClient::connect(&addr).await {
                Ok(mut client) => client.shell(&command).await?,
                Err(AdbError::AuthRequired) => {
                    AdbServerClient::default().shell(None, &command).await?
                }
                Err(err) => return Err(err.into()),
            };
            print!("{out}");
            Ok(())
        })?,
        Command::AdbGetprop { addr, property } => run_async(async move {
            let val = match AdbClient::connect(&addr).await {
                Ok(mut client) => client.getprop(&property).await?,
                Err(AdbError::AuthRequired) => {
                    AdbServerClient::default().getprop(None, &property).await?
                }
                Err(err) => return Err(err.into()),
            };
            println!("{val}");
            Ok(())
        })?,
        Command::AdbScreencap { addr, output } => run_async(async move {
            let png = match AdbClient::connect(&addr).await {
                Ok(mut client) => client.screencap_png().await?,
                Err(AdbError::AuthRequired) => {
                    AdbServerClient::default().screencap_png(None).await?
                }
                Err(err) => return Err(err.into()),
            };
            fs::write(&output, &png)?;
            println!("Saved {} bytes to {}", png.len(), output.display());
            Ok(())
        })?,
        Command::AdbInstall { addr, apk } => run_async(async move {
            let result = match AdbClient::connect(&addr).await {
                Ok(mut client) => client.install_apk(&apk).await?,
                Err(AdbError::AuthRequired) => {
                    AdbServerClient::default().install_apk(None, &apk).await?
                }
                Err(err) => return Err(err.into()),
            };
            println!("{result}");
            Ok(())
        })?,
        Command::AdbLaunch { addr, package } => run_async(async move {
            let result = match AdbClient::connect(&addr).await {
                Ok(mut client) => client.launch_package(&package).await?,
                Err(AdbError::AuthRequired) => {
                    AdbServerClient::default()
                        .launch_package(None, &package)
                        .await?
                }
                Err(err) => return Err(err.into()),
            };
            println!("{result}");
            Ok(())
        })?,
        Command::AdbTap { addr, x, y } => run_async(async move {
            match AdbClient::connect(&addr).await {
                Ok(mut client) => client.input_tap(x, y).await?,
                Err(AdbError::AuthRequired) => {
                    AdbServerClient::default().input_tap(None, x, y).await?
                }
                Err(err) => return Err(err.into()),
            };
            println!("Tapped ({x}, {y})");
            Ok(())
        })?,
        Command::AdbDevices => run_async(async move {
            let devices = AdbServerClient::default().list_devices().await?;
            if devices.is_empty() {
                println!("No devices reported by ADB server.");
            } else {
                for (serial, state) in devices {
                    println!("{serial}\t{state}");
                }
            }
            Ok(())
        })?,
        Command::AdbDisplay {
            addr,
            width,
            height,
            dpi,
        } => run_async(async move {
            match AdbClient::connect(&addr).await {
                Ok(mut client) => {
                    let _ = client.shell(&format!("wm size {width}x{height}")).await?;
                    let _ = client.shell(&format!("wm density {dpi}")).await?;
                }
                Err(AdbError::AuthRequired) => {
                    AdbServerClient::default()
                        .set_display(None, width, height, dpi)
                        .await?;
                }
                Err(err) => return Err(err.into()),
            }
            println!("Display updated to {width}x{height} @ {dpi}dpi");
            Ok(())
        })?,
        Command::AvdList => {
            let sdk = detect_android_sdk();
            let emulator = find_emulator_binary(sdk.as_deref());
            println!(
                "Android SDK:      {}",
                sdk.as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "not found".to_owned())
            );
            println!(
                "Emulator Binary:  {}",
                emulator
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "not found".to_owned())
            );
            let avds = list_avds();
            if avds.is_empty() {
                println!("AVDs:             (none found)");
            } else {
                println!("AVDs:");
                for name in avds {
                    println!("  - {name}");
                }
            }
        }
        Command::KeymapValidate { path } => {
            let profile = KeymapProfile::from_toml_file(&path)?;
            println!(
                "Keymap '{}' is valid (toggle={}, taps={}, dpads={}, aims={})",
                profile.name,
                profile.game_mode_toggle_key,
                profile.taps.len(),
                profile.dpads.len(),
                profile.aims.len()
            );
        }
        Command::BenchInput { profile, events } => {
            let loaded = KeymapProfile::from_toml_file(&profile)?;
            let mut engine = KeymapEngine::new(loaded)?;
            let mut sink = RecordingSink::with_capacity(events * 2);
            let mut encoded = Vec::with_capacity(events * 4);

            // Activate FPS aim before replaying mixed aim, tap, and D-pad bursts.
            engine.process(
                &HostInputEvent::Key {
                    code: "F3".to_owned(),
                    pressed: true,
                },
                &mut sink,
            )?;

            let sequence = [
                HostInputEvent::Key {
                    code: "W".to_owned(),
                    pressed: true,
                },
                HostInputEvent::MouseMove { dx: 4.5, dy: -1.5 },
                HostInputEvent::Key {
                    code: "D".to_owned(),
                    pressed: true,
                },
                HostInputEvent::Key {
                    code: "MouseLeft".to_owned(),
                    pressed: true,
                },
                HostInputEvent::MouseMove { dx: -3.0, dy: 2.0 },
                HostInputEvent::Key {
                    code: "MouseLeft".to_owned(),
                    pressed: false,
                },
                HostInputEvent::Key {
                    code: "W".to_owned(),
                    pressed: false,
                },
                HostInputEvent::Key {
                    code: "D".to_owned(),
                    pressed: false,
                },
            ];

            for i in 0..events {
                engine.process(&sequence[i % sequence.len()], &mut sink)?;
            }
            for ev in &sink.events {
                encode_virtio_touch(*ev, 32_767, 32_767, &mut encoded);
            }

            println!("Profile:          {}", engine.profile().name);
            let lat = engine.latency_mut();
            println!("Host events:      {events}");
            println!("Touch events:     {}", sink.events.len());
            println!("Virtio records:   {}", encoded.len());
            println!("Dispatch p50:     {:.3} us", lat.percentile_us(50.0));
            println!("Dispatch p95:     {:.3} us", lat.percentile_us(95.0));
            println!("Dispatch p99:     {:.3} us", lat.percentile_us(99.0));
            println!("Dispatch max:     {:.3} us", lat.max_us());
            if let Some(rss) = process_rss_mb() {
                println!("Host RSS:         {rss:.2} MiB");
            }
        }
        Command::AudioDevices => {
            let devices = list_output_devices();
            if devices.is_empty() {
                println!("No audio output devices found.");
            } else {
                for (i, name) in devices.iter().enumerate() {
                    println!("{}: {name}", i + 1);
                }
            }
        }
        Command::AudioTest {
            freq,
            seconds,
            volume,
        } => {
            let format = PcmFormat::default();
            let ring = AudioRingBuffer::for_latency_ms(format, 40);
            let control = AudioControl::new(volume, false);
            let output = AudioOutput::open_default(ring.clone(), control)?;
            let stop = Arc::new(AtomicBool::new(false));
            let worker = spawn_test_tone_source(freq, output.format, ring.clone(), Arc::clone(&stop));

            std::thread::sleep(std::time::Duration::from_secs(seconds.max(1)));
            stop.store(true, Ordering::Relaxed);
            let _ = worker.join();
            let (underruns, overruns) = ring.stats();
            println!(
                "Played {:.1} Hz on '{}' ({} Hz, {} ch) — underruns={underruns}, overruns={overruns}",
                freq, output.device_name, output.format.sample_rate, output.format.channels
            );
        }
    }
    Ok(())
}

type AudioPipeline = (
    Option<AudioControl>,
    Option<AudioRingBuffer>,
    Option<AudioOutput>,
    Option<std::thread::JoinHandle<()>>,
);

fn start_audio_pipeline(
    audio_addr: Option<String>,
    volume: u32,
    no_audio: bool,
    stop: Arc<AtomicBool>,
) -> AudioPipeline {
    if no_audio {
        return (None, None, None, None);
    }
    let Some(addr) = audio_addr else {
        // Expose live mute/volume control state when running without a TCP audio source.
        return (Some(AudioControl::new(volume, false)), None, None, None);
    };

    let format = PcmFormat::default();
    let ring = AudioRingBuffer::for_latency_ms(format, 40);
    let control = AudioControl::new(volume, false);
    let output = match AudioOutput::open_default(ring.clone(), control.clone()) {
        Ok(out) => Some(out),
        Err(err) => {
            tracing::warn!(error = %err, "audio output unavailable; continuing muted");
            None
        }
    };
    let worker = spawn_tcp_audio_source(addr, ring.clone(), stop);
    (Some(control), Some(ring), output, Some(worker))
}
