//! The Row Height and Column Width dialogs (Format > Row > Height…,
//! Format > Column > Width…): one number, in points or in characters of
//! the default font, filled in when every selected line has the same
//! size, as in Excel. The grid does the work (`state/sizes.rs`).

use std::collections::{BTreeMap, HashMap};

use axcel_core::{Axis, CellRange, CellStyle, TextBuffer};
use gpui::{Context, Div, FocusHandle, Window, actions, div, prelude::*, px};

use super::dialog_field::error_line;
use super::text_input::TextTarget;
use super::{Cancel, Confirm, Workbook, dialog, sheet_look, styling};
use crate::state::format_size;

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
    pub(super) fn auto_fit_columns(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.is_modal() || !self.state.commit() || !self.state.may_resize(Axis::Cols) {
            self.apply(cx, |_| {});
            return;
        }
        let (cols, range) = self.state.columns_to_fit();
        let widths = self.fitted_widths(range, window);
        let widths: Vec<(u32, f32)> = cols
            .into_iter()
            .filter_map(|col| Some((col, *widths.get(&col)?)))
            .collect();
        self.update(cx, |s| s.fit_col_widths(&widths));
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
        type Longest = Vec<(f32, String, CellStyle, f32)>;
        let mut advances: HashMap<CellStyle, HashMap<char, f32>> = HashMap::new();
        let mut columns: BTreeMap<u32, Longest> = BTreeMap::new();
        let formulas = self.state.show_formulas();
        let filters = self.state.filters_on_sheet();
        let cut = |longest: &mut Longest| {
            longest.sort_by(|a, b| b.0.total_cmp(&a.0));
            longest.truncate(MEASURED);
        };
        for (at, _) in self.state.values_in(range) {
            let style = self.state.style_at(at);
            if style.wraps() || self.state.merge_at(at).is_some() {
                continue;
            }
            let text = if formulas {
                self.shown_value(at).map(|v| v.to_string())
            } else {
                self.state.display(at)
            };
            let Some(text) = text else {
                continue;
            };
            let button = filters
                .iter()
                .any(|(_, f)| f.header_row() == at.row && f.range.contains_col(at.col));
            let mut room = styling::indent_px(&style);
            if button {
                room += sheet_look::DROPDOWN * self.state.zoom();
            }
            let font = CellStyle {
                font_family: style.font_family,
                font_size: style.font_size,
                bold: style.bold,
                italic: style.italic,
                ..CellStyle::default()
            };
            let known = advances.entry(font).or_default();
            let mut buffer = [0; 4];
            let wide = text
                .split('\n')
                .map(|line| {
                    line.chars()
                        .map(|c| {
                            *known.entry(c).or_insert_with(|| {
                                let one = c.encode_utf8(&mut buffer);
                                styling::styled_text_width(window, one, &font)
                            })
                        })
                        .sum::<f32>()
                })
                .fold(0., f32::max)
                + room;
            let longest = columns.entry(at.col).or_default();
            longest.push((wide, text, font, room));
            if longest.len() >= 16 * MEASURED {
                cut(longest);
            }
        }
        columns
            .into_iter()
            .map(|(col, mut longest)| {
                cut(&mut longest);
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

    #[gpui::test]
    fn a_double_click_after_select_all_fits_every_column(cx: &mut gpui::TestAppContext) {
        let (wb, vcx) = uneven(cx);
        let before = widths(&wb, vcx);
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
