//! The name box: showing where the selection is, going to a reference or
//! a name typed there, and defining a name for the selection.

use axcel_core::formula::{self, Expr};
use axcel_core::{ArgumentValue, CellRange, CellRef, SheetId, column_name};

use super::{Change, GridState};

/// The places Go To remembers, as many as Excel.
const MOST_GONE_TO: usize = 4;

/// A defined name as the Name Manager lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameInfo {
    pub name: String,
    pub scope: Option<SheetId>,
    /// `Workbook`, or the sheet's name.
    pub scope_label: String,
    /// The definition without its `=`.
    pub formula: String,
    pub comment: Option<String>,
}

/// Reversing a name being defined or removed.
#[derive(Debug, Clone)]
pub(super) struct NameStep {
    name: String,
    scope: Option<SheetId>,
    /// The definition to put back; `None` removes the name.
    formula: Option<String>,
    /// Whether it is hidden, and its comment.
    details: (bool, Option<String>),
}

/// A range with `$` on every part, as definitions are written.
fn absolute(range: CellRange) -> String {
    let cell = |at: CellRef| format!("${}${}", column_name(at.col), at.row + 1);
    if range.is_single() {
        cell(range.start)
    } else {
        format!("{}:{}", cell(range.start), cell(range.end))
    }
}

/// The edges of a selection whose cells name those beside them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LabelEdges {
    pub top: bool,
    pub left: bool,
    pub bottom: bool,
    pub right: bool,
}

const NO_LABELS: &str = "The selection has no labels to make names from.";

/// A label as a name: what a name cannot have becomes a line, and one
/// that starts with a digit gets a line before it.
fn name_from_label(label: &str) -> Option<String> {
    let label = label.trim();
    let mut name = String::new();
    for c in label.chars() {
        if name.is_empty() && !(c.is_alphabetic() || matches!(c, '_' | '\\')) {
            name.push('_');
        }
        let fits = c.is_alphanumeric() || matches!(c, '_' | '.' | '\\' | '?');
        name.push(if fits { c } else { '_' });
    }
    name.chars().any(char::is_alphanumeric).then_some(name)
}

impl GridState {
    /// What the name box shows: a name standing for exactly the selection,
    /// else the selection itself (`B2`, `A1:C3`, `B:D`, `2:5` or `All`).
    pub fn name_box_text(&self) -> String {
        let selection = self.selection();
        if self.has_areas() {
            return self.active.to_string();
        }
        if let Some(name) = self.book.name_for_range(self.sheet, selection) {
            return name.to_owned();
        }
        // A merged cell is named by its anchor.
        if self.selection_is_cell() {
            return self.active.to_string();
        }
        match self.whole_lines() {
            (true, true) => "All".to_owned(),
            (true, false) => format!(
                "{}:{}",
                column_name(selection.start.col),
                column_name(selection.end.col)
            ),
            (false, true) => format!("{}:{}", selection.start.row + 1, selection.end.row + 1),
            (false, false) => selection.to_string(),
        }
    }

    /// What `text` parses to, and the cells it stands for when it is a
    /// reference or a name of cells.
    pub(super) fn reference_target(
        &self,
        text: &str,
    ) -> (
        Result<Expr, axcel_core::FormulaError>,
        Option<(SheetId, CellRange)>,
    ) {
        let parsed = formula::parse_with(text, &|name| self.book.sheet_by_name(name));
        let target = match &parsed {
            Ok(Expr::Ref(at)) => Some((self.sheet, CellRange::single(*at))),
            Ok(Expr::Range(r)) => Some((self.sheet, *r)),
            Ok(Expr::SheetRef(sheet, r)) => Some((*sheet, *r)),
            Ok(Expr::Name(name)) => self.book.name_target(self.sheet, name).or_else(|| {
                let table = self.book.tables().iter();
                let mut table = table.filter(|t| t.name.eq_ignore_ascii_case(name));
                table
                    .next()
                    .map(|t| (t.sheet, t.data_range().unwrap_or(t.range)))
            }),
            _ => None,
        };
        (parsed, target)
    }

    /// Go To: selects the cells `text` stands for, a reference or a name,
    /// on their sheet. Anything else is refused in Excel's words.
    pub fn go_to_reference(&mut self, text: &str) -> Result<(), String> {
        let text = text.trim();
        if !self.commit() {
            return Ok(());
        }
        match self.reference_target(text).1 {
            Some((sheet, range)) => {
                // The list opens with the place come from, to go back to.
                let from = (self.sheet, self.selection());
                self.gone_to.retain(|place| *place != from);
                self.gone_to.insert(0, from);
                self.gone_to.truncate(MOST_GONE_TO);
                self.switch_sheet(sheet);
                self.select_range(range);
                Ok(())
            }
            None => Err("Reference isn't valid.".to_owned()),
        }
    }

