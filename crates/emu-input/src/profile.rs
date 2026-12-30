use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::events::InputError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TapBinding {
    pub id: String,
    pub key: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DpadBinding {
    pub id: String,
    pub up: String,
    pub down: String,
    pub left: String,
    pub right: String,
    pub center_x: f32,
    pub center_y: f32,
    pub radius_x: f32,
    pub radius_y: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AimBinding {
    pub id: String,
    pub toggle_key: String,
    pub center_x: f32,
    pub center_y: f32,
    pub sensitivity_x: f32,
    pub sensitivity_y: f32,
    pub max_delta_x: f32,
    pub max_delta_y: f32,
    #[serde(default = "default_true")]
    pub reset_on_bounds: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeymapProfile {
    pub name: String,
    #[serde(default = "default_toggle_key")]
    pub game_mode_toggle_key: String,
    #[serde(default)]
    pub taps: Vec<TapBinding>,
    #[serde(default)]
    pub dpads: Vec<DpadBinding>,
    #[serde(default)]
    pub aims: Vec<AimBinding>,
}

const fn default_true() -> bool {
    true
}

fn default_toggle_key() -> String {
    "F2".to_owned()
}

fn check_norm(label: &str, value: f32) -> Result<(), InputError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(InputError::InvalidProfile(format!(
            "{label} must be within 0.0..=1.0, got {value}"
        )));
    }
    Ok(())
}

fn check_positive(label: &str, value: f32) -> Result<(), InputError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(InputError::InvalidProfile(format!(
            "{label} must be finite and > 0.0, got {value}"
        )));
    }
    Ok(())
}

impl KeymapProfile {
    pub fn from_toml_str(input: &str) -> Result<Self, InputError> {
        let profile: Self = toml::from_str(input)?;
        profile.validate()?;
        Ok(profile)
    }

    pub fn from_toml_file(path: impl AsRef<Path>) -> Result<Self, InputError> {
        let raw = fs::read_to_string(path)?;
        Self::from_toml_str(&raw)
    }

    pub fn to_toml_string(&self) -> Result<String, InputError> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn validate(&self) -> Result<(), InputError> {
        if self.name.trim().is_empty() {
            return Err(InputError::InvalidProfile(
                "profile name must not be empty".to_owned(),
            ));
        }
        if self.game_mode_toggle_key.trim().is_empty() {
            return Err(InputError::InvalidProfile(
                "game_mode_toggle_key must not be empty".to_owned(),
            ));
        }

        let mut ids = HashSet::new();
        for tap in &self.taps {
            if tap.id.trim().is_empty() || !ids.insert(tap.id.as_str()) {
                return Err(InputError::InvalidProfile(format!(
                    "tap binding id '{}' is empty or duplicated",
                    tap.id
                )));
            }
            if tap.key.trim().is_empty() {
                return Err(InputError::InvalidProfile(format!(
                    "tap '{}' key must not be empty",
                    tap.id
                )));
            }
            check_norm("tap.x", tap.x)?;
            check_norm("tap.y", tap.y)?;
        }

        for dpad in &self.dpads {
            if dpad.id.trim().is_empty() || !ids.insert(dpad.id.as_str()) {
                return Err(InputError::InvalidProfile(format!(
                    "dpad binding id '{}' is empty or duplicated",
                    dpad.id
                )));
            }
            for (kname, kval) in [
                ("up", &dpad.up),
                ("down", &dpad.down),
                ("left", &dpad.left),
                ("right", &dpad.right),
            ] {
                if kval.trim().is_empty() {
                    return Err(InputError::InvalidProfile(format!(
                        "dpad '{}' key '{kname}' must not be empty",
                        dpad.id
                    )));
                }
            }
            check_norm("dpad.center_x", dpad.center_x)?;
            check_norm("dpad.center_y", dpad.center_y)?;
            check_positive("dpad.radius_x", dpad.radius_x)?;
            check_positive("dpad.radius_y", dpad.radius_y)?;
        }

        for aim in &self.aims {
            if aim.id.trim().is_empty() || !ids.insert(aim.id.as_str()) {
                return Err(InputError::InvalidProfile(format!(
                    "aim binding id '{}' is empty or duplicated",
                    aim.id
                )));
            }
            if aim.toggle_key.trim().is_empty() {
                return Err(InputError::InvalidProfile(format!(
                    "aim '{}' toggle_key must not be empty",
                    aim.id
                )));
            }
            check_norm("aim.center_x", aim.center_x)?;
            check_norm("aim.center_y", aim.center_y)?;
            check_positive("aim.sensitivity_x", aim.sensitivity_x)?;
            check_positive("aim.sensitivity_y", aim.sensitivity_y)?;
            check_positive("aim.max_delta_x", aim.max_delta_x)?;
            check_positive("aim.max_delta_y", aim.max_delta_y)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_profile_parses_and_validates() {
        let raw = r#"
name = "sample"
game_mode_toggle_key = "F2"

[[taps]]
id = "fire"
key = "MouseLeft"
x = 0.85
y = 0.70

[[dpads]]
id = "move"
up = "W"
down = "S"
left = "A"
right = "D"
center_x = 0.15
center_y = 0.75
radius_x = 0.08
radius_y = 0.12
"#;
        let profile = KeymapProfile::from_toml_str(raw).unwrap();
        assert_eq!(profile.taps.len(), 1);
        assert_eq!(profile.dpads.len(), 1);
    }

    #[test]
    fn rejects_out_of_range_coords_and_duplicate_ids() {
        let bad = KeymapProfile {
            name: "bad".to_owned(),
            game_mode_toggle_key: "F2".to_owned(),
            taps: vec![
                TapBinding {
                    id: "dup".to_owned(),
                    key: "A".to_owned(),
                    x: 1.5,
                    y: 0.5,
                },
            ],
            dpads: Vec::new(),
            aims: Vec::new(),
        };
        assert!(bad.validate().is_err());

        let dup = KeymapProfile {
            name: "dup".to_owned(),
            game_mode_toggle_key: "F2".to_owned(),
            taps: vec![
                TapBinding {
                    id: "same".to_owned(),
                    key: "A".to_owned(),
                    x: 0.2,
                    y: 0.2,
                },
                TapBinding {
                    id: "same".to_owned(),
                    key: "B".to_owned(),
                    x: 0.4,
                    y: 0.4,
                },
            ],
            dpads: Vec::new(),
            aims: Vec::new(),
        };
        assert!(dup.validate().is_err());
    }
}
