//! Filling a book from a file. Reading a file gives each constant as a
//! value already, so there is no need to parse the text it would be typed
//! as, which is most of what storing a million of them costs.

use std::borrow::Cow;
use std::sync::Arc;

use super::held::HeldCell;
use super::{Addr, Book, Cell, Content};
use crate::formula::SharedTree;
use crate::value::truncate_to_15_digits;
use crate::{CellInput, CellRef, CellValue, DateSystem, SheetId};

/// A formula of a file that others are copies of, as a shared formula has
/// them. Its copies need not be written out and read again.
#[derive(Debug)]
pub struct Original(Arc<SharedTree>);

impl Original {
    /// The text, without its `=`, that copying the formula `rows` down and
    /// `cols` across writes; `None` when a reference would leave the sheet.
    pub fn text_at(&self, rows: i64, cols: i64) -> Option<Cow<'_, str>> {
        self.0.text_at(rows, cols)
    }

    /// The input that copy is.
    pub fn copy(&self, rows: i64, cols: i64) -> Option<CellInput> {
        HeldCell::of(&self.0, (rows, cols)).map(CellInput::Held)
    }
}

impl CellInput {
    /// A constant read from a file: `input` is the text that types it, as [`Book::apply_inputs`] would store it, and `value` what
    /// typing `input` gives, except that a number is given as read and is
    /// cut here to the fifteen significant digits typed numbers keep. The
    /// input must imply no number format (no `12%`, `$5` or dates), since
    /// none is stored.
    ///
    /// It is made apart from the book, so that threads can share the work.
    pub fn loaded(input: &str, value: CellValue, dates: DateSystem) -> Self {
        let value = match value {
            CellValue::Number(n) => CellValue::Number(as_typed(n, input)),
            value => value,
        };
        debug_assert_eq!(
            CellValue::parse_input_in(input, dates),
            Some((value.clone(), None)),
            "{input:?} does not type {value:?}"
        );
        Self::Held(HeldCell(Cell::new(input, Content::Value(value), None)))
    }
}

impl Book {
    /// Stores a constant read from a file (see [`CellInput::loaded`]).
    ///
    /// Nothing is recalculated, so this is for filling a book before its
    /// formulas go in: enter them afterwards with [`Book::load_inputs`],
    /// which computes them from the values stored here. A cell on a sheet
    /// that does not exist is skipped.
    pub fn load_value(&mut self, sheet: SheetId, at: CellRef, input: CellInput) {
        if self.contains_sheet(sheet) {
            self.load_input(Addr { sheet, at }, input);
        }
    }

    /// Writes an input that is not needed any more: what it holds is moved
    /// into the cell where it can be.
    fn load_input(&mut self, addr: Addr, input: CellInput) {
        let CellInput::Held(HeldCell(cell)) = input else {
            return self.write_cell_input(addr, &input);
        };
        match &cell.content {
            // What it reads is worked out for the cell it goes in.
            Content::Copy(copy) if copy.tree.reads_more() => {
                self.write_held(addr, &HeldCell(cell));
            }
            Content::Copy(_) => self.write(addr, "", Some((cell.content, None))),
            _ => {
                self.remove(addr);
                if let Some(grid) = self.grid_mut(addr.sheet) {
                    grid.cells.insert(addr.at, cell);
                }
                if self.precision_as_displayed {
                    self.store_as_displayed(addr);
                }
            }
        }
    }

