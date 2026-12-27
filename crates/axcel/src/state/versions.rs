//! Undo by putting the book back as it was. A command over a whole sheet
//! is worked out on a copy of the book, which shares what neither changed;
//! the copy from before is kept with the step ([`Version`]), so taking the
//! step back is putting that copy in place instead of writing every cell
//! and calculating what reads it again.
//!
//! It is only good while the book is just as the step left it. Every
//! change to the document gives it a new revision, so what is known of the
//! book's content ([`Known`]) holds for one revision; after a change that
//! has no version, the step's own record of what to write is used.

use axcel_core::Book;

use super::{Change, GridState};

/// The steps, newest first, that keep the book from before them whatever
/// memory it takes. What a step changed takes memory twice while they do.
const ALWAYS_KEPT: usize = 4;
/// The most that keep it at all, and the part of the computer's memory
/// those past [`ALWAYS_KEPT`] may take together.
const MOST_KEPT: usize = 50;
const PART_OF_MEMORY: u64 = 8;

/// The bytes the versions may take on a computer with `all` memory, `left`
/// of which can still be had. It goes by the whole, or with other apps
/// open a computer with room to spare would keep next to none; only when
/// it is nearly out do the versions make way.
fn budget(all: Option<u64>, left: Option<u64>) -> u64 {
    let part = all.unwrap_or(0) / PART_OF_MEMORY;
    part.min(left.unwrap_or(part))
}

/// The book from the other side of a step.
#[derive(Debug, Clone)]
pub(super) struct Version {
    book: Book,
    /// What names that content, and the content the step is taken back
    /// from.
    there: u64,
    here: u64,
}

/// What the content of the book is named, at one revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Known {
    content: u64,
    revision: u64,
}

/// How things stood before a command ([`GridState::mark`]).
pub struct Mark {
    book: Book,
    known: u64,
    undo: usize,
    redo: usize,
    pushed: u64,
}

/// How things stood before a command that changes little
/// ([`GridState::mark_names`]).
pub struct NameMark {
    known: u64,
    undo: usize,
    pushed: u64,
}

/// What the content of the book is named on both sides of a step that
/// keeps no version, so that the versions of older steps are good again
/// once it is taken back.
#[derive(Debug, Clone, Copy)]
pub(super) struct Names {
    there: u64,
    here: u64,
}

/// A name no other content has.
fn new_name() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

impl GridState {
    /// Notes how things stand before a command that may change much.
    pub fn mark(&mut self) -> Mark {
        let known = self.content().unwrap_or_else(new_name);
        self.know(known);
        Mark {
            book: self.book.clone(),
            known,
            undo: self.undo.len(),
            redo: self.redo.len(),
            pushed: self.pushed,
        }
    }

    /// Keeps the book as it was at `mark` with the one step made, taken
    /// back or made again since.
    pub fn keep_version(&mut self, mark: Mark) {
        if self.content().is_some() {
            // Nothing changed, or a version was put in place.
            return;
        }
        self.finish_calculation();
        let made = self.undo.len() == mark.undo + 1;
        let one = match self.pushed - mark.pushed {
            // Undo and redo.
            0 => made != (self.undo.len() + 1 == mark.undo),
            // The oldest step goes as one is made when there are many.
            1 => made || (self.undo.len() == mark.undo && mark.undo == super::MAX_UNDO),
            // Several folded into one.
            _ => made && mark.undo + 1 < super::MAX_UNDO,
        };
        if !one {
            return;
        }
        let here = new_name();
        let (undone, steps) = if self.redo.len() == mark.redo + 1 {
            (true, &mut self.redo)
        } else {
            (false, &mut self.undo)
        };
        let Some(change) = steps.last_mut() else {
            return;
        };
        // Taking a sheet away or back also moves the window off or to it.
        if change.version.is_some() || change.moves_sheets() || (undone && made) {
            return;
        }
        change.version = Some(Box::new(Version {
            book: mark.book,
            there: mark.known,
            here,
        }));
        self.know(here);
        let budget = budget(axcel_core::total_memory(), axcel_core::available_memory());
        let kept = self.versions_within(&self.undo, budget);
        self.undo.forget_versions(kept);
        let kept = self.versions_within(&self.redo, budget);
        self.redo.forget_versions(kept);
    }

