//! The Row Height and Column Width dialogs (Format > Row > Height…,
//! Format > Column > Width…): one number, in points or in characters of
//! the default font, filled in when every selected line has the same
//! size, as in Excel. The grid does the work (`state/sizes.rs`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

use axcel_core::{Axis, Book, CellRange, CellRef, CellStyle, SheetId, TextBuffer};
use gpui::{Context, Div, FocusHandle, Window, actions, div, prelude::*, px};

use super::dialog_field::error_line;
use super::text_input::TextTarget;
use super::{Cancel, Confirm, Workbook, dialog, sheet_look, styling};
use crate::state::{GridState, format_size};

actions!(
    axcel,
    [
        RowHeightDialog,
        ColumnWidthDialog,
        AutoFitRowHeight,
        AutoFitColumnWidth
    ]
);

/// How many of a column's values are measured exactly: those longest by
/// the sum of their characters.
const MEASURED: usize = 24;

/// Excel's dialog is 200 wide with its frame, its field 73.
const DIALOG_W: f32 = 200.;
const FIELD_W: f32 = 73.;
const DIALOG_CONTEXT: &str = "SizeDialog";

/// The rows one thread measures at a time.
const ROWS_EACH: u32 = 4096;

/// `rows` in blocks of [`ROWS_EACH`].
fn blocks(rows: Range<u32>) -> Vec<Range<u32>> {
    rows.clone()
        .step_by(ROWS_EACH as usize)
        .map(|row| row..rows.end.min(row.saturating_add(ROWS_EACH)))
        .collect()
}

/// How wide each character is in each font.
type Advances = HashMap<CellStyle, HashMap<char, f32>>;

/// A column's longest values: how wide each is by its characters, its
/// text and font, and the room it needs beside the text.
type Longest = Vec<(f32, String, CellStyle, f32)>;

fn keep_longest(longest: &mut Longest) {
    longest.sort_by(|a, b| b.0.total_cmp(&a.0));
    longest.truncate(MEASURED);
}

/// What measuring reads of a sheet, on any thread.
struct Cells<'a> {
    book: &'a Book,
    sheet: SheetId,
    formulas: bool,
    zoom: f32,
    /// The filters' ranges.
    headings: Vec<CellRange>,
}

impl Cells<'_> {
    /// How a cell in no table looks, on a sheet without conditional
    /// formats. What those add is worked out, and remembered, by the
    /// window's own thread (`GridState::style_at`).
    fn style(&self, at: CellRef) -> Option<CellStyle> {
        if self.book.table_at(self.sheet, at).is_some() {
            return None;
        }
        let mut style = self.book.style_at(self.sheet, at);
        if let Some(look) = self.book.pivot_look(self.sheet, at) {
            axcel_core::under_pivot_look(&mut style, &look);
        }
        Some(style)
    }
}

/// What going through some rows gives: the longest values by column, or
/// the characters that have to be measured before it can.
type Measured = Result<BTreeMap<u32, Longest>, HashSet<(CellStyle, char)>>;

/// Goes through blocks of rows of `range` on several threads. Gives the
/// longest values found, the blocks to go through again, and the
/// characters to measure first.
#[allow(clippy::type_complexity)]
fn measure_rows(
    cells: &Cells<'_>,
    range: CellRange,
    blocks: &[Range<u32>],
    advances: &Advances,
) -> (
    Vec<(u32, Longest)>,
    Vec<Range<u32>>,
    HashSet<(CellStyle, char)>,
) {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut out: Vec<(usize, Measured)> = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(rows) = blocks.get(i) else {
                return out;
            };
            out.push((
                i,
                measure_block(cells, range, rows, advances, &|at| cells.style(at)),
            ));
        }
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get().min(8))
        .min(blocks.len());
    let results = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(work)).collect();
        let mut results = work();
        for other in others {
            match other.join() {
                Ok(done) => results.extend(done),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        results
    });
    let (mut done, mut again, mut unknown) = (Vec::new(), Vec::new(), HashSet::new());
    for (i, result) in results {
        match result {
            Ok(columns) => done.extend(columns),
            Err(missing) => {
                again.push(blocks[i].clone());
                unknown.extend(missing);
            }
        }
    }
    (done, again, unknown)
}

