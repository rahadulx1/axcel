//! Data > Sort & Filter: Clear, Reapply, and the Advanced Filter dialog;
//! and Data > Flash Fill.
//! The grid does the work (`state/advanced_filter.rs`). While the dialog
//! is open the grid can be pressed, and the cell pressed goes into the
//! current box, with the data around it for a list or criteria.

use axcel_core::{CellRange, CellRef, TextBuffer};
use gpui::{Context, Div, Stateful, Window, actions, div, prelude::*, px};

use super::dialog_field::{error_line, labelled, row};
use super::document::Notice;
use super::forms::Form;
use super::text_input::TextTarget;
use super::{Cancel, Confirm, Workbook, dialog};
use crate::state::{AdvancedBox, AdvancedRun, GridState};

actions!(
    axcel,
    [ClearFilter, ReapplyFilter, AdvancedFilter, FlashFill]
);

const WIDTH: f32 = 320.;
const LABEL_W: f32 = 100.;
const FIELD_W: f32 = 180.;

pub(super) struct AdvancedDialog {
    copy: bool,
    list: TextBuffer,
    criteria: TextBuffer,
    copy_to: TextBuffer,
    unique: bool,
    field: AdvancedBox,
    error: Option<String>,
}

impl AdvancedDialog {
    pub(super) fn buffer(&mut self) -> &mut TextBuffer {
        match self.field {
            AdvancedBox::List => &mut self.list,
            AdvancedBox::Criteria => &mut self.criteria,
            AdvancedBox::CopyTo => &mut self.copy_to,
        }
    }

    pub(super) fn buffer_ref(&self) -> &TextBuffer {
        self.text_of(self.field)
    }

    fn text_of(&self, field: AdvancedBox) -> &TextBuffer {
        match field {
            AdvancedBox::List => &self.list,
            AdvancedBox::Criteria => &self.criteria,
            AdvancedBox::CopyTo => &self.copy_to,
        }
    }

    fn enter(&mut self, field: AdvancedBox) {
        self.field = field;
        self.buffer().select_all();
    }
}

/// `range` with its dollars, as Excel's dialogs write one.
fn absolute(range: CellRange) -> String {
    let cell = |at: CellRef| format!("${}${}", axcel_core::column_name(at.col), at.row + 1);
    if range.is_single() {
        cell(range.start)
    } else {
        format!("{}:{}", cell(range.start), cell(range.end))
    }
}

