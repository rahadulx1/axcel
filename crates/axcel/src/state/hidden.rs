//! Hiding and showing rows and columns: the commands, each one undoable
//! step, and what the view asks to skip hidden lines. Rows are also
//! hidden by filters (`data.rs`) and either kind by dragging a line shut.

use std::fmt;

use axcel_core::Axis;

use super::{GridState, SizeStep};

/// Why rows or columns could not be hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HideError(Axis);

impl fmt::Display for HideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Axis::Rows => f.write_str("Can't hide every row on the sheet"),
            Axis::Cols => f.write_str("Can't hide every column on the sheet"),
        }
    }
}

impl std::error::Error for HideError {}

impl GridState {
    pub fn is_row_hidden(&self, row: u32) -> bool {
        self.book.is_row_hidden(self.sheet, row)
    }

    pub fn is_col_hidden(&self, col: u32) -> bool {
        self.book.is_col_hidden(self.sheet, col)
    }

    /// The space a column takes on screen: its width, or none when hidden.
    pub fn shown_col_width(&self, col: u32) -> f32 {
        if self.is_col_hidden(col) {
            0.
        } else {
            self.col_width(col)
        }
    }

    /// Whether the line before or after `line` along `axis` is hidden,
    /// for marking the gap in the headers.
    pub fn hidden_beside(&self, axis: Axis, line: u32) -> (bool, bool) {
        let hidden = |l: u32| self.book.is_line_hidden(self.sheet, axis, l);
        (
            line > 0 && hidden(line - 1),
            line + 1 < axis.size() && hidden(line + 1),
        )
    }

    /// The line drawn just before `line` along `axis`, whose far edge is
    /// `line`'s near one: the visible line before it, or at the first
    /// scrolling line the last frozen one; `None` at the start of the
    /// headers. A press on that edge resizes it.
    pub fn drawn_before(&self, axis: Axis, line: u32) -> Option<u32> {
        let frozen = self.frozen();
        let (origin, frozen) = match axis {
            Axis::Rows => (self.origin.row, frozen.rows),
            Axis::Cols => (self.origin.col, frozen.cols),
        };
        let visible = |l: u32| !self.book.is_line_hidden(self.sheet, axis, l);
        let back = |from: u32, floor: u32| {
            let before = self.book.step_visible(self.sheet, axis, from, -1);
            (before < from && before >= floor && visible(before)).then_some(before)
        };
        if line < frozen {
            back(line, 0)
        } else {
            let scrolling = (line > origin).then(|| back(line, origin)).flatten();
            scrolling.or_else(|| (frozen > 0).then(|| back(frozen, 0)).flatten())
        }
    }

    /// The scrolling columns drawn from the origin rightwards, hidden
    /// ones skipped: as many as fill `width` pixels, the last one partly,
    /// fewer at the end of the sheet.
    pub fn cols_on_screen(&self, width: f32) -> Vec<u32> {
        let mut cols = Vec::new();
        let mut filled = 0.;
        // The first column may have been hidden since the view last moved.
        let mut col = self.book.step_visible_cols(self.sheet, self.origin.col, 0);
        while filled < width {
            cols.push(col);
            filled += self.col_width(col);
            let next = self.book.step_visible_cols(self.sheet, col, 1);
            if next == col {
                break;
            }
            col = next;
        }
        cols
    }

