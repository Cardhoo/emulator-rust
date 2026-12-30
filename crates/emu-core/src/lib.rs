pub mod config;
pub mod error;
pub mod metrics;
pub mod perf;
pub mod state;

pub use config::{Abi, HypervisorBackendKind, HypervisorConfig, InstanceConfig};
pub use error::CoreError;
pub use metrics::StartupMetrics;
pub use perf::{
    apply_current_thread_affinity, apply_process_affinity, boost_current_thread_priority,
    cores_to_affinity_mask, parse_core_list, process_rss_mb,
};
pub use state::{InstanceState, InstanceStateMachine};
