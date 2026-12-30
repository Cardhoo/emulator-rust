use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use emu_adb::AdbClient;
use emu_core::{HypervisorBackendKind, InstanceConfig};
use emu_vmm::{probe_host, InstanceController, QemuBackend};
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
    Run { path: PathBuf },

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
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    if let Err(err) = dispatch(cli).await {
        error!("{err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn dispatch(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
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
        Command::Run { path } => {
            let cfg = InstanceConfig::from_toml_file(&path)?;
            if cfg.hypervisor.backend != HypervisorBackendKind::Qemu {
                return Err(
                    "native WHPX backend is not implemented yet; set hypervisor.backend = \"qemu\""
                        .into(),
                );
            }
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
        Command::AdbShell { addr, command } => {
            let mut client = AdbClient::connect(&addr).await?;
            let out = client.shell(&command).await?;
            print!("{out}");
        }
        Command::AdbGetprop { addr, property } => {
            let mut client = AdbClient::connect(&addr).await?;
            let val = client.getprop(&property).await?;
            println!("{val}");
        }
        Command::AdbScreencap { addr, output } => {
            let mut client = AdbClient::connect(&addr).await?;
            let png = client.screencap_png().await?;
            fs::write(&output, &png)?;
            println!("Saved {} bytes to {}", png.len(), output.display());
        }
    }
    Ok(())
}