    /// How many of the newest `steps` may keep their versions in `budget`
    /// bytes.
    fn versions_within(&self, steps: &super::shared::History, budget: u64) -> usize {
        let (mut newer, mut taken, mut versions) = (&self.book, 0u64, 0);
        for (i, step) in steps.iter().rev().enumerate() {
            let Some(version) = &step.version else {
                continue;
            };
            taken += version.book.bytes_apart_from(newer) as u64;
            if versions >= MOST_KEPT || (versions >= ALWAYS_KEPT && taken > budget) {
                return i;
            }
            versions += 1;
            newer = &version.book;
        }
        steps.len()
    }

    /// Notes how things stand before a command that is worked out at once.
    pub fn mark_names(&mut self) -> NameMark {
        let known = self.content().unwrap_or_else(new_name);
        self.know(known);
        NameMark {
            known,
            undo: self.undo.len(),
            pushed: self.pushed,
        }
    }

    /// Names the content on both sides of the one step made since `mark`.
    pub fn name_step(&mut self, mark: NameMark) {
        if self.content().is_some()
            || self.pushed != mark.pushed + 1
            || self.undo.len() != mark.undo + 1
        {
            return;
        }
        let here = new_name();
        let Some(change) = self.undo.last_mut() else {
            return;
        };
        if change.version.is_some() || change.moves_sheets() {
            return;
        }
        change.sides = Some(Names {
            there: mark.known,
            here,
        });
        self.know(here);
    }

    /// Notes the content after `change`, just taken back or made again:
    /// `sides` are those it had, if the book was as it left it.
    pub(super) fn know_other_side(&mut self, change: &mut Change, sides: Option<Names>) {
        if let Some(Names { there, here }) = sides {
            change.sides = Some(Names {
                there: here,
                here: there,
            });
            self.know(there);
        }
    }

    /// The names on both sides of `change`, when the book is as it left it.
    pub(super) fn sides_of(&self, change: &Change) -> Option<Names> {
        change
            .sides
            .filter(|sides| self.content() == Some(sides.here))
    }

    /// The name of the book's content, if nothing changed since it got it.
    fn content(&self) -> Option<u64> {
        self.known
            .filter(|k| k.revision == self.revision)
            .map(|k| k.content)
    }

    fn know(&mut self, content: u64) {
        self.known = Some(Known {
            content,
            revision: self.revision,
        });
    }

    /// What was just changed in the book is part of the last step, whose
    /// content was `content`: taking the step back takes that back too.
    pub(super) fn within_last_step(&mut self, content: Option<u64>) {
        if let Some(content) = content {
            self.know(content);
        }
    }

    /// The name of the content, for [`GridState::within_last_step`].
    pub(super) fn content_before(&self) -> Option<u64> {
        self.content()
    }

    /// Reverses `change` by its version, when that is good still. The
    /// change that comes back is the same one, to be reversed the other
    /// way.
    #[allow(clippy::result_large_err)] // The change is handed back, not an error.
    pub(super) fn swap_version(&mut self, mut change: Change) -> Result<Change, Change> {
        let Some(version) = change.version.take_if(|v| {
            self.known
                .is_some_and(|k| k.revision == self.revision && k.content == v.here)
        }) else {
            return Err(change);
        };
        let Version { book, there, here } = *version;
        let now = self.book.put_in_place(book);
        change.version = Some(Box::new(Version {
            book: now,
            there: here,
            here: there,
        }));
        change.other_way = !change.other_way;
        self.show_reverted(&change);
        self.know(there);
        Ok(change)
    }

    /// `change`, or when it was swapped and is the wrong way about, the
    /// one that does it: found by reversing it in the book it has.
    pub(super) fn right_way(&self, mut change: Change) -> Change {
        if !change.other_way {
            return change;
        }
        let Some(version) = change.version.take() else {
            return change;
        };
        change.other_way = false;
        let mut other = self.clone();
        other.known = None;
        other.book = version.book;
        other.revert(change)
    }
}