    /// The formula `src` (without its `=`) of a file, on `sheet`, for
    /// loading its copies, when it and all of them read as they stand and
    /// read the same before dynamic arrays as since
    /// ([`Book::legacy_formula`]).
    pub fn original(&self, sheet: SheetId, src: &str) -> Option<Original> {
        self.check_formula(src).ok()?;
        let input = format!("={src}");
        if self.with_bare_tables(sheet, &input) != input {
            return None;
        }
        let tree = SharedTree::new(src, &|name| self.sheet_by_name(name))?;
        if tree.reads_more() || tree.text_at(0, 0)? != src {
            return None;
        }
        // Whether it does may depend on its ranges being single cells. A
        // range with one end that moves is a single cell in one copy of
        // the formula at most, so of two copies one has it larger, as all
        // the others have. The rest are as large in every copy.
        let beside = [1, -1].into_iter().find_map(|d| tree.text_at(d, d))?;
        let same = [src, &beside]
            .iter()
            .all(|src| self.legacy_formula(sheet, src).is_none());
        same.then(|| Original(Arc::new(tree)))
    }

    /// Writes `inputs` and computes them, as [`Book::apply_inputs`] does,
    /// for a book being filled from a file: there is nothing to undo, so
    /// what the cells held is not gathered, and each input is dropped once
    /// it is written rather than after everything is computed.
    pub fn load_inputs(&mut self, inputs: Vec<(SheetId, CellRef, CellInput)>) {
        let mut changed = Vec::with_capacity(inputs.len());
        // Copies written together join their runs together.
        self.joining = Some(Vec::new());
        for (sheet, at, input) in inputs {
            if !self.contains_sheet(sheet) {
                continue;
            }
            let addr = Addr { sheet, at };
            self.load_input(addr, input);
            changed.push(addr);
        }
        self.join_waiting();
        // Header cells name their table's columns.
        let headers = self.follow_table_headers(&changed);
        changed.extend(headers);
        self.recalculate_written(&changed);
    }
}

