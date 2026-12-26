//! Filling a book from a file. Reading a file gives each constant as a
//! value already, so there is no need to parse the text it would be typed
//! as, which is most of what storing a million of them costs.

use super::{Addr, Book, Content};
use crate::value::truncate_to_15_digits;
use crate::{CellInput, CellRef, CellValue, SheetId};

impl Book {
    /// Stores a constant read from a file: `input` is the text that types
    /// it, as [`Book::apply_inputs`] would store it, and `value` what
    /// typing `input` gives, except that a number is given as read and is
    /// cut here to the fifteen significant digits typed numbers keep. The
    /// input must imply no number format (no `12%`, `$5` or dates), since
    /// none is stored.
    ///
    /// Nothing is recalculated, so this is for filling a book before its
    /// formulas go in: enter them afterwards with [`Book::apply_inputs`],
    /// which computes them from the values stored here. A cell on a sheet
    /// that does not exist is skipped.
    pub fn load_value(&mut self, sheet: SheetId, at: CellRef, input: &str, value: CellValue) {
        if !self.contains_sheet(sheet) {
            return;
        }
        let value = match value {
            CellValue::Number(n) => CellValue::Number(as_typed(n, input)),
            value => value,
        };
        debug_assert_eq!(
            CellValue::parse_input_in(input, self.date_system),
            Some((value.clone(), None)),
            "{input:?} does not type {value:?}"
        );
        self.write(
            Addr { sheet, at },
            input,
            Some((Content::Value(value), None)),
        );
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
            self.write_cell_input(addr, &input);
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
        book.load_value(sheet, at("A1"), "2", CellValue::Number(2.));
        book.load_value(
            sheet,
            at("A2"),
            "0.30000000000000004",
            CellValue::Number(0.1 + 0.2),
        );
        book.load_value(sheet, at("A3"), "'=x", CellValue::Text("=x".into()));
        book.load_value(sheet, at("A4"), "TRUE", CellValue::Bool(true));
        book.apply_inputs(&[(sheet, at("B1"), CellInput::Typed("=A1*3+A2".into()))]);
        assert_eq!(book.get(sheet, at("A2")), Some(&CellValue::Number(0.3)));
        assert_eq!(book.input(sheet, at("A3")).as_deref(), Some("'=x"));
        assert_eq!(book.get(sheet, at("B1")), Some(&CellValue::Number(6.3)));
        assert_eq!(book.format_at(sheet, at("A1")), None);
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
