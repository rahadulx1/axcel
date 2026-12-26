//! Several blocks selected at once, and the keys that select without the
//! mouse. The block the anchor and the extent span is the current one;
//! Ctrl+click, Shift+F8 (Add to Selection) and the commands that find
//! cells (Go To Special, Ctrl+[, Ctrl+\) select others beside it. Formats,
//! Delete, Ctrl+Enter and the status bar take them all; a command that
//! works on one block says so, as Excel does ([`ONE_AREA`]).
//!
//! F8 (Extend Selection) has plain moves extend the selection, and End
//! has the next arrow go to the edge of the data.

use std::ops::{Range, RangeInclusive};

use axcel_core::{Axis, CellRange, CellRef, CellValue, SheetId, SpecialCells};

use super::{EditKind, GridState};

/// What a command that takes one block says when several are selected.
pub const ONE_AREA: &str = "This action won't work on multiple selections.";

const NO_CELLS: &str = "No cells were found.";

/// How plain moves change the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectMode {
    /// They select the cell moved to.
    #[default]
    Normal,
    /// F8: they extend the selection, as with Shift held.
    Extend,
    /// Shift+F8: they keep what is selected and select beside it.
    Add,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Areas {
    /// The blocks selected beside the current one, none of which overlap
    /// one another. The current one may lie over them once extended.
    others: Vec<CellRange>,
    mode: SelectMode,
    /// End was pressed: the next arrow jumps.
    end: bool,
    /// Counts the changes of `others`, for what is kept by selection.
    stamp: u64,
}

impl GridState {
    /// The selected blocks, none overlapping another, the current one
    /// first.
    pub fn areas(&self) -> Vec<CellRange> {
        let current = self.selection();
        let mut out = vec![current];
        out.extend(self.areas.others.iter().flat_map(|a| a.minus(&current)));
        out
    }

    /// The blocks selected beside the current one.
    pub fn other_areas(&self) -> &[CellRange] {
        &self.areas.others
    }

    /// The blocks beside the current one that show in the pane entered:
    /// there can be very many, and only these are drawn.
    pub fn other_areas_on_screen(&self) -> Vec<CellRange> {
        if !self.has_areas() {
            return Vec::new();
        }
        let frozen = self.frozen();
        let rows = self.rows_on_screen(self.viewport_height);
        let cols = self.cols_on_screen(self.viewport_width);
        let shows = |lines: &[u32], frozen: u32, start: u32, end: u32| {
            let (first, last) = (lines.first(), lines.last());
            start < frozen || first.is_some_and(|f| end >= *f) && last.is_some_and(|l| start <= *l)
        };
        let on = |r: &&CellRange| {
            shows(&rows, frozen.rows, r.start.row, r.end.row)
                && shows(&cols, frozen.cols, r.start.col, r.end.col)
        };
        self.areas.others.iter().filter(on).copied().collect()
    }

    /// Whether more than one block is selected.
    pub fn has_areas(&self) -> bool {
        !self.areas.others.is_empty()
    }

    /// Changes whenever the blocks beside the current one do.
    pub(super) fn areas_stamp(&self) -> u64 {
        self.areas.stamp
    }

    /// How many cells are selected.
    pub fn cells_selected(&self) -> u64 {
        self.areas()
            .iter()
            .map(|r| u64::from(r.rows()) * u64::from(r.cols()))
            .sum()
    }

    /// Whether `at` is selected.
    pub fn is_selected(&self, at: CellRef) -> bool {
        self.selection().contains(at) || self.areas.others.iter().any(|a| a.contains(at))
    }

    /// Leaves the current block as the only one, in no mode.
    pub(super) fn drop_areas(&mut self) {
        self.areas.mode = SelectMode::Normal;
        self.areas.end = false;
        self.drop_others();
    }

    pub(super) fn drop_others(&mut self) {
        if !self.areas.others.is_empty() {
            self.areas.others.clear();
            self.areas.stamp += 1;
        }
    }

    pub(super) fn put_others(&mut self, others: Vec<CellRange>) {
        self.areas.others = others;
        self.areas.stamp += 1;
    }

