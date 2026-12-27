//! How much memory there is. As in Excel, nothing but the sheet and the
//! computer's memory limits how many cells a command writes or an array
//! holds: what there is no memory for is refused, where trying would end
//! the app and lose what is not saved.

/// The memory the app may still use, in bytes. macOS makes its swap file as
/// large as it needs, so there it is all the computer has.
#[cfg(target_os = "macos")]
pub fn available_memory() -> Option<u64> {
    static ALL: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *ALL.get_or_init(|| {
        let out = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        String::from_utf8(out.stdout).ok()?.trim().parse().ok()
    })
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn status() -> Option<windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid MEMORYSTATUSEX with its length set, as the
    // call asks, and outlives it.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    ok.then_some(status)
}

/// The memory the app may still use, in bytes: what Windows can still
/// promise, page file included. Asking for more fails.
#[cfg(windows)]
pub fn available_memory() -> Option<u64> {
    // Some is left for everything else.
    Some(status()?.ullAvailPageFile / 10 * 9)
}

/// The memory the computer has, in bytes, whoever uses it now.
#[cfg(target_os = "macos")]
pub fn total_memory() -> Option<u64> {
    available_memory()
}

/// The memory the computer has, in bytes, whoever uses it now.
#[cfg(windows)]
pub fn total_memory() -> Option<u64> {
    Some(status()?.ullTotalPhys)
}

/// The memory the computer has, in bytes, whoever uses it now.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn total_memory() -> Option<u64> {
    meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?, "MemTotal:")
}

/// The memory the app may still use, in bytes, swap included.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn available_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    Some(meminfo(&info, "MemAvailable:")? + meminfo(&info, "SwapFree:").unwrap_or(0))
}

/// What a line of `/proc/meminfo` says, in bytes.
#[cfg(not(any(target_os = "macos", windows)))]
fn meminfo(info: &str, name: &str) -> Option<u64> {
    let line = info.lines().find(|l| l.starts_with(name))?;
    let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kilobytes * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_says_how_much_memory_there_is() {
        let bytes = available_memory().expect("the system says");
        assert!(bytes > 64 << 20, "{bytes}");
        let all = total_memory().expect("the system says");
        assert!(all > 512 << 20, "{all}");
    }
}
