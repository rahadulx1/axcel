//! Shared formulas in the files axcel writes. Copies of one formula down a
//! column, across a row or over a block, each the first one copied to its
//! cell, are written as Excel writes a filled range: the first one's text
//! once, marked `t="shared"` with the range and a number, and the others
//! as `<f t="shared" si="..."/>`, which Excel and axcel's reader expand by
//! copying the first one's text to their cell. Excel itself writes a
//! block filled right and then down as one shared formula over the block.
//!
//! Formulas that share a tree in the book are copies of each other, and so
//! are those whose text is what copying the first one there writes (see
//! [`axcel_core::formula::shift_references`] and `rows`). Only formulas the book
//! shares between copies are written so, and of those not ones whose
//! references name a sheet or a table: Excel 365 refuses to open a file
//! with a shared formula reading another sheet, its own sheet by name, a
//! run of sheets or a table (`Sales[@Q1]`, `Sales[Q2]`), and opens those
//! using defined names, LET and LAMBDA (checked with the open check).

use std::collections::{BTreeMap, HashMap};

use axcel_core::{CellRange, CellRef};

/// A run of formulas written as one shared formula: a column, a row or a
/// block of them, the first, top left, holding the text.
pub(crate) type Run = CellRange;

/// The runs of one sheet, found from where the formulas of each kind stand
/// below one another. Those of one kind are copies of each other.
#[derive(Debug, Default)]
pub(crate) struct Runs {
    /// By first row and column: how many formulas, and their kind.
    stretches: BTreeMap<(u32, u32), (u32, u32)>,
    /// Each column's last stretch, which the next may go on from.
    last: HashMap<u32, u32>,
}

impl Runs {
    /// Notes `len` formulas of `kind` in `at` and below it. Each column's
    /// come in the order of their rows.
    pub fn add(&mut self, at: CellRef, len: u32, kind: u32) {
        if let Some(row) = self.last.get(&at.col)
            && let Some((above, k)) = self.stretches.get_mut(&(*row, at.col))
            && *k == kind
            && *row + *above == at.row
        {
            *above += len;
            return;
        }
        self.last.insert(at.col, at.row);
        self.stretches.insert((at.row, at.col), (len, kind));
    }

    /// Every run of two formulas or more, by first row and column. From
    /// each formula not yet in one, top left first, the run is the block
    /// of copies of it reaching right and down, or the column of them
    /// below it when that holds more.
    pub fn finish(mut self) -> Vec<Run> {
        let mut out = Vec::new();
        while let Some(((row, col), (column, kind))) = self.stretches.pop_first() {
            // What is left of a column beside it starts in the same row: it
            // would have come first had it started above.
            let mut beside = Vec::new();
            for next in col + 1.. {
                match self.stretches.get(&(row, next)) {
                    Some((len, k)) if *k == kind => beside.push(*len),
                    _ => break,
                }
            }
            let mut width = beside.len() as u32 + 1;
            let mut height = beside.iter().copied().fold(column, u32::min);
            if u64::from(column) > u64::from(width) * u64::from(height) {
                (width, height) = (1, column);
            }
            if u64::from(width) * u64::from(height) < 2 {
                continue;
            }
            let columns = std::iter::once(column).chain(beside);
            for (c, len) in (col..col + width).zip(columns) {
                self.stretches.remove(&(row, c));
                if len > height {
                    self.stretches
                        .insert((row + height, c), (len - height, kind));
                }
            }
            out.push(CellRange::new(
                CellRef::new(row, col),
                CellRef::new(row + height - 1, col + width - 1),
            ));
        }
        out
    }
}

/// Whether formula text can head a shared formula. References naming a
/// sheet (a `!` outside text in quotes), table and external references
/// (a `[` outside quotes) stay written out in full, as do formulas too
/// long for a shared formula's text.
pub(crate) fn shareable(text: &str) -> bool {
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '!' | '[' if !quoted => return false,
            _ => {}
        }
    }
    text.len() < 8192
}

