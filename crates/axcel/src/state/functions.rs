//! Insert Function and Function Arguments on the grid: the entry the
//! dialogs write the call into, which call of it they open on, and the
//! values they show. Formulas pass in their invariant form; the entry
//! holds them in the formula language.

use axcel_core::formula::{CallText, call_text, call_to_edit};
use axcel_core::{ArgumentValue, CellRange, CellRef, TextBuffer};

use super::{EditKind, GridState};

/// The entry a call is being written into, with the text on both sides
/// of the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallPlace {
    before: String,
    after: String,
    /// The formula as it was, which stays as long as no argument changes.
    original: Option<(Vec<String>, String)>,
    pub name: String,
}

impl GridState {
    /// Opens the active cell's entry for a function: as F2 does when the
    /// cell holds a formula or is being edited, else with `=` in place of
    /// what it holds. `false` when the cell cannot be typed in.
    pub fn begin_function_entry(&mut self) -> bool {
        let formula = self
            .editor
            .as_ref()
            .map(|e| e.buffer.text().starts_with('='))
            .unwrap_or_else(|| {
                self.input(self.active)
                    .is_some_and(|input| input.starts_with('='))
            });
        if formula {
            self.begin_edit();
        } else {
            self.editor = None;
            self.type_text("=");
        }
        self.editor.is_some()
    }