    /// Go To Special: selects the cells of the kind `what` among those
    /// selected.
    pub fn select_special(&mut self, what: axcel_core::SpecialCells) -> Result<(), &'static str> {
        if !self.commit() {
            return Ok(());
        }
        let (sheet, active) = (self.sheet, self.active);
        let areas = if self.has_areas() {
            // Those of the whole sheet that lie in the blocks selected.
            let one = CellRange::single(active);
            let found = self.book.special_cells(sheet, one, active, what);
            let within = self.areas();
            let within = found
                .iter()
                .flat_map(|f| within.iter().filter_map(|a| a.intersection(f)));
            within.collect()
        } else {
            self.book
                .special_cells(sheet, self.selection(), active, what)
        };
        if areas.is_empty() {
            return Err("No cells were found.");
        }
        self.select_areas(areas);
        Ok(())
    }

    /// What Go To lists: the places gone to with it, the last first, then
    /// the names that stand for cells and the tables, by name.
    pub fn go_to_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .name_list()
            .into_iter()
            .filter(|n| self.book.name_target(self.sheet, &n.name).is_some())
            .map(|n| n.name)
            .collect();
        names.extend(self.book.tables().iter().map(|t| t.name.clone()));
        names.sort_by_key(|n| n.to_lowercase());
        let mut list: Vec<String> = self
            .gone_to
            .iter()
            .filter(|(sheet, _)| self.book.contains_sheet(*sheet))
            .map(|(sheet, range)| self.absolute_reference(*sheet, *range))
            .collect();
        list.extend(names);
        list
    }

    /// `Sheet1!$A$1:$B$2`.
    fn absolute_reference(&self, sheet: SheetId, range: CellRange) -> String {
        let corner = |at: CellRef| format!("${}${}", axcel_core::column_name(at.col), at.row + 1);
        let cells = match range.start == range.end {
            true => corner(range.start),
            false => format!("{}:{}", corner(range.start), corner(range.end)),
        };
        let name = axcel_core::formula::quote_sheet_name(self.book.sheet_name(sheet));
        format!("{name}!{cells}")
    }

    /// Acts on text typed in the name box: a reference (`C7`, `B2:D9`,
    /// `Sheet2!A1`) or a name standing for cells selects them, on their
    /// sheet; a name not yet defined is defined, for the whole book, as the
    /// selection. Returns why nothing happened otherwise.
    pub fn name_box_enter(&mut self, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() || !self.commit() {
            return Ok(());
        }
        let (parsed, target) = self.reference_target(text);
        if let Some((sheet, range)) = target {
            self.switch_sheet(sheet);
            self.select_range(range);
            return Ok(());
        }
        let exists = [Some(self.sheet), None]
            .into_iter()
            .any(|scope| self.book.name_formula(text, scope).is_some());
        if exists {
            return Err(format!("\"{text}\" does not stand for cells"));
        }
        // A sheet-qualified reference that does not parse is not a name.
        if let Err(e) = &parsed
            && text.contains('!')
        {
            return Err(e.to_string());
        }
        self.define_name_for_selection(text)
    }

    /// Defines `name` for the whole book as the selection, as one undoable
    /// step.
    fn define_name_for_selection(&mut self, name: &str) -> Result<(), String> {
        let definition = self.selection_definition();
        self.define_name(name, None, &definition)
    }

    /// The selection as a definition: `Sheet1!$A$1:$B$2`.
    pub fn selection_definition(&self) -> String {
        format!(
            "{}!{}",
            formula::quote_sheet_name(self.book.sheet_name(self.sheet)),
            absolute(self.selection())
        )
    }

    /// The names the Name Manager shows: every visible name, by name.
    pub fn name_list(&self) -> Vec<NameInfo> {
        let mut names: Vec<NameInfo> = self
            .book
            .names()
            .iter()
            .filter(|n| !n.hidden())
            .map(|n| NameInfo {
                name: n.name().to_owned(),
                scope: n.scope(),
                scope_label: n.scope().map_or_else(
                    || "Workbook".to_owned(),
                    |s| self.book.sheet_name(s).to_owned(),
                ),
                formula: n.formula().to_owned(),
                comment: n.comment().map(str::to_owned),
            })
            .collect();
        names.sort_by_key(|n| n.name.to_lowercase());
        names
    }

    /// Defines (or redefines) `name` in `scope` as `formula`, as one
    /// undoable step.
    pub fn define_name(
        &mut self,
        name: &str,
        scope: Option<SheetId>,
        formula: &str,
    ) -> Result<(), String> {
        if !self.commit() {
            return Ok(());
        }
        let details = self.name_details(name, scope);
        let previous = self
            .book
            .define_name(name, scope, formula)
            .map_err(|e| e.to_string())?;
        self.record_name(NameStep {
            name: name.to_owned(),
            scope,
            formula: previous,
            details,
        });
        Ok(())
    }

    /// Removes `name` from `scope`, as one undoable step. Says whether
    /// there was such a name.
    pub fn delete_name(&mut self, name: &str, scope: Option<SheetId>) -> bool {
        if !self.commit() {
            return false;
        }
        let details = self.name_details(name, scope);
        let Some(formula) = self.book.remove_name(name, scope) else {
            return false;
        };
        self.record_name(NameStep {
            name: name.to_owned(),
            scope,
            formula: Some(formula),
            details,
        });
        true
    }

    /// Whether a name is hidden, and its comment.
    fn name_details(&self, name: &str, scope: Option<SheetId>) -> (bool, Option<String>) {
        let mut names = self.book.names().iter();
        names
            .find(|n| n.scope() == scope && n.name().eq_ignore_ascii_case(name))
            .map(|n| (n.hidden(), n.comment().map(str::to_owned)))
            .unwrap_or_default()
    }

    /// Gives a name its comment (none when blank), as one undoable step.
    pub fn set_name_comment(&mut self, name: &str, scope: Option<SheetId>, comment: &str) {
        let comment = Some(comment.trim()).filter(|c| !c.is_empty());
        let details = self.name_details(name, scope);
        let Some(formula) = self.book.name_formula(name, scope).map(str::to_owned) else {
            return;
        };
        if details.1.as_deref() == comment {
            return;
        }
        self.book.set_name_details(name, scope, details.0, comment);
        self.record_name(NameStep {
            name: name.to_owned(),
            scope,
            formula: Some(formula),
            details,
        });
    }

    /// New Name or, with the name `old`, Edit Name: the name's definition
    /// and its comment, as one undoable step.
    pub fn save_name(
        &mut self,
        old: Option<(&str, Option<SheetId>)>,
        name: &str,
        scope: Option<SheetId>,
        formula: &str,
        comment: &str,
    ) -> Result<(), String> {
        let len = self.undo.len();
        match old {
            Some(old) => self.edit_name(old, name, scope, formula)?,
            None => self.define_name(name, scope, formula)?,
        }
        self.set_name_comment(name, scope, comment);
        self.merge_changes_since(len);
        Ok(())
    }

    /// What a name comes to, as the Name Manager lists it.
    pub fn name_value(&self, name: &NameInfo) -> String {
        let sheet = name.scope.unwrap_or(self.sheet);
        let src = name.formula.trim_start_matches('=');
        match self.book.argument_value(sheet, self.active, src) {
            ArgumentValue::Value(value) => value,
            ArgumentValue::Error(e) => e.to_string(),
            ArgumentValue::Empty | ArgumentValue::Volatile | ArgumentValue::Invalid => {
                "{...}".to_owned()
            }
        }
    }

    /// Changes a name's name, scope or definition, as one undoable step.
    pub fn edit_name(
        &mut self,
        old: (&str, Option<SheetId>),
        name: &str,
        scope: Option<SheetId>,
        formula: &str,
    ) -> Result<(), String> {
        let same_slot = old.0.eq_ignore_ascii_case(name) && old.1 == scope;
        if same_slot {
            return self.define_name(name, scope, formula);
        }
        let undo_len = self.undo.len();
        let kept = self.book.name_formula(old.0, old.1).map(str::to_owned);
        self.define_name(name, scope, formula)?;
        if kept.is_some() {
            self.delete_name(old.0, old.1);
        }
        self.merge_changes_since(undo_len);
        Ok(())
    }

    /// Selects the cell `at` alone and shows it.
    pub fn go_to_cell(&mut self, at: CellRef) {
        self.select_range(CellRange::single(at));
    }

    /// F3: puts a name at the caret of the entry, or starts a formula
    /// with it.
    pub fn paste_name(&mut self, name: &str) {
        if self.editor.is_none() {
            self.type_text("=");
        }
        self.type_text(name);
    }

    /// Paste List: every name and what it stands for, in two columns from
    /// the active cell on, as one undoable step.
    pub fn paste_name_list(&mut self) {
        if !self.commit() {
            return;
        }
        let at = self.active;
        let edits = self
            .name_list()
            .into_iter()
            .zip(at.row..axcel_core::MAX_ROWS)
            .flat_map(|(info, row)| {
                let formula = info.formula.trim_start_matches('=');
                let to = CellRef::new(row, (at.col + 1).min(axcel_core::MAX_COLS - 1));
                [
                    (self.sheet, CellRef::new(row, at.col), info.name),
                    (self.sheet, to, format!("'={formula}")),
                ]
            })
            .collect();
        self.apply(edits);
    }

    /// Which edges of the selection hold labels, as Create Names from
    /// Selection first supposes: text there and something else beside it.
    pub fn label_edges(&self) -> LabelEdges {
        let r = self.selection();
        let is_text = |row, col| {
            matches!(
                self.value(CellRef::new(row, col)),
                Some(axcel_core::CellValue::Text(_))
            )
        };
        let last = (r.end.row, r.end.col);
        LabelEdges {
            top: r.rows() > 1 && is_text(r.start.row, last.1) && !is_text(r.start.row + 1, last.1),
            left: r.cols() > 1 && is_text(last.0, r.start.col) && !is_text(last.0, r.start.col + 1),
            bottom: false,
            right: false,
        }
    }

    /// Ctrl+Shift+F3: names the cells beside each label on the chosen
    /// edges of the selection after it, as one undoable step. How many
    /// names were made.
    pub fn create_names(&mut self, edges: LabelEdges) -> Result<usize, &'static str> {
        if !self.commit() {
            return Ok(0);
        }
        let r = self.selection();
        // Only as far as there are cells: whole columns have few labels.
        let used = self.book.used_range(self.sheet);
        let Some(r) = used.and_then(|used| used.intersection(&r)) else {
            return Err(NO_LABELS);
        };
        let first = CellRef::new(
            r.start.row + u32::from(edges.top),
            r.start.col + u32::from(edges.left),
        );
        let (Some(last_row), Some(last_col)) = (
            r.end.row.checked_sub(u32::from(edges.bottom)),
            r.end.col.checked_sub(u32::from(edges.right)),
        ) else {
            return Err(NO_LABELS);
        };
        if first.row > last_row || first.col > last_col {
            return Err(NO_LABELS);
        }
        let mut named: Vec<(CellRef, CellRange)> = Vec::new();
        let column =
            |col| CellRange::new(CellRef::new(first.row, col), CellRef::new(last_row, col));
        let row = |row| CellRange::new(CellRef::new(row, first.col), CellRef::new(row, last_col));
        let cols = first.col..=last_col;
        let rows = first.row..=last_row;
        if edges.top {
            named.extend(
                cols.clone()
                    .map(|c| (CellRef::new(r.start.row, c), column(c))),
            );
        }
        if edges.bottom {
            named.extend(cols.map(|c| (CellRef::new(r.end.row, c), column(c))));
        }
        if edges.left {
            named.extend(rows.clone().map(|l| (CellRef::new(l, r.start.col), row(l))));
        }
        if edges.right {
            named.extend(rows.map(|l| (CellRef::new(l, r.end.col), row(l))));
        }
        // The label where both meet names all of the cells.
        if edges.top && edges.left {
            let all = CellRange::new(first, CellRef::new(last_row, last_col));
            named.push((r.start, all));
        }
        let sheet = formula::quote_sheet_name(self.book.sheet_name(self.sheet));
        let undo_len = self.undo.len();
        let mut made = 0;
        for (label, cells) in named {
            let Some(name) = self.display(label).and_then(|text| name_from_label(&text)) else {
                continue;
            };
            let refers = format!("{sheet}!{}", absolute(cells));
            // A name like a reference (`Q1`) has a line after it.
            let done = self.define_name(&name, None, &refers).is_ok()
                || self.define_name(&format!("{name}_"), None, &refers).is_ok();
            made += usize::from(done);
        }
        self.merge_changes_since(undo_len);
        if made == 0 {
            return Err(NO_LABELS);
        }
        Ok(made)
    }

    fn record_name(&mut self, step: NameStep) {
        self.push_change(Change {
            names: vec![step],
            ..Change::at(self.view())
        });
        self.revision += 1;
    }

    /// Selects `range` on the current sheet, with the active cell at its
    /// top-left, and scrolls to it.
    pub(super) fn select_range(&mut self, range: CellRange) {
        self.drop_areas();
        self.active = self.merge_anchor(range.start);
        self.anchor = range.start;
        self.extent = range.end;
        self.tab_origin = None;
        self.scroll_into_view(range.start);
    }

    /// Puts a name back as `step` had it, returning the step that redoes
    /// what this undid.
    pub(super) fn revert_name(&mut self, step: NameStep) -> NameStep {
        let NameStep {
            name,
            scope,
            formula,
            details,
        } = step;
        let before = self.name_details(&name, scope);
        let current = self.book.name_formula(&name, scope).map(str::to_owned);
        match &formula {
            Some(f) => {
                let _ = self.book.define_name(&name, scope, f);
                self.book
                    .set_name_details(&name, scope, details.0, details.1.as_deref());
            }
            None => {
                self.book.remove_name(&name, scope);
            }
        }
        NameStep {
            name,
            scope,
            formula: current,
            details: before,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::state;
    use super::*;

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn range(a: &str, b: &str) -> CellRange {
        CellRange::new(at(a), at(b))
    }

    #[test]
    fn a_names_comment_is_kept_through_edits_and_undo() {
        let mut s = state();
        let info = |s: &GridState| s.name_list().into_iter().next();
        s.save_name(None, "Rate", None, "=0.5+1", "Yearly").unwrap();
        let steps = s.undo_len();
        let made = info(&s).unwrap();
        assert_eq!(made.comment.as_deref(), Some("Yearly"));
        assert_eq!(s.name_value(&made), "1.5");
        let old = Some(("Rate", None));
        s.save_name(old, "Tax", None, "=2", "Monthly").unwrap();
        assert_eq!(s.undo_len(), steps + 1);
        assert_eq!(info(&s).unwrap().comment.as_deref(), Some("Monthly"));
        s.undo();
        let back = info(&s).unwrap();
        assert_eq!(
            (back.name.as_str(), back.comment.as_deref()),
            ("Rate", Some("Yearly"))
        );
        s.undo();
        assert!(info(&s).is_none());
        s.redo();
        assert_eq!(info(&s).unwrap().comment.as_deref(), Some("Yearly"));
    }

    #[test]
    fn going_to_references() {
        let mut s = state();
        let other = s.book.add_sheet(Some("My Data"), None).unwrap();
        s.name_box_enter("c7").unwrap();
        assert_eq!((s.active(), s.selection()), (at("C7"), range("C7", "C7")));
        s.name_box_enter(" B2:D9 ").unwrap();
        assert_eq!((s.active(), s.selection()), (at("B2"), range("B2", "D9")));
        assert_eq!(s.name_box_text(), "B2:D9");
        s.name_box_enter("'My Data'!E5").unwrap();
        assert_eq!(s.sheet(), other);
        assert_eq!(s.selection(), range("E5", "E5"));
        assert_eq!(
            s.name_box_enter("Nope!A1").unwrap_err(),
            "There is no sheet named \"Nope\""
        );
        assert!(!s.can_undo(), "going somewhere is not an edit");
    }

    #[test]
    fn typing_a_new_name_defines_it_for_the_selection() {
        let mut s = state();
        s.set_cell(at("A1"), "3").unwrap();
        s.set_cell(at("A2"), "4").unwrap();
        s.set_cell(at("C1"), "=SUM(Pair)").unwrap();
        s.name_box_enter("A1:A2").unwrap();
        let revision = s.revision();
        s.name_box_enter("Pair").unwrap();
        assert_eq!(s.book.name_formula("Pair", None), Some("Sheet1!$A$1:$A$2"));
        assert_eq!(s.display(at("C1")).as_deref(), Some("7"));
        assert_eq!(s.name_box_text(), "Pair", "the selection shows its name");
        assert!(s.revision() > revision, "defining a name is an edit");

        // Going to the name selects its cells.
        s.name_box_enter("E5").unwrap();
        assert_eq!(s.name_box_text(), "E5");
        s.name_box_enter("pair").unwrap();
        assert_eq!(s.selection(), range("A1", "A2"));

        s.undo();
        assert_eq!(s.book.name_formula("Pair", None), None);
        assert_eq!(s.display(at("C1")).as_deref(), Some("#NAME?"));
        s.redo();
        assert_eq!(s.display(at("C1")).as_deref(), Some("7"));
    }

    #[test]
    fn names_that_cannot_be_gone_to_or_defined() {
        let mut s = state();
        s.book.define_name("Rate", None, "0.2").unwrap();
        assert_eq!(
            s.name_box_enter("Rate").unwrap_err(),
            "\"Rate\" does not stand for cells"
        );
        assert_eq!(
            s.book.name_formula("Rate", None),
            Some("0.2"),
            "not replaced"
        );
        assert_eq!(
            s.name_box_enter("my name").unwrap_err(),
            "A name cannot contain \" \""
        );
        assert_eq!(
            s.name_box_enter("TRUE").unwrap_err(),
            "\"TRUE\" cannot be a name"
        );
        assert!(!s.can_undo());
    }

    #[test]
    fn the_name_manager_lists_defines_edits_and_deletes() {
        let mut s = state();
        s.set_cell(at("A1"), "5").unwrap();
        s.set_cell(at("B1"), "=Rate*2").unwrap();
        s.define_name("Rate", None, "0.5").unwrap();
        s.define_name("Here", Some(s.sheet()), "Sheet1!$A$1")
            .unwrap();
        let list = s.name_list();
        assert_eq!(list.len(), 2);
        assert_eq!(
            (list[0].name.as_str(), list[0].scope_label.as_str()),
            ("Here", "Sheet1")
        );
        assert_eq!(
            (list[1].name.as_str(), list[1].formula.as_str()),
            ("Rate", "0.5")
        );
        assert_eq!(s.display(at("B1")).as_deref(), Some("1"));
        // Editing renames and redefines in one step.
        s.edit_name(("Rate", None), "Factor", None, "3").unwrap();
        assert_eq!(s.book.name_formula("Rate", None), None);
        assert_eq!(s.book.name_formula("Factor", None), Some("3"));
        s.undo();
        assert_eq!(s.book.name_formula("Rate", None), Some("0.5"));
        assert_eq!(s.book.name_formula("Factor", None), None);
        s.redo();
        assert!(s.delete_name("Factor", None));
        assert!(!s.delete_name("Factor", None));
        assert_eq!(s.name_list().len(), 1);
        s.undo();
        assert_eq!(s.book.name_formula("Factor", None), Some("3"));
        assert_eq!(
            s.define_name("bad name", None, "1").unwrap_err(),
            "A name cannot contain \" \""
        );
        assert!(s.define_name("Oops", None, "=1+").is_err());
    }

    #[test]
    fn whole_lines_show_as_lines() {
        let mut s = state();
        s.select_columns(1, false);
        s.select_columns(3, true);
        assert_eq!(s.name_box_text(), "B:D");
        s.select_rows(1, false);
        assert_eq!(s.name_box_text(), "2:2");
        s.select_all();
        assert_eq!(s.name_box_text(), "All");
    }

    #[test]
    fn labels_on_the_edges_name_the_cells_beside_them() {
        let mut s = state();
        for (cell, input) in [
            ("A1", "Region"),
            ("B1", "Unit price"),
            ("C1", "2024"),
            ("A2", "North"),
            ("B2", "3"),
            ("C2", "4"),
            ("A3", "South"),
            ("B3", "5"),
            ("C3", "6"),
        ] {
            s.set_cell(at(cell), input).unwrap();
        }
        s.select(at("A1"), false);
        s.select(at("C3"), true);
        let edges = LabelEdges {
            top: true,
            left: true,
            ..LabelEdges::default()
        };
        let steps = s.undo_len();
        assert_eq!(s.create_names(edges), Ok(5));
        let names: Vec<(String, String)> = s
            .name_list()
            .into_iter()
            .map(|n| (n.name, n.formula))
            .collect();
        let has = |name: &str, refers: &str| {
            names
                .iter()
                .any(|(n, f)| n == name && f.trim_start_matches('=') == refers)
        };
        assert!(has("Unit_price", "Sheet1!$B$2:$B$3"), "{names:?}");
        assert!(has("_2024", "Sheet1!$C$2:$C$3"));
        assert!(has("South", "Sheet1!$B$3:$C$3"));
        assert!(has("Region", "Sheet1!$B$2:$C$3"));
        assert_eq!(s.undo_len(), steps + 1);
        s.select(at("E1"), false);
        s.paste_name_list();
        assert_eq!(s.input(at("E1")).as_deref(), Some("_2024"));
        assert_eq!(s.display(at("F1")).as_deref(), Some("=Sheet1!$C$2:$C$3"));
        s.select(at("E9"), false);
        s.type_text("=SUM(");
        s.paste_name("South");
        assert_eq!(s.formula_text(), "=SUM(South");
    }
}
