use std::path::PathBuf;
use thiserror::Error;

use crate::state::InstanceState;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse TOML configuration: {0}")]
    ConfigParse(#[from] toml::de::Error),

    #[error("failed to serialize TOML configuration: {0}")]
    ConfigSerialize(#[from] toml::ser::Error),

    #[error("invalid configuration: {0}")]
    Validation(String),

    #[error("invalid state transition from {from} to {to}")]
    InvalidTransition { from: InstanceState, to: InstanceState },
}