/// `style` gives how a cell looks, or `None` for one to leave out.
fn measure_block(
    cells: &Cells<'_>,
    range: CellRange,
    rows: &Range<u32>,
    advances: &Advances,
    style: &dyn Fn(CellRef) -> Option<CellStyle>,
) -> Measured {
    let block = CellRange::new(
        CellRef::new(rows.start, range.start.col),
        CellRef::new(rows.end - 1, range.end.col),
    );
    let Cells { book, sheet, .. } = *cells;
    let mut columns: BTreeMap<u32, Longest> = BTreeMap::new();
    let mut missing = HashSet::new();
    let none = HashMap::new();
    for (at, _) in book.values_in(sheet, block) {
        let Some(style) = style(at) else {
            continue;
        };
        if style.wraps() || book.merge_at(sheet, at).is_some() {
            continue;
        }
        let text = if cells.formulas {
            book.edit_text(sheet, at).map(|i| i.into_owned())
        } else {
            book.display(sheet, at)
        };
        let Some(text) = text else {
            continue;
        };
        let button = cells
            .headings
            .iter()
            .any(|r| r.start.row == at.row && r.contains_col(at.col));
        let mut room = styling::indent_px(&style);
        if button {
            room += sheet_look::DROPDOWN * cells.zoom;
        }
        let font = CellStyle {
            font_family: style.font_family,
            font_size: style.font_size,
            bold: style.bold,
            italic: style.italic,
            ..CellStyle::default()
        };
        let known = advances.get(&font).unwrap_or(&none);
        let mut wide = 0f32;
        for line in text.split('\n') {
            let mut width = 0.;
            for c in line.chars() {
                match known.get(&c) {
                    Some(w) => width += w,
                    None => {
                        missing.insert((font, c));
                    }
                }
            }
            wide = wide.max(width);
        }
        if !missing.is_empty() {
            continue;
        }
        let longest = columns.entry(at.col).or_default();
        longest.push((wide + room, text, font, room));
        if longest.len() >= 16 * MEASURED {
            keep_longest(longest);
        }
    }
    if missing.is_empty() {
        Ok(columns)
    } else {
        Err(missing)
    }
}

/// Columns being fitted to what a range holds of them: what is still to
/// be gone through, and what was found so far.
struct Fitting {
    range: CellRange,
    advances: Advances,
    columns: BTreeMap<u32, Longest>,
    /// Cells whose look the grid state works out, a block at a time: those
    /// in tables, or all of them on a sheet with conditional formats.
    own: Vec<(CellRange, Range<u32>)>,
    /// Rows whose other cells several threads go through: at first a few,
    /// for the fonts and most of the characters there are.
    first: Vec<Range<u32>>,
    rest: Vec<Range<u32>>,
}

impl Fitting {
    fn new(state: &GridState, range: CellRange) -> Self {
        let conditional = !state.conditional_rules().is_empty();
        let own: Vec<CellRange> = if conditional {
            vec![range]
        } else {
            state
                .book
                .tables_on(state.sheet())
                .filter_map(|t| t.range.intersection(&range))
                .collect()
        };
        let own = own
            .into_iter()
            .flat_map(|part| {
                blocks(part.start.row..part.end.row.saturating_add(1))
                    .into_iter()
                    .map(move |rows| (part, rows))
            })
            .collect();
        let end = range.end.row.saturating_add(1);
        let few = end.min(range.start.row + 64);
        let (first, rest) = if conditional {
            (Vec::new(), Vec::new())
        } else {
            (blocks(range.start.row..few), blocks(few..end))
        };
        Self {
            range,
            advances: Advances::new(),
            columns: BTreeMap::new(),
            own,
            first,
            rest,
        }
    }

    fn is_done(&self) -> bool {
        self.own.is_empty() && self.first.is_empty() && self.rest.is_empty()
    }

