use std::process::Stdio;

use emu_core::InstanceConfig;
use tokio::process::{Child, Command};
use tracing::info;

use crate::backend::{VmBackend, VmError};
use crate::probe::probe_host;

pub const DEFAULT_QEMU_BINARY: &str = "qemu-system-x86_64";

#[derive(Debug, Default)]
pub struct QemuBackend {
    child: Option<Child>,
    whpx_available: Option<bool>,
}

impl QemuBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_whpx_override(whpx_available: bool) -> Self {
        Self {
            child: None,
            whpx_available: Some(whpx_available),
        }
    }
}

pub fn build_qemu_args(
    config: &InstanceConfig,
    whpx_available: bool,
) -> Result<Vec<String>, VmError> {
    config.validate()?;

    let hv = &config.hypervisor;
    if hv.kernel_path.is_none() && hv.system_image.is_none() {
        return Err(VmError::Backend(
            "at least one of hypervisor.kernel_path or hypervisor.system_image must be configured"
                .to_owned(),
        ));
    }

    let mut args = vec![
        "-name".to_owned(),
        config.name.clone(),
        "-machine".to_owned(),
        "q35".to_owned(),
        "-smp".to_owned(),
        config.cpus.to_string(),
        "-m".to_owned(),
        config.memory_mb.to_string(),
        "-display".to_owned(),
        "none".to_owned(),
        "-serial".to_owned(),
        "stdio".to_owned(),
    ];

    let accel = if hv.prefer_whpx && whpx_available {
        "whpx"
    } else {
        "tcg"
    };
    args.push("-accel".to_owned());
    args.push(accel.to_owned());

    if let Some(kernel) = &hv.kernel_path {
        args.push("-kernel".to_owned());
        args.push(kernel.to_string_lossy().into_owned());
    }

    if let Some(initrd) = &hv.initrd_path {
        args.push("-initrd".to_owned());
        args.push(initrd.to_string_lossy().into_owned());
    }

    if let Some(cmdline) = &hv.kernel_cmdline {
        args.push("-append".to_owned());
        args.push(cmdline.clone());
    }

    if let Some(system_image) = &hv.system_image {
        args.push("-drive".to_owned());
        args.push(format!(
            "file={},if=virtio,format=raw,readonly=on",
            system_image.to_string_lossy()
        ));
    }

    if let Some(data_image) = &hv.data_image {
        args.push("-drive".to_owned());
        args.push(format!(
            "file={},if=virtio,format=raw",
            data_image.to_string_lossy()
        ));
    }

    args.push("-netdev".to_owned());
    args.push(format!(
        "user,id=net0,hostfwd=tcp:127.0.0.1:{}-:5555",
        config.adb_port
    ));
    args.push("-device".to_owned());
    args.push("virtio-net-pci,netdev=net0".to_owned());

    args.extend(hv.extra_args.iter().cloned());
    Ok(args)
}

impl VmBackend for QemuBackend {
    fn backend_name(&self) -> &'static str {
        "qemu"
    }

    async fn start(&mut self, config: &InstanceConfig) -> Result<(), VmError> {
        if self.is_running() {
            return Err(VmError::Backend("VM process is already running".to_owned()));
        }
        config.validate_host_paths()?;

        let whpx_ok = self
            .whpx_available
            .unwrap_or_else(|| probe_host().whpx.is_available());
        let args = build_qemu_args(config, whpx_ok)?;

        let program = config
            .hypervisor
            .qemu_binary
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| DEFAULT_QEMU_BINARY.to_owned());

        info!(
            instance = %config.name,
            program = %program,
            whpx = whpx_ok,
            adb_port = config.adb_port,
            "launching QEMU guest"
        );

        let child = Command::new(&program)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|source| VmError::Spawn { program, source })?;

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
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn builds_whpx_args_when_available() {
        let mut cfg = InstanceConfig::default();
        cfg.hypervisor.system_image = Some(PathBuf::from("system.img"));
        cfg.hypervisor.data_image = Some(PathBuf::from("userdata.img"));
        cfg.adb_port = 5560;

        let args = build_qemu_args(&cfg, true).expect("build args");
        assert!(args.windows(2).any(|w| w == ["-accel", "whpx"]));
        assert!(args
            .iter()
            .any(|a| a.contains("hostfwd=tcp:127.0.0.1:5560-:5555")));
        assert!(args.iter().any(|a| a.contains("file=system.img,if=virtio")));
        assert!(args
            .iter()
            .any(|a| a.contains("file=userdata.img,if=virtio")));
    }

    #[test]
    fn falls_back_to_tcg_when_whpx_unavailable() {
        let mut cfg = InstanceConfig::default();
        cfg.hypervisor.kernel_path = Some(PathBuf::from("bzImage"));

        let args = build_qemu_args(&cfg, false).expect("build args");
        assert!(args.windows(2).any(|w| w == ["-accel", "tcg"]));
        assert!(args.windows(2).any(|w| w == ["-kernel", "bzImage"]));
    }

    #[test]
    fn requires_kernel_or_system_image() {
        let cfg = InstanceConfig::default();
        assert!(build_qemu_args(&cfg, false).is_err());
    }
}
