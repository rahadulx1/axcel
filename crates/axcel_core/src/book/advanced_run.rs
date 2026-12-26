//! Running an advanced filter (Data > Sort & Filter > Advanced): the
//! records of a list that pass a criteria range, shown in place or copied
//! somewhere else, each record once if asked.
//!
//! A criteria range is read as the database functions read theirs: its
//! first row names columns of the list, and a record passes when it meets
//! every condition of any row below. A condition that is a formula under a
//! heading the list does not have (or under none) is a computed one: it is
//! written for the list's first record and read for each record in turn.

use std::collections::HashSet;
use std::fmt;

use super::conditional::{RelativeFormula, truthy};
use super::{AdvancedFilter, Book, CellInput, SheetEdit, text_input};
use crate::formula::RecordTest;
use crate::{Axis, CellRange, CellRef, CellValue, MAX_ROWS, SheetId};

/// Why an advanced filter was not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvancedFilterError {
    /// The list has no row under its headings.
    NoRecords,
    /// The criteria have no row under their headings.
    NoCriteria,
    /// The place to copy to names a column the list lacks.
    FieldName,
    /// The records would be copied over the list or its criteria.
    Overlap,
    /// They would go past the last row or column.
    OffSheet,
}

impl fmt::Display for AdvancedFilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoRecords => "The list needs a row of headings and at least one row under it.",
            Self::NoCriteria => {
                "The criteria range needs a row of headings and at least one row under it."
            }
            Self::FieldName => "The extract range has a missing or invalid field name.",
            Self::Overlap => "The records cannot be copied over the list or its criteria.",
            Self::OffSheet => "The records do not fit on the sheet there.",
        })
    }
}

impl std::error::Error for AdvancedFilterError {}

/// One condition of a criteria range.
enum Test {
    /// On the column of the list this many from its first.
    Column(u32, RecordTest),
    Formula(RelativeFormula),
}

fn overlap(a: CellRange, b: CellRange) -> bool {
    a.start.row <= b.end.row
        && b.start.row <= a.end.row
        && a.start.col <= b.end.col
        && b.start.col <= a.end.col
}

impl Book {
    /// What the heading cell `at` says, as headings are compared.
    fn heading(&self, sheet: SheetId, at: CellRef) -> String {
        self.get(sheet, at)
            .map(|v| v.to_string().trim().to_lowercase())
            .unwrap_or_default()
    }

    /// The column of `list` whose heading is `heading`, from its first.
    fn list_column(&self, sheet: SheetId, list: CellRange, heading: &str) -> Option<u32> {
        if heading.is_empty() {
            return None;
        }
        (0..list.cols()).find(|i| {
            let at = CellRef::new(list.start.row, list.start.col + i);
            self.heading(sheet, at) == heading
        })
    }