    fn keep(&mut self, done: impl IntoIterator<Item = (u32, Longest)>) {
        for (col, longest) in done {
            let all = self.columns.entry(col).or_default();
            all.extend(longest);
            keep_longest(all);
        }
    }

    /// Goes through what is left once. What holds characters not measured
    /// yet, which it returns, stays for the next pass.
    fn pass(&mut self, state: &GridState) -> HashSet<(CellStyle, char)> {
        let cells = Cells {
            book: &state.book,
            sheet: state.sheet(),
            formulas: state.show_formulas(),
            zoom: state.zoom(),
            headings: state
                .filters_on_sheet()
                .iter()
                .map(|(_, f)| f.range)
                .collect(),
        };
        let mut unknown = HashSet::new();
        let look = |at| Some(state.style_at(at));
        for (part, rows) in std::mem::take(&mut self.own) {
            match measure_block(&cells, part, &rows, &self.advances, &look) {
                Ok(done) => self.keep(done),
                Err(missing) => {
                    unknown.extend(missing);
                    self.own.push((part, rows));
                }
            }
        }
        let few = !self.first.is_empty();
        let todo = std::mem::take(if few { &mut self.first } else { &mut self.rest });
        let (done, again, missing) = measure_rows(&cells, self.range, &todo, &self.advances);
        self.keep(done);
        unknown.extend(missing);
        *(if few { &mut self.first } else { &mut self.rest }) = again;
        unknown
    }

    fn measure(&mut self, unknown: HashSet<(CellStyle, char)>, window: &Window) {
        for (font, c) in unknown {
            let mut buffer = [0; 4];
            let width = styling::styled_text_width(window, c.encode_utf8(&mut buffer), &font);
            self.advances.entry(font).or_default().insert(c, width);
        }
    }

    /// The columns' widths, once done.
    fn widths(self, window: &Window) -> BTreeMap<u32, f32> {
        self.columns
            .into_iter()
            .map(|(col, longest)| {
                let width = longest
                    .iter()
                    .map(|(_, text, font, room)| {
                        styling::styled_text_width(window, text, font).ceil() + room
                    })
                    .fold(0., f32::max);
                (col, width + crate::state::CELL_CHROME + 1.)
            })
            .collect()
    }
}

pub(super) struct SizeDialog {
    axis: Axis,
    text: TextBuffer,
    error: Option<String>,
}

pub(super) struct SizeUi {
    pub(super) dialog: Option<SizeDialog>,
    pub(super) focus: FocusHandle,
}

impl SizeUi {
    pub(super) fn new(cx: &gpui::App) -> Self {
        Self {
            dialog: None,
            focus: cx.focus_handle(),
        }
    }

    pub(super) fn buffer(&mut self) -> Option<&mut TextBuffer> {
        self.dialog.as_mut().map(|d| &mut d.text)
    }

    pub(super) fn buffer_ref(&self) -> Option<&TextBuffer> {
        self.dialog.as_ref().map(|d| &d.text)
    }
}

