//! Commands that can go over a whole sheet (sorting, inserting and
//! deleting, copying, pasting, filling, clearing, formatting, calculating,
//! and undoing any step) worked out away from the
//! thread that draws. In a workbook of millions of cells they take seconds,
//! and the window would not answer meanwhile.
//!
//! The command runs on a copy of the window's state ([`GridState`]'s book
//! is copy-on-write, so the copy costs next to nothing) while the window
//! goes on showing what there was; the copy then takes its place. Until
//! then the window and the others on the book take no other command. Keys
//! pressed are kept, and typed once it is done, so that nothing typed after
//! an Undo or a Ctrl+Plus is lost. A command that takes a moment says so on
//! a panel. In a workbook that is not large a command runs at once.

use std::time::{Duration, Instant};

use axcel_core::Axis;
use gpui::accesskit::Role;
use gpui::{Context, Keystroke, SharedString, Stateful, Subscription, Window, div, prelude::*, px};

use super::a11y_shell::Access;
use super::document::AfterClose;
use super::tokens::{self, TokenStyle};
use super::{Notice, Workbook, colors};
use crate::state::GridState;

/// The most cells a workbook has for a command to run at once: going over
/// these takes a few frames at most.
const AT_ONCE: usize = 50_000;
/// How often the panel tells the time.
const TICK: Duration = Duration::from_millis(100);
/// How many of these a command takes before the panel appears.
const SHOWN_AFTER: u32 = 4;
/// From when on the panel says how long it has been, in seconds.
const TELL_TIME_FROM: u64 = 2;
/// The most keys kept, should one be held down.
const MOST_KEYS: usize = 200;

/// A command being worked out in the background.
pub(super) struct Working {
    what: &'static str,
    since: Instant,
    ticks: u32,
    /// The keys pressed since, in order.
    keys: Vec<Keystroke>,
    /// The window was to close.
    close: Option<AfterClose>,
    /// The notes of a save that finished meanwhile, for the book that
    /// takes this one's place.
    saved_notes: Option<axcel_core::NoteSnapshot>,
    /// Keeps the keys while it is there.
    _keys: Subscription,
    _ticker: gpui::Task<()>,
}

impl Workbook {
    /// Whether a command is being worked out, here or in another window on
    /// the book.
    pub(super) fn is_working(&self) -> bool {
        self.working.is_some() || self.held
    }

