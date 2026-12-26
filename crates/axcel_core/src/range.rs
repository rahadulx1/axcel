use std::fmt;

use crate::{CellRef, MAX_COLS, MAX_ROWS, column_name};

/// A rectangular block of cells, always stored top-left to bottom-right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellRange {
    pub start: CellRef,
    pub end: CellRef,
}

impl CellRange {
    /// What of the range lies outside `hole`: at most four blocks that do
    /// not overlap.
    pub fn minus(&self, hole: &Self) -> Vec<Self> {
        let Some(cut) = self.intersection(hole) else {
            return vec![*self];
        };
        let block = |r0, c0, r1, c1| Self::new(CellRef::new(r0, c0), CellRef::new(r1, c1));
        let (s, e) = (self.start, self.end);
        let mut out = Vec::new();
        if cut.start.row > s.row {
            out.push(block(s.row, s.col, cut.start.row - 1, e.col));
        }
        if cut.start.col > s.col {
            out.push(block(cut.start.row, s.col, cut.end.row, cut.start.col - 1));
        }
        if cut.end.col < e.col {
            out.push(block(cut.start.row, cut.end.col + 1, cut.end.row, e.col));
        }
        if cut.end.row < e.row {
            out.push(block(cut.end.row + 1, s.col, e.row, e.col));
        }
        out
    }

    /// The parts of the range between the rows `gone` (in order).
    pub fn rows_but(&self, gone: &[u32]) -> Vec<Self> {
        let part = |first: u32, last: u32| {
            Self::new(
                CellRef::new(first, self.start.col),
                CellRef::new(last, self.end.col),
            )
        };
        let mut parts = Vec::new();
        let mut next = self.start.row;
        for &row in gone {
            if !(self.start.row..=self.end.row).contains(&row) {
                continue;
            }
            if row > next {
                parts.push(part(next, row - 1));
            }
            next = row + 1;
        }
        if next <= self.end.row {
            parts.push(part(next, self.end.row));
        }
        parts
    }

    /// Where the range lies once the rows `gone` (in order) are taken out
    /// and those below them have moved up; `None` when nothing is left.
    pub fn without_rows(&self, gone: &[u32]) -> Option<Self> {
        let above = |row: u32| gone.partition_point(|&g| g < row) as u32;
        let first = self.start.row - above(self.start.row);
        // One past the last, so that a last row taken out does not count.
        let end = self.end.row + 1 - above(self.end.row + 1);
        (end > first).then(|| {
            Self::new(
                CellRef::new(first, self.start.col),
                CellRef::new(end - 1, self.end.col),
            )
        })
    }

    /// The range spanning two corners, given in any order.
    pub fn new(a: CellRef, b: CellRef) -> Self {
        Self {
            start: CellRef::new(a.row.min(b.row), a.col.min(b.col)),
            end: CellRef::new(a.row.max(b.row), a.col.max(b.col)),
        }
    }

    pub fn single(at: CellRef) -> Self {
        Self { start: at, end: at }
    }

    /// Whole columns `a` to `b` (in any order), as `A:C` names them.
    pub fn columns(a: u32, b: u32) -> Self {
        Self::new(
            CellRef::new(0, a.min(b)),
            CellRef::new(MAX_ROWS - 1, a.max(b)),
        )
    }

    /// Whole rows `a` to `b` (in any order), as `2:5` names them.
    pub fn rows_span(a: u32, b: u32) -> Self {
        Self::new(
            CellRef::new(a.min(b), 0),
            CellRef::new(a.max(b), MAX_COLS - 1),
        )
    }

    /// Whether the range runs the full height of the sheet.
    pub fn is_whole_columns(&self) -> bool {
        self.start.row == 0 && self.end.row == MAX_ROWS - 1
    }

    /// Whether the range runs the full width of the sheet.
    pub fn is_whole_rows(&self) -> bool {
        self.start.col == 0 && self.end.col == MAX_COLS - 1
    }

    /// The range with rows and columns changed over round `origin`, which
    /// is above and left of it or its corner.
    pub fn transposed(&self, origin: CellRef) -> Self {
        Self::new(self.start.transposed(origin), self.end.transposed(origin))
    }

