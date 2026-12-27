//! Find and Replace: Excel's dialog of two tabs, searching the book,
//! stepping through matches, listing them all, and replacing.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axcel_core::formula::FormulaLocale;
use axcel_core::{Found, LookIn, Search, SearchOptions, SearchOrder, TextBuffer, Within};
use gpui::{
    App, Context, Div, FocusHandle, MouseButton, MouseDownEvent, ScrollStrategy, SharedString,
    Stateful, Task, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};

use super::dialog_field::{column, row};
use super::document::Notice;
use super::text_input::TextTarget;
use super::{
    Cancel, Confirm, ConfirmUp, Find, FindNext, FindPrevious, Replace, Workbook, colors, controls,
    dialog, widgets,
};
use crate::state::{GridState, Replaced};
use crate::workbook::tokens::TokenStyle;

/// Height of a row of a bar under the formula bar (the note bar's).
const ROW_H: f32 = 32.;
const LABEL_W: f32 = 64.;
/// Excel's Find and Replace is 464 wide: its two labels 73 wide before
/// fields 359 wide, its three option boxes 90 wide after labels 47 wide,
/// and its buttons 79.
const DIALOG_W: f32 = 464.;
const FIELD_LABEL_W: f32 = 73.;
const OPTION_LABEL_W: f32 = 47.;
const OPTION_W: f32 = 90.;
/// The list Find All fills, as high as Excel opens it.
const RESULTS_H: f32 = 110.;
/// The height kept for the status line, so that the dialog does not jump
/// as a query is typed.
const STATUS_H: f32 = 16.;
const DIALOG_CONTEXT: &str = "FindDialog";

/// One of the dialog's text fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Field {
    Query,
    Replacement,
}

/// From how many matches on Find All's list makes only the rows in view.
const MANY_RESULTS: usize = 200;
/// The most cells a book has for its matches to be counted as it is drawn.
const COUNTED_AT_ONCE: usize = 20_000;

/// What matches are looked for, and in what.
#[derive(Clone, PartialEq)]
struct Sought {
    search: Search,
    within: Within,
    revision: u64,
}

/// The matches last found, and what they were found for.
struct Matches {
    sought: Sought,
    found: Arc<Vec<Found>>,
}

/// Matches being looked for in the background, until this is dropped.
struct Counting {
    sought: Sought,
    stop: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Counting {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What Find All listed.
struct Results {
    found: Arc<Vec<Found>>,
    /// The row chosen.
    picked: usize,
    scroll: UniformListScrollHandle,
}

pub(super) struct FindDialog {
    open: bool,
    /// On the Replace tab.
    replacing: bool,
    /// Showing Within, Search, Look in and the two checkboxes.
    options_shown: bool,
    query: TextBuffer,
    replacement: TextBuffer,
    /// The field typing goes to.
    field: Field,
    focus: FocusHandle,
    options: SearchOptions,
    all_sheets: bool,
    /// Kept between frames for the match count.
    matches: Option<Matches>,
    counting: Option<Counting>,
    results: Option<Results>,
}

impl FindDialog {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            open: false,
            replacing: false,
            options_shown: false,
            query: TextBuffer::default(),
            replacement: TextBuffer::default(),
            field: Field::Query,
            focus: cx.focus_handle(),
            options: SearchOptions::default(),
            all_sheets: false,
            matches: None,
            counting: None,
            results: None,
        }
    }

    /// The search the dialog describes, or `None` with no query. Replacing
    /// works on what was typed, so the Replace tab always looks in
    /// formulas, as Excel's does. Formulas are read and replaced in
    /// `language`, as the formula bar shows them.
    fn search(&self, language: FormulaLocale) -> Option<Search> {
        let mut options = SearchOptions {
            language,
            ..self.options
        };
        if self.replacing {
            options.look_in = LookIn::Formulas;
        }
        Search::new(self.query.text(), options)
    }

    /// The field typing goes to. The two share the dialog's focus, so
    /// whichever is asked for stands for the current one.
    pub(super) fn buffer(&mut self, _field: Field) -> &mut TextBuffer {
        match self.current() {
            Field::Query => &mut self.query,
            Field::Replacement => &mut self.replacement,
        }
    }