    /// Runs `f` on the grid state, then `then` with what it returned: at
    /// once in a workbook that is not large, else in the background, where
    /// `what` says what is being done ("Sorting").
    pub(super) fn work<R: Send + 'static>(
        &mut self,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut GridState) -> R + Send + 'static,
        then: impl FnOnce(&mut Self, R, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.is_working() {
            return;
        }
        let revision = self.state.revision();
        // A command that empties a sheet, or the undoing of one, has as much
        // to do as when it was full.
        self.most_held = self.most_held.max(self.state.cells_held());
        if self.most_held.max(std::mem::take(&mut self.expected)) <= AT_ONCE {
            let result = f(&mut self.state);
            self.state.carry_to_group();
            self.applied(revision, cx);
            then(self, result, window, cx);
            return;
        }
        // The others have what is here now, and wait like this one.
        self.sync_siblings(cx);
        let mut state = self.state.hand_over();
        self.working = Some(self.begin_work(what, window, cx));
        self.hold_others(true, cx);
        let work = cx.background_executor().spawn(async move {
            let mark = state.mark();
            let result = f(&mut state);
            state.carry_to_group();
            state.keep_version(mark);
            (state, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (state, result) = work.await;
            let _ = this.update_in(cx, |wb, window, cx| {
                let old = std::mem::replace(&mut wb.state, state);
                let Some(working) = wb.working.take() else {
                    return;
                };
                wb.hold_others(false, cx);
                if let Some(notes) = working.saved_notes {
                    wb.state.book.remember_saved_notes(notes);
                }
                wb.applied(revision, cx);
                // Freeing what the command replaced takes a while too.
                cx.background_executor()
                    .spawn(async move { drop(old) })
                    .detach();
                then(wb, result, window, cx);
                if let Some(then) = working.close {
                    if wb.confirm_close(then, window, cx) {
                        window.remove_window();
                        if then == AfterClose::ContinueQuit {
                            cx.defer(super::document::quit);
                        }
                    }
                } else {
                    Self::type_kept(working.keys, window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Works out what the last entry put off, as soon as what is running
    /// now is done.
    pub(super) fn calculate_what_is_due(&mut self, cx: &mut Context<Self>) {
        if !self.state.book.is_calculation_due() || self.is_working() {
            return;
        }
        let this = cx.entity();
        cx.defer(move |cx| {
            let own = cx
                .windows()
                .into_iter()
                .filter_map(|w| w.downcast::<Self>())
                .find(|w| w.entity(cx).is_ok_and(|e| e == this));
            let Some(own) = own else { return };
            let _ = own.update(cx, |wb, window, cx| {
                if wb.state.book.is_calculation_due() {
                    // However few the cells are, there is much to compute.
                    wb.expect_cells(u64::MAX);
                    wb.work(
                        "Calculating",
                        window,
                        cx,
                        GridState::finish_calculation,
                        |_, (), _, _| {},
                    );
                }
            });
        });
    }

    /// [`Workbook::work`] for a grid command, which waits while a dialog
    /// is open.
    pub(super) fn work_unless_modal(
        &mut self,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut GridState) + Send + 'static,
    ) {
        if !self.is_modal() {
            self.work(what, window, cx, f, |_, (), _, _| {});
        }
    }

    /// Has the next [`Workbook::work`] count on `cells` cells to be written,
    /// however few the workbook has now.
    pub(super) fn expect_cells(&mut self, cells: u64) {
        self.expected = usize::try_from(cells).unwrap_or(usize::MAX);
    }

    /// [`Workbook::work_unless_modal`], but at once while a cell is being
    /// edited: the command is then for the entry's text.
    pub(super) fn work_on_cells(
        &mut self,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut GridState) + Send + 'static,
    ) {
        if self.state.editor().is_some() {
            self.update(cx, f);
        } else {
            self.work_unless_modal(what, window, cx, f);
        }
    }

    /// [`Workbook::work_unless_modal`] for a command that can be refused,
    /// which the status bar then says.
    pub(super) fn work_refusable<E: std::fmt::Display + Send + 'static>(
        &mut self,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut GridState) -> Result<(), E> + Send + 'static,
    ) {
        if self.is_modal() {
            return;
        }
        self.work(what, window, cx, f, |this, result, _, cx| {
            if let Err(e) = result {
                this.notice = Some(Notice::error(e.to_string()));
                cx.notify();
            }
        });
    }

    /// Insert Cells or Delete Cells.
    pub(super) fn shift_cells(
        &mut self,
        insert: bool,
        axis: Axis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = if insert {
            "Inserting cells"
        } else {
            "Deleting cells"
        };
        self.work_refusable(what, window, cx, move |s| s.shift_cells(insert, axis));
    }

    fn begin_work(
        &self,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Working {
        let (this, own) = (cx.entity().downgrade(), window.window_handle());
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != own {
                return;
            }
            let _ = this.update(cx, |wb, _| {
                if let Some(working) = &mut wb.working
                    && !event.keystroke.is_modifier_key()
                    && working.keys.len() < MOST_KEYS
                {
                    working.keys.push(event.keystroke.clone());
                }
            });
            cx.stop_propagation();
        });
        let timer = cx.background_executor().clone();
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                timer.timer(TICK).await;
                let going = this.update(cx, |wb, cx| {
                    let working = wb.working.as_mut()?;
                    working.ticks += 1;
                    if working.ticks >= SHOWN_AFTER {
                        cx.notify();
                    }
                    Some(())
                });
                if !matches!(going, Ok(Some(()))) {
                    break;
                }
            }
        });
        Working {
            what,
            since: Instant::now(),
            ticks: 0,
            keys: Vec::new(),
            close: None,
            saved_notes: None,
            _keys: keys,
            _ticker: ticker,
        }
    }

    /// Has the other windows on the book wait, or go on.
    fn hold_others(&self, held: bool, cx: &mut Context<Self>) {
        for other in self.others(cx) {
            let _ = other.update(cx, |wb, cx| {
                wb.held = held;
                cx.notify();
            });
        }
    }

    /// Types `keys`, kept while a command was worked out. One of them may
    /// start another, which keeps the rest.
    fn type_kept(keys: Vec<Keystroke>, window: &mut Window, cx: &mut Context<Self>) {
        if keys.is_empty() {
            return;
        }
        let this = cx.entity().downgrade();
        // Once this window is no longer being changed: keys change it.
        window.defer(cx, move |window, cx| {
            let mut keys = keys.into_iter();
            while let Some(key) = keys.next() {
                window.dispatch_keystroke(key, cx);
                let rest = this.update(cx, |wb, _| match &mut wb.working {
                    Some(working) => {
                        working.keys.extend(keys.by_ref());
                        true
                    }
                    None => false,
                });
                if !matches!(rest, Ok(false)) {
                    break;
                }
            }
        });
    }

    /// Notes that the window is to close once the command being worked out
    /// is done, if there is one.
    pub(super) fn close_after_work(&mut self, then: AfterClose) -> bool {
        let Some(working) = &mut self.working else {
            return false;
        };
        working.close = Some(then);
        true
    }

    /// What a save wrote as the book's notes.
    pub(super) fn remember_saved_notes(&mut self, notes: axcel_core::NoteSnapshot) {
        match &mut self.working {
            Some(working) => working.saved_notes = Some(notes),
            None => self.state.book.remember_saved_notes(notes),
        }
    }

    /// Holds presses anywhere in the window while a command is worked out,
    /// and says what it is once it has taken a moment.
    pub(super) fn render_working(&self) -> Option<Stateful<gpui::Div>> {
        if !self.is_working() {
            return None;
        }
        let ground = div()
            .id("working-ground")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude();
        let shown = self.working.as_ref().filter(|w| w.ticks >= SHOWN_AFTER);
        Some(ground.children(shown.map(|working| {
            let seconds = working.since.elapsed().as_secs();
            let text = SharedString::from(if seconds < TELL_TIME_FROM {
                format!("{}\u{2026}", working.what)
            } else {
                format!("{}\u{2026} ({seconds} s)", working.what)
            });
            Access::new(Role::ProgressIndicator, text.clone())
                .apply(div().id("working"))
                .px(px(tokens::SPACE_20))
                .py(px(tokens::SPACE_12))
                .bg(colors::bg1())
                .border_1()
                .border_color(colors::stroke1())
                .radius_xlarge()
                .elevation(tokens::SHADOW16)
                .type_body_strong()
                .child(text)
        })))
    }
}

#[cfg(test)]
mod tests;