    /// Keeps the current block selected beside the one about to begin.
    pub(super) fn keep_area(&mut self) {
        let current = self.selection();
        let mut others: Vec<CellRange> = std::mem::take(&mut self.areas.others)
            .iter()
            .flat_map(|a| a.minus(&current))
            .collect();
        others.push(current);
        self.areas.others = others;
        self.areas.stamp += 1;
    }

    /// What a plain move does before it selects: in Add mode the block
    /// selected stays, unless it is only the cell being moved.
    pub(super) fn begin_area(&mut self) {
        self.areas.end = false;
        if self.areas.mode != SelectMode::Add {
            self.drop_others();
        } else if self.areas.others.is_empty() || !self.selection().is_single() {
            self.keep_area();
        }
    }

    /// Ctrl+click: selects `cell` beside what is selected already, or
    /// takes it out when it is selected, unless nothing would be left.
    pub fn add_area(&mut self, cell: CellRef) {
        if self.editor.is_some() || !self.selectable(cell) {
            self.click(cell, false);
            return;
        }
        let hole = self.merge_at(cell).unwrap_or(CellRange::single(cell));
        if self.is_selected(cell) {
            let areas = self.areas();
            let left: Vec<CellRange> = areas.iter().flat_map(|a| a.minus(&hole)).collect();
            let origin = self.origin;
            self.select_areas(left);
            self.origin = origin;
            return;
        }
        self.keep_area();
        let (others, mode) = (std::mem::take(&mut self.areas.others), self.areas.mode);
        self.areas.mode = SelectMode::Normal;
        self.select(cell, false);
        self.areas.others = others;
        self.areas.mode = mode;
        self.areas.stamp += 1;
    }

    /// Ctrl+click on a row's or a column's header.
    pub fn add_line(&mut self, axis: Axis, line: u32) {
        if !self.commit_soon() {
            return;
        }
        self.keep_area();
        let others = std::mem::take(&mut self.areas.others);
        match axis {
            Axis::Rows => self.select_rows(line, false),
            Axis::Cols => self.select_columns(line, false),
        }
        self.areas.others = others;
        self.areas.stamp += 1;
    }

    /// When the selected blocks make up whole rows and columns of one
    /// block, that block with the rows and columns between them, as what
    /// is copied; `None` when they do not line up.
    pub(super) fn aligned(&self) -> Option<(CellRange, Vec<u32>, Vec<u32>)> {
        let lines = |axis: Axis| {
            let runs = self.line_runs(axis);
            let (first, last) = (*runs.first()?.start(), *runs.last()?.end());
            let between: Vec<u32> = runs
                .windows(2)
                .flat_map(|w| w[0].end() + 1..*w[1].start())
                .collect();
            let taken = u64::from(last - first + 1) - between.len() as u64;
            Some((first, last, between, taken))
        };
        let (top, bottom, rows, height) = lines(Axis::Rows)?;
        let (left, right, cols, width) = lines(Axis::Cols)?;
        (height * width == self.cells_selected()).then(|| {
            let block = CellRange::new(CellRef::new(top, left), CellRef::new(bottom, right));
            (block, rows, cols)
        })
    }

    // ---- Modes ---------------------------------------------------------

    /// Whether plain moves extend the selection: F8 was pressed.
    pub(super) fn extending(&self) -> bool {
        self.areas.mode == SelectMode::Extend
    }

    /// F8 and Shift+F8: turn a mode on, or off again. While a cell is
    /// edited they do nothing.
    pub fn toggle_select_mode(&mut self, mode: SelectMode) {
        if self.editor.is_some() {
            return;
        }
        self.areas.end = false;
        self.areas.mode = if self.areas.mode == mode {
            SelectMode::Normal
        } else {
            mode
        };
    }

    /// Escape leaves a mode before it does anything else. Whether one was
    /// on.
    pub(super) fn leave_mode(&mut self) -> bool {
        let on = self.areas.mode != SelectMode::Normal || self.areas.end;
        self.areas.mode = SelectMode::Normal;
        self.areas.end = false;
        on
    }

