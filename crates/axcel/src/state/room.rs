//! How many cells a command may write. As in Excel, nothing but the sheet
//! and the computer's memory limits a fill or a paste: one there is no
//! memory for is refused, where trying would end the app and lose what is
//! not saved.

use axcel_core::available_memory;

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
    MEMORY.get().or_else(available_memory)
}

#[cfg(not(test))]
fn memory() -> Option<u64> {
    available_memory()
}

#[cfg(test)]
mod tests {
    use super::*;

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
