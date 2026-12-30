use std::future::Future;

use emu_core::{CoreError, InstanceConfig};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VmError {
    #[error(transparent)]
    Core(#[from] CoreError),

    #[error("hypervisor backend error: {0}")]
    Backend(String),

    #[error("failed to launch VM process '{program}': {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },

    #[error("VM process I/O error: {0}")]
    ProcessIo(#[from] std::io::Error),

    #[error("native WHPX backend is not yet implemented; use backend = \"qemu\" in milestone 1")]
    NotImplemented,
}

pub trait VmBackend: Send {
    fn backend_name(&self) -> &'static str;

    fn start(&mut self, config: &InstanceConfig) -> impl Future<Output = Result<(), VmError>> + Send;

    fn stop(&mut self) -> impl Future<Output = Result<(), VmError>> + Send;

    fn is_running(&mut self) -> bool;

    fn pid(&self) -> Option<u32>;
}