    /// The cells two ranges share, if any.
    pub fn intersection(&self, other: &Self) -> Option<Self> {
        let start = CellRef::new(
            self.start.row.max(other.start.row),
            self.start.col.max(other.start.col),
        );
        let end = CellRef::new(
            self.end.row.min(other.end.row),
            self.end.col.min(other.end.col),
        );
        (start.row <= end.row && start.col <= end.col).then_some(Self { start, end })
    }

    /// The smallest range holding both.
    pub fn union(&self, other: &Self) -> Self {
        Self::new(
            CellRef::new(
                self.start.row.min(other.start.row),
                self.start.col.min(other.start.col),
            ),
            CellRef::new(
                self.end.row.max(other.end.row),
                self.end.col.max(other.end.col),
            ),
        )
    }

    pub fn contains(&self, at: CellRef) -> bool {
        (self.start.row..=self.end.row).contains(&at.row)
            && (self.start.col..=self.end.col).contains(&at.col)
    }

    pub fn contains_row(&self, row: u32) -> bool {
        (self.start.row..=self.end.row).contains(&row)
    }

    pub fn contains_col(&self, col: u32) -> bool {
        (self.start.col..=self.end.col).contains(&col)
    }

    pub fn is_single(&self) -> bool {
        self.start == self.end
    }

    pub fn rows(&self) -> u32 {
        self.end.row - self.start.row + 1
    }

    pub fn cols(&self) -> u32 {
        self.end.col - self.start.col + 1
    }
}

impl fmt::Display for CellRange {
    /// `A1`, `A1:B2`, or for whole columns and rows `A:B` and `1:2`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_single() {
            write!(f, "{}", self.start)
        } else if self.is_whole_columns() && !self.is_whole_rows() {
            write!(
                f,
                "{}:{}",
                column_name(self.start.col),
                column_name(self.end.col)
            )
        } else if self.is_whole_rows() && !self.is_whole_columns() {
            write!(f, "{}:{}", self.start.row + 1, self.end.row + 1)
        } else {
            write!(f, "{}:{}", self.start, self.end)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_corners() {
        let r = CellRange::new(CellRef::new(4, 1), CellRef::new(2, 3));
        assert_eq!(r.start, CellRef::new(2, 1));
        assert_eq!(r.end, CellRef::new(4, 3));
        assert_eq!((r.rows(), r.cols()), (3, 3));
        assert_eq!(r.to_string(), "B3:D5");
        assert!(r.contains(CellRef::new(3, 2)));
        assert!(!r.contains(CellRef::new(5, 2)));
        assert_eq!(CellRange::single(CellRef::new(0, 0)).to_string(), "A1");
    }

    #[test]
    fn whole_columns_and_rows() {
        let cols = CellRange::columns(2, 0);
        assert_eq!(cols.to_string(), "A:C");
        assert!(cols.is_whole_columns() && !cols.is_whole_rows());
        let rows = CellRange::rows_span(1, 4);
        assert_eq!(rows.to_string(), "2:5");
        assert_eq!(
            cols.intersection(&rows),
            Some(CellRange::new(CellRef::new(1, 0), CellRef::new(4, 2)))
        );
        assert_eq!(
            CellRange::single(CellRef::new(0, 0)).intersection(&rows),
            None
        );
        assert_eq!(
            CellRange::single(CellRef::new(0, 0))
                .union(&CellRange::single(CellRef::new(2, 2)))
                .to_string(),
            "A1:C3"
        );
        assert_eq!(cols.union(&rows).to_string(), "A1:XFD1048576");
    }

    #[test]
    fn rows_taken_out_split_and_close_up_a_range() {
        let r = |s: &str| {
            let (a, b) = s.split_once(':').unwrap();
            CellRange::new(a.parse().unwrap(), b.parse().unwrap())
        };
        let text = |v: Vec<CellRange>| v.iter().map(|r| r.to_string()).collect::<Vec<_>>();
        // Rows 3, 4 and 7.
        let gone = [2, 3, 6];
        assert_eq!(
            text(r("A2:B8").rows_but(&gone)),
            ["A2:B2", "A5:B6", "A8:B8"]
        );
        assert_eq!(text(r("A3:B4").rows_but(&gone)), Vec::<String>::new());
        assert_eq!(r("A2:B8").without_rows(&gone), Some(r("A2:B5")));
        assert_eq!(r("A5:B7").without_rows(&gone), Some(r("A3:B4")));
        assert_eq!(r("A3:B4").without_rows(&gone), None);
    }
}
