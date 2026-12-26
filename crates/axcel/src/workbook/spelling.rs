//! Spelling (F7): goes through the words typed in the selected cells, or
//! in the sheet from the active cell on, and asks about each that the
//! system's dictionary (`dictionary.rs`) does not know. Formulas, numbers
//! and what a protected sheet locks are passed over.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::{Duration, Instant};

use axcel_core::{CellRef, SheetId, TextBuffer};
use gpui::{
    Context, Div, MenuItem, MouseButton, MouseDownEvent, Stateful, Window, actions, div,
    prelude::*, px,
};

use super::dialog_field::row;
use super::dictionary::Dictionary;
use super::document::Notice;
use super::forms::Form;
use super::text_input::TextTarget;
use super::{Cancel, Confirm, Workbook, dialog};

actions!(axcel, [Spelling]);

const DIALOG_W: f32 = 440.;
const LIST_H: f32 = 130.;
/// How long cells are looked at before the window is let draw.
const SLICE: Duration = Duration::from_millis(15);

/// A word asked about.
struct Unknown {
    at: CellRef,
    range: Range<usize>,
    word: String,
    guesses: Vec<String>,
    picked: Option<usize>,
}

pub(super) struct SpellingDialog {
    dictionary: Dictionary,
    sheet: SheetId,
    /// The cells to look at, and the one being looked at.
    cells: Vec<CellRef>,
    next: usize,
    /// Where in that cell's text the next word may start.
    from: usize,
    /// Texts found without a mistake, which repeat in a long column.
    good: HashSet<String>,
    ignored: HashSet<String>,
    /// Change All: words and what each becomes.
    always: HashMap<String, String>,
    found: Option<Unknown>,
    change_to: TextBuffer,
}

/// Where the search for the next word got to.
enum Step {
    Found,
    /// Its time is up.
    Later,
    Done,
}

impl SpellingDialog {
    pub(super) fn buffer(&mut self) -> Option<&mut TextBuffer> {
        self.found.is_some().then_some(&mut self.change_to)
    }

    pub(super) fn buffer_ref(&self) -> Option<&TextBuffer> {
        self.found.is_some().then_some(&self.change_to)
    }
}

pub(super) fn menu_items() -> Vec<MenuItem> {
    vec![
        MenuItem::separator(),
        MenuItem::action("Spelling\u{2026}", Spelling),
    ]
}

