//! The Format Painter in the window: its button picks up the selection's
//! formats, the next cells selected with the mouse are painted when the
//! button is let go, and a double-click of the button keeps the painter
//! on until Escape (`state/format_painter.rs`).

use std::time::{Duration, Instant};

use gpui::{Context, Div, Window, actions, prelude::*};

use super::Workbook;
use crate::state::GridState;

actions!(axcel, [FormatPainter]);

/// Two presses of the button no further apart than this are a
/// double-click, which locks the painter on.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

impl Workbook {
    /// The button: picks the formats up, or puts the painter down; the
    /// second press of a double-click locks it on instead.
    fn press_format_painter(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let double = self.state.format_painter().is_some()
            && self
                .painter_pressed
                .is_some_and(|at| now.duration_since(at) <= DOUBLE_CLICK);
        self.painter_pressed = Some(now);
        self.update(cx, |s| s.toggle_format_painter(double));
    }

    /// After cells were selected with the mouse: paints them when
    /// formats are picked up.
    pub(super) fn paint_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.format_painter().is_some() {
            self.work_refusable("Formatting", window, cx, GridState::paint_formats);
        }
    }

    pub(super) fn on_format_painter_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &FormatPainter, _, cx| {
            this.press_format_painter(cx);
        }))
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::{Book, CellRef};
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::state::FontToggle;
    use crate::workbook::{Drag, key_bindings};

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<Workbook>, &mut VisualTestContext) {
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(Book::new(), None, None, cx));
        vcx.update(|window, cx| {
            let focus = wb.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        wb.update(vcx, |wb, cx| {
            wb.update(cx, |s| s.toggle_font(FontToggle::Bold));
        });
        (wb, vcx)
    }

    /// Selects `cell` as a press and release of the mouse on it does.
    fn click(wb: &mut Workbook, cell: CellRef, window: &mut Window, cx: &mut Context<Workbook>) {
        wb.update(cx, |s| s.click(cell, false));
        wb.drag = Drag::Cells;
        wb.end_drag((false, false), window, cx);
    }

    #[gpui::test]
    fn a_press_paints_the_next_cells_selected_once(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx);
        vcx.dispatch_action(FormatPainter);
        vcx.run_until_parked();
        wb.update_in(vcx, |wb, window, cx| {
            assert!(wb.state.format_painter().is_some_and(|p| !p.locked));
            click(wb, CellRef::new(2, 2), window, cx);
            assert!(wb.state.style_at(CellRef::new(2, 2)).bold);
            assert!(wb.state.format_painter().is_none());
            click(wb, CellRef::new(4, 4), window, cx);
            assert!(!wb.state.style_at(CellRef::new(4, 4)).bold);
        });
    }

    #[gpui::test]
    fn a_double_click_keeps_painting_until_escape(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx);
        vcx.dispatch_action(FormatPainter);
        vcx.dispatch_action(FormatPainter);
        vcx.run_until_parked();
        wb.update_in(vcx, |wb, window, cx| {
            assert!(wb.state.format_painter().is_some_and(|p| p.locked));
            click(wb, CellRef::new(2, 2), window, cx);
            click(wb, CellRef::new(4, 4), window, cx);
            assert!(wb.state.style_at(CellRef::new(2, 2)).bold);
            assert!(wb.state.style_at(CellRef::new(4, 4)).bold);
        });
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        wb.update_in(vcx, |wb, window, cx| {
            assert!(wb.state.format_painter().is_none());
            click(wb, CellRef::new(6, 6), window, cx);
            assert!(!wb.state.style_at(CellRef::new(6, 6)).bold);
        });
    }
}
