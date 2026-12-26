//! Giving memory back to the system once something large is done with.
//!
//! The allocator keeps what a thread freed for that thread to use again,
//! and what threads that have ended left behind until another thread needs
//! it. Reading a large workbook on several threads leaves about as much of
//! that as the workbook itself takes (seven million cells: 1,059 MB held
//! where 538 were in use), so it is handed back when the work is over.

/// Gives back what this thread, and those that have ended, hold and do not
/// use. It takes a few milliseconds with a large workbook open: call it on
/// the thread that did the work, not the one that draws.
#[cfg(any(windows, target_os = "macos"))]
#[allow(unsafe_code)]
pub fn give_back() {
    // SAFETY: `mi_collect` takes no pointers and may be called from any
    // thread at any time; it frees only pages nothing is allocated in.
    unsafe { libmimalloc_sys::mi_collect(true) }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn give_back() {}