    /// Hides the rows or columns the selection spans, as one undoable
    /// step, and moves the selection on to the next visible line (or back
    /// to the one before). A sheet keeps at least one visible line on
    /// each axis.
    pub fn hide_lines(&mut self, axis: Axis) -> Result<(), HideError> {
        if !self.commit() {
            return Ok(());
        }
        let runs = self.line_runs(axis);
        let count: u32 = runs.iter().map(|r| r.end() - r.start() + 1).sum();
        let last = runs.iter().map(|r| *r.end()).max().unwrap_or(0);
        let size = axis.size();
        let hidden_inside: u32 = runs
            .iter()
            .map(|r| {
                self.book
                    .hidden_lines_in(self.sheet, axis, *r.start()..r.end() + 1)
            })
            .sum();
        let hidden_total = self.book.hidden_lines_in(self.sheet, axis, 0..size);
        if size - count - (hidden_total - hidden_inside) == 0 {
            return Err(HideError(axis));
        }
        let changed: Vec<(u32, bool)> = runs
            .iter()
            .cloned()
            .flatten()
            .filter(|line| !self.book.is_line_hidden(self.sheet, axis, *line))
            .map(|line| (line, false))
            .collect();
        if changed.is_empty() {
            return Ok(());
        }
        let view = self.view();
        self.did(super::repeat::Repeat::HideLines(axis));
        // Groups keep their collapsed marks in step with what is hidden.
        let grouped = self.book.outline_depth(self.sheet, axis) > 0;
        if grouped {
            if runs.len() > 1 {
                self.refuse(super::ONE_AREA);
                return Ok(());
            }
            self.hide_grouped_lines(axis, runs[0].clone(), true, view);
        } else {
            for (line, _) in &changed {
                self.book.set_line_hidden(self.sheet, axis, *line, true);
            }
            self.revision += 1;
        }
        let to = self.book.step_visible(self.sheet, axis, last, 0);
        let (whole_cols, whole_rows) = self.whole_lines();
        match axis {
            Axis::Rows if whole_rows => self.select_rows(to, false),
            Axis::Cols if whole_cols => self.select_columns(to, false),
            _ => self.select(axis.with(self.active, to), false),
        }
        self.origin = self.clamp_origin(self.origin);
        if !grouped {
            self.record_size_from(SizeStep::Hidden(axis, changed), view);
        }
        Ok(())
    }

    /// Shows the hidden rows or columns the selection spans, as one
    /// undoable step.
    pub fn unhide_lines(&mut self, axis: Axis) {
        if !self.commit() {
            return;
        }
        let runs = self.line_runs(axis);
        let changed: Vec<(u32, bool)> = self
            .book
            .hidden_lines(self.sheet, axis)
            .filter(|line| runs.iter().any(|run| run.contains(line)))
            .map(|line| (line, true))
            .collect();
        if changed.is_empty() {
            return;
        }
        let grouped = self.book.outline_depth(self.sheet, axis) > 0;
        if grouped {
            if runs.len() > 1 {
                self.refuse(super::ONE_AREA);
                return;
            }
            let view = self.view();
            self.hide_grouped_lines(axis, runs[0].clone(), false, view);
        } else {
            for (line, _) in &changed {
                self.book.set_line_hidden(self.sheet, axis, *line, false);
            }
            self.revision += 1;
        }
        // Lines shown again just before the view scroll into it.
        self.did(super::repeat::Repeat::UnhideLines(axis));
        let first = changed[0].0;
        if first < axis.of(self.origin) {
            self.origin = axis.with(self.origin, first);
        }
        self.origin = self.clamp_origin(self.origin);
        if !grouped {
            self.record_size(SizeStep::Hidden(axis, changed));
        }
    }