impl Change {
    /// Whether a sheet comes, goes, moves or is renamed.
    fn moves_sheets(&self) -> bool {
        self.sheet.is_some() || self.also.iter().any(Self::moves_sheets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::FontToggle;
    use axcel_core::{Axis, CellRef};

    /// Everything a cell and its line are, for the first rows.
    fn look(s: &GridState) -> String {
        use std::fmt::Write;
        let (book, mut out) = (&s.book, String::new());
        for sheet in book.sheet_ids() {
            for row in 0..60 {
                for col in 0..9 {
                    let at = CellRef::new(row, col);
                    let (input, value) = (book.input(sheet, at), book.get(sheet, at));
                    let (style, format) = (book.style_at(sheet, at), book.format_at(sheet, at));
                    writeln!(out, "{at} {input:?} {value:?} {style:?} {format:?}").unwrap();
                }
                write!(out, "{:?}", book.row_height(sheet, row)).unwrap();
            }
            write!(out, "{:?}", book.merges(sheet)).unwrap();
        }
        out
    }

    fn state() -> GridState {
        let mut book = Book::new();
        let sheet = book.first_sheet();
        for row in 0..40u32 {
            let n = (row * 7919) % 41;
            for (col, input) in [
                (0, n.to_string()),
                (1, format!("=A{}*2", row + 1)),
                (2, format!("=SUM(A$1:A{})", row + 1)),
                (3, format!("w{n}")),
            ] {
                book.set_input(sheet, CellRef::new(row, col), &input)
                    .unwrap();
            }
        }
        GridState::new(book)
    }

    fn select(s: &mut GridState, range: &str) {
        let (a, b) = range.split_once(':').unwrap_or((range, range));
        s.select(a.parse().unwrap(), false);
        s.select(b.parse().unwrap(), true);
    }

    type Command = fn(&mut GridState);

    const COMMANDS: &[Command] = &[
        |s| {
            select(s, "A1:D40");
            s.sort_by_active(false).unwrap();
        },
        |s| {
            select(s, "B3:C20");
            s.delete();
        },
        |s| {
            select(s, "A1:C12");
            let text = s.copy(false).unwrap();
            select(s, "F5");
            s.try_paste(Some(&text)).unwrap();
        },
        |s| {
            select(s, "A2:B9");
            let text = s.copy(true).unwrap();
            select(s, "G30");
            s.try_paste(Some(&text)).unwrap();
        },
        |s| {
            select(s, "A5:A7");
            s.insert_lines(Axis::Rows).unwrap();
        },
        |s| {
            select(s, "B1");
            s.delete_lines(Axis::Cols).unwrap();
        },
        |s| {
            select(s, "A1:H40");
            s.toggle_font(FontToggle::Bold);
        },
        |s| {
            select(s, "B1:C30");
            s.fill_down();
        },
    ];

    fn work(s: &mut GridState, f: impl FnOnce(&mut GridState)) {
        let mark = s.mark();
        f(s);
        s.keep_version(mark);
    }

    #[test]
    fn a_version_put_back_is_what_undoing_step_by_step_gives() {
        let mut seed = 11u32;
        for _ in 0..30 {
            let (mut quick, mut slow) = (state(), state());
            let mut looks = vec![look(&quick)];
            for _ in 0..6 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let command = COMMANDS[(seed >> 16) as usize % COMMANDS.len()];
                work(&mut quick, command);
                command(&mut slow);
                assert_eq!(look(&quick), look(&slow));
                if quick.undo.len() == looks.len() {
                    looks.push(look(&quick));
                }
            }
            for want in looks.iter().rev().skip(1) {
                work(&mut quick, GridState::undo);
                slow.undo();
                assert_eq!(&look(&quick), want);
                assert_eq!(&look(&slow), want);
                assert_eq!(quick.selection(), slow.selection());
            }
            for want in looks.iter().skip(1) {
                work(&mut quick, GridState::redo);
                slow.redo();
                assert_eq!(&look(&quick), want);
                assert_eq!(quick.selection(), slow.selection());
            }
        }
    }

    #[test]
    fn a_version_is_left_when_the_book_changed_otherwise() {
        let mut s = state();
        let before = look(&s);
        work(&mut s, COMMANDS[1]);
        let after = look(&s);
        assert!(s.undo.last_mut().unwrap().version.is_some());
        work(&mut s, GridState::undo);
        assert!(s.redo.last_mut().unwrap().other_way, "it was swapped");
        assert_eq!(look(&s), before);
        // Something that is not a step: the redo is found again.
        s.revision += 1;
        work(&mut s, GridState::redo);
        assert_eq!(look(&s), after);
        assert!(!s.undo.last_mut().unwrap().other_way);
        s.revision += 1;
        work(&mut s, GridState::undo);
        assert_eq!(look(&s), before);
        // That was worked out, and kept from then on.
        work(&mut s, GridState::redo);
        assert!(s.undo.last_mut().unwrap().other_way);
        assert_eq!(look(&s), after);
    }

    #[test]
    fn volatile_formulas_and_view_settings_are_of_now() {
        let mut s = state();
        select(&mut s, "H1");
        s.type_text("=RAND()");
        assert!(s.commit());
        work(&mut s, COMMANDS[1]);
        let was = s.value("H1".parse().unwrap()).cloned();
        s.store_views();
        work(&mut s, GridState::undo);
        assert_ne!(s.value("H1".parse().unwrap()).cloned(), was);
        assert_eq!(s.book.active_sheet(), Some(s.sheet()));
    }

    #[test]
    fn as_many_steps_keep_a_version_as_there_is_memory_for() {
        let mut s = state();
        for _ in 0..7 {
            work(&mut s, |s| {
                select(s, "A1");
                s.insert_lines(Axis::Rows).unwrap();
            });
        }
        // Small steps cost next to nothing.
        assert_eq!(s.versions_within(&s.undo, 1 << 30), 7);
        assert_eq!(s.versions_within(&s.undo, 0), ALWAYS_KEPT);
        s.undo.forget_versions(ALWAYS_KEPT);
        let kept = (0..7).filter(|i| s.undo.get_mut(*i).unwrap().version.is_some());
        assert_eq!(kept.count(), ALWAYS_KEPT);
        let start = look(&state());
        for _ in 0..7 {
            work(&mut s, GridState::undo);
        }
        assert_eq!(look(&s), start);
    }

    /// Other apps' memory is not counted against undo until there is hardly
    /// any left.
    #[test]
    fn the_budget_goes_by_the_whole_memory() {
        const GB: u64 = 1 << 30;
        assert_eq!(budget(Some(16 * GB), Some(6 * GB)), 2 * GB);
        assert_eq!(budget(Some(8 * GB), Some(GB / 2)), GB / 2);
        assert_eq!(budget(Some(8 * GB), None), GB);
        assert_eq!(budget(None, Some(GB)), 0);
    }

    /// A step is counted as what its rows take, not more: ten columns of
    /// numbers changed in one are ten cells a row of 40 bytes each.
    #[test]
    fn a_step_counts_for_what_it_takes() {
        let mut book = Book::new();
        let sheet = book.sheet_ids()[0];
        let cell = |i: u32| (sheet, CellRef::new(i / 10, i % 10), i.to_string());
        book.apply(&(0..10_000).map(cell).collect::<Vec<_>>());
        let mut s = GridState::new(book);
        work(&mut s, |s| {
            select(s, "A1:A1000");
            s.delete();
        });
        let version = &s.undo.last_mut().unwrap().version.clone().unwrap();
        let bytes = version.book.bytes_apart_from(&s.book);
        assert!((400_000..700_000).contains(&bytes), "{bytes}");
        assert_eq!(s.book.bytes_apart_from(&s.book.clone()), 0);
    }

    /// Entries between large steps are taken back one by one, and the
    /// versions of the steps before them are good again.
    #[test]
    fn small_steps_between_leave_the_versions_good() {
        let mut s = state();
        let entry = |s: &mut GridState, text: &str| {
            let mark = s.mark_names();
            select(s, "A3");
            s.type_text(text);
            assert!(s.commit());
            s.name_step(mark);
        };
        let mut looks = vec![look(&s)];
        work(&mut s, COMMANDS[0]);
        looks.push(look(&s));
        entry(&mut s, "77");
        looks.push(look(&s));
        entry(&mut s, "=B1+1");
        looks.push(look(&s));
        work(&mut s, COMMANDS[1]);
        looks.push(look(&s));
        for _ in 0..2 {
            for want in looks.iter().rev().skip(1) {
                work(&mut s, GridState::undo);
                assert_eq!(&look(&s), want);
            }
            let swapped = |s: &mut GridState, i: usize| s.redo.get_mut(i).unwrap().other_way;
            assert!(swapped(&mut s, 0) && swapped(&mut s, 3), "both by version");
            for want in looks.iter().skip(1) {
                work(&mut s, GridState::redo);
                assert_eq!(&look(&s), want);
            }
        }
    }
}
