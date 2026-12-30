use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhpxStatus {
    Available,
    Disabled,
    LibraryMissing,
    Error(i32),
    UnsupportedPlatform,
}

impl WhpxStatus {
    pub fn is_available(&self) -> bool {
        matches!(self, WhpxStatus::Available)
    }
}

impl fmt::Display for WhpxStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WhpxStatus::Available => write!(f, "available"),
            WhpxStatus::Disabled => write!(f, "disabled (enable Windows Hypervisor Platform)"),
            WhpxStatus::LibraryMissing => write!(f, "unavailable (WinHvPlatform.dll not found)"),
            WhpxStatus::Error(hr) => write!(f, "error (HRESULT 0x{hr:08X})"),
            WhpxStatus::UnsupportedPlatform => write!(f, "unsupported on this OS"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCapabilities {
    pub os: &'static str,
    pub arch: &'static str,
    pub logical_cpus: usize,
    pub total_memory_mb: Option<u64>,
    pub available_memory_mb: Option<u64>,
    pub whpx: WhpxStatus,
}

pub fn probe_host() -> HostCapabilities {
    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let (total_memory_mb, available_memory_mb) = probe_memory_mb();
    let whpx = probe_whpx();

    HostCapabilities {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        logical_cpus,
        total_memory_mb,
        available_memory_mb,
        whpx,
    }
}

#[cfg(windows)]
fn probe_memory_mb() -> (Option<u64>, Option<u64>) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: `MEMORYSTATUSEX` is a plain C struct where all-zero is valid, and
    // `dwLength` is initialized to the exact struct size as required by the API.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return (None, None);
    }
    const MIB: u64 = 1024 * 1024;
    (
        Some(status.ullTotalPhys / MIB),
        Some(status.ullAvailPhys / MIB),
    )
}

#[cfg(not(windows))]
fn probe_memory_mb() -> (Option<u64>, Option<u64>) {
    (None, None)
}

#[cfg(windows)]
fn probe_whpx() -> WhpxStatus {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    // WHvCapabilityCodeHypervisorPresent = 0x0000_0000 per Windows Hypervisor Platform API.
    const WHV_CAPABILITY_CODE_HYPERVISOR_PRESENT: u32 = 0x0000_0000;
    const S_OK: i32 = 0;

    type WHvGetCapabilityFn =
        unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;

    let dll_name: Vec<u16> = "WinHvPlatform.dll\0".encode_utf16().collect();
    // SAFETY: `dll_name` is a valid NUL-terminated UTF-16 string.
    let module = unsafe { LoadLibraryW(dll_name.as_ptr()) };
    if module.is_null() {
        return WhpxStatus::LibraryMissing;
    }

    let result = {
        let proc_name = b"WHvGetCapability\0";
        // SAFETY: `module` is a live handle and `proc_name` is NUL-terminated ASCII.
        let proc = unsafe { GetProcAddress(module, proc_name.as_ptr()) };
        match proc {
            None => WhpxStatus::LibraryMissing,
            Some(addr) => {
                // SAFETY: `WHvGetCapability` matches the documented WinHvPlatform.dll ABI.
                let get_cap: WHvGetCapabilityFn = unsafe { std::mem::transmute(addr) };
                let mut present: i32 = 0;
                let mut written: u32 = 0;
                // SAFETY: `present` and `written` are valid writable stack pointers.
                let hr = unsafe {
                    get_cap(
                        WHV_CAPABILITY_CODE_HYPERVISOR_PRESENT,
                        (&mut present as *mut i32).cast::<c_void>(),
                        std::mem::size_of::<i32>() as u32,
                        &mut written,
                    )
                };
                if hr != S_OK {
                    WhpxStatus::Error(hr)
                } else if present != 0 {
                    WhpxStatus::Available
                } else {
                    WhpxStatus::Disabled
                }
            }
        }
    };

    // SAFETY: `module` was returned by a successful `LoadLibraryW` call above.
    unsafe { FreeLibrary(module) };
    result
}

#[cfg(not(windows))]
fn probe_whpx() -> WhpxStatus {
    WhpxStatus::UnsupportedPlatform
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_reports_at_least_one_cpu() {
        let caps = probe_host();
        assert!(caps.logical_cpus >= 1);
        assert!(!caps.os.is_empty());
        assert!(!caps.arch.is_empty());
    }
}
