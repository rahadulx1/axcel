//! How many cells a command may write. As in Excel, nothing but the sheet
//! and the computer's memory limits a fill or a paste: one there is no
//! memory for is refused, where trying would end the app and lose what is
//! not saved.

/// What a refused command says.
pub(super) const NO_ROOM: &str =
    "There is not enough memory to write that many cells. Select fewer cells.";

/// What a value and a formula take while they are written, with what
/// undoing that needs, in bytes, as measured with whole columns filled.
const VALUE: u64 = 250;
const FORMULA: u64 = 650;

/// So many cells are written without asking the system for its memory.
const ALWAYS: u64 = 1 << 20;

/// Whether there is memory to write so many cells.
pub(super) fn has_room_for(values: u64, formulas: u64) -> bool {
    let needed = values
        .saturating_mul(VALUE)
        .saturating_add(formulas.saturating_mul(FORMULA));
    values.saturating_add(formulas) <= ALWAYS || memory().is_none_or(|bytes| needed <= bytes)
}

#[cfg(test)]
thread_local! {
    /// The memory tests say there is.
    pub(super) static MEMORY: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn memory() -> Option<u64> {
    MEMORY.get().or_else(system_memory)
}

#[cfg(not(test))]
fn memory() -> Option<u64> {
    system_memory()
}

/// The memory the app may still use, in bytes. macOS makes its swap file as
/// large as it needs, so there it is all the computer has.
#[cfg(target_os = "macos")]
fn system_memory() -> Option<u64> {
    static ALL: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *ALL.get_or_init(|| {
        let out = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        String::from_utf8(out.stdout).ok()?.trim().parse().ok()
    })
}

/// The memory the app may still use, in bytes: what Windows can still
/// promise, page file included. Asking for more fails.
#[cfg(windows)]
#[allow(unsafe_code)]
fn system_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid MEMORYSTATUSEX with its length set, as the
    // call asks, and outlives it.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    // Some is left for everything else.
    ok.then(|| status.ullAvailPageFile / 10 * 9)
}

/// The memory the app may still use, in bytes, swap included.
#[cfg(not(any(target_os = "macos", windows)))]
fn system_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kilobytes = |name: &str| -> Option<u64> {
        let line = info.lines().find(|l| l.starts_with(name))?;
        line.split_whitespace().nth(1)?.parse().ok()
    };
    Some((kilobytes("MemAvailable:")? + kilobytes("SwapFree:").unwrap_or(0)) * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_says_how_much_memory_there_is() {
        let bytes = system_memory().expect("the system says");
        assert!(bytes > 64 << 20, "{bytes}");
    }

    #[test]
    fn room_follows_the_memory() {
        MEMORY.set(Some(VALUE * 3 * ALWAYS));
        assert!(has_room_for(3 * ALWAYS, 0));
        assert!(!has_room_for(3 * ALWAYS + 1, 0));
        assert!(!has_room_for(0, 3 * ALWAYS));
        assert!(!has_room_for(u64::MAX, u64::MAX));
        MEMORY.set(Some(0));
        assert!(has_room_for(ALWAYS, 0));
        MEMORY.set(None);
    }
}
