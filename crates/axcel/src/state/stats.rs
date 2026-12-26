//! What the status bar says about the selection: how many cells it holds
//! and what its numbers add up to, worked out once per selection and
//! state of the sheet rather than on every frame.

use axcel_core::{Book, CellRange, CellValue, SheetId};

use super::GridState;

/// Selections up to this many cells are summed as soon as they are
/// asked about; larger ones are worth waiting for the selection to
/// settle, since a drag changes it on every mouse move.
pub const STATS_AT_ONCE_CELLS: u64 = 20_000;

/// Counts and sums over the selected cells that hold something and show:
/// those in rows and columns that are hidden or filtered out do not count,
/// as in Excel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionStats {
    /// Cells holding anything.
    pub count: usize,
    /// Cells holding a number.
    pub numbers: usize,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
}

/// What statistics are of: the state of the document, the sheet, and the
/// selected cells (the current block, and a count that changes with the
/// others).
pub type StatsKey = (u64, SheetId, CellRange, u64);

/// The statistics last worked out, and what they are of.
#[derive(Debug, Default, Clone)]
pub struct StatsCache {
    key: Option<StatsKey>,
    stats: Option<SelectionStats>,
}

impl SelectionStats {
    /// Those of `selection`: a pass over its cells that hold something.
    fn of(book: &Book, sheet: SheetId, areas: &[CellRange]) -> Self {
        let mut stats = Self {
            count: 0,
            numbers: 0,
            sum: 0.,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        };
        // Cells come row by row.
        let mut row = (u32::MAX, false);
        let cols: std::collections::HashSet<u32> = book.hidden_cols(sheet).collect();
        for (at, value) in areas.iter().flat_map(|a| book.values_in(sheet, *a)) {
            if row.0 != at.row {
                row = (at.row, book.is_row_hidden(sheet, at.row));
            }
            if row.1 || cols.contains(&at.col) {
                continue;
            }
            stats.count += 1;
            if let CellValue::Number(n) = value {
                stats.numbers += 1;
                stats.sum += n;
                stats.min = stats.min.min(*n);
                stats.max = stats.max.max(*n);
            }
        }
        stats
    }
}

/// The statistics of a large selection, to be worked out away from the
/// thread that draws.
pub struct StatsWork {
    book: Book,
    key: StatsKey,
    areas: Vec<CellRange>,
}

impl StatsWork {
    /// Works them out, for [`GridState::take_stats`].
    pub fn run(self) -> StatsCache {
        StatsCache {
            key: Some(self.key),
            stats: Some(SelectionStats::of(&self.book, self.key.1, &self.areas)),
        }
    }
}

impl GridState {
    /// What working out the selection's statistics takes: the book as it
    /// is now, which is shared and not copied.
    pub fn stats_work(&self) -> StatsWork {
        StatsWork {
            book: self.book.clone(),
            key: self.stats_key(),
            areas: self.areas(),
        }
    }

    /// Keeps statistics worked out, if they are still the selection's.
    pub fn take_stats(&mut self, stats: StatsCache) {
        if stats.key == Some(self.stats_key()) {
            *self.stats.borrow_mut() = stats;
        }
    }

    pub fn stats_key(&self) -> StatsKey {
        (
            self.revision,
            self.sheet,
            self.selection(),
            self.areas_stamp(),
        )
    }

    /// Whether the selection is small enough to sum without waiting.
    pub fn stats_are_cheap(&self) -> bool {
        self.cells_selected() <= STATS_AT_ONCE_CELLS
    }

    /// The statistics of the selection if they have been worked out for
    /// it as it is now.
    pub fn known_selection_stats(&self) -> Option<SelectionStats> {
        let cache = self.stats.borrow();
        (cache.key == Some(self.stats_key()))
            .then_some(cache.stats)
            .flatten()
    }

    /// The statistics of the selection, worked out now unless they are
    /// known: a pass over the selected cells that hold something.
    pub fn selection_stats(&self) -> SelectionStats {
        if let Some(stats) = self.known_selection_stats() {
            return stats;
        }
        let stats = SelectionStats::of(&self.book, self.sheet, &self.areas());
        *self.stats.borrow_mut() = StatsCache {
            key: Some(self.stats_key()),
            stats: Some(stats),
        };
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axcel_core::{Book, CellRef};

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    #[test]
    fn stats_follow_the_selection_and_the_cells() {
        let mut s = GridState::new(Book::new());
        s.set_cell(at("A1"), "1").unwrap();
        s.set_cell(at("A2"), "5").unwrap();
        s.set_cell(at("A3"), "text").unwrap();
        s.select(at("A1"), false);
        s.select(at("A3"), true);
        assert!(s.known_selection_stats().is_none());
        let stats = s.selection_stats();
        assert_eq!(
            (stats.count, stats.numbers, stats.sum, stats.min, stats.max),
            (3, 2, 6., 1., 5.)
        );
        assert_eq!(s.known_selection_stats(), Some(stats));

        s.select(at("A2"), true);
        assert!(s.known_selection_stats().is_none(), "another selection");
        assert_eq!(s.selection_stats().sum, 6.);

        s.type_text("9");
        s.commit();
        s.select(at("A1"), false);
        s.select(at("A2"), true);
        assert!(s.known_selection_stats().is_none(), "the cells changed");
        assert_eq!(s.selection_stats().sum, 14.);
    }

    #[test]
    fn what_a_filter_hides_does_not_count() {
        let mut s = GridState::new(Book::new());
        for (cell, input) in [
            ("A1", "Region"),
            ("A2", "North"),
            ("A3", "South"),
            ("A4", "North"),
            ("B1", "Price"),
            ("B2", "10"),
            ("B3", "200"),
            ("B4", "3"),
        ] {
            s.set_cell(at(cell), input).unwrap();
        }
        s.select(at("A1"), false);
        s.select(at("B4"), true);
        assert_eq!(s.selection_stats().sum, 213.);
        s.toggle_filter().unwrap();
        let only = axcel_core::ColumnFilter::values(vec!["North".into()], false);
        s.set_column_filter(0, Some(only));
        s.select(at("A1"), false);
        s.select(at("B4"), true);
        let stats = s.selection_stats();
        assert_eq!((stats.count, stats.numbers, stats.sum), (6, 2, 13.));
        s.book.set_col_hidden(s.sheet, 1, true);
        s.revision += 1;
        assert_eq!(s.selection_stats().count, 3);
    }

    #[test]
    fn whole_columns_wait_and_small_selections_do_not() {
        let mut s = GridState::new(Book::new());
        s.select(at("A1"), false);
        s.select(at("D100"), true);
        assert!(s.stats_are_cheap());
        s.select_columns(2, false);
        assert!(!s.stats_are_cheap());
    }
}
