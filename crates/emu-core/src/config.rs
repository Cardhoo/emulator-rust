use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

pub const DEFAULT_MIN_MEMORY_MB: u64 = 512;
pub const DEFAULT_MAX_MEMORY_MB: u64 = 65_536;
pub const DEFAULT_MIN_DIMENSION: u32 = 320;
pub const DEFAULT_MAX_DIMENSION: u32 = 7680;
pub const DEFAULT_MAX_FPS: u32 = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Abi {
    #[default]
    #[serde(rename = "x86_64")]
    X86_64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HypervisorBackendKind {
    #[default]
    Qemu,
    Avd,
    NativeWhpx,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HypervisorConfig {
    #[serde(default)]
    pub backend: HypervisorBackendKind,

    #[serde(default = "default_true")]
    pub prefer_whpx: bool,

    #[serde(default)]
    pub qemu_binary: Option<PathBuf>,

    #[serde(default)]
    pub emulator_binary: Option<PathBuf>,

    #[serde(default)]
    pub avd_name: Option<String>,

    #[serde(default)]
    pub gpu_mode: Option<String>,

    #[serde(default)]
    pub no_window: bool,

    #[serde(default)]
    pub kernel_path: Option<PathBuf>,

    #[serde(default)]
    pub initrd_path: Option<PathBuf>,

    #[serde(default)]
    pub system_image: Option<PathBuf>,

    #[serde(default)]
    pub data_image: Option<PathBuf>,

    #[serde(default)]
    pub kernel_cmdline: Option<String>,

    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl Default for HypervisorConfig {
    fn default() -> Self {
        Self {
            backend: HypervisorBackendKind::Qemu,
            prefer_whpx: true,
            qemu_binary: None,
            emulator_binary: None,
            avd_name: None,
            gpu_mode: None,
            no_window: false,
            kernel_path: None,
            initrd_path: None,
            system_image: None,
            data_image: None,
            kernel_cmdline: None,
            extra_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceConfig {
    pub name: String,

    #[serde(default)]
    pub abi: Abi,

    #[serde(default = "default_cpus")]
    pub cpus: u32,

    #[serde(default = "default_memory_mb")]
    pub memory_mb: u64,

    #[serde(default = "default_width")]
    pub width: u32,

    #[serde(default = "default_height")]
    pub height: u32,

    #[serde(default = "default_dpi")]
    pub dpi: u32,

    #[serde(default = "default_max_fps")]
    pub max_fps: u32,

    #[serde(default = "default_adb_port")]
    pub adb_port: u16,

    #[serde(default)]
    pub hypervisor: HypervisorConfig,
}

impl Default for InstanceConfig {
    fn default() -> Self {
        Self {
            name: "default".to_owned(),
            abi: Abi::X86_64,
            cpus: default_cpus(),
            memory_mb: default_memory_mb(),
            width: default_width(),
            height: default_height(),
            dpi: default_dpi(),
            max_fps: default_max_fps(),
            adb_port: default_adb_port(),
            hypervisor: HypervisorConfig::default(),
        }
    }
}

impl InstanceConfig {
    pub fn from_toml_str(input: &str) -> Result<Self, CoreError> {
        let cfg: Self = toml::from_str(input)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn from_toml_file(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let path = path.as_ref();
        let raw = fs::read_to_string(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&raw)
    }

    pub fn to_toml_string(&self) -> Result<String, CoreError> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn to_toml_file(&self, path: impl AsRef<Path>) -> Result<(), CoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|source| CoreError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let body = self.to_toml_string()?;
        fs::write(path, body).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            return Err(CoreError::Validation(
                "instance name must not be empty".to_owned(),
            ));
        }
        if !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(CoreError::Validation(
                "instance name may only contain ASCII letters, digits, '-' and '_'".to_owned(),
            ));
        }
        if self.cpus == 0 || self.cpus > 128 {
            return Err(CoreError::Validation(format!(
                "cpus must be between 1 and 128, got {}",
                self.cpus
            )));
        }
        if self.memory_mb < DEFAULT_MIN_MEMORY_MB || self.memory_mb > DEFAULT_MAX_MEMORY_MB {
            return Err(CoreError::Validation(format!(
                "memory_mb must be between {DEFAULT_MIN_MEMORY_MB} and {DEFAULT_MAX_MEMORY_MB}, got {}",
                self.memory_mb
            )));
        }
        if self.width < DEFAULT_MIN_DIMENSION || self.width > DEFAULT_MAX_DIMENSION {
            return Err(CoreError::Validation(format!(
                "width must be between {DEFAULT_MIN_DIMENSION} and {DEFAULT_MAX_DIMENSION}, got {}",
                self.width
            )));
        }
        if self.height < DEFAULT_MIN_DIMENSION || self.height > DEFAULT_MAX_DIMENSION {
            return Err(CoreError::Validation(format!(
                "height must be between {DEFAULT_MIN_DIMENSION} and {DEFAULT_MAX_DIMENSION}, got {}",
                self.height
            )));
        }
        if self.dpi < 72 || self.dpi > 960 {
            return Err(CoreError::Validation(format!(
                "dpi must be between 72 and 960, got {}",
                self.dpi
            )));
        }
        if self.max_fps == 0 || self.max_fps > DEFAULT_MAX_FPS {
            return Err(CoreError::Validation(format!(
                "max_fps must be between 1 and {DEFAULT_MAX_FPS}, got {}",
                self.max_fps
            )));
        }
        if self.adb_port == 0 {
            return Err(CoreError::Validation(
                "adb_port must be between 1 and 65535".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn validate_host_paths(&self) -> Result<(), CoreError> {
        let checks = [
            ("hypervisor.kernel_path", &self.hypervisor.kernel_path),
            ("hypervisor.initrd_path", &self.hypervisor.initrd_path),
            ("hypervisor.system_image", &self.hypervisor.system_image),
            ("hypervisor.data_image", &self.hypervisor.data_image),
        ];

        for (field, maybe_path) in checks {
            if let Some(path) = maybe_path {
                if !path.is_file() {
                    return Err(CoreError::Validation(format!(
                        "{field} does not exist or is not a file: {}",
                        path.display()
                    )));
                }
            }
        }
        Ok(())
    }
}

const fn default_true() -> bool {
    true
}

const fn default_cpus() -> u32 {
    2
}

const fn default_memory_mb() -> u64 {
    2048
}

const fn default_width() -> u32 {
    1600
}

const fn default_height() -> u32 {
    900
}

const fn default_dpi() -> u32 {
    240
}

const fn default_max_fps() -> u32 {
    60
}

const fn default_adb_port() -> u16 {
    5555
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips_toml() {
        let cfg = InstanceConfig::default();
        let encoded = cfg.to_toml_string().expect("serialize");
        let decoded = InstanceConfig::from_toml_str(&encoded).expect("deserialize");
        assert_eq!(cfg, decoded);
    }

    #[test]
    fn rejects_invalid_config_values() {
        let bad_name = InstanceConfig {
            name: "bad name!".to_owned(),
            ..Default::default()
        };
        assert!(bad_name.validate().is_err());

        let low_ram = InstanceConfig {
            memory_mb: 128,
            ..Default::default()
        };
        assert!(low_ram.validate().is_err());

        let zero_cpu = InstanceConfig {
            cpus: 0,
            ..Default::default()
        };
        assert!(zero_cpu.validate().is_err());

        let zero_port = InstanceConfig {
            adb_port: 0,
            ..Default::default()
        };
        assert!(zero_port.validate().is_err());
    }
}