    /// The conditions of a criteria range, row by row.
    fn criteria_tests(
        &self,
        (sheet, list): (SheetId, CellRange),
        (criteria_sheet, criteria): (SheetId, CellRange),
    ) -> Vec<Vec<Test>> {
        let first = CellRef::new(list.start.row + 1, list.start.col);
        let columns: Vec<Option<u32>> = (criteria.start.col..=criteria.end.col)
            .map(|col| {
                let at = CellRef::new(criteria.start.row, col);
                self.list_column(sheet, list, &self.heading(criteria_sheet, at))
            })
            .collect();
        (criteria.start.row + 1..=criteria.end.row)
            .map(|row| {
                (criteria.start.col..)
                    .zip(&columns)
                    .filter_map(|(col, column)| {
                        let at = CellRef::new(row, col);
                        match column {
                            Some(column) => self
                                .get(criteria_sheet, at)
                                .map(|value| Test::Column(*column, RecordTest::of(value))),
                            None => {
                                let input = self.input(criteria_sheet, at)?;
                                let formula = input.strip_prefix('=')?;
                                Some(Test::Formula(RelativeFormula::new(self, formula, first)))
                            }
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// The rows of `list` (whose first row is its headings) an advanced
    /// filter shows: those that pass `criteria`, all of them when there
    /// are none, and of those alike in every column just the first when
    /// `unique`.
    pub fn advanced_filter_rows(
        &self,
        sheet: SheetId,
        list: CellRange,
        criteria: Option<(SheetId, CellRange)>,
        unique: bool,
    ) -> Result<Vec<u32>, AdvancedFilterError> {
        let used = self.used_range(sheet).map_or(0, |r| r.end.row);
        let last = list.end.row.min(used);
        if last <= list.start.row {
            return Err(AdvancedFilterError::NoRecords);
        }
        if criteria.is_some_and(|(_, range)| range.rows() < 2) {
            return Err(AdvancedFilterError::NoCriteria);
        }
        let tests = criteria.map(|(s, range)| (s, self.criteria_tests((sheet, list), (s, range))));
        let passes = |row: u32| {
            let Some((criteria_sheet, rows)) = &tests else {
                return true;
            };
            rows.iter().any(|row_of_tests| {
                row_of_tests.iter().all(|test| match test {
                    Test::Column(col, test) => {
                        test.passes(self.get(sheet, CellRef::new(row, list.start.col + col)))
                    }
                    Test::Formula(formula) => formula
                        .value(self, *criteria_sheet, CellRef::new(row, list.start.col))
                        .is_some_and(|v| truthy(&v)),
                })
            })
        };
        let mut seen = HashSet::new();
        Ok((list.start.row + 1..=last)
            .filter(|row| passes(*row))
            .filter(|row| {
                !unique
                    || seen.insert(
                        (list.start.col..=list.end.col)
                            .map(|col| self.duplicate_key(sheet, CellRef::new(*row, col)))
                            .collect::<Vec<_>>(),
                    )
            })
            .collect())
    }

    /// Filters `list` in place: the rows that do not pass are hidden, and
    /// the sheet's AutoFilter, if it has one, goes. Returns how many rows
    /// show. [`Book::filter_snapshot`] before it undoes it.
    pub fn filter_in_place(
        &mut self,
        sheet: SheetId,
        list: CellRange,
        criteria: Option<(SheetId, CellRange)>,
        unique: bool,
    ) -> Result<u32, AdvancedFilterError> {
        let shown = self.advanced_filter_rows(sheet, list, criteria, unique)?;
        self.clear_advanced_filter(sheet);
        self.remove_auto_filter(sheet);
        let used = self.used_range(sheet).map_or(0, |r| r.end.row);
        let end = CellRef::new(list.end.row.min(used), list.end.col);
        let list = CellRange::new(list.start, end);
        let passing: HashSet<u32> = shown.iter().copied().collect();
        let (show, hide): (Vec<u32>, Vec<u32>) =
            (list.start.row + 1..=list.end.row).partition(|row| passing.contains(row));
        let active = !hide.is_empty();
        self.set_lines_hidden(sheet, Axis::Rows, show, false);
        self.set_lines_hidden(sheet, Axis::Rows, hide, true);
        self.set_advanced_filter(
            sheet,
            Some(AdvancedFilter {
                range: list,
                active,
            }),
        );
        Ok(shown.len() as u32)
    }

    /// Plans copying the records of `list` that pass to `to`, on the sheet
    /// `to_sheet`, as values with their formats. Where `to` is one row of
    /// headings, the columns it names are copied, in its order, and what
    /// is under it is cleared first; an empty `to` takes every column.
    pub fn filter_copy_edits(
        &self,
        (sheet, list): (SheetId, CellRange),
        criteria: Option<(SheetId, CellRange)>,
        (to_sheet, to): (SheetId, CellRange),
        unique: bool,
    ) -> Result<Vec<SheetEdit>, AdvancedFilterError> {
        let rows = self.advanced_filter_rows(sheet, list, criteria, unique)?;
        let sources = [Some((sheet, list)), criteria];
        let hits = |range: CellRange| {
            sources
                .iter()
                .flatten()
                .any(|(s, r)| *s == to_sheet && overlap(*r, range))
        };
        if hits(to) {
            return Err(AdvancedFilterError::Overlap);
        }
        let named: Vec<String> = (to.start.col..=to.end.col)
            .map(|col| self.heading(to_sheet, CellRef::new(to.start.row, col)))
            .collect();
        let headed = named.iter().any(|h| !h.is_empty());
        let columns: Vec<u32> = if headed {
            named
                .iter()
                .map(|h| self.list_column(sheet, list, h))
                .collect::<Option<_>>()
                .ok_or(AdvancedFilterError::FieldName)?
        } else {
            (0..list.cols()).collect()
        };
        let end = to.start.offset(rows.len() as i64, columns.len() as i64 - 1);
        let output = CellRange::new(to.start, end);
        if output.rows() as usize != rows.len() + 1 || output.cols() as usize != columns.len() {
            return Err(AdvancedFilterError::OffSheet);
        }
        if hits(output) {
            return Err(AdvancedFilterError::Overlap);
        }

        // What an earlier run left below goes, unless the list or the
        // criteria are down there.
        let mut cleared = output;
        let below = CellRange::new(output.start, CellRef::new(MAX_ROWS - 1, output.end.col));
        if !hits(below)
            && let Some(used) = self.used_range(to_sheet)
        {
            cleared.end.row = cleared.end.row.max(used.end.row);
        }
        let mut cells: Vec<(CellRef, CellInput)> = self
            .inputs_in(to_sheet, cleared)
            .into_iter()
            .filter(|(at, _)| at.row > output.end.row)
            .map(|(at, _)| (at, CellInput::Typed(String::new())))
            .collect();

        let mut formats: Vec<SheetEdit> = Vec::new();
        for (into, column) in (output.start.col..).zip(&columns) {
            let from = list.start.col + column;
            let source = |i: u32| match i {
                0 => list.start.row,
                i => rows[i as usize - 1],
            };
            // Runs of rows that look alike take one edit.
            let mut run: Option<(u32, _, _)> = None;
            for i in 0..output.rows() {
                let from = CellRef::new(source(i), from);
                let at = CellRef::new(output.start.row + i, into);
                // The headings already there stay as they are.
                if i == 0 && headed {
                    continue;
                }
                let input = match self.get(sheet, from) {
                    None => CellInput::Typed(String::new()),
                    Some(CellValue::Number(n)) => CellInput::Number {
                        value: *n,
                        format: None,
                    },
                    Some(CellValue::Text(text)) => CellInput::Typed(text_input(text)),
                    Some(other) => CellInput::Typed(other.to_string()),
                };
                cells.push((at, input));
                let look = (
                    self.style_at(sheet, from),
                    self.format_at(sheet, from).cloned(),
                );
                if run.as_ref().is_none_or(|(_, _, was)| *was != look) {
                    if let Some((first, last, look)) = run.take() {
                        lay(&mut formats, into, first..=last, look);
                    }
                    run = Some((at.row, at.row, look));
                } else if let Some((_, last, _)) = &mut run {
                    *last = at.row;
                }
            }
            if let Some((first, last, look)) = run {
                lay(&mut formats, into, first..=last, look);
            }
        }
        formats.push(SheetEdit::Cells(cells));
        Ok(formats)
    }
}

/// The edits that make `rows` of the column `col` look like `look`.
fn lay(
    edits: &mut Vec<SheetEdit>,
    col: u32,
    rows: std::ops::RangeInclusive<u32>,
    (style, format): (crate::CellStyle, Option<crate::NumberFormat>),
) {
    let range = CellRange::new(
        CellRef::new(*rows.start(), col),
        CellRef::new(*rows.end(), col),
    );
    if style != crate::CellStyle::default() {
        edits.push(SheetEdit::Style(
            range,
            crate::StylePatch::from_style(style),
        ));
    }
    if let Some(format) = format {
        edits.push(SheetEdit::Format(range, format));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: SheetId = SheetId(0);

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn range(s: &str) -> CellRange {
        crate::print::parse_range(s).unwrap()
    }

    fn book(cells: &[(&str, &str)]) -> Book {
        let mut book = Book::new();
        for (cell, input) in cells {
            book.set_input(S, at(cell), input).unwrap();
        }
        book
    }

    /// Orders in A1:C6, their region, amount and code.
    fn orders(more: &[(&str, &str)]) -> Book {
        let mut book = book(&[
            ("A1", "Region"),
            ("B1", "Amount"),
            ("C1", "Code"),
            ("A2", "East"),
            ("B2", "10"),
            ("C2", "'007"),
            ("A3", "West"),
            ("B3", "20"),
            ("C3", "x"),
            ("A4", "East"),
            ("B4", "30"),
            ("C4", "y"),
            ("A5", "Eastern"),
            ("B5", "40"),
            ("C5", "z"),
            ("A6", "East"),
            ("B6", "10"),
            ("C6", "'007"),
        ]);
        for (cell, input) in more {
            book.set_input(S, at(cell), input).unwrap();
        }
        book
    }

    /// The rows shown, as numbered on the sheet.
    fn rows(book: &Book, criteria: Option<&str>, unique: bool) -> Vec<u32> {
        book.advanced_filter_rows(S, range("A1:C6"), criteria.map(|c| (S, range(c))), unique)
            .unwrap()
            .iter()
            .map(|r| r + 1)
            .collect()
    }

    #[test]
    fn records_pass_every_condition_of_any_row() {
        let b = orders(&[
            ("E1", "region"),
            ("F1", "Amount"),
            ("G1", "Amount"),
            ("E2", "east"),
            ("F2", ">10"),
            ("E3", "West"),
            ("H1", "Region"),
            ("H2", "'=East"),
        ]);
        // Bare text finds what starts with it.
        assert_eq!(rows(&b, Some("E1:E2"), false), [2, 4, 5, 6]);
        assert_eq!(rows(&b, Some("E1:F2"), false), [4, 5]);
        assert_eq!(rows(&b, Some("E1:F3"), false), [3, 4, 5]);
        assert_eq!(rows(&b, Some("H1:H2"), false), [2, 4, 6]);
        // An empty row of criteria lets everything through.
        assert_eq!(rows(&b, Some("H1:H3"), false), [2, 3, 4, 5, 6]);
        assert_eq!(rows(&b, None, true), [2, 3, 4, 5]);
        let refused = b.advanced_filter_rows(S, range("A1:C6"), Some((S, range("E1"))), false);
        assert_eq!(refused, Err(AdvancedFilterError::NoCriteria));
        let refused = b.advanced_filter_rows(S, range("A6:C6"), None, false);
        assert_eq!(refused, Err(AdvancedFilterError::NoRecords));
    }

    #[test]
    fn a_computed_condition_is_read_for_each_record() {
        let b = orders(&[
            ("E2", "=B2>AVERAGE($B$2:$B$6)"),
            ("F1", "Big"),
            ("F2", "=AND(B2>=20,A2=\"East\")"),
        ]);
        assert_eq!(rows(&b, Some("E1:E2"), false), [4, 5]);
        assert_eq!(rows(&b, Some("F1:F2"), false), [4]);
    }

    #[test]
    fn in_place_the_others_are_hidden_until_cleared() {
        let mut b = orders(&[("E1", "Amount"), ("E2", ">15")]);
        b.add_auto_filter(S, range("A1:C6"));
        let before = b.filter_snapshot(S);
        let shown = b.filter_in_place(S, range("A1:C1048576"), Some((S, range("E1:E2"))), false);
        assert_eq!(shown, Ok(3));
        let hidden: Vec<u32> = b.hidden_lines(S, Axis::Rows).map(|r| r + 1).collect();
        assert_eq!(hidden, [2, 6]);
        assert!(b.auto_filter(S).is_none());
        let filter = b.advanced_filter(S).unwrap();
        assert_eq!((filter.range, filter.active), (range("A1:C6"), true));
        // Run again it starts from every row.
        b.set_input(S, at("E2"), "<15").unwrap();
        b.filter_in_place(S, range("A1:C6"), Some((S, range("E1:E2"))), false)
            .unwrap();
        let hidden: Vec<u32> = b.hidden_lines(S, Axis::Rows).map(|r| r + 1).collect();
        assert_eq!(hidden, [3, 4, 5]);
        b.restore_filter(S, before);
        assert_eq!(b.hidden_lines(S, Axis::Rows).count(), 0);
        assert!(b.auto_filter(S).is_some());
        assert_eq!(b.advanced_filter(S), None);
    }

    #[test]
    fn records_are_copied_as_values_with_their_formats() {
        let mut b = orders(&[("B2", "=5*2"), ("H9", "old")]);
        b.set_format(S, range("B2:B6"), crate::NumberFormat::new("0.00"));
        let copy = |b: &Book, to: &str| {
            b.filter_copy_edits((S, range("A1:C6")), None, (S, range(to)), true)
        };
        let edits = copy(&b, "G1").unwrap();
        let undo = b.apply_batch(S, edits).unwrap();
        assert_eq!(b.input(S, at("G1")).as_deref(), Some("Region"));
        assert_eq!(b.get(S, at("H2")), Some(&CellValue::Number(10.)));
        assert_eq!(b.display(S, at("H2")).as_deref(), Some("10.00"));
        assert_eq!(b.get(S, at("I2")), Some(&CellValue::Text("007".into())));
        assert_eq!(b.display(S, at("H5")).as_deref(), Some("40.00"));
        assert_eq!(b.get(S, at("H9")), None, "what was below is cleared");
        b.undo_batch(undo);
        assert_eq!(b.get(S, at("G1")), None);
        assert_eq!(b.input(S, at("H9")).as_deref(), Some("old"));

        // Headings choose the columns and their order.
        b.set_input(S, at("K1"), "code").unwrap();
        b.set_input(S, at("L1"), "Region").unwrap();
        let edits = copy(&b, "K1:L1").unwrap();
        b.apply_batch(S, edits).unwrap();
        assert_eq!(b.input(S, at("K1")).as_deref(), Some("code"));
        assert_eq!(b.get(S, at("L3")), Some(&CellValue::Text("West".into())));
        assert_eq!(b.get(S, at("M2")), None);

        b.set_input(S, at("L1"), "Nowhere").unwrap();
        assert_eq!(copy(&b, "K1:L1"), Err(AdvancedFilterError::FieldName));
        assert_eq!(copy(&b, "C6"), Err(AdvancedFilterError::Overlap));
        assert_eq!(copy(&b, "A1048575"), Err(AdvancedFilterError::OffSheet));
    }
}