impl Workbook {
    pub(super) fn on_spelling_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &Spelling, window, cx| {
            this.open_spelling(window, cx);
        }))
    }

    fn open_spelling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_modal() || !self.state.commit() {
            cx.notify();
            return;
        }
        let Some(dictionary) = Dictionary::open() else {
            self.notice = Some(Notice::error("This system has no spelling checker."));
            cx.notify();
            return;
        };
        let cells = self.state.cells_with_words();
        let dialog = SpellingDialog {
            dictionary,
            sheet: self.state.sheet(),
            cells,
            next: 0,
            from: 0,
            good: HashSet::new(),
            ignored: HashSet::new(),
            always: HashMap::new(),
            found: None,
            change_to: TextBuffer::default(),
        };
        self.show_form(Form::Spelling(Box::new(dialog)), None, window, cx);
        self.next_misspelt(window, cx);
    }

    /// Looks for the next word to ask about, a slice of time after
    /// another so that a long sheet does not hold the window.
    fn next_misspelt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.look_for_misspelt(cx) {
            Step::Found => {
                self.dialog_keys.enter_field();
                window.focus(&self.forms.focus, cx);
            }
            Step::Later => {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1))
                        .await;
                    let _ = this.update_in(cx, |wb, window, cx| {
                        if matches!(wb.forms.dialog, Some(Form::Spelling(_))) {
                            wb.next_misspelt(window, cx);
                        }
                    });
                })
                .detach();
            }
            Step::Done => {
                self.close_form(window, cx);
                self.say("Spelling check complete.", "", window, cx);
            }
        }
        cx.notify();
    }

    fn look_for_misspelt(&mut self, cx: &mut Context<Self>) -> Step {
        let since = Instant::now();
        let mut found = None;
        loop {
            let Some(Form::Spelling(d)) = &mut self.forms.dialog else {
                return Step::Later;
            };
            d.found = None;
            let Some(&at) = d.cells.get(d.next) else {
                return Step::Done;
            };
            let text = self.state.words_in(at).unwrap_or_default();
            if d.from == 0 && d.good.contains(&text) {
                d.next += 1;
                continue;
            }
            let from = d.from;
            let next = d
                .dictionary
                .misspelt(&text)
                .into_iter()
                .find(|r| r.start >= from && !d.ignored.contains(&text[r.clone()]));
            let Some(range) = next else {
                if from == 0 {
                    d.good.insert(text);
                }
                (d.next, d.from) = (d.next + 1, 0);
                if since.elapsed() > SLICE {
                    return Step::Later;
                }
                continue;
            };
            let word = text[range.clone()].to_owned();
            if let Some(to) = d.always.get(&word).cloned() {
                d.from = range.start + to.len();
                self.apply(cx, |s| {
                    s.replace_in_cell(at, range, &to);
                });
                if since.elapsed() > SLICE {
                    return Step::Later;
                }
                continue;
            }
            let guesses = d.dictionary.guesses(&word);
            d.change_to = TextBuffer::new(guesses.first().unwrap_or(&word));
            d.change_to.select_all();
            found.replace(at);
            d.found = Some(Unknown {
                at,
                range,
                word,
                picked: (!guesses.is_empty()).then_some(0),
                guesses,
            });
            break;
        }
        if let Some(at) = found {
            self.state.go_to_cell(at);
        }
        Step::Found
    }

    /// Goes on after the word asked about, having done `f` with it.
    fn answer_spelling(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SpellingDialog, &Unknown),
    ) {
        if let Some(Form::Spelling(d)) = &mut self.forms.dialog
            && let Some(found) = d.found.take()
        {
            d.from = found.range.end;
            f(d, &found);
            self.next_misspelt(window, cx);
        }
    }

    fn change_misspelt(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Form::Spelling(d)) = &mut self.forms.dialog else {
            return;
        };
        let to = d.change_to.text().to_owned();
        let Some(found) = d.found.take() else { return };
        if all {
            d.always.insert(found.word, to.clone());
        }
        d.from = found.range.start + to.len();
        let mut changed = true;
        self.apply(cx, |s| {
            changed = s.replace_in_cell(found.at, found.range.clone(), &to);
        });
        // A locked cell says why, and the check goes on past it.
        if !changed && let Some(Form::Spelling(d)) = &mut self.forms.dialog {
            d.from = found.range.end;
        }
        self.next_misspelt(window, cx);
    }

    fn pick_guess(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(Form::Spelling(d)) = &mut self.forms.dialog
            && let Some(found) = &mut d.found
        {
            found.picked = Some(i);
            d.change_to = TextBuffer::new(found.guesses[i].clone());
            d.change_to.select_all();
            cx.notify();
        }
    }

    pub(super) fn spelling_panel(
        &self,
        d: &SpellingDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = "Spelling";
        let Some(found) = &d.found else {
            return self
                .form_panel(title, DIALOG_W, window, cx)
                .child("Checking spelling\u{2026}")
                .child(dialog::buttons([dialog::button(
                    "Cancel",
                    cx,
                    Self::close_form,
                )]))
                .on_action(
                    cx.listener(|this, _: &Cancel, window, cx| this.close_form(window, cx)),
                );
        };
        debug_assert_eq!(d.sheet, self.state.sheet());
        let field = self
            .dialog_field(
                TextTarget::Form,
                "Change to",
                d.change_to.text(),
                true,
                false,
                window,
                cx,
                |_, _, cx| cx.notify(),
            )
            .flex_1();
        let rows: Vec<_> = found
            .guesses
            .iter()
            .enumerate()
            .map(|(i, guess)| {
                let on = found.picked == Some(i);
                let el = div()
                    .px_2()
                    .when(on, |el| el.bg(super::colors::bg1_selected()))
                    .child(guess.clone());
                let pick = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                    this.pick_guess(i, cx);
                };
                dialog::option(el, i, guess.clone(), on, false, cx, pick).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if event.click_count == 2 {
                            this.change_misspelt(false, window, cx);
                        }
                    }),
                )
            })
            .collect();
        let none = found.guesses.is_empty();
        let list = dialog::list("Suggestions")
            .h(px(LIST_H))
            .overflow_y_scroll()
            .border_1()
            .border_color(super::colors::stroke_accessible())
            .children(rows)
            .when(none, |el| el.child(div().px_2().child("(no suggestions)")));
        self.form_panel(title, DIALOG_W, window, cx)
            .child(row().child("Not in dictionary:").child(found.word.clone()))
            .child(
                row()
                    .mt_2()
                    .child(dialog::label("Change &to:"))
                    .child(field),
            )
            .child(div().mt_2().child("Suggestions:"))
            .child(list)
            .child(dialog::buttons([
                dialog::button("&Ignore Once", cx, |this, window, cx| {
                    this.answer_spelling(window, cx, |_, _| {});
                }),
                dialog::button("I&gnore All", cx, |this, window, cx| {
                    this.answer_spelling(window, cx, |d, found| {
                        d.ignored.insert(found.word.clone());
                    });
                }),
                dialog::button("&Add to Dictionary", cx, |this, window, cx| {
                    this.answer_spelling(window, cx, |d, found| {
                        d.dictionary.learn(&found.word);
                        d.ignored.insert(found.word.clone());
                    });
                }),
            ]))
            .child(dialog::buttons([
                dialog::default_button("&Change", cx, |this, window, cx| {
                    this.change_misspelt(false, window, cx);
                }),
                dialog::button("Change A&ll", cx, |this, window, cx| {
                    this.change_misspelt(true, window, cx);
                }),
                dialog::button("Cancel", cx, Self::close_form),
            ]))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.change_misspelt(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_form(window, cx)))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use axcel_core::Book;
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn f7_asks_about_each_unknown_word_and_changes_it(cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys(crate::workbook::key_bindings()));
        let mut book = Book::new();
        let sheet = book.first_sheet();
        for (cell, input) in [
            ("A1", "a good word"),
            ("A2", "teh house and teh dog"),
            ("A3", "=\"teh\""),
            ("A4", "a xqzzv"),
            ("A5", "xqzzv again"),
        ] {
            book.set_input(sheet, cell.parse().unwrap(), input).unwrap();
        }
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(book, None, None, cx));
        vcx.update(|window, cx| {
            let focus = wb.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        let asked = |vcx: &mut gpui::VisualTestContext| {
            // A slow check stops to go on in a moment, as on a busy
            // machine, and the test's clock only moves when told to.
            loop {
                vcx.run_until_parked();
                let looking = wb.read_with(vcx, |wb, _| {
                    matches!(&wb.forms.dialog, Some(Form::Spelling(d)) if d.found.is_none())
                });
                if !looking {
                    break;
                }
                vcx.executor().advance_clock(Duration::from_millis(1));
            }
            wb.read_with(vcx, |wb, _| match &wb.forms.dialog {
                Some(Form::Spelling(d)) => d.found.as_ref().map(|f| f.word.clone()),
                _ => None,
            })
        };
        vcx.simulate_keystrokes("f7");
        assert_eq!(asked(vcx).as_deref(), Some("teh"));
        let set = |vcx: &mut gpui::VisualTestContext, to: &str| {
            wb.update(vcx, |wb, _| {
                if let Some(Form::Spelling(d)) = &mut wb.forms.dialog {
                    d.change_to = TextBuffer::new(to);
                }
            });
        };
        set(vcx, "the");
        vcx.simulate_keystrokes("alt-l");
        // Both of them went, the formula's stayed, and A4 is next.
        assert_eq!(asked(vcx).as_deref(), Some("xqzzv"));
        let text = |vcx: &mut gpui::VisualTestContext, cell: &str| {
            wb.read_with(vcx, |wb, _| wb.state.display(cell.parse().unwrap()))
        };
        assert_eq!(text(vcx, "A2").as_deref(), Some("the house and the dog"));
        vcx.simulate_keystrokes("alt-g");
        assert_eq!(asked(vcx), None, "ignored everywhere");
        assert!(!wb.read_with(vcx, |wb, _| wb.is_modal()));
        assert!(vcx.has_pending_prompt(), "it says it is done");
    }
}