impl Workbook {
    pub(super) fn on_filter_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &ClearFilter, window, cx| {
            this.work(
                "Filtering",
                window,
                cx,
                GridState::clear_filter,
                |_, _, _, _| {},
            );
        }))
        .on_action(cx.listener(|this, _: &ReapplyFilter, window, cx| {
            this.work(
                "Filtering",
                window,
                cx,
                GridState::reapply_filter,
                |_, _, _, _| {},
            );
        }))
        .on_action(cx.listener(|this, _: &FlashFill, window, cx| {
            let fill = GridState::flash_fill;
            this.work("Filling", window, cx, fill, |this, filled, _, cx| {
                if let Err(e) = filled {
                    this.notice = Some(Notice::error(e));
                    cx.notify();
                }
            });
        }))
        .on_action(cx.listener(|this, _: &AdvancedFilter, window, cx| {
            let list = this.state.advanced_filter_list();
            let mut dialog = AdvancedDialog {
                copy: false,
                list: TextBuffer::new(list.map(absolute).unwrap_or_default()),
                criteria: TextBuffer::default(),
                copy_to: TextBuffer::default(),
                unique: false,
                field: AdvancedBox::List,
                error: None,
            };
            dialog.enter(match list {
                Some(_) => AdvancedBox::Criteria,
                None => AdvancedBox::List,
            });
            this.open_form(Form::AdvancedFilter(dialog), window, cx);
        }))
    }

    fn edit_advanced(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut AdvancedDialog)) {
        if let Some(Form::AdvancedFilter(d)) = &mut self.forms.dialog {
            d.error = None;
            f(d);
            cx.notify();
        }
    }

    /// A press on `cell` while the dialog is open.
    pub(super) fn point_advanced(&mut self, cell: CellRef, cx: &mut Context<Self>) {
        let around = self.state.book.current_region(self.state.sheet(), cell);
        self.edit_advanced(cx, |d| {
            let range = match d.field {
                AdvancedBox::CopyTo => CellRange::single(cell),
                AdvancedBox::List | AdvancedBox::Criteria => around,
            };
            *d.buffer() = TextBuffer::new(absolute(range));
        });
    }

    fn apply_advanced(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Form::AdvancedFilter(d)) = &self.forms.dialog else {
            return;
        };
        let [list, criteria, copy_to] =
            [&d.list, &d.criteria, &d.copy_to].map(|b| b.text().to_owned());
        let (copy, unique) = (d.copy, d.unique);
        let filter = move |s: &mut GridState| {
            s.advanced_filter(AdvancedRun {
                list: &list,
                criteria: &criteria,
                copy_to: copy.then_some(&copy_to),
                unique,
            })
        };
        self.work(
            "Filtering",
            window,
            cx,
            filter,
            |this, ran, window, cx| match ran {
                Ok(()) => this.close_form(window, cx),
                Err((field, error)) => {
                    this.edit_advanced(cx, |d| {
                        d.enter(field);
                        d.error = Some(error);
                    });
                    this.dialog_keys.enter_field();
                }
            },
        );
    }

    fn advanced_row(
        &self,
        label: &'static str,
        name: &str,
        field: AdvancedBox,
        d: &AdvancedDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let el = self.dialog_field(
            TextTarget::Form,
            name,
            d.text_of(field).text(),
            d.field == field,
            false,
            window,
            cx,
            move |this, _, cx| this.edit_advanced(cx, |d| d.enter(field)),
        );
        row()
            .child(labelled(dialog::label(label), LABEL_W))
            .child(el.w(px(FIELD_W)))
    }

    pub(super) fn advanced_filter_panel(
        &self,
        d: &AdvancedDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let action = dialog::group(
            "Action",
            [
                dialog::choice("&Filter the list, in-place", !d.copy, cx, |this, _, cx| {
                    this.edit_advanced(cx, |d| {
                        d.copy = false;
                        if d.field == AdvancedBox::CopyTo {
                            d.enter(AdvancedBox::List);
                        }
                    });
                }),
                dialog::choice("C&opy to another location", d.copy, cx, |this, _, cx| {
                    this.edit_advanced(cx, |d| d.copy = true);
                }),
            ],
        );
        let list = self.advanced_row(
            "&List range:",
            "List range",
            AdvancedBox::List,
            d,
            window,
            cx,
        );
        let criteria = self.advanced_row(
            "&Criteria range:",
            "Criteria range",
            AdvancedBox::Criteria,
            d,
            window,
            cx,
        );
        let copy_to = d
            .copy
            .then(|| self.advanced_row("Copy &to:", "Copy to", AdvancedBox::CopyTo, d, window, cx));
        let unique = dialog::checkbox("Unique &records only", d.unique, cx, |this, _, cx| {
            this.edit_advanced(cx, |d| d.unique ^= true);
        });
        self.form_panel("Advanced Filter", WIDTH, window, cx)
            .child(div().child("Action"))
            .child(action)
            .child(
                div()
                    .mt_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(list)
                    .child(criteria)
                    .children(copy_to)
                    .child(unique),
            )
            .children(error_line(d.error.as_deref()))
            .child(dialog::buttons([
                dialog::default_button("OK", cx, Self::apply_advanced),
                dialog::button("Cancel", cx, Self::close_form),
            ]))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.apply_advanced(window, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_form(window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::Book;
    use gpui::TestAppContext;

    use super::*;
    use crate::workbook::key_bindings;

    #[gpui::test]
    fn the_dialog_filters_in_place_and_copies(cx: &mut TestAppContext) {
        let mut book = Book::new();
        let sheet = book.first_sheet();
        for (at, input) in [
            ("A1", "Name"),
            ("B1", "Score"),
            ("A2", "cat"),
            ("B2", "7"),
            ("A3", "ant"),
            ("B3", "9"),
            ("D1", "Score"),
            ("D2", ">8"),
        ] {
            book.set_input(sheet, at.parse().unwrap(), input).unwrap();
        }
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(book, None, None, cx));
        vcx.update(|window, cx| {
            let focus = wb.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        vcx.run_until_parked();
        let open = |vcx: &mut gpui::VisualTestContext| {
            vcx.dispatch_action(AdvancedFilter);
            vcx.run_until_parked();
        };
        let press = |vcx: &mut gpui::VisualTestContext, keys: &str| {
            vcx.simulate_keystrokes(keys);
            vcx.run_until_parked();
        };
        let point = |vcx: &mut gpui::VisualTestContext, cell: &str| {
            let cell = cell.parse().unwrap();
            wb.update_in(vcx, |wb, window, cx| {
                assert!(wb.what_if_takes_cells());
                wb.point_what_if(cell, window, cx);
            });
        };
        let texts = |vcx: &mut gpui::VisualTestContext| {
            wb.read_with(vcx, |wb, _| match &wb.forms.dialog {
                Some(Form::AdvancedFilter(d)) => Some((
                    d.list.text().to_owned(),
                    d.criteria.text().to_owned(),
                    d.error.is_some(),
                )),
                _ => None,
            })
        };
        // The list is the data around the cell; the criteria are pointed at.
        open(vcx);
        point(vcx, "D2");
        let want = ("$A$1:$B$3".to_owned(), "$D$1:$D$2".to_owned(), false);
        assert_eq!(texts(vcx), Some(want));
        press(vcx, "enter");
        assert_eq!(texts(vcx), None);
        assert!(wb.read_with(vcx, |wb, _| wb.state.is_row_hidden(1)));
        vcx.dispatch_action(ClearFilter);
        vcx.run_until_parked();
        assert!(!wb.read_with(vcx, |wb, _| wb.state.is_row_hidden(1)));

        // Copying asks where.
        open(vcx);
        point(vcx, "D1");
        press(vcx, "alt-o enter");
        assert!(texts(vcx).unwrap().2);
        point(vcx, "F1");
        press(vcx, "enter");
        assert_eq!(texts(vcx), None);
        wb.read_with(vcx, |wb, _| {
            let shown = wb.state.display("F2".parse().unwrap());
            assert_eq!(shown.as_deref(), Some("ant"));
        });
    }
}
