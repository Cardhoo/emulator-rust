use crate::error::CoreError;

/// Parses a comma-separated list of logical CPU core indices (e.g. `"0,1,2,3"`).
pub fn parse_core_list(spec: &str) -> Result<Vec<usize>, CoreError> {
    let mut cores = Vec::new();
    for raw in spec.split(',') {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        let idx: usize = part.parse().map_err(|_| {
            CoreError::Validation(format!("invalid CPU core index '{part}'"))
        })?;
        if idx >= usize::BITS as usize {
            return Err(CoreError::Validation(format!(
                "CPU core index {idx} exceeds platform affinity bit width ({})",
                usize::BITS
            )));
        }
        if !cores.contains(&idx) {
            cores.push(idx);
        }
    }
    if cores.is_empty() {
        return Err(CoreError::Validation(
            "CPU core list must contain at least one index".to_owned(),
        ));
    }
    cores.sort_unstable();
    Ok(cores)
}

/// Converts logical CPU core indices into an OS affinity bitmask.
pub fn cores_to_affinity_mask(cores: &[usize]) -> Result<usize, CoreError> {
    if cores.is_empty() {
        return Err(CoreError::Validation(
            "CPU core list must not be empty".to_owned(),
        ));
    }
    let mut mask = 0usize;
    for &idx in cores {
        if idx >= usize::BITS as usize {
            return Err(CoreError::Validation(format!(
                "CPU core index {idx} exceeds platform affinity bit width ({})",
                usize::BITS
            )));
        }
        mask |= 1usize << idx;
    }
    Ok(mask)
}

/// Applies a CPU affinity mask to the calling thread.
#[cfg(windows)]
pub fn apply_current_thread_affinity(cores: &[usize]) -> Result<usize, CoreError> {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadAffinityMask};

    let mask = cores_to_affinity_mask(cores)?;
    // SAFETY: `GetCurrentThread` returns a valid pseudo-handle for the calling thread.
    let prev = unsafe { SetThreadAffinityMask(GetCurrentThread(), mask) };
    if prev == 0 {
        return Err(CoreError::Validation(format!(
            "SetThreadAffinityMask failed for mask 0x{mask:X}: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(mask)
}

#[cfg(not(windows))]
pub fn apply_current_thread_affinity(cores: &[usize]) -> Result<usize, CoreError> {
    cores_to_affinity_mask(cores)
}

/// Applies a CPU affinity mask to the current process.
#[cfg(windows)]
pub fn apply_process_affinity(cores: &[usize]) -> Result<usize, CoreError> {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessAffinityMask};

    let mask = cores_to_affinity_mask(cores)?;
    // SAFETY: `GetCurrentProcess` returns a valid pseudo-handle for the current process.
    let ok = unsafe { SetProcessAffinityMask(GetCurrentProcess(), mask) };
    if ok == 0 {
        return Err(CoreError::Validation(format!(
            "SetProcessAffinityMask failed for mask 0x{mask:X}: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(mask)
}

#[cfg(not(windows))]
pub fn apply_process_affinity(cores: &[usize]) -> Result<usize, CoreError> {
    cores_to_affinity_mask(cores)
}

/// Raises the calling thread priority slightly for smoother frame pacing and input response.
#[cfg(windows)]
pub fn boost_current_thread_priority() -> Result<(), CoreError> {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };

    // SAFETY: `GetCurrentThread` returns a valid pseudo-handle for the calling thread.
    let ok = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
    if ok == 0 {
        return Err(CoreError::Validation(format!(
            "SetThreadPriority failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn boost_current_thread_priority() -> Result<(), CoreError> {
    Ok(())
}

/// Returns the current process working set (resident memory) in MiB, if supported.
#[cfg(windows)]
pub fn process_rss_mb() -> Option<f32> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: `PROCESS_MEMORY_COUNTERS` is a plain C struct where zeroed memory is valid.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `counters.cb` matches the struct size and `GetCurrentProcess` is always valid.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok == 0 {
        return None;
    }
    Some(counters.WorkingSetSize as f32 / (1024.0_f32 * 1024.0_f32))
}

#[cfg(not(windows))]
pub fn process_rss_mb() -> Option<f32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_deduplicates_and_sorts_core_list() {
        let cores = parse_core_list("3, 0, 2, 0").unwrap();
        assert_eq!(cores, vec![0, 2, 3]);
        assert_eq!(cores_to_affinity_mask(&cores).unwrap(), 0b1101);
    }

    #[test]
    fn rejects_empty_or_invalid_core_lists() {
        assert!(parse_core_list("").is_err());
        assert!(parse_core_list(" , ").is_err());
        assert!(parse_core_list("abc").is_err());
        assert!(parse_core_list("999").is_err());
        assert!(cores_to_affinity_mask(&[]).is_err());
    }

    #[test]
    fn reports_positive_rss_on_windows() {
        #[cfg(windows)]
        {
            let rss = process_rss_mb().expect("RSS on Windows");
            assert!(rss > 0.0);
        }
    }
}
