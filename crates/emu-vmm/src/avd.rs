use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use emu_core::InstanceConfig;
use tokio::process::{Child, Command};
use tracing::info;

use crate::backend::{VmBackend, VmError};

pub const DEFAULT_GPU_MODE: &str = "host";

/// Attempts to locate an installed Android SDK directory from standard environment
/// variables and user-local defaults.
pub fn detect_android_sdk() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Ok(val) = env::var(var) {
            if !val.trim().is_empty() {
                candidates.push(PathBuf::from(val));
            }
        }
    }
    #[cfg(windows)]
    if let Ok(local) = env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("Android").join("Sdk"));
    }
    #[cfg(not(windows))]
    if let Ok(home) = env::var("HOME") {
        candidates.push(PathBuf::from(&home).join("Android").join("Sdk"));
        candidates.push(PathBuf::from(home).join("Library").join("Android").join("sdk"));
    }
    candidates.into_iter().find(|p| p.is_dir())
}

/// Locates the Android SDK `emulator` binary.
pub fn find_emulator_binary(sdk: Option<&Path>) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "emulator.exe"
    } else {
        "emulator"
    };
    if let Some(root) = sdk {
        let candidate = root.join("emulator").join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Returns the user's Android AVD directory if present.
pub fn avd_home_dir() -> Option<PathBuf> {
    if let Ok(val) = env::var("ANDROID_AVD_HOME") {
        let p = PathBuf::from(val);
        if p.is_dir() {
            return Some(p);
        }
    }
    let home = env::var("USERPROFILE").or_else(|_| env::var("HOME")).ok()?;
    let p = PathBuf::from(home).join(".android").join("avd");
    p.is_dir().then_some(p)
}

/// Lists configured AVD names discovered from `*.ini` descriptors.
pub fn list_avds() -> Vec<String> {
    let Some(dir) = avd_home_dir() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("ini") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                names.push(stem.to_owned());
            }
        }
    }
    names.sort();
    names
}

pub fn build_avd_args(config: &InstanceConfig) -> Result<Vec<String>, VmError> {
    config.validate()?;
    let hv = &config.hypervisor;
    let avd_name = hv
        .avd_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            VmError::Backend("hypervisor.avd_name must be set when backend = \"avd\"".to_owned())
        })?;

    // Android emulator console port is even (`adb_port - 1` when `adb_port` is odd).
    let console_port = if config.adb_port % 2 == 1 {
        config.adb_port.saturating_sub(1)
    } else {
        config.adb_port
    };
    let gpu = hv
        .gpu_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_GPU_MODE);

    let mut args = vec![
        "-avd".to_owned(),
        avd_name.to_owned(),
        "-port".to_owned(),
        console_port.to_string(),
        "-memory".to_owned(),
        config.memory_mb.to_string(),
        "-cores".to_owned(),
        config.cpus.to_string(),
        "-gpu".to_owned(),
        gpu.to_owned(),
        "-skin".to_owned(),
        format!("{}x{}", config.width, config.height),
        "-dpi-device".to_owned(),
        config.dpi.to_string(),
        "-prop".to_owned(),
        format!("qemu.sf.lcd_density={}", config.dpi),
        "-no-boot-anim".to_owned(),
        "-no-snapshot-save".to_owned(),
        "-no-metrics".to_owned(),
    ];

    if hv.no_window {
        args.push("-no-window".to_owned());
    }
    args.extend(hv.extra_args.iter().cloned());
    Ok(args)
}

#[derive(Debug, Default)]
pub struct AvdBackend {
    child: Option<Child>,
}

impl AvdBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

impl VmBackend for AvdBackend {
    fn backend_name(&self) -> &'static str {
        "avd"
    }

    async fn start(&mut self, config: &InstanceConfig) -> Result<(), VmError> {
        if self.is_running() {
            return Err(VmError::Backend("AVD emulator is already running".to_owned()));
        }
        let args = build_avd_args(config)?;
        let sdk = detect_android_sdk();
        let program = config
            .hypervisor
            .emulator_binary
            .clone()
            .or_else(|| find_emulator_binary(sdk.as_deref()))
            .ok_or_else(|| {
                VmError::Backend(
                    "Android SDK emulator binary not found; set hypervisor.emulator_binary or ANDROID_HOME"
                        .to_owned(),
                )
            })?;

        info!(
            instance = %config.name,
            program = %program.display(),
            avd = ?config.hypervisor.avd_name,
            adb_port = config.adb_port,
            "launching Android SDK emulator (AOSP/gfxstream)"
        );

        let child = Command::new(&program)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|source| VmError::Spawn {
                program: program.to_string_lossy().into_owned(),
                source,
            })?;

        self.child = Some(child);
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), VmError> {
        if let Some(mut child) = self.child.take() {
            if child.try_wait()?.is_none() {
                child.kill().await?;
                child.wait().await?;
            }
        }
        Ok(())
    }

    fn is_running(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn pid(&self) -> Option<u32> {
        self.child.as_ref().and_then(Child::id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::HypervisorBackendKind;

    #[test]
    fn builds_lean_avd_args_with_host_gpu_and_no_metrics() {
        let mut cfg = InstanceConfig::default();
        cfg.hypervisor.backend = HypervisorBackendKind::Avd;
        cfg.hypervisor.avd_name = Some("Test_AVD".to_owned());
        cfg.adb_port = 5555;
        cfg.memory_mb = 4096;
        cfg.cpus = 4;

        let args = build_avd_args(&cfg).unwrap();
        assert!(args.windows(2).any(|w| w == ["-avd", "Test_AVD"]));
        assert!(args.windows(2).any(|w| w == ["-port", "5554"]));
        assert!(args.windows(2).any(|w| w == ["-gpu", "host"]));
        assert!(args.windows(2).any(|w| w == ["-dpi-device", "240"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-prop", "qemu.sf.lcd_density=240"]));
        assert!(args.windows(2).any(|w| w == ["-memory", "4096"]));
        assert!(args.contains(&"-no-metrics".to_owned()));
        assert!(args.contains(&"-no-boot-anim".to_owned()));
    }

    #[test]
    fn rejects_missing_avd_name() {
        let mut cfg = InstanceConfig::default();
        cfg.hypervisor.backend = HypervisorBackendKind::Avd;
        assert!(build_avd_args(&cfg).is_err());
    }
}