    pub(super) fn buffer_ref(&self, _field: Field) -> &TextBuffer {
        match self.current() {
            Field::Query => &self.query,
            Field::Replacement => &self.replacement,
        }
    }

    pub(super) fn focus_handle(&self, _field: Field) -> &FocusHandle {
        &self.focus
    }

    /// The current field: the Find tab has only the one.
    fn current(&self) -> Field {
        if self.replacing {
            self.field
        } else {
            Field::Query
        }
    }
}

impl Workbook {
    /// Shows Find and Replace (on its Replace tab when `replace`) and
    /// puts the caret in Find what.
    pub(super) fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.commit() {
            cx.notify();
            return;
        }
        self.find.open = true;
        self.find.replacing = replace;
        self.find.field = Field::Query;
        self.find.query.select_all();
        window.focus(&self.find.focus, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.results = None;
        self.find.counting = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn edit_find(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut FindDialog)) {
        f(&mut self.find);
        cx.notify();
    }

    fn query_text(&self) -> String {
        self.find.query.text().to_owned()
    }

    /// Goes to the next (or previous) match. With nothing to search for,
    /// opens Find and Replace instead.
    pub(super) fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.find.search(self.state.formula_locale()) else {
            self.open_find(self.find.replacing, window, cx);
            return;
        };
        if let Some(found) = self.found_already(&search) {
            let to = self.state.find_step_among(&search, &found, forward);
            self.stepped(to, cx);
            return;
        }
        let within = self.state.search_scope(self.find.all_sheets);
        self.work(
            "Searching",
            window,
            cx,
            move |s| s.find_step(&search, within, forward),
            |this, to, _, cx| this.stepped(to, cx),
        );
    }

    /// Says so when stepping to a match found none.
    fn stepped(&mut self, to: Option<Found>, cx: &mut Context<Self>) {
        self.notice = match to {
            Some(_) => None,
            None if self.state.error().is_some() => None,
            None => Some(self.no_matches()),
        };
        // Going there may have entered what was being typed.
        self.calculate_what_is_due(cx);
        cx.notify();
    }

    fn no_matches(&self) -> Notice {
        Notice::info(format!(
            "No matches for \u{201c}{}\u{201d}",
            self.query_text()
        ))
    }

    /// What `search` is to look in now.
    fn sought(&self, search: &Search) -> Sought {
        Sought {
            search: search.clone(),
            within: self.state.search_scope(self.find.all_sheets),
            revision: self.state.revision(),
        }
    }

    /// The matches of `search`, if they were counted already.
    fn found_already(&self, search: &Search) -> Option<Arc<Vec<Found>>> {
        // An entry in progress is about to change them.
        if self.state.editor().is_some() {
            return None;
        }
        let matches = self.find.matches.as_ref()?;
        (matches.sought == self.sought(search)).then(|| matches.found.clone())
    }

    /// Find All: lists every match under the dialog's buttons, as Excel
    /// does, and goes to the first.
    fn find_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.find.search(self.state.formula_locale()) else {
            return;
        };
        if let Some(found) = self.found_already(&search) {
            self.found_all(found, cx);
            return;
        }
        let within = self.state.search_scope(self.find.all_sheets);
        self.work(
            "Searching",
            window,
            cx,
            move |s| Arc::new(search.find_all(&s.book, within)),
            |this, found, _, cx| this.found_all(found, cx),
        );
    }

    fn found_all(&mut self, found: Arc<Vec<Found>>, cx: &mut Context<Self>) {
        if let Some(first) = found.first().copied() {
            self.state.go_to(first);
            self.notice = None;
        } else {
            self.notice = Some(self.no_matches());
        }
        self.find.results = Some(Results {
            found,
            picked: 0,
            scroll: UniformListScrollHandle::new(),
        });
        self.calculate_what_is_due(cx);
        cx.notify();
    }

    /// Chooses a row of Find All's list and goes to its cell.
    fn pick_found(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(results) = &mut self.find.results else {
            return;
        };
        if let Some(to) = results.found.get(at).copied() {
            results.picked = at;
            results.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
            self.state.go_to(to);
        }
        cx.notify();
    }

    fn replace(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.find.search(self.state.formula_locale()) else {
            return;
        };
        let within = self.state.search_scope(self.find.all_sheets);
        let with = self.find.replacement.text().to_owned();
        if self.is_modal() {
            return;
        }
        let run = move |s: &mut GridState| {
            let done = if all {
                s.replace_all(&search, within, &with)
            } else {
                s.replace_current(&search, within, &with)
            };
            // Nothing replaced: was there anything to find?
            let any = done != Replaced::default() || !search.find_all(&s.book, within).is_empty();
            (done, any)
        };
        self.work(
            "Replacing",
            window,
            cx,
            run,
            move |this, (done, any), _, cx| {
                this.replaced(all, done, any, cx);
            },
        );
    }

    /// Says what a replacement did; `any` is whether there was a match.
    fn replaced(&mut self, all: bool, done: Replaced, any: bool, cx: &mut Context<Self>) {
        self.find.results = None;
        let Replaced { cells, invalid } = done;
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let skipped = (invalid > 0).then(|| {
            format!(
                "{invalid} cell{} left alone: the result would not be a valid formula",
                plural(invalid)
            )
        });
        self.notice = match (cells, skipped) {
            (0, Some(skipped)) => Some(Notice::error(skipped)),
            (n, Some(skipped)) => Some(Notice::error(format!(
                "Replaced {n} cell{}; {skipped}",
                plural(n)
            ))),
            (0, None) => (!any).then(|| self.no_matches()),
            (n, None) if all => Some(Notice::info(format!("Replaced {n} cell{}", plural(n)))),
            (_, None) => None,
        };
        cx.notify();
    }

    /// The dialog's actions, which work wherever the focus is.
    pub(super) fn find_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &Find, window, cx| this.open_find(false, window, cx)))
            .on_action(
                cx.listener(|this, _: &Replace, window, cx| this.open_find(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FindNext, window, cx| this.find_step(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &FindPrevious, window, cx| this.find_step(false, window, cx)),
            )
    }

    /// "3 of 12": where the active cell is among the matches. In a large
    /// book they are counted in the background, and this says so until
    /// they are.
    fn match_count(&mut self, cx: &mut Context<Self>) -> String {
        let Some(search) = self.find.search(self.state.formula_locale()) else {
            self.find.counting = None;
            return String::new();
        };
        let sought = self.sought(&search);
        let fresh = |m: &Matches| m.sought == sought;
        if !self.find.matches.as_ref().is_some_and(fresh) {
            if self.state.cells_held() > COUNTED_AT_ONCE {
                self.count_matches(sought, cx);
                return "Searching\u{2026}".to_owned();
            }
            let found = search.find_all(&self.state.book, sought.within);
            self.find.matches = Some(Matches {
                sought,
                found: Arc::new(found),
            });
        }
        let Some(m) = &self.find.matches else {
            return String::new();
        };
        let here = self.state.here();
        match (
            m.found.len(),
            m.sought.search.position(&self.state.book, &m.found, here),
        ) {
            (0, _) => "No matches".to_owned(),
            (n, Some(i)) => format!("{} of {n}", i + 1),
            (1, None) => "1 match".to_owned(),
            (n, None) => format!("{n} matches"),
        }
    }

    /// Looks for the matches in the background, unless that is under way,
    /// giving up any search for others.
    fn count_matches(&mut self, sought: Sought, cx: &mut Context<Self>) {
        if self.is_working()
            || self
                .find
                .counting
                .as_ref()
                .is_some_and(|c| c.sought == sought)
        {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (book, what, stopped) = (self.state.book.clone(), sought.clone(), stop.clone());
        let search = cx.background_executor().spawn(async move {
            let found = what.search.find_all_until(&book, what.within, &stopped)?;
            Some(Matches {
                sought: what,
                found: Arc::new(found),
            })
        });
        let task = cx.spawn(async move |this, cx| {
            let Some(matches) = search.await else { return };
            let _ = this.update(cx, |wb, cx| {
                wb.find.matches = Some(matches);
                wb.find.counting = None;
                cx.notify();
            });
        });
        self.find.counting = Some(Counting {
            sought,
            stop,
            _task: task,
        });
    }

    // ---- Rendering -------------------------------------------------------

    /// Excel's Find and Replace: the Find and Replace tabs, Find what and
    /// Replace with, the options Options shows, and Replace All, Replace,
    /// Find All, Find Next and Close. It keeps no clicks off the grid:
    /// like Excel's it stays open while the sheet is worked on.
    pub(super) fn render_find_dialog(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.find.open {
            return None;
        }
        let count = self.match_count(cx);
        Some(dialog::scope(|| self.find_dialog(count, window, cx)))
    }

    fn find_dialog(&self, count: String, window: &Window, cx: &mut Context<Self>) -> Div {
        let d = &self.find;
        let replacing = d.replacing;
        let tabs = [("Find", false), ("Replace", true)].map(|(name, replace)| {
            widgets::tab(name, replacing == replace, cx, move |this, _, cx| {
                this.edit_find(cx, |d| {
                    d.replacing = replace;
                    d.results = None;
                });
            })
        });
        let strip = widgets::tabs("Find and Replace", tabs);

        // A label is made before its control, which takes its access key.
        let labelled = |label: Div, control: Stateful<Div>, width: f32| {
            row()
                .items_center()
                .child(label.w(px(width)).flex_none())
                .child(control)
        };
        let field = |this: &Self, field: Field, name: &str, cx: &mut Context<Self>| {
            let buffer = match field {
                Field::Query => &d.query,
                Field::Replacement => &d.replacement,
            };
            this.dialog_field(
                TextTarget::Find(field),
                name,
                buffer.text(),
                d.current() == field,
                false,
                window,
                cx,
                move |this, _, cx| this.edit_find(cx, |d| d.field = field),
            )
            .flex_1()
        };
        let what_label = dialog::label("Fi&nd what:");
        let what = field(self, Field::Query, "Find what", cx);
        let mut fields = column()
            .gap_1()
            .child(labelled(what_label, what, FIELD_LABEL_W));
        if replacing {
            let with_label = dialog::label("R&eplace with:");
            let with = field(self, Field::Replacement, "Replace with", cx);
            fields = fields.child(labelled(with_label, with, FIELD_LABEL_W));
        }

        let options = d.options_shown.then(|| self.find_options(cx));
        let toggle_label = if d.options_shown {
            "Op&tions <<"
        } else {
            "Op&tions >>"
        };
        let toggle = dialog::button(toggle_label, cx, |this, _, cx| {
            this.edit_find(cx, |d| d.options_shown ^= true);
        });
        let body = column().gap_2().child(fields).child(
            row()
                .items_end()
                .justify_between()
                .child(options.unwrap_or_else(div))
                .child(toggle.min_w(px(controls::BUTTON_W))),
        );

        // Excel's row of buttons: the two that replace stand apart at the
        // left, and are dimmed with nothing to find.
        let can = !d.query.text().is_empty();
        let button = |label: &'static str,
                      cx: &mut Context<Self>,
                      press: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            if can {
                dialog::button(label, cx, press)
            } else {
                dialog::disabled_button(label)
            }
        };
        let replace_buttons = replacing.then(|| {
            dialog::buttons([
                button("Replace &All", cx, |this, window, cx| {
                    this.replace(true, window, cx)
                }),
                button("&Replace", cx, |this, window, cx| {
                    this.replace(false, window, cx)
                }),
            ])
        });
        let find_all = button("F&ind All", cx, |this, window, cx| {
            this.find_all(window, cx)
        });
        let find_next = if can {
            dialog::default_button("&Find Next", cx, |this, window, cx| {
                this.find_step(true, window, cx);
            })
        } else {
            dialog::disabled_button("&Find Next")
        };
        let close = dialog::button("Close", cx, Self::close_find);
        let buttons = div()
            .flex()
            .items_end()
            .justify_between()
            .child(replace_buttons.unwrap_or_else(div))
            .child(dialog::buttons([find_all, find_next, close]));

        let results = d
            .results
            .as_ref()
            .map(|results| self.find_results(results, cx));
        // Where the active cell is among the matches: axcel's own, under
        // the buttons where Excel's status line stands.
        let status = div()
            .h(px(STATUS_H))
            .type_caption()
            .text_color(colors::fg3())
            .child(SharedString::from(count));

        let panel = dialog::panel(
            "Find and Replace",
            DIALOG_W,
            self.bar_height() + 24.,
            window,
            cx,
        )
        .key_context(DIALOG_CONTEXT)
        .track_focus(&self.find.focus)
        .child(strip)
        .child(widgets::page().p_2p5().child(body))
        .child(buttons)
        .children(results)
        .child(status)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                window.focus(&this.find.focus, cx);
                cx.notify();
            }),
        )
        .on_action(cx.listener(|this, _: &Confirm, window, cx| {
            // Enter in Replace with replaces, as it did in the bar.
            if this.find.replacing && this.find.field == Field::Replacement {
                this.replace(false, window, cx);
            } else {
                this.find_step(true, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ConfirmUp, window, cx| this.find_step(false, window, cx)))
        .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_find(window, cx)));
        let panel = self.text_keys(panel, TextTarget::Find(Field::Query), cx);
        // No backdrop: the grid stays in reach while the dialog is open.
        div().absolute().top_0().left_0().child(panel)
    }

    /// What Options shows: Within, Search and Look in, and the two
    /// checkboxes, with Excel's labels and access keys.
    fn find_options(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.find;
        let labelled = |label: Div, control: Stateful<Div>| {
            row()
                .items_center()
                .child(label.w(px(OPTION_LABEL_W)).flex_none())
                .child(control)
        };
        let within_label = dialog::label("Wit&hin:");
        let within = widgets::combo(
            "Within",
            &["Sheet".into(), "Workbook".into()],
            Some(usize::from(d.all_sheets)),
            &[],
            OPTION_W,
            cx,
            |this, at, _, cx| this.edit_find(cx, |d| d.all_sheets = at == 1),
        );
        let search_label = dialog::label("&Search:");
        let search = widgets::combo(
            "Search",
            &["By Rows".into(), "By Columns".into()],
            Some(match d.options.order {
                SearchOrder::ByRows => 0,
                SearchOrder::ByColumns => 1,
            }),
            &[],
            OPTION_W,
            cx,
            |this, at, _, cx| {
                this.edit_find(cx, |d| {
                    d.options.order = if at == 0 {
                        SearchOrder::ByRows
                    } else {
                        SearchOrder::ByColumns
                    };
                });
            },
        );
        let look_label = dialog::label("&Look in:");
        // Replacing looks in formulas only, in Excel too.
        let look_in: &[SharedString] = if d.replacing {
            &["Formulas".into()]
        } else {
            &[
                "Formulas".into(),
                "Values".into(),
                "Notes".into(),
                "Comments".into(),
            ]
        };
        let looking = match (d.replacing, d.options.look_in) {
            (false, LookIn::Values) => 1,
            (false, LookIn::Notes) => 2,
            (false, LookIn::Comments) => 3,
            _ => 0,
        };
        let look = widgets::combo(
            "Look in",
            look_in,
            Some(looking),
            &[],
            OPTION_W,
            cx,
            |this, at, _, cx| {
                this.edit_find(cx, |d| {
                    d.options.look_in = match at {
                        1 => LookIn::Values,
                        2 => LookIn::Notes,
                        3 => LookIn::Comments,
                        _ => LookIn::Formulas,
                    };
                });
            },
        );
        let case = dialog::checkbox("Match &case", d.options.match_case, cx, |this, _, cx| {
            this.edit_find(cx, |d| d.options.match_case ^= true);
        });
        let whole = dialog::checkbox(
            "Match entire cell c&ontents",
            d.options.whole_cell,
            cx,
            |this, _, cx| this.edit_find(cx, |d| d.options.whole_cell ^= true),
        );
        row()
            .gap_2()
            .child(
                column()
                    .gap_1()
                    .child(labelled(within_label, within))
                    .child(labelled(search_label, search))
                    .child(labelled(look_label, look)),
            )
            .child(column().gap_1().child(case).child(whole))
    }

    /// The list Find All fills: each match's sheet, cell and value, and
    /// how many there are. Choosing a row goes to its cell.
    fn find_results(&self, results: &Results, cx: &mut Context<Self>) -> Div {
        let (found, picked) = (&results.found, results.picked);
        let option = |i: usize, cx: &mut Context<Self>| {
            widgets::row(
                i,
                self.found_name(found[i]),
                i == picked,
                i == picked,
                cx,
                move |this, _, cx| this.pick_found(i, cx),
            )
        };
        let list = if found.len() <= MANY_RESULTS {
            widgets::list_box("Found", RESULTS_H).children((0..found.len()).map(|i| option(i, cx)))
        } else {
            // The rows in view are made as they are drawn. The keyboard and
            // screen readers have the chosen one and those beside it, which
            // take no room.
            dialog::new_set();
            let near = picked.saturating_sub(1)..(picked + 2).min(found.len());
            let keyed = div()
                .h_0()
                .overflow_hidden()
                .children(near.map(|i| option(i, cx)));
            let rows = uniform_list(
                "found-rows",
                found.len(),
                cx.processor(|this, range: Range<usize>, _, cx| this.found_rows(range, cx)),
            )
            .track_scroll(&results.scroll)
            .size_full();
            controls::list_box(dialog::list("Found"))
                .h(px(RESULTS_H))
                .child(keyed)
                .child(rows)
        };
        let count = match found.len() {
            1 => "1 cell found".to_owned(),
            n => format!("{n} cells found"),
        };
        column()
            .mt_2()
            .gap_1()
            .child(list)
            .child(div().type_caption().child(SharedString::from(count)))
    }

    /// A match's sheet, cell and value.
    fn found_name(&self, found: Found) -> String {
        let book = &self.state.book;
        let value = book.display(found.sheet, found.at).unwrap_or_default();
        format!("{}!{}  {value}", book.sheet_name(found.sheet), found.at)
    }

    /// The rows `range` of a long list of matches.
    fn found_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let Some(results) = &self.find.results else {
            return Vec::new();
        };
        range
            .filter_map(|i| Some((i, *results.found.get(i)?)))
            .map(|(i, found)| {
                let row = div().id(("found", i));
                controls::list_row(row, i == results.picked, false)
                    .child(SharedString::from(self.found_name(found)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.pick_found(i, cx);
                        }),
                    )
            })
            .collect()
    }

    pub(super) fn row(label: &'static str) -> Div {
        div()
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap_1()
            .pr_2()
            .child(
                // At least the labels' common width, and never wrapped: a
                // longer one ("Comment") takes the room it needs.
                div()
                    .min_w(px(LABEL_W))
                    .flex_none()
                    .whitespace_nowrap()
                    .px_2()
                    .text_color(colors::fg3())
                    .child(label),
            )
    }

    /// A clickable label. Clicks keep the focus where it is.
    pub(super) fn find_button(
        &self,
        label: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let button = div()
            .px_2()
            .py_0p5()
            .radius_medium()
            .border_1()
            .border_color(colors::stroke_control())
            .bg(colors::bg1())
            .whitespace_nowrap()
            .type_body()
            .child(label);
        if !enabled {
            return button.text_color(colors::fg_disabled());
        }
        button
            .cursor_pointer()
            .hover(|d| d.bg(colors::bg1_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    on_click(this, window, cx);
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::{Book, CellRef};
    use gpui::accesskit::Role;
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::workbook::a11y_shell::{Access, seen};
    use crate::workbook::key_bindings;

    fn open(cx: &mut TestAppContext, replace: bool) -> (Entity<Workbook>, &mut VisualTestContext) {
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(Book::new(), None, None, cx));
        vcx.update(|window, cx| {
            let focus = wb.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        wb.update_in(vcx, |wb, window, cx| {
            for (r, text) in ["pear", "apple", "Pear tart", "fig"].iter().enumerate() {
                wb.state.set_cell(CellRef::new(r as u32, 0), text).unwrap();
            }
            wb.open_find(replace, window, cx);
        });
        vcx.run_until_parked();
        (wb, vcx)
    }

    #[gpui::test]
    fn a_large_sheet_is_searched_in_the_background(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx, false);
        wb.update(vcx, |wb, cx| {
            let sheet = wb.state.sheet();
            let edits: Vec<_> = (0..60_000)
                .map(|row| (sheet, CellRef::new(row, 0), format!("pear {row}")))
                .collect();
            let mut book = Book::new();
            book.apply(&edits);
            wb.state = GridState::new(book);
            wb.find.query = TextBuffer::new("PEAR 1");
            cx.notify();
        });
        // Drawn before the count is known, and again once it is.
        vcx.update(|window, cx| wb.update(cx, |wb, cx| wb.find_all(window, cx)));
        wb.read_with(vcx, |wb, _| {
            assert!(wb.is_working() && wb.find.results.is_none())
        });
        vcx.run_until_parked();
        let count = 1 + 10 + 100 + 1000 + 10_000;
        wb.update(vcx, |wb, cx| {
            assert_eq!(wb.find.results.as_ref().unwrap().found.len(), count);
            assert_eq!(wb.match_count(cx), format!("1 of {count}"));
            wb.pick_found(count - 1, cx);
            assert_eq!(wb.state.active(), CellRef::new(19_999, 0));
        });
        vcx.run_until_parked();
        assert!(has(Role::ListBoxOption, "Sheet1!A20000  pear 19999"));
        // With the matches known, stepping is at once.
        vcx.update(|window, cx| wb.update(cx, |wb, cx| wb.find_step(true, window, cx)));
        wb.read_with(vcx, |wb, _| {
            assert!(!wb.is_working());
            assert_eq!(wb.state.active(), CellRef::new(1, 0));
        });
        // A new query is counted while the window goes on.
        wb.update(vcx, |wb, cx| {
            wb.find.query = TextBuffer::new("nothing");
            assert_eq!(wb.match_count(cx), "Searching\u{2026}");
        });
        vcx.run_until_parked();
        wb.update(vcx, |wb, cx| assert_eq!(wb.match_count(cx), "No matches"));
    }

    fn of(role: Role, name: &str) -> Access {
        seen::last_frame()
            .into_iter()
            .find(|a| a.role == role && a.label == name)
            .unwrap_or_else(|| panic!("no {name}"))
    }

    fn has(role: Role, name: &str) -> bool {
        seen::last_frame()
            .iter()
            .any(|a| a.role == role && a.label == name)
    }

    fn keys(vcx: &mut VisualTestContext, keys: &str) {
        vcx.simulate_keystrokes(keys);
        vcx.run_until_parked();
    }

    #[gpui::test]
    fn find_is_excels_dialog_and_enter_steps_through_the_matches(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx, false);
        assert!(has(Role::Dialog, "Find and Replace"));
        assert_eq!(of(Role::Tab, "Find").selected, Some(true));
        assert_eq!(of(Role::Tab, "Replace").selected, Some(false));
        // The Find tab has neither Replace with nor the replacing buttons.
        assert!(!has(Role::TextInput, "Replace with"));
        assert!(!has(Role::Button, "Replace All"));
        // With nothing to find, Find Next and Find All are dimmed.
        assert!(of(Role::Button, "Find Next").disabled);
        assert!(of(Role::Button, "Find All").disabled);
        assert!(of(Role::TextInput, "Find what").current);
        vcx.simulate_input("pear");
        vcx.run_until_parked();
        assert_eq!(
            of(Role::TextInput, "Find what").value.as_deref(),
            Some("pear")
        );
        assert!(!of(Role::Button, "Find Next").disabled);
        // Enter is Find Next, and Shift+Enter goes back.
        keys(vcx, "enter");
        let at = |wb: &Entity<Workbook>, vcx: &mut VisualTestContext| {
            wb.read_with(vcx, |wb, _| wb.state.active())
        };
        assert_eq!(at(&wb, vcx), CellRef::new(2, 0));
        keys(vcx, "enter");
        assert_eq!(at(&wb, vcx), CellRef::new(0, 0));
        keys(vcx, "shift-enter");
        assert_eq!(at(&wb, vcx), CellRef::new(2, 0));
        // Escape closes it and gives the grid the keyboard.
        keys(vcx, "escape");
        assert!(!has(Role::Dialog, "Find and Replace"));
    }

    #[gpui::test]
    fn options_show_excels_choices_and_narrow_the_search(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx, false);
        assert!(!has(Role::ComboBox, "Within"));
        // Alt+T is Options.
        keys(vcx, "alt-t");
        assert_eq!(of(Role::ComboBox, "Within").value.as_deref(), Some("Sheet"));
        assert_eq!(
            of(Role::ComboBox, "Search").value.as_deref(),
            Some("By Rows")
        );
        assert_eq!(
            of(Role::ComboBox, "Look in").value.as_deref(),
            Some("Formulas")
        );
        assert!(has(Role::CheckBox, "Match case"));
        assert!(has(Role::CheckBox, "Match entire cell contents"));
        assert!(has(Role::Button, "Options <<"));
        // Alt+C is Match case: only "Pear tart" has a capital P.
        keys(vcx, "alt-c alt-n");
        vcx.simulate_input("Pear");
        keys(vcx, "enter");
        let at = wb.read_with(vcx, |wb, _| wb.state.active());
        assert_eq!(at, CellRef::new(2, 0));
        keys(vcx, "enter");
        let at = wb.read_with(vcx, |wb, _| wb.state.active());
        assert_eq!(at, CellRef::new(2, 0), "the only match");
    }

    #[gpui::test]
    fn find_all_lists_the_matches_and_a_row_goes_to_its_cell(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx, false);
        vcx.simulate_input("pear");
        keys(vcx, "alt-i");
        let frame = seen::last_frame_but_previews();
        let rows: Vec<&str> = frame
            .iter()
            .filter(|a| a.role == Role::ListBoxOption)
            .map(|a| a.label.as_str())
            .collect();
        assert_eq!(rows, ["Sheet1!A1  pear", "Sheet1!A3  Pear tart"]);
        wb.update_in(vcx, |wb, _, cx| wb.pick_found(1, cx));
        let at = wb.read_with(vcx, |wb, _| wb.state.active());
        assert_eq!(at, CellRef::new(2, 0));
    }

    #[gpui::test]
    fn replace_has_its_own_tab_and_replace_all_is_one_undo(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx, true);
        assert_eq!(of(Role::Tab, "Replace").selected, Some(true));
        assert!(has(Role::TextInput, "Replace with"));
        vcx.simulate_input("pear");
        // Alt+E is Replace with; Alt+A is Replace All.
        keys(vcx, "alt-e");
        assert!(of(Role::TextInput, "Replace with").current);
        vcx.simulate_input("plum");
        keys(vcx, "alt-a");
        let shown = |wb: &Entity<Workbook>, vcx: &mut VisualTestContext, row: u32| {
            wb.read_with(vcx, |wb, _| wb.state.display(CellRef::new(row, 0)))
        };
        assert_eq!(shown(&wb, vcx, 0).as_deref(), Some("plum"));
        assert_eq!(shown(&wb, vcx, 2).as_deref(), Some("plum tart"));
        wb.update_in(vcx, |wb, _, cx| wb.update(cx, |s| s.undo()));
        assert_eq!(shown(&wb, vcx, 0).as_deref(), Some("pear"));
        assert_eq!(shown(&wb, vcx, 2).as_deref(), Some("Pear tart"));
    }
}