/// `n`, read from `input`, as typing `input` stores it. Only numbers whose
/// shortest form has more than fifteen significant digits change, and
/// `input` having no more than that means it does not: no shorter text
/// reads as the same number.
fn as_typed(n: f64, input: &str) -> f64 {
    let mantissa = input.split(['e', 'E']).next().unwrap_or(input).as_bytes();
    let first = mantissa.iter().position(|d| matches!(d, b'1'..=b'9'));
    let last = mantissa.iter().rposition(|d| matches!(d, b'1'..=b'9'));
    let significant = match (first, last) {
        (Some(first), Some(last)) => mantissa[first..=last]
            .iter()
            .filter(|d| d.is_ascii_digit())
            .count(),
        _ => 0,
    };
    if significant <= 15 {
        n
    } else {
        truncate_to_15_digits(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_inputs_are_what_applying_them_gives() {
        let at = |row, col| CellRef::new(row, col);
        let typed = |text: String| CellInput::Typed(text);
        let mut loaded = Book::new();
        let sheet = loaded.first_sheet();
        // A filled column, a formula read before it is written, a cell
        // written twice, and a sheet that is not there.
        let mut inputs = vec![(sheet, at(0, 3), typed("=SUM(B1:B50)".into()))];
        for row in 0..50 {
            let n = row + 1;
            inputs.push((sheet, at(row, 0), typed(n.to_string())));
            inputs.push((sheet, at(row, 1), typed(format!("=A{n}*2"))));
        }
        inputs.push((sheet, at(4, 0), typed("100".into())));
        inputs.push((SheetId(99), at(0, 0), typed("lost".into())));
        let mut applied = loaded.clone();
        applied.apply_inputs(&inputs);
        loaded.load_inputs(inputs);
        assert_eq!(loaded.get(sheet, at(4, 1)), Some(&CellValue::Number(200.)));
        assert_eq!(loaded.get(sheet, at(0, 3)), Some(&CellValue::Number(2740.)));
        for row in 0..50 {
            for col in 0..4 {
                let cell = at(row, col);
                assert_eq!(loaded.get(sheet, cell), applied.get(sheet, cell), "{cell}");
                assert_eq!(loaded.input(sheet, cell), applied.input(sheet, cell));
            }
        }
        // They are linked: a change reaches them.
        loaded.apply_inputs(&[(sheet, at(0, 0), typed("11".into()))]);
        assert_eq!(loaded.get(sheet, at(0, 3)), Some(&CellValue::Number(2760.)));
    }

    #[test]
    fn stored_values_read_like_typed_ones() {
        let mut book = Book::new();
        let sheet = book.first_sheet();
        let at = |s: &str| s.parse::<CellRef>().unwrap();
        for (cell, input, value) in [
            ("A1", "2", CellValue::Number(2.)),
            ("A2", "0.30000000000000004", CellValue::Number(0.1 + 0.2)),
            ("A3", "'=x", CellValue::Text("=x".into())),
            ("A4", "TRUE", CellValue::Bool(true)),
        ] {
            let input = CellInput::loaded(input, value, DateSystem::From1900);
            book.load_value(sheet, at(cell), input);
        }
        book.apply_inputs(&[(sheet, at("B1"), CellInput::Typed("=A1*3+A2".into()))]);
        assert_eq!(book.get(sheet, at("A2")), Some(&CellValue::Number(0.3)));
        assert_eq!(book.input(sheet, at("A3")).as_deref(), Some("'=x"));
        assert_eq!(book.get(sheet, at("B1")), Some(&CellValue::Number(6.3)));
        assert_eq!(book.format_at(sheet, at("A1")), None);
    }

    #[test]
    fn copies_loaded_from_the_first_are_what_their_text_gives() {
        let at = |s: &str| s.parse::<CellRef>().unwrap();
        for src in [
            "A2*$B$1",
            "SUM(A$1:A2)",
            "Sheet1!A2&\"x\"",
            "IF(A2>1,A2,-A2)",
        ] {
            let mut book = Book::new();
            let sheet = book.first_sheet();
            for row in 0..20 {
                let n = CellInput::Typed((row * 3).to_string());
                book.load_inputs(vec![(sheet, CellRef::new(row, 0), n)]);
            }
            let mut typed = book.clone();
            let original = book.original(sheet, src).expect(src);
            let (mut held, mut texts) = (Vec::new(), Vec::new());
            for row in 0..15 {
                let to = CellRef::new(row + 1, 3);
                held.push((sheet, to, original.copy(row.into(), 0).unwrap()));
                let text = original.text_at(row.into(), 0).unwrap();
                texts.push((sheet, to, CellInput::Typed(format!("={text}"))));
            }
            book.load_inputs(held);
            typed.load_inputs(texts);
            for row in 0..20 {
                let cell = CellRef::new(row, 3);
                assert_eq!(book.input(sheet, cell), typed.input(sheet, cell), "{cell}");
                assert_eq!(book.get(sheet, cell), typed.get(sheet, cell), "{cell}");
            }
            // They are linked: a change reaches them.
            for book in [&mut book, &mut typed] {
                book.apply_inputs(&[(sheet, at("A5"), CellInput::Typed("100".into()))]);
            }
            for row in 0..20 {
                let cell = CellRef::new(row, 3);
                assert_eq!(book.get(sheet, cell), typed.get(sheet, cell), "{cell}");
            }
        }
    }

    #[test]
    fn formulas_that_need_a_look_are_no_originals() {
        let mut book = Book::new();
        let sheet = book.first_sheet();
        // A range where a value belongs, also when it is a single cell in
        // the first of them; one that does not parse; and a name.
        for src in ["A1:A9*2", "A$1:A1*2", "A1:A$2*2", "A1+", "Rate*A1"] {
            assert!(book.original(sheet, src).is_none(), "{src}");
        }
        book.set_input(sheet, CellRef::new(0, 0), "x").unwrap();
        assert!(book.original(sheet, "A1*2").is_some());
    }

    #[test]
    fn only_long_numbers_are_cut() {
        assert_eq!(as_typed(1000., "1000"), 1000.);
        assert_eq!(as_typed(0.001, "0.001"), 0.001);
        assert_eq!(as_typed(1e300, "1e300"), 1e300);
        let long = 123_456_789_012_345_678.;
        assert_eq!(as_typed(long, &long.to_string()), 123_456_789_012_345_000.);
    }
}