    /// The function whose name (and perhaps parenthesis) is right before
    /// the entry's caret, in the invariant form, and whether the
    /// parenthesis is there.
    pub fn function_before_caret(&self) -> Option<(String, bool)> {
        let e = self.editor.as_ref()?;
        if !e.is_formula() || e.buffer.selection().is_some() {
            return None;
        }
        let before = &e.buffer.text()[..e.buffer.cursor()];
        let (before, open) = match before.strip_suffix('(') {
            Some(rest) => (rest, true),
            None => (before, false),
        };
        let start = before
            .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '_')))
            .map_or(0, |i| {
                i + before[i..].chars().next().map_or(1, char::len_utf8)
            });
        let typed = format!("{}(", &before[start..]);
        let name = self.formula_locale.delocalize(&typed).to_uppercase();
        let name = name.trim_end_matches('(').to_owned();
        axcel_core::formula::function_info(&name)?;
        Some((name, open))
    }

    /// Ctrl+Shift+A: writes the names of the arguments of the function
    /// before the caret, the first of them selected to be typed over.
    /// Whether there was one.
    pub fn insert_argument_names(&mut self) -> bool {
        let Some((name, open)) = self.function_before_caret() else {
            return false;
        };
        let names: Vec<String> = axcel_core::formula::signature(&name)
            .unwrap_or_default()
            .iter()
            .map(|n| n.trim_matches(['[', ']']).to_owned())
            .filter(|n| !n.contains('\u{2026}') && n != "...")
            .collect();
        let separator = self.formula_locale.list_separator().to_string();
        let Some(e) = &mut self.editor else {
            return false;
        };
        let from = e.buffer.cursor() + usize::from(!open);
        let opening = if open { "" } else { "(" };
        e.buffer
            .insert(&format!("{opening}{})", names.join(&separator)));
        e.point = None;
        e.kind = EditKind::Edit;
        if let Some(first) = names.first() {
            e.buffer.select(from..from + first.len());
        }
        true
    }

    /// F9 while a formula is typed: the selected part of it, or all of it
    /// with nothing selected, gives way to its value. Escape still leaves
    /// the cell as it was. An entry that is no formula stays.
    pub fn evaluate_in_entry(&mut self) -> Result<(), &'static str> {
        let (sheet, at) = self.entry_home();
        let Some(e) = &self.editor else {
            return Ok(());
        };
        if !e.is_formula() {
            return Ok(());
        }
        let selected = e.buffer.selection().filter(|r| r.start > 0);
        let range = selected.clone().unwrap_or(1..e.buffer.text().len());
        let part = &e.buffer.text()[range.clone()];
        if part.trim().is_empty() {
            return Ok(());
        }
        let src = self.formula_locale.delocalize(part).into_owned();
        let value = match self.book.value_in_formula(sheet, at, &src) {
            Some(value) => value?,
            None => return Err("The selected part of the formula can't be calculated on its own."),
        };
        let shown = self.formula_locale.localize(&value).into_owned();
        if let Some(e) = &mut self.editor {
            // The whole formula becomes the value alone, as in Excel; a
            // part stays selected, to be seen and typed over.
            e.buffer.select(range.clone());
            e.buffer.insert(&shown);
            if selected.is_some() {
                e.buffer.select(range.start..range.start + shown.len());
            }
            e.point = None;
            e.kind = EditKind::Edit;
        }
        Ok(())
    }

    /// The call the entry's caret is in, or its last one, to show in
    /// Function Arguments.
    pub fn call_in_entry(&self, at_caret: bool) -> Option<(CallPlace, Vec<String>)> {
        let input = self.entry_input()?;
        let src = input.strip_prefix('=')?;
        // The caret is in the text as typed; its place among the calls is
        // the same from the front as it is in the invariant form.
        let caret = at_caret.then(|| {
            let e = self.editor.as_ref()?;
            let typed = e.buffer.text().get(1..e.buffer.cursor().max(1))?;
            Some(self.formula_locale.delocalize(typed).len())
        });
        let CallText { name, span, args } = call_to_edit(src, caret.flatten())?;
        Some((
            CallPlace {
                before: src[..span.start].to_owned(),
                after: src[span.end..].to_owned(),
                original: Some((args.clone(), src[span].to_owned())),
                name,
            },
            args,
        ))
    }

    /// Puts the function `name` at the entry's caret, in place of what is
    /// selected, and says where it is.
    pub fn insert_call(&mut self, name: &str) -> Option<CallPlace> {
        let e = self.editor.as_ref()?;
        let text = e.buffer.text();
        let range = e
            .buffer
            .selection()
            .unwrap_or(e.buffer.cursor()..e.buffer.cursor());
        let side = |text: &str| self.formula_locale.delocalize(text).into_owned();
        let mut before = side(text.get(1..range.start.max(1))?);
        // After a value Excel adds the call to it.
        if before
            .trim_end()
            .ends_with(|c: char| !"(,+-*/^&=<>{;".contains(c))
        {
            before.push('+');
        }
        let place = CallPlace {
            before,
            after: side(&text[range.end.max(1)..]),
            original: None,
            name: name.to_owned(),
        };
        self.write_call(&place, &[]);
        Some(place)
    }

    /// Writes the call with `args` into the entry.
    pub fn write_call(&mut self, place: &CallPlace, args: &[String]) {
        let call = self.call_source(place, args);
        let locale = self.formula_locale;
        let text = locale
            .localize_input(&format!("={}{call}{}", place.before, place.after))
            .into_owned();
        // The caret stays after the call, inside its parenthesis.
        let after = locale.localize(&place.after).len();
        if let Some(e) = &mut self.editor {
            let caret = text.len().saturating_sub(after);
            e.buffer = TextBuffer::new(text);
            e.buffer.move_to(caret, false);
            e.kind = EditKind::Edit;
            e.point = None;
        }
    }

    /// The call with `args`, as written before while they are the same.
    pub fn call_source(&self, place: &CallPlace, args: &[String]) -> String {
        fn given(list: &[String]) -> &[String] {
            let end = list.iter().rposition(|a| !a.trim().is_empty());
            &list[..end.map_or(0, |i| i + 1)]
        }
        match &place.original {
            Some((was, text)) if given(was) == given(args) => text.clone(),
            _ => call_text(&place.name, args),
        }
    }

    /// Why the entry was refused, taken from the grid's own line.
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    /// The value beside an argument's box.
    pub fn argument_value(&self, src: &str) -> ArgumentValue {
        let (sheet, at) = self.entry_home();
        self.book.argument_value(sheet, at, src)
    }

    /// What the cell would show with the entry as it is.
    pub fn entry_result(&self) -> ArgumentValue {
        let (sheet, at) = self.entry_home();
        match self.entry_input() {
            Some(input) => {
                self.book
                    .formula_result(sheet, at, input.strip_prefix('=').unwrap_or_default())
            }
            None => ArgumentValue::Empty,
        }
    }

    /// Words typed for an argument that takes them, in quotes.
    pub fn argument_quoted(&self, src: &str) -> Option<String> {
        self.book.argument_quoted(self.entry_home().0, src)
    }

    /// The cells from `anchor` to `extent` of the sheet shown, as a
    /// reference in the entry.
    pub fn entry_reference(&self, anchor: CellRef, extent: CellRef) -> String {
        let cells = CellRange::new(anchor, extent);
        if self.entry_home().0 == self.sheet {
            return cells.to_string();
        }
        let sheet = axcel_core::formula::quote_sheet_name(self.book.sheet_name(self.sheet));
        format!("{sheet}!{cells}")
    }

    fn entry_home(&self) -> (axcel_core::SheetId, CellRef) {
        self.editor
            .as_ref()
            .map_or((self.sheet, self.active), |e| e.home)
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::Book;
    use axcel_core::formula::FormulaLocale;

    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn entry(s: &GridState) -> &str {
        s.editor().unwrap().buffer.text()
    }

    #[test]
    fn a_function_goes_to_the_caret_and_its_arguments_into_the_entry() {
        let mut s = GridState::new(Book::new());
        s.set_cell("A1".parse().unwrap(), "4").unwrap();
        s.select("B1".parse().unwrap(), false);
        assert!(s.begin_function_entry());
        let place = s.insert_call("PMT").unwrap();
        assert_eq!(entry(&s), "=PMT()");
        s.write_call(&place, &args(&["1", "A1", "", ""]));
        assert_eq!(entry(&s), "=PMT(1,A1)");
        assert_eq!(s.argument_value("A1"), ArgumentValue::Value("4".into()));
        s.cancel();
        assert_eq!(s.input("B1".parse().unwrap()), None);
    }

    #[test]
    fn a_function_is_added_to_the_value_before_it() {
        let mut s = GridState::new(Book::new());
        for (input, want) in [("=1+2", "=1+2+PI()"), ("5", "=PI()"), ("", "=PI()")] {
            s.set_cell("A1".parse().unwrap(), input).unwrap();
            assert!(s.begin_function_entry());
            s.insert_call("PI").unwrap();
            assert_eq!(entry(&s), want);
            s.cancel();
        }
    }

    #[test]
    fn a_call_not_changed_stays_as_it_was_written() {
        let mut s = GridState::new(Book::new());
        s.set_cell("A1".parse().unwrap(), "=1+IF(B1, 2,)*3")
            .unwrap();
        assert!(s.begin_function_entry());
        let was = entry(&s).to_owned();
        let (place, mut list) = s.call_in_entry(false).unwrap();
        assert_eq!(list, ["B1", "2", ""]);
        s.write_call(&place, &list);
        assert_eq!(entry(&s), was);
        list[2] = "5".into();
        s.write_call(&place, &list);
        assert_eq!(entry(&s), "=1+IF(B1,2,5)*3");
        list[2].clear();
        list[1] = "7".into();
        s.write_call(&place, &list);
        assert_eq!(entry(&s), "=1+IF(B1,7)*3");
    }

    #[test]
    fn the_entry_is_written_in_the_formula_language() {
        let mut s = GridState::new(Book::new());
        s.set_formula_locale(FormulaLocale::DeDe);
        assert!(s.begin_function_entry());
        let place = s.insert_call("SUM").unwrap();
        s.write_call(&place, &args(&["1.5", "2"]));
        assert_eq!(entry(&s), "=SUMME(1,5;2)");
        let (_, list) = s.call_in_entry(true).unwrap();
        assert_eq!(list, ["1.5", "2"]);
    }

    #[test]
    fn f9_puts_the_value_of_the_selected_part_in_its_place() {
        let mut s = GridState::new(Book::new());
        s.set_cell("A1".parse().unwrap(), "3").unwrap();
        s.set_cell("A2".parse().unwrap(), "a\"b").unwrap();
        s.select("C1".parse().unwrap(), false);
        s.type_text("=A1*2+SUM(A1,4)");
        if let Some(e) = &mut s.editor {
            e.buffer.select(6..15);
        }
        s.evaluate_in_entry().unwrap();
        assert_eq!(s.formula_text(), "=A1*2+7");
        s.toggle_edit();
        if let Some(e) = &mut s.editor {
            e.buffer.move_to_edge(true, false);
        }
        s.evaluate_in_entry().unwrap();
        assert_eq!(s.formula_text(), "=13");
        s.cancel();
        s.type_text("=A1:A2");
        s.evaluate_in_entry().unwrap();
        assert_eq!(s.formula_text(), "={3;\"a\"\"b\"}");
        s.cancel();
        s.type_text("=A1*2+");
        if let Some(e) = &mut s.editor {
            e.buffer.select(3..5);
        }
        assert!(s.evaluate_in_entry().is_err());
        assert_eq!(s.formula_text(), "=A1*2+");
    }

    #[test]
    fn ctrl_shift_a_writes_the_arguments_names() {
        let mut s = GridState::new(Book::new());
        s.type_text("=1+round(");
        assert_eq!(s.function_before_caret(), Some(("ROUND".into(), true)));
        assert!(s.insert_argument_names());
        assert_eq!(s.formula_text(), "=1+round(number,num_digits)");
        s.type_text("5");
        assert_eq!(s.formula_text(), "=1+round(5,num_digits)");
        s.cancel();
        s.type_text("=A1");
        assert!(!s.insert_argument_names());
    }
}