impl Workbook {
    pub(super) fn size_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &RowHeightDialog, window, cx| {
            this.open_size_dialog(Axis::Rows, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ColumnWidthDialog, window, cx| {
            this.open_size_dialog(Axis::Cols, window, cx);
        }))
        .on_action(cx.listener(|this, _: &AutoFitRowHeight, window, cx| {
            this.auto_fit_rows(window, cx);
        }))
        .on_action(cx.listener(|this, _: &AutoFitColumnWidth, window, cx| {
            this.auto_fit_columns(window, cx);
        }))
    }

    /// Fits each selected column to what the selection holds of it, as
    /// Excel's AutoFit does; a column with nothing keeps its width.
    pub(super) fn auto_fit_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_modal() || !self.state.commit() || !self.state.may_resize(Axis::Cols) {
            self.apply(cx, |_| {});
            return;
        }
        let (cols, range) = self.state.columns_to_fit();
        let fitting = Fitting::new(&self.state, range);
        self.go_on_fitting(cols, fitting, window, cx);
    }

    /// Fits the selected rows to their contents.
    pub(super) fn auto_fit_rows(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.is_modal() || !self.state.commit() || !self.state.may_resize(Axis::Rows) {
            self.apply(cx, |_| {});
            return;
        }
        let heights: Vec<(u32, Option<f32>)> = self
            .state
            .selected_rows_with_heights()
            .into_iter()
            .map(|row| (row, self.fitted_height(row, window)))
            .collect();
        self.update(cx, |s| s.fit_selected_row_heights(&heights));
    }

    /// The width each column of `range` needs to show what the range holds
    /// of it, in pixels; columns with nothing to measure are left out.
    /// Wrapped and merged cells do not count, as in Excel, and a heading
    /// has room for its filter's button beside it.
    ///
    /// Every value is measured by its characters' widths, each looked up
    /// once, and only the longest are shaped, so that a column of a
    /// million rows is fitted without shaping a million lines.
    pub(super) fn fitted_widths(&self, range: CellRange, window: &Window) -> BTreeMap<u32, f32> {
        let mut fitting = Fitting::new(&self.state, range);
        while !fitting.is_done() {
            let unknown = fitting.pass(&self.state);
            fitting.measure(unknown, window);
        }
        fitting.widths(window)
    }

    /// Goes on fitting `cols`, a pass at a time in the background: only
    /// the window's thread can measure the characters each finds.
    fn go_on_fitting(
        &mut self,
        cols: Vec<u32>,
        mut fitting: Fitting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if fitting.is_done() {
            let widths = fitting.widths(window);
            let widths: Vec<(u32, f32)> = cols
                .into_iter()
                .filter_map(|col| Some((col, *widths.get(&col)?)))
                .collect();
            self.apply(cx, |s| s.fit_col_widths(&widths));
            return;
        }
        let pass = move |s: &mut GridState| {
            let unknown = fitting.pass(s);
            (fitting, unknown)
        };
        self.work(
            "Fitting the columns",
            window,
            cx,
            pass,
            |this, (mut fitting, unknown), window, cx| {
                fitting.measure(unknown, window);
                this.go_on_fitting(cols, fitting, window, cx);
            },
        );
    }

    fn open_size_dialog(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_modal() || !self.state.commit() {
            cx.notify();
            return;
        }
        let size = match axis {
            Axis::Rows => self.state.selection_row_points(),
            Axis::Cols => self.state.selection_col_chars(),
        };
        let mut text = TextBuffer::new(size.map(format_size).unwrap_or_default());
        text.select_all();
        self.size_ui.dialog = Some(SizeDialog {
            axis,
            text,
            error: None,
        });
        window.focus(&self.size_ui.focus, cx);
        cx.notify();
    }

    fn close_size_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.size_ui.dialog = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn confirm_size_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.size_ui.dialog.as_ref() else {
            return;
        };
        let (axis, text) = (d.axis, d.text.text().to_owned());
        let mut result = Ok(());
        self.apply(cx, |s| {
            result = match axis {
                Axis::Rows => s.set_row_height_text(&text),
                Axis::Cols => s.set_col_width_text(&text),
            }
        });
        match result {
            Ok(()) => self.close_size_dialog(window, cx),
            Err(e) => {
                if let Some(d) = &mut self.size_ui.dialog {
                    d.error = Some(e.to_string());
                    d.text.select_all();
                }
                cx.notify();
            }
        }
    }

    pub(super) fn render_size_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let d = self.size_ui.dialog.as_ref()?;
        let (title, label, name) = match d.axis {
            Axis::Rows => ("Row Height", "&Row height", "Row height"),
            Axis::Cols => ("Column Width", "&Column width", "Column width"),
        };
        // Excel's: the label at the left, a field 73 wide at the right
        // of the same row, and the two buttons under them.
        let label = dialog::label(label);
        let field = self
            .dialog_field(
                TextTarget::Size,
                name,
                d.text.text(),
                true,
                false,
                window,
                cx,
                |_, _, _| {},
            )
            .w(px(FIELD_W));
        let panel = dialog::panel(title, DIALOG_W, self.bar_height() + 24., window, cx)
            .key_context(DIALOG_CONTEXT)
            .track_focus(&self.size_ui.focus)
            .child(
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label)
                    .child(field),
            )
            .children(error_line(d.error.as_deref()))
            .child(dialog::buttons([
                dialog::default_button("OK", cx, Self::confirm_size_dialog),
                dialog::button("Cancel", cx, Self::close_size_dialog),
            ]))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.confirm_size_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                this.close_size_dialog(window, cx);
            }));
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(dialog::modal_backdrop(cx))
                .child(self.text_keys(panel, TextTarget::Size, cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::Book;
    use gpui::TestAppContext;
    use gpui::accesskit::Role;

    use super::*;
    use crate::workbook::a11y_shell::seen;
    use crate::workbook::key_bindings;

    #[gpui::test]
    fn the_field_is_named_and_keyed_as_excels(cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(Book::new(), None, None, cx));
        vcx.update(|window, cx| {
            let focus = wb.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        vcx.dispatch_action(ColumnWidthDialog);
        vcx.run_until_parked();
        let frame = seen::last_frame();
        assert!(
            frame
                .iter()
                .any(|a| a.role == Role::Dialog && a.label == "Column Width")
        );
        let field = frame
            .iter()
            .find(|a| a.role == Role::TextInput && a.label == "Column width")
            .unwrap();
        assert_eq!(field.shortcut.as_deref(), Some("Alt+C"));
        assert!(field.current);
        // What is typed takes the selected width's place, and Enter sets it.
        vcx.simulate_input("12");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        let (before, after) = wb.update(vcx, |wb, cx| {
            assert!(wb.size_ui.dialog.is_none());
            let after = wb.state.col_width(0);
            wb.apply(cx, |s| {
                s.undo();
            });
            (wb.state.col_width(0), after)
        });
        assert_ne!(before, after);
    }

    /// A book with columns A to C of differing lengths, D empty.
    fn uneven(
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::Entity<Workbook>, &mut gpui::VisualTestContext) {
        let mut book = axcel_core::Book::new();
        let sheet = book.first_sheet();
        for (at, input) in [
            ("A1", "Salesperson, first and last name"),
            ("B1", "x"),
            ("B2", "Christopher Longname-Sample"),
            ("C1", "7"),
        ] {
            book.set_input(sheet, at.parse().unwrap(), input).unwrap();
        }
        cx.update(|cx| cx.bind_keys(crate::workbook::key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(book, None, None, cx));
        wb.update_in(vcx, |wb, window, cx| window.focus(&wb.focus.clone(), cx));
        vcx.run_until_parked();
        (wb, vcx)
    }

    fn widths(wb: &gpui::Entity<Workbook>, vcx: &mut gpui::VisualTestContext) -> Vec<f32> {
        wb.read_with(vcx, |wb, _| (0..4).map(|c| wb.state.col_width(c)).collect())
    }

    /// The longest value of a column counts wherever it is: far down, past
    /// what one thread measures at a time, in characters and a font no
    /// value before it has, and in a sheet with conditional formats.
    #[gpui::test]
    fn the_longest_value_is_found_far_down(cx: &mut gpui::TestAppContext) {
        const ROWS: u32 = 3 * ROWS_EACH;
        let mut book = Book::new();
        let sheet = book.first_sheet();
        let last = CellRef::new(ROWS - 2, 1);
        for row in 0..ROWS {
            for col in 0..3 {
                let at = CellRef::new(row, col);
                book.set_input(sheet, at, &(row % 10).to_string()).unwrap();
            }
        }
        let long = "\u{c9}t\u{e9} \u{2014} Quality Workbooks & Co. ???";
        book.set_input(sheet, last, long).unwrap();
        let bold = axcel_core::StylePatch {
            bold: Some(true),
            ..Default::default()
        };
        book.set_style(sheet, CellRange::single(last), bold);
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(book, None, None, cx));
        let range = CellRange::new(CellRef::new(0, 0), CellRef::new(ROWS - 1, 2));
        let fitted = |wb: &gpui::Entity<Workbook>, vcx: &mut gpui::VisualTestContext| {
            wb.update_in(vcx, |wb, window, _| {
                let style = wb.state.style_at(last);
                let text = styling::styled_text_width(window, long, &style).ceil();
                (wb.fitted_widths(range, window), text)
            })
        };
        let (widths, text) = fitted(&wb, vcx);
        assert_eq!(widths[&1], text + crate::state::CELL_CHROME + 1.);
        assert_eq!(widths[&0], widths[&2]);
        assert!(widths[&0] < widths[&1]);
        // The same when the window's thread works out how cells look.
        wb.update(vcx, |wb, _| {
            let rule = axcel_core::Rule::Expression("FALSE".into());
            wb.state
                .add_conditional_rule(rule, axcel_core::StylePatch::default(), false)
                .unwrap();
        });
        assert_eq!(fitted(&wb, vcx).0, widths);
    }

    #[gpui::test]
    fn a_double_click_after_select_all_fits_every_column(cx: &mut gpui::TestAppContext) {
        let (wb, vcx) = uneven(cx);
        let before = widths(&wb, vcx);
        // Once for the data, once more for the sheet.
        vcx.dispatch_action(crate::workbook::SelectAll);
        vcx.dispatch_action(crate::workbook::SelectAll);
        vcx.run_until_parked();
        // The edge between the headers of A and B.
        let at = wb.read_with(vcx, |wb, _| {
            let x = wb.grid_left() + wb.state.header_width() + wb.state.col_width(0) - 1.;
            gpui::point(px(x), px(wb.grid_top() + wb.state.header_height() / 2.))
        });
        for click_count in [1, 2] {
            vcx.simulate_event(gpui::MouseDownEvent {
                position: at,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count,
                first_mouse: false,
            });
            vcx.simulate_event(gpui::MouseUpEvent {
                position: at,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count,
            });
        }
        vcx.run_until_parked();
        let after = widths(&wb, vcx);
        assert!(after[0] > before[0] && after[1] > before[1], "{after:?}");
        assert!(after[2] < before[2], "{after:?}");
        assert_eq!(after[3], before[3]);
        // One step puts them all back.
        vcx.dispatch_action(crate::workbook::Undo);
        assert_eq!(widths(&wb, vcx), before);
    }

    #[gpui::test]
    fn autofit_measures_only_the_selected_cells(cx: &mut gpui::TestAppContext) {
        let (wb, vcx) = uneven(cx);
        let before = widths(&wb, vcx);
        wb.update(vcx, |wb, _| {
            wb.state.select(axcel_core::CellRef::new(0, 1), false)
        });
        vcx.dispatch_action(AutoFitColumnWidth);
        let after = widths(&wb, vcx);
        assert!(after[1] < before[1], "{after:?}");
        assert_eq!((after[0], after[2]), (before[0], before[2]));
    }

    #[gpui::test]
    fn autofit_puts_back_rows_sized_by_hand(cx: &mut gpui::TestAppContext) {
        let (wb, vcx) = uneven(cx);
        let normal = wb.read_with(vcx, |wb, _| wb.state.row_height(0));
        wb.update(vcx, |wb, _| {
            wb.state.set_row_height(0, 60.);
            wb.state.set_row_height(4, 60.);
            wb.state.select_all();
        });
        vcx.dispatch_action(AutoFitRowHeight);
        let heights = wb.read_with(vcx, |wb, _| [0, 4].map(|r| wb.state.row_height(r)));
        assert_eq!(heights, [normal, normal]);
        vcx.dispatch_action(crate::workbook::Undo);
        let heights = wb.read_with(vcx, |wb, _| [0, 4].map(|r| wb.state.row_height(r)));
        assert_eq!(heights, [60., 60.]);
    }
}
