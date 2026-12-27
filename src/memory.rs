//! How much memory this process uses, as the operating system counts it.

/// In bytes.
#[derive(Clone, Copy, Debug)]
pub struct Memory {
    pub current: u64,
    /// The most used at any time since the process started.
    pub peak: u64,
}

/// The "physical footprint", which is what Activity Monitor shows as memory.
/// On Apple silicon it includes textures.
#[cfg(target_os = "macos")]
pub fn process() -> Option<Memory> {
    // SAFETY: the struct is plain integers, so all zeros is a valid value.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    // SAFETY: the flavor matches the type of the buffer.
    let status = unsafe {
        libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&raw mut info).cast())
    };
    (status == 0).then_some(Memory {
        current: info.ri_phys_footprint,
        peak: info.ri_lifetime_max_phys_footprint,
    })
}

/// The working set. Memory on a separate graphics card is not part of it.
#[cfg(windows)]
pub fn process() -> Option<Memory> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: the struct is plain integers, so all zeros is a valid value.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the size passed is that of the buffer.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(Memory {
        current: counters.WorkingSetSize as u64,
        peak: counters.PeakWorkingSetSize as u64,
    })
}

/// The resident set. Memory on a separate graphics card is not part of it.
#[cfg(target_os = "linux")]
pub fn process() -> Option<Memory> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let bytes = |key: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(key))?;
        let kib: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;
        Some(kib * 1024)
    };
    Some(Memory {
        current: bytes("VmRSS:")?,
        peak: bytes("VmHWM:")?,
    })
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub fn process() -> Option<Memory> {
    None
}

/// Bytes as a number of megabytes (of 1,000,000 bytes, as Activity Monitor and
/// the generator of the test library count them).
pub fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_in_use_is_reported_and_its_peak_is_kept() {
        let before = process().unwrap();
        assert!(before.current > 0 && before.peak > 0);

        // Writing to the pages is what makes them count.
        let block = std::hint::black_box(vec![1u8; 64 << 20]);
        let during = process().unwrap();
        assert!(during.current > before.current + (32 << 20));
        drop(block);
        assert!(process().unwrap().peak >= before.current + (32 << 20));
    }
}