#[cfg(test)]
mod tests {
    use super::*;
    use axcel_core::formula;

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    /// The runs of a sheet of these formulas, as a book of them has them.
    fn runs_of(cells: &[(&str, &str)]) -> Vec<String> {
        let mut texts: Vec<(CellRef, &str)> = cells.iter().map(|(c, t)| (at(c), *t)).collect();
        texts.sort_unstable();
        let mut kinds: Vec<(CellRef, &str)> = Vec::new();
        let mut runs = Runs::default();
        for (cell, text) in texts.into_iter().filter(|(_, t)| shareable(t)) {
            let same = kinds.iter().position(|(from, src)| {
                let rows = i64::from(cell.row) - i64::from(from.row);
                let cols = i64::from(cell.col) - i64::from(from.col);
                formula::shift_references_checked(src, rows, cols).as_deref() == Some(text)
            });
            let kind = same.unwrap_or_else(|| {
                kinds.push((cell, text));
                kinds.len() - 1
            });
            runs.add(cell, 1, kind as u32);
        }
        runs.finish().iter().map(|r| format!("{r}")).collect()
    }

    #[test]
    fn runs_are_copies_down_a_column() {
        let found = runs_of(&[
            ("B1", "A1*2"),
            ("C1", "SUM($A$1:A1)"),
            ("B2", "A2*2"),
            ("C2", "SUM($A$1:A2)"),
            ("B3", "A3*2"),
            ("C3", "A3+1"),
            ("B4", "A4*3"),
            ("B5", "A5*3"),
            // A row left out ends the run.
            ("B7", "A7*3"),
            ("D1", "Sales[@Q1]"),
            ("D2", "Sales[@Q1]"),
            ("E1", "Other!A1"),
            ("E2", "Other!A2"),
            ("F1", "'My sheet'!A1"),
            ("F2", "'My sheet'!A2"),
        ]);
        assert_eq!(found, ["B1:B3", "C1:C2", "B4:B5"]);
    }

    #[test]
    fn runs_go_across_rows_and_over_blocks_as_excel_writes_them() {
        // What Excel wrote filling D8 right to H8, and C10 right to F10
        // and then down to row 14: the block from D10 and the column from
        // C11, C10 alone (Excel writes the cell filled from as it was).
        let mut owned: Vec<(String, String)> = ["B8+C$1", "C8+D$1", "D8+E$1", "E8+F$1", "F8+G$1"]
            .iter()
            .zip(["D8", "E8", "F8", "G8", "H8"])
            .map(|(t, c)| (c.to_owned(), (*t).to_owned()))
            .collect();
        for r in 10..=14 {
            for c in ["C", "D", "E", "F"] {
                owned.push((format!("{c}{r}"), format!("$A{r}*{c}$1")));
            }
        }
        let cells: Vec<(&str, &str)> = owned.iter().map(|(c, t)| (&c[..], &t[..])).collect();
        assert_eq!(runs_of(&cells), ["D8:H8", "C10:F14"]);
        // A column longer than the block beside its top is a column, and
        // the copies beside it a run of their own.
        let mut owned = Vec::new();
        for r in 1..=6 {
            owned.push((format!("A{r}"), format!("X{r}*2")));
        }
        owned.push(("B1".to_owned(), "Y1*2".to_owned()));
        owned.push(("C1".to_owned(), "Z1*2".to_owned()));
        let cells: Vec<(&str, &str)> = owned.iter().map(|(c, t)| (&c[..], &t[..])).collect();
        assert_eq!(runs_of(&cells), ["A1:A6", "B1:C1"]);
    }

    #[test]
    fn names_let_and_lambda_share_and_text_in_quotes_does_not_count() {
        let found = runs_of(&[
            ("A1", "B1*Rate"),
            ("A2", "B2*Rate"),
            ("C1", "_xlfn.LET(_xlpm.x,B1,_xlpm.x*2)"),
            ("C2", "_xlfn.LET(_xlpm.x,B2,_xlpm.x*2)"),
            ("D1", r#"B1&"!""#),
            ("D2", r#"B2&"!""#),
            ("E1", r#"B1&"[x]""#),
            ("E2", r#"B2&"[x]""#),
            ("F1", "Data!Rate+B1"),
            ("F2", "Data!Rate+B2"),
        ]);
        assert_eq!(found, ["A1:A2", "C1:C2", "D1:D2", "E1:E2"]);
    }
}