    /// Puts lines back as they were hidden or shown, returning what puts
    /// them back again.
    pub(super) fn revert_hidden(
        &mut self,
        axis: Axis,
        lines: Vec<(u32, bool)>,
        sheet: axcel_core::SheetId,
    ) -> SizeStep {
        let now = lines
            .into_iter()
            .map(|(line, before)| {
                let now = self.book.is_line_hidden(sheet, axis, line);
                self.book.set_line_hidden(sheet, axis, line, before);
                (line, now)
            })
            .collect();
        SizeStep::Hidden(axis, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::state;
    use crate::state::{DEFAULT_ROW_H, MIN_COL_WIDTH, MIN_ROW_H};
    use axcel_core::{Book, CellRef, Direction, MAX_COLS, MAX_ROWS};

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    #[test]
    fn the_line_drawn_before_skips_hidden_and_scrolled_off_lines() {
        let mut s = state();
        let sheet = s.sheet();
        assert_eq!(s.drawn_before(Axis::Cols, 0), None);
        assert_eq!(s.drawn_before(Axis::Cols, 3), Some(2));
        s.book.set_col_hidden(sheet, 2, true);
        assert_eq!(s.drawn_before(Axis::Cols, 3), Some(1), "C is hidden");
        // Frozen A and B, scrolled to G: what is drawn before G is B,
        // and before H, G.
        s.book
            .set_frozen(sheet, axcel_core::Frozen { rows: 1, cols: 2 });
        s.scroll_by(0, 5);
        assert_eq!(s.origin().col, 6);
        assert_eq!(s.drawn_before(Axis::Cols, 6), Some(1));
        assert_eq!(s.drawn_before(Axis::Cols, 7), Some(6));
        assert_eq!(s.drawn_before(Axis::Cols, 1), Some(0));
        assert_eq!(
            s.drawn_before(Axis::Rows, 1),
            Some(0),
            "under the frozen row"
        );
        s.scroll_by(3, 0);
        assert_eq!(s.drawn_before(Axis::Rows, s.origin().row), Some(0));
    }

    #[test]
    fn hidden_columns_take_no_space_and_are_skipped() {
        let mut s = state(); // 5 default columns of 96px
        let w = s.default_col_width();
        s.set_cell(at("B1"), "b").unwrap();
        s.select(at("B1"), false);
        s.hide_lines(Axis::Cols).unwrap();
        assert!(s.is_col_hidden(1));
        assert_eq!(s.active(), at("C1"), "the selection moves on");
        assert_eq!(s.shown_col_width(1), 0.);
        assert_eq!(s.col_width(1), w, "the width is kept");
        assert_eq!(s.col_offset(2), w);
        assert_eq!(s.col_span(0, 3), 2. * w);
        assert_eq!(s.visible_cols(), 5);
        assert_eq!(s.cols_on_screen(5. * w), [0, 2, 3, 4, 5]);
        assert_eq!(s.hidden_beside(Axis::Cols, 0), (false, true));
        assert_eq!(s.hidden_beside(Axis::Cols, 2), (true, false));

        s.select(at("A1"), false);
        s.arrow(Direction::Right, false);
        assert_eq!(s.active(), at("C1"), "B is skipped");
        s.tab(false);
        assert_eq!(s.active(), at("A1"));
        s.arrow(Direction::Right, true);
        assert_eq!(s.selection().to_string(), "A1:C1");
        s.select(at("C1"), false);
        s.jump(Direction::Left, false);
        assert_eq!(s.active(), at("A1"), "the jump lands on B, which is hidden");
        s.jump(Direction::Right, false);
        assert_eq!(s.active(), at("C1"));

        // The whole hide is one undo step that brings the selection back.
        s.undo();
        assert!(!s.is_col_hidden(1));
        assert_eq!(s.active(), at("B1"));
        s.redo();
        assert!(s.is_col_hidden(1));
        assert_eq!(s.cols_on_screen(5. * w), [0, 2, 3, 4, 5]);

        // Unhiding takes the hidden columns inside the selection.
        s.select(at("A1"), false);
        s.unhide_lines(Axis::Cols);
        assert!(s.is_col_hidden(1), "a selection beside it does nothing");
        s.select(at("C1"), true);
        s.unhide_lines(Axis::Cols);
        assert!(!s.is_col_hidden(1));
        s.undo();
        assert!(s.is_col_hidden(1));
    }

    #[test]
    fn whole_lines_hide_and_the_sheet_keeps_a_visible_one() {
        let mut s = state();
        s.select_columns(0, false);
        s.select_columns(2, true);
        s.hide_lines(Axis::Cols).unwrap();
        assert_eq!(s.book.hidden_cols(s.sheet()).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(
            s.selection().start.col,
            3,
            "whole columns select the next one"
        );
        assert_eq!(s.whole_lines(), (true, false));
        assert_eq!(s.origin().col, 3, "the view starts at a visible column");
        s.select_all();
        assert_eq!(s.hide_lines(Axis::Cols), Err(HideError(Axis::Cols)));
        assert_eq!(s.hide_lines(Axis::Rows), Err(HideError(Axis::Rows)));
        s.unhide_lines(Axis::Cols);
        assert_eq!(s.book.hidden_cols(s.sheet()).count(), 0);
        assert_eq!(s.origin().col, 0);

        // Rows: a cell selection hides its rows and lands below them.
        s.select(at("B2"), false);
        s.select(at("B3"), true);
        s.hide_lines(Axis::Rows).unwrap();
        assert!(s.is_row_hidden(1) && s.is_row_hidden(2));
        assert_eq!(s.active(), at("B4"));
        assert_eq!(s.row_offset(3), DEFAULT_ROW_H);
        s.select_rows(0, false);
        s.select_rows(4, true);
        s.unhide_lines(Axis::Rows);
        assert!(!s.is_row_hidden(1) && !s.is_row_hidden(2));
        // The last row, hidden, hides the ones that fit.
        s.select_rows(1, false);
        s.select_rows(MAX_ROWS - 1, true);
        s.hide_lines(Axis::Rows).unwrap();
        assert_eq!(s.active(), at("A1"), "back to the only visible row");
        assert_eq!(s.visible_rows(), 1);
        s.undo();
        assert_eq!(s.book.hidden_rows(s.sheet()).count(), 0);
        let _ = MAX_COLS;
    }

    #[test]
    fn dragging_a_line_shut_hides_it_and_keeps_its_size() {
        let mut s = state();
        let w = s.default_col_width();
        s.set_col_width(1, 150.);
        s.record_col_resize(1, None);
        // A drag that ends below the minimum width hides the column.
        let before = s.col_width_setting(1);
        s.set_col_width(1, 40.);
        s.set_col_width(1, MIN_COL_WIDTH - 1.);
        assert!(s.is_col_hidden(1));
        assert_eq!(s.col_offset(2), w);
        s.set_col_width(1, 60.);
        assert!(!s.is_col_hidden(1), "dragging back out shows it again");
        s.set_col_width(1, 0.);
        s.record_col_resize(1, before);
        assert!(s.is_col_hidden(1));
        assert_eq!(s.col_width(1), 150., "hidden with the width it had");
        s.undo();
        assert!(!s.is_col_hidden(1));
        assert_eq!(s.col_width(1), 150.);
        s.undo();
        assert_eq!(s.col_width(1), w);

        let before = s.row_height_setting(2);
        s.set_row_height(2, MIN_ROW_H - 1.);
        assert!(s.is_row_hidden(2));
        s.record_row_resize(2, before);
        assert_eq!(s.row_offset(3), 2. * DEFAULT_ROW_H);
        s.undo();
        assert!(!s.is_row_hidden(2));
    }

    /// Regions in A, prices in B and a formula in C, filtered to North:
    /// rows 3 and 5 are hidden.
    fn filtered() -> GridState {
        let mut s = GridState::new(Book::new());
        let rows = [
            ("Region", "Price", "Double"),
            ("North", "1", "=B2*2"),
            ("South", "2", "=B3*2"),
            ("North", "3", "=B4*2"),
            ("South", "4", "=B5*2"),
            ("North", "5", "=B6*2"),
        ];
        for (i, (a, b, c)) in rows.into_iter().enumerate() {
            for (col, input) in [a, b, c].into_iter().enumerate() {
                let to = CellRef::new(i as u32, col as u32);
                s.set_cell(to, input).unwrap();
            }
        }
        s.select(at("A1"), false);
        s.toggle_filter().unwrap();
        let only = axcel_core::ColumnFilter::values(vec!["North".into()], false);
        s.set_column_filter(0, Some(only));
        assert!(s.is_row_hidden(2) && s.is_row_hidden(4));
        s
    }

    fn pick(s: &mut GridState, from: &str, to: &str) {
        s.select(at(from), false);
        s.select(at(to), true);
    }

    fn column(s: &GridState, col: &str, rows: std::ops::RangeInclusive<u32>) -> Vec<String> {
        rows.map(|r| s.input(at(&format!("{col}{r}"))).unwrap_or_default().into())
            .collect()
    }

    #[test]
    fn a_copy_leaves_out_what_a_filter_hides() {
        let mut s = filtered();
        pick(&mut s, "A1", "C6");
        let text = s.copy(false).unwrap();
        assert_eq!(
            text.trim_end(),
            "Region\tPrice\tDouble\nNorth\t1\t2\nNorth\t3\t6\nNorth\t5\t10"
        );
        assert_eq!(s.clip_range().unwrap().to_string(), "A1:C6");
        s.select(at("E10"), false);
        s.paste(Some(&text));
        assert_eq!(
            column(&s, "E", 10..=14),
            ["Region", "North", "North", "North", ""]
        );
        assert_eq!(column(&s, "G", 10..=14), ["Double", "2", "6", "10", ""]);
        s.undo();
        assert_eq!(column(&s, "E", 10..=11), ["", ""]);
    }

    #[test]
    fn clearing_and_filling_leave_what_a_filter_hides() {
        let mut s = filtered();
        pick(&mut s, "B2", "B6");
        s.delete();
        assert_eq!(column(&s, "B", 2..=6), ["", "2", "", "4", ""]);
        s.undo();
        s.clear_all();
        assert_eq!(column(&s, "B", 2..=6), ["", "2", "", "4", ""]);
        s.undo();
        assert_eq!(column(&s, "B", 2..=6), ["1", "2", "3", "4", "5"]);
        s.fill_down();
        assert_eq!(column(&s, "B", 2..=6), ["1", "2", "1", "4", "1"]);
        s.undo();
        pick(&mut s, "B2", "B6");
        s.type_text("9");
        s.confirm_all();
        assert_eq!(column(&s, "B", 2..=6), ["9", "2", "9", "4", "9"]);
    }

    #[test]
    fn formatting_leaves_what_a_filter_hides() {
        let mut s = filtered();
        pick(&mut s, "B2", "B6");
        s.set_number_format(axcel_core::NumberFormat::new("0.00"));
        s.set_style(axcel_core::StylePatch {
            bold: Some(true),
            ..Default::default()
        });
        let of = |s: &GridState, cell: &str| {
            let bold = s.book.style_at(s.sheet, at(cell)).bold;
            (bold, s.book.applied_format(s.sheet, at(cell)).is_some())
        };
        assert_eq!(of(&s, "B4"), (true, true));
        assert_eq!(of(&s, "B3"), (false, false));
        s.undo();
        s.undo();
        assert_eq!(of(&s, "B4"), (false, false));
    }

    #[test]
    fn deleting_rows_leaves_what_a_filter_hides() {
        let mut s = filtered();
        pick(&mut s, "A2", "A6");
        s.delete_lines(Axis::Rows).unwrap();
        assert_eq!(column(&s, "B", 1..=4), ["Price", "2", "4", ""]);
        assert_eq!(column(&s, "C", 2..=3), ["=B2*2", "=B3*2"]);
        s.undo();
        assert_eq!(column(&s, "B", 2..=6), ["1", "2", "3", "4", "5"]);
        assert_eq!(
            column(&s, "C", 2..=6),
            ["=B2*2", "=B3*2", "=B4*2", "=B5*2", "=B6*2"]
        );
        assert!(s.is_row_hidden(2) && s.is_row_hidden(4));
        s.redo();
        assert_eq!(column(&s, "B", 1..=4), ["Price", "2", "4", ""]);
        s.undo();
        assert_eq!(column(&s, "B", 2..=6), ["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn rows_hidden_by_hand_are_copied() {
        let mut s = GridState::new(Book::new());
        for (cell, input) in [("A1", "1"), ("A2", "2"), ("A3", "3")] {
            s.set_cell(at(cell), input).unwrap();
        }
        s.book.set_row_hidden(s.sheet, 1, true);
        pick(&mut s, "A1", "A3");
        assert_eq!(s.copy(false).unwrap().trim_end(), "1\n2\n3");
    }
}
