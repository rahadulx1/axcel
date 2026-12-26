use axcel_core::{Book, CellRef, SheetId};
use gpui::{Entity, TestAppContext, VisualTestContext};

use super::super::a11y_shell::seen;
use super::*;

const ROWS: u32 = 30_000;

fn at(s: &str) -> CellRef {
    s.parse().unwrap()
}

/// 30,000 rows counting up, and a formula doubling each: too many cells
/// to work out at once.
fn large() -> Book {
    let mut book = Book::new();
    let sheet = book.first_sheet();
    let edits: Vec<(SheetId, CellRef, String)> = (0..ROWS)
        .flat_map(|row| {
            let n = row + 1;
            [
                (sheet, CellRef::new(row, 0), n.to_string()),
                (sheet, CellRef::new(row, 1), format!("=A{n}*2")),
            ]
        })
        .collect();
    book.apply(&edits);
    book
}

fn open(cx: &mut TestAppContext) -> (Entity<Workbook>, &mut VisualTestContext) {
    cx.update(|cx| cx.bind_keys(crate::workbook::key_bindings()));
    let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(large(), None, None, cx));
    vcx.update(|window, cx| {
        let focus = wb.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    vcx.run_until_parked();
    (wb, vcx)
}

fn shown(wb: &Entity<Workbook>, vcx: &VisualTestContext, cell: &str) -> Option<String> {
    wb.read_with(vcx, |wb, _| {
        wb.state.display(at(cell)).map(|t| t.to_string())
    })
}

fn working(wb: &Entity<Workbook>, vcx: &VisualTestContext) -> bool {
    wb.read_with(vcx, |wb, _| wb.is_working())
}

/// Presses `keys` one after the other, without letting anything else run.
fn press(vcx: &mut VisualTestContext, keys: &[&'static str]) {
    for key in keys {
        let key = Keystroke::parse(key).unwrap();
        vcx.update(|window, cx| window.dispatch_keystroke(key, cx));
    }
}

#[gpui::test]
fn a_large_sort_leaves_the_window_free_and_is_undone(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    vcx.update(|window, cx| wb.update(cx, |wb, cx| wb.sort(true, window, cx)));
    // The command returned at once; what there was still shows.
    assert!(working(&wb, vcx));
    assert_eq!(shown(&wb, vcx, "A1").as_deref(), Some("1"));
    assert!(wb.read_with(vcx, |wb, _| !wb.state.can_undo()));
    // Another command waits, and so does an edit.
    vcx.update(|window, cx| {
        wb.update(cx, |wb, cx| {
            wb.edit_lines(true, Some(Axis::Rows), window, cx);
            wb.apply(cx, |s| {
                s.type_text("lost");
                s.commit();
            });
        });
    });
    vcx.run_until_parked();
    assert!(!working(&wb, vcx));
    assert_eq!(shown(&wb, vcx, "A1").as_deref(), Some("30000"));
    assert_eq!(shown(&wb, vcx, "B1").as_deref(), Some("60000"));
    wb.read_with(vcx, |wb, _| {
        assert_eq!(wb.state.undo_len(), 1);
        assert!(wb.is_dirty());
    });
    vcx.dispatch_action(super::super::Undo);
    assert_eq!(shown(&wb, vcx, "A1").as_deref(), Some("1"));
    vcx.dispatch_action(super::super::Redo);
    assert_eq!(shown(&wb, vcx, "A1").as_deref(), Some("30000"));
}

#[gpui::test]
fn keys_pressed_meanwhile_are_typed_after(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    for _ in 0..2 {
        vcx.update(|window, cx| {
            wb.update(cx, |wb, cx| {
                wb.edit_lines(true, Some(Axis::Rows), window, cx);
            });
        });
        vcx.run_until_parked();
    }
    assert_eq!(shown(&wb, vcx, "A3").as_deref(), Some("1"));
    // Both Undos, then an entry, are pressed before the first is done.
    press(vcx, &[undo, undo, "7", "enter", "8", "enter"]);
    assert!(working(&wb, vcx));
    vcx.run_until_parked();
    assert!(!working(&wb, vcx));
    assert_eq!(shown(&wb, vcx, "A1").as_deref(), Some("7"));
    assert_eq!(shown(&wb, vcx, "A2").as_deref(), Some("8"));
    assert_eq!(shown(&wb, vcx, "A3").as_deref(), Some("3"));
}

#[gpui::test]
fn what_takes_a_moment_says_so(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    let panel = || {
        seen::last_frame()
            .into_iter()
            .find(|a| a.role == Role::ProgressIndicator)
    };
    vcx.update(|window, cx| {
        wb.update(cx, |wb, cx| {
            wb.working = Some(wb.begin_work("Sorting", window, cx));
            cx.notify();
        });
    });
    vcx.run_until_parked();
    assert!(panel().is_none(), "not for a moment's work");
    for _ in 0..SHOWN_AFTER {
        vcx.executor().advance_clock(TICK);
        vcx.run_until_parked();
    }
    assert_eq!(panel().unwrap().label.as_ref(), "Sorting\u{2026}");
    wb.update(vcx, |wb, cx| {
        wb.working = None;
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(panel().is_none());
}

#[gpui::test]
fn a_refused_command_is_said(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    wb.update(vcx, |wb, _| {
        let sheet = wb.state.sheet();
        wb.state
            .book
            .set_input(sheet, CellRef::new(axcel_core::MAX_ROWS - 1, 0), "last")
            .unwrap();
    });
    vcx.update(|window, cx| {
        wb.update(cx, |wb, cx| {
            wb.edit_lines(true, Some(Axis::Rows), window, cx);
        });
    });
    vcx.run_until_parked();
    wb.read_with(vcx, |wb, _| {
        assert!(wb.notice.is_some());
        assert!(!wb.state.can_undo());
    });
}

#[gpui::test]
fn closing_waits_for_the_command_and_then_asks(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    let closed = vcx.update(|window, cx| {
        wb.update(cx, |wb, cx| {
            wb.sort(true, window, cx);
            wb.confirm_close(AfterClose::Nothing, window, cx)
        })
    });
    assert!(!closed, "the sort would be lost");
    assert!(!vcx.has_pending_prompt());
    vcx.run_until_parked();
    assert_eq!(shown(&wb, vcx, "A1").as_deref(), Some("30000"));
    assert!(vcx.has_pending_prompt(), "unsaved changes are asked about");
}

#[gpui::test]
fn the_other_window_on_the_book_waits_and_follows(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    wb.update(vcx, |wb, cx| wb.open_sibling(cx));
    vcx.run_until_parked();
    let other = wb
        .read_with(vcx, |wb, cx| {
            let me = wb.entity_id;
            let all = wb.siblings.as_ref().unwrap().borrow().clone();
            let _ = cx;
            all.into_iter().find(|w| w.entity_id() != me)
        })
        .and_then(|w| w.upgrade())
        .unwrap();
    vcx.update(|window, cx| {
        wb.update(cx, |wb, cx| {
            wb.edit_lines(true, Some(Axis::Rows), window, cx)
        });
    });
    assert!(working(&other, vcx));
    other.update(vcx, |wb, cx| {
        wb.apply(cx, |s| {
            s.type_text("lost");
            s.commit();
        });
    });
    vcx.run_until_parked();
    assert!(!working(&other, vcx));
    assert_eq!(shown(&other, vcx, "A1"), None);
    assert_eq!(shown(&other, vcx, "A2").as_deref(), Some("1"));
    other.read_with(vcx, |wb, _| assert_eq!(wb.state.undo_len(), 1));
}

fn select(wb: &Entity<Workbook>, vcx: &mut VisualTestContext, from: &str, to: &str) {
    wb.update(vcx, |wb, cx| {
        wb.apply(cx, |s| {
            s.select(at(from), false);
            s.select(at(to), true);
        });
    });
}

/// Runs `action`, which must go on in the background, to its end.
fn in_background(
    wb: &Entity<Workbook>,
    vcx: &mut VisualTestContext,
    what: &str,
    action: impl gpui::Action,
) {
    // `dispatch_action` would let the background finish.
    vcx.update(|window, cx| {
        let focus = wb.read(cx).focus.clone();
        window.focus(&focus, cx);
        let _ = window.draw(cx);
        window.dispatch_action(action.boxed_clone(), cx);
    });
    let started = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = started.clone();
    vcx.update(|_, cx| seen.set(wb.read(cx).is_working()));
    vcx.run_until_parked();
    assert!(started.get(), "{what} kept the window waiting");
    assert!(!working(wb, vcx), "{what} did not end");
}

#[gpui::test]
fn copying_pasting_and_clearing_large_ranges_leave_the_window_free(cx: &mut TestAppContext) {
    use super::super::{ClearAll, Copy, Cut, Delete, Paste, Undo};
    let (wb, vcx) = open(cx);
    select(&wb, vcx, "A1", "B30000");
    in_background(&wb, vcx, "copying", Copy);
    select(&wb, vcx, "D1", "D1");
    in_background(&wb, vcx, "pasting", Paste);
    assert_eq!(shown(&wb, vcx, "E30000").as_deref(), Some("60000"));
    in_background(&wb, vcx, "undoing", Undo);
    assert_eq!(shown(&wb, vcx, "E30000"), None);
    select(&wb, vcx, "A1", "B30000");
    in_background(&wb, vcx, "cutting", Cut);
    select(&wb, vcx, "D2", "D2");
    in_background(&wb, vcx, "pasting the cut", Paste);
    assert_eq!(shown(&wb, vcx, "A1"), None);
    assert_eq!(shown(&wb, vcx, "E30001").as_deref(), Some("60000"));
    in_background(&wb, vcx, "undoing the cut", Undo);
    assert_eq!(shown(&wb, vcx, "B30000").as_deref(), Some("60000"));
    // With nothing left, undoing has as much to bring back.
    select(&wb, vcx, "A1", "B30000");
    in_background(&wb, vcx, "deleting", Delete);
    assert_eq!(wb.read_with(vcx, |wb, _| wb.state.cells_held()), 0);
    in_background(&wb, vcx, "undoing the deletion", Undo);
    assert_eq!(shown(&wb, vcx, "B30000").as_deref(), Some("60000"));
    select(&wb, vcx, "A1", "B30000");
    in_background(&wb, vcx, "clearing", ClearAll);
    in_background(&wb, vcx, "undoing the clearing", Undo);
    assert_eq!(shown(&wb, vcx, "A30000").as_deref(), Some("30000"));
}

#[gpui::test]
fn a_large_fill_of_a_small_workbook_leaves_the_window_free(cx: &mut TestAppContext) {
    use super::super::{FillDown, Undo};
    let (wb, vcx) = open(cx);
    vcx.update(|_, cx| {
        wb.update(cx, |wb, _| {
            let mut book = Book::new();
            let sheet = book.first_sheet();
            book.set_input(sheet, at("A1"), "=ROW()").unwrap();
            wb.state = GridState::new(book);
            wb.most_held = 0;
        });
    });
    select(&wb, vcx, "A1", "A60000");
    in_background(&wb, vcx, "filling", FillDown);
    assert_eq!(shown(&wb, vcx, "A60000").as_deref(), Some("60000"));
    in_background(&wb, vcx, "undoing the fill", Undo);
    assert_eq!(shown(&wb, vcx, "A60000"), None);
}

#[gpui::test]
fn formatting_and_fitting_a_large_workbook_leave_the_window_free(cx: &mut TestAppContext) {
    use super::super::sizes::AutoFitColumnWidth;
    use super::super::styling::ToggleBold;
    let (wb, vcx) = open(cx);
    select(&wb, vcx, "A1", "B30000");
    in_background(&wb, vcx, "formatting", ToggleBold);
    assert!(wb.read_with(vcx, |wb, _| wb.state.style_at(at("B9")).bold));
    let range = axcel_core::CellRange::new(at("A1"), at("B30000"));
    let wanted = wb.update_in(vcx, |wb, window, _| wb.fitted_widths(range, window));
    in_background(&wb, vcx, "fitting", AutoFitColumnWidth);
    wb.read_with(vcx, |wb, _| {
        assert_eq!(wb.state.undo_len(), 2);
        for (col, width) in wanted {
            assert!((wb.state.col_width(col) - width).abs() < 0.5, "{col}");
        }
    });
}

#[gpui::test]
fn deleting_in_an_entry_is_done_at_once(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    select(&wb, vcx, "A12", "A12");
    wb.update(vcx, |wb, cx| wb.apply(cx, GridState::toggle_edit));
    press(vcx, &["home", "delete"]);
    assert!(!working(&wb, vcx));
    press(vcx, &["enter"]);
    assert_eq!(shown(&wb, vcx, "A12").as_deref(), Some("2"));
}

/// [`large`], with every formula reading C1.
fn all_read_one() -> Book {
    let mut book = Book::new();
    let sheet = book.first_sheet();
    let edits: Vec<(SheetId, CellRef, String)> = (0..ROWS)
        .map(|row| (sheet, CellRef::new(row, 1), format!("=$C$1+{row}")))
        .collect();
    book.apply(&edits);
    book
}

#[gpui::test]
fn an_entry_much_depends_on_is_worked_out_in_the_background(cx: &mut TestAppContext) {
    let (wb, vcx) = open(cx);
    wb.update(vcx, |wb, cx| {
        wb.state = GridState::new(all_read_one());
        wb.state.select(at("C1"), false);
        cx.notify();
    });
    vcx.run_until_parked();
    // Entering says so at once, and moves on; the formulas follow.
    press(vcx, &["5", "enter"]);
    assert!(working(&wb, vcx));
    assert_eq!(shown(&wb, vcx, "C1").as_deref(), Some("5"));
    assert_eq!(shown(&wb, vcx, "B2").as_deref(), Some("1"));
    // What is typed meanwhile goes where it would have.
    press(vcx, &["7", "enter"]);
    vcx.run_until_parked();
    assert!(!working(&wb, vcx));
    assert_eq!(shown(&wb, vcx, "B2").as_deref(), Some("6"));
    assert_eq!(shown(&wb, vcx, "C2").as_deref(), Some("7"));
    vcx.dispatch_action(super::super::Undo);
    vcx.dispatch_action(super::super::Undo);
    assert_eq!(shown(&wb, vcx, "B2").as_deref(), Some("1"));
    // Clicking away enters it too.
    press(vcx, &["9"]);
    wb.update(vcx, |wb, cx| wb.apply(cx, |s| s.click(at("D9"), false)));
    assert!(working(&wb, vcx));
    vcx.run_until_parked();
    assert_eq!(shown(&wb, vcx, "B2").as_deref(), Some("10"));
}