    /// End on the grid: the next arrow goes to the edge of the data, and
    /// Home to the last cell used. Pressed again, it is off.
    pub(super) fn toggle_end_mode(&mut self) {
        self.areas.end = !self.areas.end;
    }

    /// Whether End was pressed just before, which is then over.
    pub(super) fn take_end_mode(&mut self) -> bool {
        std::mem::take(&mut self.areas.end)
    }

    /// What the status bar says of the mode beside "Ready", as Excel's
    /// does.
    pub fn select_mode_label(&self) -> Option<&'static str> {
        match self.areas.mode {
            _ if self.areas.end => Some("End Mode"),
            SelectMode::Normal => None,
            SelectMode::Extend => Some("Extend Selection"),
            SelectMode::Add => Some("Add or Remove Selection"),
        }
    }

    // ---- Selecting from the keyboard -------------------------------------

    /// Selects `areas`, the one with the active cell current (or else the
    /// first, whose first cell is then active).
    pub(super) fn select_areas(&mut self, mut areas: Vec<CellRange>) {
        let active = self.active;
        let at = areas.iter().position(|a| a.contains(active));
        if areas.is_empty() {
            return;
        }
        let current = areas.remove(at.unwrap_or(0));
        self.drop_areas();
        self.select_range(current);
        if at.is_some() {
            self.active = active;
        }
        self.areas.others = areas;
        self.areas.stamp += 1;
    }

    /// Ctrl+A: the data around the active cell, and pressed again (or
    /// with nothing around it) the whole sheet. In a table its data comes
    /// first, then the table with its headers.
    pub fn select_all_in_steps(&mut self) {
        if self.editor.is_some() || !self.commit() {
            self.select_all();
            return;
        }
        let steps: Vec<CellRange> = match self.active_table() {
            Some(table) => table
                .data_range()
                .into_iter()
                .chain([table.range])
                .collect(),
            None => vec![self.book.current_region(self.sheet, self.active)],
        };
        let now = self.selection();
        let holds = |outer: &CellRange, inner: &CellRange| {
            outer.contains(inner.start) && outer.contains(inner.end)
        };
        let next = steps.into_iter().find(|step| {
            !step.is_single() && step.contains(self.active) && holds(step, &now) && *step != now
        });
        match next {
            Some(step) if !self.has_areas() => {
                let origin = self.origin;
                self.select_areas(vec![step]);
                // The view stays where it is.
                self.origin = origin;
            }
            _ => {
                self.drop_areas();
                self.select_all();
            }
        }
    }

    /// Ctrl+Shift+8: the data around the active cell.
    pub fn select_region(&mut self) {
        if self.editor.is_none() {
            let _ = self.select_special(SpecialCells::CurrentRegion);
        }
    }

    /// Shift+Backspace: only the active cell. While a cell is edited it
    /// is Backspace.
    pub fn select_active_only(&mut self) {
        if self.editor.is_some() {
            self.backspace();
            return;
        }
        self.drop_areas();
        self.select(self.active, false);
    }

    /// Ctrl+.: the active cell to the next corner of its block, clockwise.
    pub fn next_corner(&mut self) {
        if self.editor.is_some() {
            return;
        }
        let areas = self.areas();
        let Some((i, r)) = areas
            .iter()
            .enumerate()
            .find(|(_, a)| a.contains(self.active))
        else {
            return;
        };
        let corners = [
            r.start,
            CellRef::new(r.start.row, r.end.col),
            r.end,
            CellRef::new(r.end.row, r.start.col),
        ];
        let here = corners.iter().position(|c| *c == self.active);
        // A block one cell wide or high has corners that are the same.
        let next = match here {
            Some(at) => (1..4)
                .map(|n| corners[(at + n) % 4])
                .find(|c| *c != self.active),
            None => Some(corners[0]),
        };
        let Some(next) = next else { return };
        self.active = self.merge_anchor(next);
        if i == 0 {
            // Shift then extends from the corner.
            self.anchor = next;
            self.extent = CellRef::new(
                r.start.row + r.end.row - next.row,
                r.start.col + r.end.col - next.col,
            );
        }
        self.scroll_into_view(self.active);
    }

    /// Ctrl+[ and Ctrl+]: selects the cells the selected formulas read, or
    /// the formulas that read the selected cells; with `all` (Shift held)
    /// those of every level. On this sheet, or where there are none here,
    /// on the first sheet that has some.
    pub fn select_linked(&mut self, precedents: bool, all: bool) -> Result<(), &'static str> {
        if !self.commit() {
            return Ok(());
        }
        let areas = self.areas();
        let found = if precedents {
            self.book.precedents_of(self.sheet, &areas, all)
        } else {
            self.book.dependents_in(self.sheet, &areas, all)
        };
        let here = found.iter().position(|(sheet, _)| *sheet == self.sheet);
        let Some((sheet, cells)) = found.into_iter().nth(here.unwrap_or(0)) else {
            return Err(NO_CELLS);
        };
        self.show_areas(sheet, cells);
        Ok(())
    }

    fn show_areas(&mut self, sheet: SheetId, cells: Vec<CellRange>) {
        self.switch_sheet(sheet);
        if self.sheet == sheet {
            self.select_areas(cells);
        }
    }

    /// Alt+Page Up and Page Down: the view and the active cell a screen
    /// to the left or right.
    pub fn page_across(&mut self, right: bool, extend: bool) {
        if self.is_editing_in_place() || self.select_limit().is_some() {
            return;
        }
        let extend = extend || self.extending();
        let cols = i64::from(self.visible_cols().max(1)) * if right { 1 } else { -1 };
        self.origin = self.clamp_origin(self.step(self.origin, 0, cols));
        let from = if extend { self.extent } else { self.active };
        self.select(self.step(from, 0, cols), extend);
    }

    // ---- Entering from the keyboard --------------------------------------

    /// Ctrl+' and Ctrl+Shift+': starts an entry (or goes on with the one
    /// being typed) with the formula of the cell above exactly as it
    /// stands there, or with its value.
    pub fn copy_from_above(&mut self, value: bool) {
        let at = self.active;
        let Some(row) = at.row.checked_sub(1) else {
            return;
        };
        let above = self.merge_anchor(CellRef::new(row, at.col));
        let text = if value {
            match self.value(above) {
                Some(axcel_core::CellValue::Number(n)) => n.to_string(),
                Some(v) => v.to_string(),
                None => String::new(),
            }
        } else if self.formula_hidden(above) {
            String::new()
        } else {
            let input = self.input(above).unwrap_or_default().into_owned();
            self.formula_locale.localize_input(&input).into_owned()
        };
        if text.is_empty() {
            return;
        }
        self.type_text(&text);
        if let Some(e) = &mut self.editor {
            e.kind = EditKind::Edit;
        }
    }

    /// The text entries of the column's block of data around the active
    /// cell, each once and in order: what Alt+Down offers.
    pub fn column_entries(&self) -> Vec<String> {
        let at = self.active;
        let text = |row: u32| {
            let cell = CellRef::new(row, at.col);
            self.book.is_occupied(self.sheet, cell).then(|| {
                match (self.value(cell), self.book.is_formula(self.sheet, cell)) {
                    (Some(axcel_core::CellValue::Text(t)), false) if !t.is_empty() => {
                        Some(t.clone())
                    }
                    _ => None,
                }
            })
        };
        let up = (0..at.row).rev().map_while(text);
        let down = (at.row + 1..axcel_core::MAX_ROWS).map_while(text);
        let mut found: Vec<String> = up.chain(down).flatten().collect();
        found.sort_by_cached_key(|t| t.to_lowercase());
        found.dedup_by_key(|t| t.to_lowercase());
        found
    }

    /// The cells Spelling looks at, in order: those with typed text in the
    /// selection, or with one cell selected in the sheet, from it on and
    /// round to it.
    pub fn cells_with_words(&self) -> Vec<CellRef> {
        let all = self.selection_is_cell() && !self.has_areas();
        let areas = if all {
            self.book.used_range(self.sheet).into_iter().collect()
        } else {
            self.areas()
        };
        let mut cells: Vec<CellRef> = areas
            .iter()
            .flat_map(|area| self.book.inputs_in(self.sheet, *area))
            .filter(|(_, input)| !input.starts_with('='))
            .map(|(at, _)| at)
            .filter(|at| matches!(self.value(*at), Some(CellValue::Text(_))))
            .collect();
        cells.sort_unstable_by_key(|at| (at.row, at.col));
        cells.dedup();
        if all {
            let first =
                cells.partition_point(|at| (at.row, at.col) < (self.active.row, self.active.col));
            cells.rotate_left(first);
        }
        cells
    }

    /// The text typed in `at`, as Spelling reads it.
    pub fn words_in(&self, at: CellRef) -> Option<String> {
        match self.value(at) {
            Some(CellValue::Text(text)) if !self.book.is_formula(self.sheet, at) => {
                Some(text.to_string())
            }
            _ => None,
        }
    }

    /// Puts `with` in place of the bytes `range` of the text in `at`, as
    /// an entry in it would, so that the looks of the rest stay. Whether it
    /// did: a locked cell refuses.
    pub fn replace_in_cell(&mut self, at: CellRef, range: Range<usize>, with: &str) -> bool {
        let Some(text) = self.words_in(at) else {
            return false;
        };
        self.go_to_cell(at);
        self.begin_edit();
        let Some(e) = &mut self.editor else {
            return false;
        };
        // An apostrophe before the text is part of the entry alone.
        let shift = e.buffer.text().len().saturating_sub(text.len());
        e.buffer.select(range.start + shift..range.end + shift);
        self.type_text(with);
        if !self.commit() {
            self.cancel();
        }
        self.words_in(at).is_some_and(|now| now != text)
    }

    /// The rows (or columns) the selected blocks span, as runs that do
    /// not touch, from the first on.
    pub(super) fn line_runs(&self, axis: Axis) -> Vec<RangeInclusive<u32>> {
        let mut spans: Vec<(u32, u32)> = self
            .areas()
            .iter()
            .map(|r| match axis {
                Axis::Rows => (r.start.row, r.end.row),
                Axis::Cols => (r.start.col, r.end.col),
            })
            .collect();
        spans.sort_unstable();
        let mut runs: Vec<RangeInclusive<u32>> = Vec::new();
        for (first, last) in spans {
            match runs.last_mut() {
                Some(run) if first <= run.end() + 1 => {
                    *run = *run.start()..=last.max(*run.end());
                }
                _ => runs.push(first..=last),
            }
        }
        runs
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::{Book, Direction};

    use super::super::tests::state;
    use super::*;

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn range(s: &str) -> CellRange {
        let (a, b) = s.split_once(':').unwrap_or((s, s));
        CellRange::new(at(a), at(b))
    }

    fn shown(s: &GridState) -> Vec<String> {
        let mut out: Vec<String> = s.areas().iter().map(ToString::to_string).collect();
        out.sort();
        out
    }

    fn filled(cells: &[(&str, &str)]) -> GridState {
        let mut s = GridState::new(Book::new());
        s.set_viewport(400., 800.);
        for (cell, input) in cells {
            s.set_cell(at(cell), input).unwrap();
        }
        s
    }

    #[test]
    fn ctrl_click_selects_beside_and_formats_and_delete_take_every_block() {
        let mut s = filled(&[("A1", "1"), ("B1", "2"), ("C3", "3"), ("D9", "4")]);
        s.select(at("A1"), false);
        s.select(at("A2"), true);
        s.add_area(at("C3"));
        s.drag_to(at("D4"));
        assert_eq!(shown(&s), ["A1:A2", "C3:D4"]);
        assert_eq!(s.active(), at("C3"));
        assert_eq!(s.selection_stats().sum, 4.);
        s.set_number_format(axcel_core::NumberFormat::new("0.0"));
        s.toggle_font(super::super::styling::FontToggle::Bold);
        assert!(s.style_at(at("A2")).bold && s.style_at(at("D4")).bold);
        assert!(!s.style_at(at("B1")).bold);
        assert_eq!(s.format_at(at("A1")).unwrap().code(), "0.0");
        s.delete();
        assert_eq!((s.input(at("A1")), s.input(at("C3"))), (None, None));
        assert_eq!(s.input(at("B1")).as_deref(), Some("2"));
        s.undo();
        assert_eq!(s.input(at("C3")).as_deref(), Some("3"));
        assert_eq!(s.input(at("A1")).as_deref(), Some("1"));
        s.select(at("F1"), false);
        assert!(!s.has_areas());
    }

    #[test]
    fn ctrl_enter_fills_and_enter_goes_through_every_block() {
        let mut s = state();
        s.select(at("A1"), false);
        s.select(at("A2"), true);
        s.add_area(at("C1"));
        s.type_text("7");
        s.confirm_all();
        for cell in ["A1", "A2", "C1"] {
            assert_eq!(s.input(at(cell)).as_deref(), Some("7"), "{cell}");
        }
        assert_eq!(s.active(), at("C1"));
        s.confirm(true);
        assert_eq!(s.active(), at("A1"));
        s.confirm(true);
        s.confirm(true);
        assert_eq!(s.active(), at("C1"));
        s.tab(false);
        assert_eq!(s.active(), at("A2"));
        assert!(s.has_areas());
    }

    #[test]
    fn f8_extends_and_shift_f8_adds_with_the_arrows() {
        let mut s = state();
        s.select(at("B2"), false);
        s.toggle_select_mode(SelectMode::Extend);
        assert_eq!(s.select_mode_label(), Some("Extend Selection"));
        s.arrow(Direction::Right, false);
        s.arrow(Direction::Down, false);
        assert_eq!((s.selection(), s.active()), (range("B2:C3"), at("B2")));
        s.cancel();
        assert_eq!(s.areas.mode, SelectMode::Normal);
        assert_eq!(s.selection(), range("B2:C3"), "Escape leaves the mode only");

        s.toggle_select_mode(SelectMode::Add);
        s.arrow(Direction::Down, false);
        s.arrow(Direction::Down, false);
        s.arrow(Direction::Down, true);
        assert_eq!(shown(&s), ["B2:C3", "B4:B5"]);
        s.toggle_select_mode(SelectMode::Add);
        s.arrow(Direction::Down, false);
        assert!(!s.has_areas());
    }

    #[test]
    fn end_then_an_arrow_goes_to_the_edge_of_the_data() {
        let mut s = filled(&[("A1", "1"), ("A2", "2"), ("A3", "3"), ("D7", "x")]);
        s.select(at("A1"), false);
        s.end(false);
        assert_eq!(s.select_mode_label(), Some("End Mode"));
        s.arrow(Direction::Down, false);
        assert_eq!((s.active(), s.select_mode_label()), (at("A3"), None));
        s.arrow(Direction::Down, false);
        assert_eq!(s.active(), at("A4"), "one arrow only");
        s.end(false);
        s.home(false);
        assert_eq!(s.active(), at("D7"));
        s.end(false);
        s.arrow(Direction::Up, true);
        assert_eq!(s.selection(), range("D1:D7"));
    }

    #[test]
    fn ctrl_a_takes_the_data_first_and_the_sheet_next() {
        let mut s = filled(&[("B2", "1"), ("C3", "2"), ("H9", "far")]);
        s.select(at("C3"), false);
        s.select_all_in_steps();
        assert_eq!((s.selection(), s.active()), (range("B2:C3"), at("C3")));
        s.select_all_in_steps();
        assert_eq!(s.whole_lines(), (true, true));
        // Nothing around the cell: the sheet at once.
        s.select(at("F5"), false);
        s.select_all_in_steps();
        assert_eq!(s.whole_lines(), (true, true));
    }

    #[test]
    fn ctrl_a_in_a_table_takes_its_data_then_its_headers_too() {
        let mut s = filled(&[("A1", "h"), ("B1", "g"), ("A2", "1"), ("B3", "2")]);
        s.select(at("A1"), false);
        s.select(at("B3"), true);
        s.insert_table(range("A1:B3"), true).unwrap();
        s.select(at("A2"), false);
        s.select_all_in_steps();
        assert_eq!(s.selection(), range("A2:B3"));
        s.select_all_in_steps();
        assert_eq!(s.selection(), range("A1:B3"));
        s.select_all_in_steps();
        assert_eq!(s.whole_lines(), (true, true));
    }

    #[test]
    fn blocks_that_line_up_are_copied_closed_up() {
        let mut s = filled(&[
            ("A1", "1"),
            ("B1", "2"),
            ("C1", "=A1+1"),
            ("A3", "4"),
            ("C3", "5"),
        ]);
        s.select_columns(0, false);
        s.add_line(Axis::Cols, 2);
        assert_eq!(s.copy(false).as_deref(), Some("1\t2\n\t\n4\t5"));
        s.select(at("F1"), false);
        s.paste(None);
        assert_eq!(s.input(at("F1")).as_deref(), Some("1"));
        assert_eq!(s.input(at("G1")).as_deref(), Some("2"), "the result");
        assert_eq!(s.input(at("G3")).as_deref(), Some("5"));
        // Blocks that do not line up are refused, and so is a cut.
        s.select(at("A1"), false);
        s.add_area(at("B2"));
        assert_eq!(s.copy(false), None);
        assert_eq!(s.take_refusal().as_deref(), Some(ONE_AREA));
        s.select(at("A1"), false);
        s.add_area(at("A3"));
        assert_eq!(s.copy(true), None);
    }

    #[test]
    fn only_visible_cells_are_copied_after_selecting_them() {
        let mut s = filled(&[("A1", "1"), ("A2", "2"), ("A3", "3"), ("A4", "4")]);
        s.select_rows(1, false);
        s.hide_lines(Axis::Rows).unwrap();
        s.select(at("A1"), false);
        s.select(at("A4"), true);
        s.select_special(SpecialCells::VisibleOnly).unwrap();
        assert_eq!(s.copy(false).as_deref(), Some("1\n3\n4"));
    }

    #[test]
    fn ctrl_click_on_a_selected_cell_takes_it_out() {
        let mut s = state();
        s.select(at("A1"), false);
        s.select(at("A3"), true);
        s.add_area(at("A2"));
        assert_eq!(shown(&s), ["A1", "A3"]);
        s.select(at("A1"), false);
        s.add_area(at("A1"));
        assert_eq!(shown(&s), ["A1"], "never nothing");
    }

    #[test]
    fn widths_heights_and_hiding_take_every_line_selected() {
        let mut s = state();
        s.select_columns(1, false);
        s.add_line(Axis::Cols, 4);
        s.set_col_width_text("20").unwrap();
        assert_eq!(s.col_width(1), s.col_width(4));
        assert!(s.col_width(1) > s.col_width(2));
        s.undo();
        assert_eq!(s.col_width(4), s.col_width(2));
        s.select_columns(1, false);
        s.add_line(Axis::Cols, 4);
        s.hide_lines(Axis::Cols).unwrap();
        assert!(s.is_col_hidden(1) && s.is_col_hidden(4) && !s.is_col_hidden(2));
        s.undo();
        assert!(!s.is_col_hidden(1) && !s.is_col_hidden(4));
    }

    #[test]
    fn rules_and_styles_take_every_block() {
        let mut s = filled(&[("A1", "9"), ("C1", "9")]);
        s.select(at("A1"), false);
        s.add_area(at("C1"));
        let red = axcel_core::Color::rgb(0xFF0000);
        s.add_conditional_rule(
            axcel_core::Rule::CellIs {
                op: axcel_core::Comparison::Greater,
                value: "5".into(),
                second: None,
            },
            axcel_core::StylePatch {
                fill: Some(Some(red)),
                ..axcel_core::StylePatch::default()
            },
            false,
        )
        .unwrap();
        assert_eq!(s.book.conditional_rules(s.sheet()).len(), 1);
        assert!(s.style_at(at("A1")).fill.is_some() && s.style_at(at("C1")).fill.is_some());
    }

    #[test]
    fn the_corners_go_round_and_shift_backspace_leaves_the_active_cell() {
        let mut s = state();
        s.select(at("B2"), false);
        s.select(at("D5"), true);
        let mut seen = Vec::new();
        for _ in 0..4 {
            s.next_corner();
            seen.push(s.active().to_string());
        }
        assert_eq!(seen, ["D2", "D5", "B5", "B2"]);
        assert_eq!(s.selection(), range("B2:D5"));
        s.next_corner();
        s.select_active_only();
        assert_eq!(s.selection(), range("D2"));
    }

    #[test]
    fn precedents_and_dependents_are_selected() {
        let mut s = filled(&[
            ("A1", "1"),
            ("A2", "2"),
            ("C1", "5"),
            ("B1", "=SUM(A1:A2)+C1"),
            ("D1", "=B1"),
            ("E5", "=D1"),
        ]);
        s.select(at("B1"), false);
        s.select_linked(true, false).unwrap();
        assert_eq!(shown(&s), ["A1:A2", "C1"]);
        s.select(at("E5"), false);
        s.select_linked(true, true).unwrap();
        assert_eq!(shown(&s), ["A1:A2", "B1:D1"]);
        s.select(at("B1"), false);
        s.select_linked(false, false).unwrap();
        assert_eq!(shown(&s), ["D1"]);
        s.select(at("B1"), false);
        s.select_linked(false, true).unwrap();
        assert_eq!(shown(&s), ["D1", "E5"]);
        s.select(at("H1"), false);
        assert!(s.select_linked(true, false).is_err());
    }

    #[test]
    fn visible_cells_only_are_every_block_between_hidden_lines() {
        let mut s = state();
        s.select_rows(2, false);
        s.hide_lines(Axis::Rows).unwrap();
        s.select(at("A1"), false);
        s.select(at("B5"), true);
        s.select_special(SpecialCells::VisibleOnly).unwrap();
        assert_eq!(shown(&s), ["A1:B2", "A4:B5"]);
    }

    #[test]
    fn the_cell_above_is_repeated_as_a_formula_or_a_value() {
        let mut s = filled(&[("A1", "2"), ("B1", "=A1*3")]);
        s.select(at("B2"), false);
        s.copy_from_above(false);
        s.confirm(true);
        assert_eq!(s.input(at("B2")).as_deref(), Some("=A1*3"), "as it stands");
        s.copy_from_above(true);
        s.confirm(true);
        assert_eq!(s.input(at("B3")).as_deref(), Some("6"));
    }

    #[test]
    fn the_columns_entries_are_listed_once_and_in_order() {
        let s = {
            let mut s = filled(&[
                ("A1", "pear"),
                ("A2", "Apple"),
                ("A3", "4"),
                ("A4", "pear"),
                ("A6", "fig"),
                ("A8", "far"),
            ]);
            s.select(at("A5"), false);
            s
        };
        assert_eq!(s.column_entries(), ["Apple", "fig", "pear"]);
    }

    #[test]
    fn deleting_and_hiding_lines_takes_every_block() {
        let mut s = filled(&[
            ("A1", "1"),
            ("A2", "2"),
            ("A3", "3"),
            ("A4", "4"),
            ("A5", "5"),
        ]);
        s.select_rows(1, false);
        s.add_line(Axis::Rows, 3);
        s.delete_lines(Axis::Rows).unwrap();
        let left: Vec<_> = (1..=3)
            .map(|r| s.input(at(&format!("A{r}"))).unwrap().into_owned())
            .collect();
        assert_eq!(left, ["1", "3", "5"]);
        s.undo();
        assert_eq!(s.input(at("A4")).as_deref(), Some("4"));
        s.select_rows(1, false);
        s.add_line(Axis::Rows, 3);
        s.insert_lines(Axis::Rows).unwrap();
        let moved = |cell: &str| s.input(at(cell)).map(|i| i.into_owned());
        assert_eq!(
            (moved("A2"), moved("A3"), moved("A5")),
            (None, Some("2".into()), None)
        );
        assert_eq!(moved("A6").as_deref(), Some("4"));
    }
}
