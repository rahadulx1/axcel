//! What is stored in cells, one after another, for writing them to a file.

use std::borrow::Cow;
use std::sync::Arc;

use super::{Book, Cell, Content};
use crate::{CellRange, CellRef, CellValue, RichText, SheetId};

/// What an occupied cell holds.
#[derive(Clone, Copy)]
pub struct StoredCell<'a>(&'a Cell);

/// Which formulas a formula is a copy of: those with the same tree and
/// origin, in a book as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CopyOf {
    pub tree: usize,
    /// The cell the tree's own formula would stand in for the copy to be
    /// where it is, which may be off the sheet.
    pub origin: (i64, i64),
}

impl<'a> StoredCell<'a> {
    pub fn value(self) -> &'a CellValue {
        self.0.value()
    }

    /// What was typed: for a formula its text, with the `=`.
    pub fn input(self) -> Cow<'a, str> {
        self.0.input()
    }

    pub fn is_formula(self) -> bool {
        self.0.formula().is_some()
    }

    /// Whether it is a formula kept from a file (see
    /// [`KeptFormula`](crate::KeptFormula)).
    pub fn is_kept(self) -> bool {
        self.0.kept().is_some()
    }

    pub fn rich(self) -> Option<&'a RichText> {
        match &self.0.content {
            Content::Rich(rich) => Some(&rich.text),
            _ => None,
        }
    }

    /// For a formula in `at` sharing its tree with copies of it, which.
    pub fn copy_of(self, at: CellRef) -> Option<CopyOf> {
        let Content::Copy(copy) = &self.0.content else {
            return None;
        };
        let (rows, cols) = copy.offset;
        Some(CopyOf {
            tree: Arc::as_ptr(&copy.tree) as usize,
            origin: (
                i64::from(at.row) - i64::from(rows),
                i64::from(at.col) - i64::from(cols),
            ),
        })
    }

    /// [`Book::copies_of`] for this cell.
    pub fn copies(self) -> Option<(usize, bool)> {
        match &self.0.content {
            Content::Copy(copy) if copy.deps.is_none() && !copy.tree.reads_more() => Some((
                Arc::as_ptr(&copy.tree) as usize,
                copy.tree.reads_single_cells(),
            )),
            _ => None,
        }
    }
}

impl Book {
    /// The occupied cells of `range`, in row-major order.
    pub fn stored_cells(
        &self,
        sheet: SheetId,
        range: CellRange,
    ) -> impl Iterator<Item = (CellRef, StoredCell<'_>)> {
        self.grid(sheet)
            .into_iter()
            .flat_map(move |g| g.cells.range(range))
            .map(|(at, cell)| (at, StoredCell(cell)))
    }
}
