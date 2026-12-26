//! The keys Excel for Windows has that are no command of a menu: the ways
//! to select (F8, Ctrl+Shift+8, Ctrl+[), to repeat (F4), to go from window
//! to window, and the small dialogs they open (Insert, Delete, Paste Name,
//! Create from Selection). They are the same on macOS, where each works
//! with Cmd as well as with Ctrl (see [`super::all_key_bindings`]).

use axcel_core::chart::ChartType;
use axcel_core::{Axis, SpecialCells};
use gpui::{
    App, Context, Div, KeyBinding, Menu, MenuItem, MouseButton, MouseDownEvent, PromptLevel,
    Stateful, Window, actions, div, point, prelude::*, px,
};

use super::document::Notice;
use super::forms::Form;
use super::keyboard::Part;
use super::special_dialog::SelectSpecial;
use super::{
    CONTEXT, Cancel, Confirm, GRID_CONTEXT, TEXT_CONTEXT, Workbook, autosum, charts, clipboard,
    dialog, drawings, format_cells, print, styling, tables,
};
use crate::state::{GridState, LabelEdges, NameInfo, ONE_AREA, SelectMode};

actions!(
    axcel,
    [
        /// F4 and Ctrl+Y: does the last command again.
        RepeatLast,
        /// Ctrl+Q: what can be done with the selection, in a menu.
        QuickAnalysis,
        ExtendSelection,
        AddToSelection,
        SelectRegion,
        SelectActiveCell,
        NextCorner,
        VisibleCellsOnly,
        DirectPrecedents,
        DirectDependents,
        AllPrecedents,
        AllDependents,
        RowDifferences,
        ColumnDifferences,
        CellsWithNotes,
        PageLeft,
        PageRight,
        SelectPageLeft,
        SelectPageRight,
        SelectNextSheet,
        SelectPreviousSheet,
        SelectAllSheets,
        UngroupSheets,
        NextWindow,
        PreviousWindow,
        CopyFormulaAbove,
        CopyValueAbove,
        PasteName,
        CreateNames,
        InsertArgumentNames,
        CommaStyle,
        AccountingStyle,
        ChartOnNewSheet,
        ToggleObjects,
        MinimizeWindow,
        MaximizeWindow,
        ToggleFullScreenRibbon,
        Help,
        Macros,
        VisualBasic,
        Thesaurus,
    ]
);

const HELP: &str = "https://github.com/rahadulx1/axcel/tree/main/docs#readme";
const DIALOG_W: f32 = 232.;
const NAMES_W: f32 = 320.;
const NAMES_H: f32 = 200.;

/// The keys here. Shift with a digit or a sign is reported as either key
/// depending on the platform, so those are bound both ways.
pub(super) fn key_bindings() -> Vec<KeyBinding> {
    let (all, grid) = (Some(CONTEXT), Some(GRID_CONTEXT));
    let special = |what| SelectSpecial { what };
    vec![
        // Selecting.
        KeyBinding::new("f8", ExtendSelection, grid),
        KeyBinding::new("shift-f8", AddToSelection, grid),
        KeyBinding::new("ctrl-shift-8", SelectRegion, grid),
        KeyBinding::new("ctrl-*", SelectRegion, grid),
        KeyBinding::new("ctrl-shift-space", super::SelectAll, grid),
        KeyBinding::new("shift-backspace", SelectActiveCell, grid),
        KeyBinding::new("shift-backspace", super::Backspace, Some(TEXT_CONTEXT)),
        KeyBinding::new("ctrl-.", NextCorner, grid),
        KeyBinding::new("alt-;", VisibleCellsOnly, grid),
        KeyBinding::new("ctrl-[", DirectPrecedents, grid),
        KeyBinding::new("ctrl-]", DirectDependents, grid),
        KeyBinding::new("ctrl-shift-[", AllPrecedents, grid),
        KeyBinding::new("ctrl-{", AllPrecedents, grid),
        KeyBinding::new("ctrl-shift-]", AllDependents, grid),
        KeyBinding::new("ctrl-}", AllDependents, grid),
        KeyBinding::new("ctrl-\\", RowDifferences, grid),
        KeyBinding::new("ctrl-shift-\\", ColumnDifferences, grid),
        KeyBinding::new("ctrl-|", ColumnDifferences, grid),
        KeyBinding::new("ctrl-shift-o", CellsWithNotes, grid),
        KeyBinding::new("ctrl-/", special(SpecialCells::CurrentArray), grid),
        // Moving.
        KeyBinding::new("alt-pageup", PageLeft, all),
        KeyBinding::new("alt-pagedown", PageRight, all),
        KeyBinding::new("alt-shift-pageup", SelectPageLeft, all),
        KeyBinding::new("alt-shift-pagedown", SelectPageRight, all),
        KeyBinding::new("ctrl-shift-pageup", SelectPreviousSheet, all),
        KeyBinding::new("ctrl-shift-pagedown", SelectNextSheet, all),
        KeyBinding::new("ctrl-tab", NextWindow, all),
        KeyBinding::new("ctrl-shift-tab", PreviousWindow, all),
        KeyBinding::new("ctrl-f6", NextWindow, all),
        KeyBinding::new("ctrl-shift-f6", PreviousWindow, all),
        KeyBinding::new("ctrl-g", super::GoTo, all),
        KeyBinding::new("shift-f5", super::Find, all),
        KeyBinding::new("shift-f4", super::FindNext, all),
        KeyBinding::new("ctrl-shift-f4", super::FindPrevious, all),
        // Editing.
        KeyBinding::new("ctrl-y", RepeatLast, all),
        KeyBinding::new("ctrl-'", CopyFormulaAbove, all),
        KeyBinding::new("ctrl-shift-'", CopyValueAbove, all),
        KeyBinding::new("ctrl-\"", CopyValueAbove, all),
        KeyBinding::new("f3", PasteName, all),
        KeyBinding::new("ctrl-shift-f3", CreateNames, all),
        KeyBinding::new("ctrl-shift-a", InsertArgumentNames, all),
        KeyBinding::new("ctrl-q", QuickAnalysis, all),
        // Formatting.
        KeyBinding::new("ctrl-2", styling::ToggleBold, all),
        KeyBinding::new("ctrl-3", styling::ToggleItalic, all),
        KeyBinding::new("ctrl-4", styling::ToggleUnderline, all),
        KeyBinding::new("ctrl-5", styling::ToggleStrikethrough, all),
        KeyBinding::new("ctrl-shift-7", styling::OutsideBorders, all),
        KeyBinding::new("ctrl-&", styling::OutsideBorders, all),
        KeyBinding::new("ctrl-shift--", styling::NoBorders, all),
        KeyBinding::new("ctrl-_", styling::NoBorders, all),
        KeyBinding::new("ctrl-shift-f", font_page(), all),
        KeyBinding::new("ctrl-shift-p", font_page(), all),
        KeyBinding::new("alt-'", super::cell_styles::CellStyles, grid),
        // Charts, tables and review.
        KeyBinding::new("f11", ChartOnNewSheet, all),
        KeyBinding::new("alt-f1", charts::InsertColumnChart, all),
        KeyBinding::new("ctrl-l", tables::InsertTable, all),
        KeyBinding::new("ctrl-shift-f2", super::notes::NewComment, all),
        KeyBinding::new("ctrl-6", ToggleObjects, all),
        KeyBinding::new("f7", super::spelling::Spelling, all),
        KeyBinding::new("shift-f7", Thesaurus, all),
        // Files, windows and macros.
        KeyBinding::new("shift-f12", super::Save, all),
        KeyBinding::new("ctrl-f12", super::Open, all),
        KeyBinding::new("ctrl-f2", print::PrintPreview, all),
        KeyBinding::new("ctrl-f4", super::CloseWindow, all),
        KeyBinding::new("ctrl-f9", MinimizeWindow, all),
        KeyBinding::new("ctrl-f10", MaximizeWindow, all),
        KeyBinding::new("ctrl-shift-f1", ToggleFullScreenRibbon, all),
        KeyBinding::new("f1", Help, all),
        KeyBinding::new("alt-f8", Macros, all),
        KeyBinding::new("alt-f11", VisualBasic, all),
        KeyBinding::new("alt-shift-f1", super::InsertSheet, all),
        KeyBinding::new("menu", super::ContextMenu, all),
    ]
}

fn font_page() -> format_cells::FormatCellsOn {
    format_cells::FormatCellsOn {
        page: format_cells::Tab::Font,
    }
}

/// What a dialog of Insert or Delete does with the cells round the hole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shift {
    /// The cells in the same rows move across.
    Across,
    /// The cells in the same columns move up or down.
    Down,
    Rows,
    Columns,
}

/// Insert, or Delete, open: Ctrl+Shift+= and Ctrl+-.
pub(super) struct ShiftDialog {
    insert: bool,
    how: Shift,
}

/// Paste Name open.
pub(super) struct PasteNameDialog {
    names: Vec<NameInfo>,
    picked: usize,
    /// Pasted into the entry in progress, which stays open.
    editing: bool,
}

impl Workbook {
    /// Commands that take one block of cells say so when several are
    /// selected, before they do anything.
    fn for_one_area(root: Div, cx: &mut Context<Self>) -> Div {
        macro_rules! one_area {
            ($root:expr, [$($action:ty),* $(,)?]) => {
                $root$(.capture_action(cx.listener(|this, _: &$action, window, cx| {
                    this.refuse_areas(window, cx);
                })))*
            };
        }
        one_area!(
            root,
            [
                super::Paste,
                clipboard::PasteValues,
                clipboard::PasteFormats,
                clipboard::PasteTranspose,
                clipboard::PasteSpecialDialog,
                super::InsertCellsDown,
                super::InsertCellsRight,
                super::DeleteCellsUp,
                super::DeleteCellsLeft,
                super::SortAscending,
                super::SortDescending,
                super::sort::SortDialog,
                super::ToggleFilter,
                super::advanced_filter::AdvancedFilter,
                super::advanced_filter::FlashFill,
                super::FillDown,
                super::FillRight,
                super::series_dialog::FillSeries,
                super::ConfirmArray,
                super::duplicates::RemoveDuplicatesDialog,
                super::subtotal::SubtotalDialog,
                super::text_to_columns::TextToColumnsWizard,
                super::what_if::DataTable,
                super::format_painter::FormatPainter,
                super::pivots::InsertPivotTable,
                tables::InsertTable,
                charts::InsertColumnChart,
                charts::InsertBarChart,
                charts::InsertLineChart,
                charts::InsertPieChart,
                charts::InsertScatterChart,
                charts::InsertAreaChart,
                ChartOnNewSheet,
                CreateNames,
            ]
        )
    }

    fn refuse_areas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let elsewhere = matches!(
            self.keyboard_owner(window),
            Part::Question
                | Part::Dialog
                | Part::Backstage
                | Part::Search
                | Part::NameBox
                | Part::Entry
        );
        if self.state.has_areas() && self.state.editor().is_none() && !elsewhere {
            self.notice = Some(Notice::error(ONE_AREA));
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn on_excel_keys(root: Div, cx: &mut Context<Self>) -> Div {
        let root = Self::for_one_area(root, cx);
        macro_rules! select {
            ($root:expr, { $($action:ty => $body:expr),* $(,)? }) => {
                $root$(.on_action(cx.listener(|this, _: &$action, _, cx| {
                    if this.state.editor().is_none() {
                        this.update(cx, $body);
                    }
                })))*
            };
        }
        let root = select!(root, {
            ExtendSelection => |s| s.toggle_select_mode(SelectMode::Extend),
            AddToSelection => |s| s.toggle_select_mode(SelectMode::Add),
            SelectRegion => GridState::select_region,
            SelectActiveCell => GridState::select_active_only,
            NextCorner => GridState::next_corner,
            PageLeft => |s| s.page_across(false, false),
            PageRight => |s| s.page_across(true, false),
            SelectPageLeft => |s| s.page_across(false, true),
            SelectPageRight => |s| s.page_across(true, true),
        });
        macro_rules! special {
            ($root:expr, { $($action:ty => $what:expr),* $(,)? }) => {
                $root$(.on_action(cx.listener(|this, _: &$action, _, cx| {
                    if !this.is_modal() {
                        this.select_special($what, cx);
                    }
                })))*
            };
        }
        let root = special!(root, {
            VisibleCellsOnly => SpecialCells::VisibleOnly,
            RowDifferences => SpecialCells::RowDifferences,
            ColumnDifferences => SpecialCells::ColumnDifferences,
            CellsWithNotes => SpecialCells::Notes,
        });
        root.on_action(cx.listener(|this, _: &DirectPrecedents, window, cx| {
            this.select_linked(true, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &AllPrecedents, window, cx| {
            this.select_linked(true, true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &DirectDependents, window, cx| {
            this.select_linked(false, false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &AllDependents, window, cx| {
            this.select_linked(false, true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectNextSheet, _, cx| {
            this.update(cx, |s| s.extend_group(true));
        }))
        .on_action(cx.listener(|this, _: &SelectPreviousSheet, _, cx| {
            this.update(cx, |s| s.extend_group(false));
        }))
        .on_action(cx.listener(|this, _: &SelectAllSheets, _, cx| {
            this.update(cx, GridState::group_all);
        }))
        .on_action(cx.listener(|this, _: &UngroupSheets, _, cx| {
            this.update(cx, GridState::ungroup_sheets);
        }))
        .on_action(cx.listener(|_, _: &NextWindow, window, cx| go_to_window(1, window, cx)))
        .on_action(cx.listener(|_, _: &PreviousWindow, window, cx| go_to_window(-1, window, cx)))
        .on_action(cx.listener(|this, _: &RepeatLast, window, cx| this.repeat_last(window, cx)))
        .on_action(cx.listener(|this, _: &CopyFormulaAbove, window, cx| {
            this.copy_above(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &CopyValueAbove, window, cx| {
            this.copy_above(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &InsertArgumentNames, _, cx| {
            this.update(cx, |s| {
                s.insert_argument_names();
            });
        }))
        .on_action(cx.listener(|this, _: &PasteName, window, cx| {
            this.open_paste_name(window, cx);
        }))
        .on_action(cx.listener(|this, _: &CreateNames, window, cx| {
            if !this.is_modal() && this.state.commit() {
                let form = Form::CreateNames(this.state.label_edges());
                this.open_form(form, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &QuickAnalysis, window, cx| {
            this.open_quick_analysis(window, cx);
        }))
        .on_action(cx.listener(|this, _: &CommaStyle, _, cx| {
            this.update(cx, |s| s.apply_style_named("Comma"));
        }))
        .on_action(cx.listener(|this, _: &AccountingStyle, _, cx| {
            this.update(cx, |s| s.apply_style_named("Currency"));
        }))
        .on_action(cx.listener(|this, _: &ChartOnNewSheet, _, cx| {
            let mut made = Ok(());
            this.update(cx, |s| made = s.chart_on_new_sheet(ChartType::Column));
            if let Err(why) = made {
                this.notice = Some(Notice::error(why));
                cx.notify();
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleObjects, _, cx| {
            if this.is_modal() {
                return;
            }
            this.drawings.hidden = !this.drawings.hidden;
            this.state.select_drawing(None);
            let say = if this.drawings.hidden {
                "Pictures and charts are hidden. Press Ctrl+6 to show them."
            } else {
                "Pictures and charts are shown."
            };
            this.notice = Some(Notice::info(say));
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| window.minimize_window()))
        .on_action(cx.listener(|_, _: &MaximizeWindow, window, _| window.zoom_window()))
        .on_action(cx.listener(|this, _: &ToggleFullScreenRibbon, window, cx| {
            this.toggle_full_screen_ribbon(window, cx);
        }))
        .on_action(cx.listener(|_, _: &Help, _, cx| cx.open_url(HELP)))
        .on_action(cx.listener(|this, _: &Macros, window, cx| {
            this.say(NO_MACROS, NO_MACROS_WHY, window, cx);
        }))
        .on_action(cx.listener(|this, _: &VisualBasic, window, cx| {
            this.say(NO_MACROS, NO_MACROS_WHY, window, cx);
        }))
        .on_action(cx.listener(|this, _: &Thesaurus, window, cx| {
            this.say(
                "Axcel has no thesaurus",
                "Spelling (F7) checks the words of a sheet.",
                window,
                cx,
            );
        }))
    }

    /// Says something that needs no answer.
    pub(super) fn say(
        &self,
        headline: &str,
        detail: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_modal() {
            return;
        }
        let detail = Some(detail).filter(|d| !d.is_empty());
        let answer = window.prompt(PromptLevel::Info, headline, detail, &["OK"], cx);
        cx.spawn(async move |_, _| {
            let _ = answer.await;
        })
        .detach();
    }

    /// Ctrl+A: in a formula after a function's name, its arguments; in an
    /// entry, the text; else the data round the active cell, then the
    /// sheet.
    pub(super) fn select_all_or_arguments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_modal() {
            return;
        }
        if self.state.function_before_caret().is_some() {
            self.open_function(window, cx);
        } else if self.state.editor().is_some() {
            self.update(cx, GridState::select_all);
        } else {
            self.update(cx, GridState::select_all_in_steps);
        }
    }

    /// Whether what is typed goes in a box beside the grid (Search, the
    /// Name Box, Find or a dialog): keys that write in cells are not for
    /// the grid then.
    fn typing_in_a_box(&self, window: &Window) -> bool {
        matches!(
            self.keyboard_owner(window),
            Part::Question | Part::Dialog | Part::Backstage | Part::Search | Part::NameBox
        ) || self.ribbon_text_focus().is_focused(window)
    }

    /// Ctrl+' and Ctrl+Shift+': the formula or the value above.
    fn copy_above(&mut self, value: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_modal() && !self.typing_in_a_box(window) {
            self.edit_active(move |s| s.copy_from_above(value), window, cx);
        }
    }

    /// F4 and Ctrl+Y.
    pub(super) fn repeat_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_modal() || self.typing_in_a_box(window) {
            return;
        }
        if !self.state.can_redo() && !self.state.can_repeat() {
            self.notice = Some(Notice::info("There is nothing to repeat."));
            cx.notify();
            return;
        }
        if self.state.can_redo() {
            self.ribbon_restoring();
        }
        self.expect_selection();
        self.work_refusable("Repeating", window, cx, GridState::redo_or_repeat);
    }

    /// F9 while an entry is typed: its value takes the formula's place.
    pub(super) fn evaluate_entry(&mut self, cx: &mut Context<Self>) {
        let mut done = Ok(());
        self.update(cx, |s| done = s.evaluate_in_entry());
        if let Err(why) = done {
            self.notice = Some(Notice::error(why));
            cx.notify();
        }
    }

    pub(super) fn select_linked(
        &mut self,
        precedents: bool,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.work_refusable("Searching", window, cx, move |s| {
            s.select_linked(precedents, all)
        });
    }

    // ---- Insert and Delete ------------------------------------------------

    /// Ctrl+Shift+= and Ctrl+-: whole rows or columns selected are
    /// inserted or deleted at once; for cells Excel asks what is to move.
    pub(super) fn insert_or_delete(
        &mut self,
        insert: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_modal() {
            return;
        }
        let (cols, rows) = self.state.whole_lines();
        if cols || rows {
            self.edit_lines(insert, None, window, cx);
            return;
        }
        let selection = self.state.selection();
        // The way that moves fewer cells is offered first, as in Excel.
        let how = match insert {
            true if selection.rows() > selection.cols() => Shift::Across,
            true => Shift::Down,
            false if selection.cols() > selection.rows() => Shift::Down,
            false => Shift::Across,
        };
        self.open_form(Form::Shift(ShiftDialog { insert, how }), window, cx);
    }

    fn apply_shift_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Form::Shift(d)) = &self.forms.dialog else {
            return;
        };
        let (insert, how) = (d.insert, d.how);
        self.close_form(window, cx);
        match how {
            Shift::Rows => self.edit_lines(insert, Some(Axis::Rows), window, cx),
            Shift::Columns => self.edit_lines(insert, Some(Axis::Cols), window, cx),
            _ if self.state.has_areas() => {
                self.notice = Some(Notice::error(ONE_AREA));
                cx.notify();
            }
            Shift::Down => self.shift_cells(insert, Axis::Rows, window, cx),
            Shift::Across => self.shift_cells(insert, Axis::Cols, window, cx),
        }
    }

    pub(super) fn shift_panel(
        &self,
        d: &ShiftDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (title, across, down) = if d.insert {
            ("Insert", "Shift cells r&ight", "Shift cells &down")
        } else {
            ("Delete", "Shift cells &left", "Shift cells &up")
        };
        let mut choice = |label: &'static str, how: Shift| {
            dialog::choice(label, d.how == how, cx, move |this, _, cx| {
                if let Some(Form::Shift(d)) = &mut this.forms.dialog {
                    d.how = how;
                }
                cx.notify();
            })
        };
        let choices = [
            choice(across, Shift::Across),
            choice(down, Shift::Down),
            choice("Entire &row", Shift::Rows),
            choice("Entire &column", Shift::Columns),
        ];
        let choices = dialog::group(title, choices).flex_col().items_start();
        self.form_panel(title, DIALOG_W, window, cx)
            .child(choices.mt_1())
            .child(dialog::buttons([
                dialog::default_button("OK", cx, Self::apply_shift_dialog),
                dialog::button("Cancel", cx, Self::close_form),
            ]))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.apply_shift_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_form(window, cx)))
    }

    // ---- Names -------------------------------------------------------------

    fn open_paste_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_modal() {
            return;
        }
        let names = self.state.name_list();
        if names.is_empty() {
            self.notice = Some(Notice::info("The workbook has no names to paste."));
            cx.notify();
            return;
        }
        let editing = self.state.editor().is_some();
        let form = Form::PasteName(PasteNameDialog {
            names,
            picked: 0,
            editing,
        });
        // An entry in progress stays open for the name.
        self.show_form(form, None, window, cx);
    }

    fn apply_paste_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Form::PasteName(d)) = &self.forms.dialog else {
            return;
        };
        let name = d.names.get(d.picked).map(|n| n.name.clone());
        self.close_form(window, cx);
        if let Some(name) = name {
            self.edit_active(move |s| s.paste_name(&name), window, cx);
        }
    }

    fn paste_name_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_form(window, cx);
        self.update(cx, GridState::paste_name_list);
    }

    pub(super) fn paste_name_panel(
        &self,
        d: &PasteNameDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let rows: Vec<_> = d
            .names
            .iter()
            .enumerate()
            .map(|(i, info)| {
                let row = div()
                    .px_2()
                    .py_0p5()
                    .when(i == d.picked, |el| el.bg(super::colors::bg1_selected()))
                    .child(info.name.clone());
                let pick = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                    if let Some(Form::PasteName(d)) = &mut this.forms.dialog {
                        d.picked = i;
                    }
                    cx.notify();
                };
                let chosen = i == d.picked;
                dialog::option(row, i, info.name.clone(), chosen, chosen, cx, pick).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if event.click_count == 2 {
                            this.apply_paste_name(window, cx);
                        }
                    }),
                )
            })
            .collect();
        let list = dialog::list("Paste name")
            .h(px(NAMES_H))
            .overflow_y_scroll()
            .border_1()
            .border_color(super::colors::stroke_accessible())
            .children(rows);
        let mut buttons = Vec::new();
        if !d.editing {
            buttons.push(dialog::button("Paste &List", cx, Self::paste_name_list));
        }
        buttons.push(dialog::default_button("OK", cx, Self::apply_paste_name));
        buttons.push(dialog::button("Cancel", cx, Self::close_form));
        self.form_panel("Paste Name", NAMES_W, window, cx)
            .child(list)
            .child(dialog::buttons(buttons))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.apply_paste_name(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_form(window, cx)))
    }

    fn apply_create_names(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Form::CreateNames(edges)) = &self.forms.dialog else {
            return;
        };
        let edges = *edges;
        self.close_form(window, cx);
        let mut made = Ok(0);
        self.update(cx, |s| made = s.create_names(edges));
        self.notice = Some(match made {
            Ok(1) => Notice::info("1 name created."),
            Ok(n) => Notice::info(format!("{n} names created.")),
            Err(why) => Notice::error(why),
        });
        cx.notify();
    }

    pub(super) fn create_names_panel(
        &self,
        edges: LabelEdges,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut check = |label: &'static str, of: fn(&mut LabelEdges) -> &mut bool| {
            let mut now = edges;
            let on = *of(&mut now);
            dialog::checkbox(label, on, cx, move |this, _, cx| {
                if let Some(Form::CreateNames(edges)) = &mut this.forms.dialog {
                    *of(edges) ^= true;
                }
                cx.notify();
            })
        };
        let checks = [
            check("&Top row", |e| &mut e.top),
            check("&Left column", |e| &mut e.left),
            check("&Bottom row", |e| &mut e.bottom),
            check("&Right column", |e| &mut e.right),
        ];
        self.form_panel("Create Names from Selection", DIALOG_W + 40., window, cx)
            .child(dialog::section("Create names from values in the:"))
            .child(super::dialog_field::column().mt_1().children(checks))
            .child(dialog::buttons([
                dialog::default_button("OK", cx, Self::apply_create_names),
                dialog::button("Cancel", cx, Self::close_form),
            ]))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.apply_create_names(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.close_form(window, cx)))
    }

    // ---- Quick Analysis ----------------------------------------------------

    fn open_quick_analysis(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_modal() || !self.state.commit() {
            cx.notify();
            return;
        }
        // A cell in a list stands for the list, as in Excel.
        if self.state.selection_is_cell() && !self.state.has_areas() {
            self.update(cx, GridState::select_region);
        }
        let empty = self
            .state
            .book
            .inputs_in(self.state.sheet(), self.state.selection())
            .is_empty();
        if empty {
            self.notice = Some(Notice::info("Select cells with data to analyse them."));
            cx.notify();
            return;
        }
        let Some((left, bottom)) = self.below_active_cell() else {
            return;
        };
        window.focus(&self.focus, cx);
        self.open_menu(quick_items(), point(px(left + 12.), px(bottom - 4.)), cx);
        self.show_menu_cues();
    }
}

const NO_MACROS: &str = "Axcel does not run macros";
const NO_MACROS_WHY: &str =
    "A workbook's macros are not run or edited. This keeps files from others from running code.";

/// The menu of Quick Analysis, by Excel's five tabs.
fn quick_items() -> Vec<MenuItem> {
    let submenu = |name: &'static str, items: Vec<MenuItem>| {
        MenuItem::submenu(Menu {
            disabled: false,
            name: name.into(),
            items,
        })
    };
    vec![
        submenu("Formatting", super::ribbon_actions::conditional_menu()),
        submenu("Charts", charts::insert_items()),
        submenu("Totals", autosum::menu_items()),
        submenu(
            "Tables",
            vec![
                MenuItem::action("Table", tables::InsertTable),
                MenuItem::action("PivotTable", super::pivots::InsertPivotTable),
            ],
        ),
        submenu(
            "Sparklines",
            vec![
                MenuItem::action("Line", drawings::LineSparklines),
                MenuItem::action("Column", drawings::ColumnSparklines),
                MenuItem::action("Win/Loss", drawings::WinLossSparklines),
            ],
        ),
    ]
}

/// Ctrl+Tab and Ctrl+F6: brings the window after (or before) this one to
/// the front, in the order they were opened.
fn go_to_window(by: isize, window: &Window, cx: &mut App) {
    let own = window.window_handle();
    let mut all: Vec<_> = cx
        .windows()
        .into_iter()
        .filter(|w| w.downcast::<Workbook>().is_some())
        .collect();
    all.sort_by_key(|w| w.window_id());
    let Some(at) = all.iter().position(|w| *w == own) else {
        return;
    };
    let next = all[(at as isize + by).rem_euclid(all.len() as isize) as usize];
    if next != own {
        cx.defer(move |cx| {
            let _ = next.update(cx, |_, window, _| window.activate_window());
        });
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::Book;
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::workbook::all_key_bindings;

    /// A window on `cells` with the grid focused, with every key of the
    /// platform the test runs on.
    fn open<'a>(
        cells: &[(&str, &str)],
        cx: &'a mut TestAppContext,
    ) -> (Entity<Workbook>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            let keys = all_key_bindings(cx);
            cx.bind_keys(keys);
        });
        let mut book = Book::new();
        let sheet = book.first_sheet();
        for (cell, input) in cells {
            book.set_input(sheet, cell.parse().unwrap(), input).unwrap();
        }
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(book, None, None, cx));
        vcx.update(|window, cx| {
            window.activate_window();
            let focus = wb.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        vcx.run_until_parked();
        (wb, vcx)
    }

    fn press(vcx: &mut VisualTestContext, keys: &str) {
        vcx.simulate_keystrokes(keys);
        vcx.run_until_parked();
    }

    fn go(wb: &Entity<Workbook>, vcx: &mut VisualTestContext, cell: &str) {
        wb.update(vcx, |wb, _| wb.state.select(cell.parse().unwrap(), false));
    }

    fn selected(wb: &Entity<Workbook>, vcx: &mut VisualTestContext) -> String {
        wb.read_with(vcx, |wb, _| {
            let areas: Vec<_> = wb.state.areas().iter().map(ToString::to_string).collect();
            areas.join(",")
        })
    }

    fn input(wb: &Entity<Workbook>, vcx: &mut VisualTestContext, cell: &str) -> String {
        wb.read_with(vcx, |wb, _| {
            let input = wb.state.input(cell.parse().unwrap());
            input.map(|i| i.into_owned()).unwrap_or_default()
        })
    }

    fn notice(wb: &Entity<Workbook>, vcx: &mut VisualTestContext) -> String {
        wb.read_with(vcx, |wb, _| {
            wb.notice
                .as_ref()
                .map(|n| n.text.clone())
                .unwrap_or_default()
        })
    }

    const TABLE: &[(&str, &str)] = &[
        ("A1", "Item"),
        ("B1", "Cost"),
        ("A2", "pen"),
        ("B2", "2"),
        ("A3", "ink"),
        ("B3", "=B2*3"),
        ("D9", "far"),
    ];

    /// The commands each key of Excel for Windows runs, wherever axcel
    /// runs. A key missing here did nothing, or something else, once.
    #[gpui::test]
    fn the_keys_of_excel_are_bound_on_every_system(cx: &mut TestAppContext) {
        let keymap = gpui::Keymap::new(cx.update(|cx| all_key_bindings(cx)));
        let grid = gpui::KeyContext::parse("Workbook grid").unwrap();
        for (keys, action) in [
            ("ctrl--", "DeleteLines"),
            ("ctrl-shift-=", "InsertLines"),
            ("ctrl-q", "QuickAnalysis"),
            ("ctrl-shift--", "NoBorders"),
            ("ctrl-g", "GoTo"),
            ("ctrl-a", "SelectAll"),
            ("f8", "ExtendSelection"),
            ("shift-f8", "AddToSelection"),
            ("end", "End"),
            ("ctrl-shift-8", "SelectRegion"),
            ("ctrl-shift-space", "SelectAll"),
            ("shift-backspace", "SelectActiveCell"),
            ("ctrl-.", "NextCorner"),
            ("alt-;", "VisibleCellsOnly"),
            ("ctrl-[", "DirectPrecedents"),
            ("ctrl-]", "DirectDependents"),
            ("ctrl-shift-[", "AllPrecedents"),
            ("ctrl-shift-]", "AllDependents"),
            ("ctrl-\\", "RowDifferences"),
            ("ctrl-shift-\\", "ColumnDifferences"),
            ("ctrl-shift-o", "CellsWithNotes"),
            ("alt-pageup", "PageLeft"),
            ("alt-pagedown", "PageRight"),
            ("ctrl-pagedown", "NextSheet"),
            ("ctrl-shift-pageup", "SelectPreviousSheet"),
            ("ctrl-shift-pagedown", "SelectNextSheet"),
            ("ctrl-tab", "NextWindow"),
            ("ctrl-f6", "NextWindow"),
            ("f5", "GoTo"),
            ("shift-f5", "Find"),
            ("shift-f4", "FindNext"),
            ("ctrl-h", "Replace"),
            ("f4", "ToggleAbsolute"),
            ("ctrl-y", "RepeatLast"),
            ("ctrl-'", "CopyFormulaAbove"),
            ("ctrl-shift-'", "CopyValueAbove"),
            ("f3", "PasteName"),
            ("ctrl-f3", "NameManager"),
            ("ctrl-shift-f3", "CreateNames"),
            ("ctrl-shift-a", "InsertArgumentNames"),
            ("alt-down", "ShowListChoices"),
            ("f9", "CalculateNow"),
            ("ctrl-2", "ToggleBold"),
            ("ctrl-3", "ToggleItalic"),
            ("ctrl-4", "ToggleUnderline"),
            ("ctrl-5", "ToggleStrikethrough"),
            ("ctrl-6", "ToggleObjects"),
            ("ctrl-shift-7", "OutsideBorders"),
            ("ctrl-shift-f", "FormatCellsOn"),
            ("ctrl-shift-p", "FormatCellsOn"),
            ("alt-'", "CellStyles"),
            ("f11", "ChartOnNewSheet"),
            ("alt-f1", "InsertColumnChart"),
            ("ctrl-l", "InsertTable"),
            ("ctrl-t", "InsertTable"),
            ("f7", "Spelling"),
            ("shift-f7", "Thesaurus"),
            ("ctrl-shift-f2", "NewComment"),
            ("shift-f12", "Save"),
            ("ctrl-f12", "Open"),
            ("ctrl-f2", "PrintPreview"),
            ("ctrl-f4", "CloseWindow"),
            ("ctrl-f9", "MinimizeWindow"),
            ("ctrl-f10", "MaximizeWindow"),
            ("ctrl-f1", "ToggleRibbon"),
            ("ctrl-shift-f1", "ToggleFullScreenRibbon"),
            ("f1", "Help"),
            ("alt-f8", "Macros"),
            ("alt-f11", "VisualBasic"),
            ("alt-shift-f1", "InsertSheet"),
            ("ctrl-alt-=", "ZoomIn"),
            ("ctrl-alt--", "ZoomOut"),
            ("menu", "ContextMenu"),
            ("shift-f10", "ContextMenu"),
            ("ctrl-shift-0", "UnhideColumns"),
            ("alt-q", "Search"),
            ("alt", "FocusRibbon"),
        ] {
            let input = [gpui::Keystroke::parse(keys).unwrap()];
            let (found, _) = keymap.bindings_for_input(&input, std::slice::from_ref(&grid));
            let name = found.first().map(|b| b.action().name());
            let short = name.and_then(|n| n.rsplit("::").next());
            assert_eq!(short, Some(action), "{keys}");
        }
    }

    #[gpui::test]
    fn keys_pressed_in_a_box_write_nothing_in_the_grid(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        go(&wb, vcx, "D2");
        vcx.simulate_input("5");
        press(vcx, "enter");
        let steps = wb.read_with(vcx, |wb, _| wb.state.undo_len());
        for box_ in ["search", "name", "find"] {
            wb.update_in(vcx, |wb, window, cx| match box_ {
                "search" => wb.open_search(window, cx),
                "name" => window.focus(&wb.name_box_focus, cx),
                _ => window.dispatch_action(Box::new(super::super::Find), cx),
            });
            vcx.run_until_parked();
            for key in ["ctrl-y", "f4", "ctrl-'", "ctrl-shift-'"] {
                press(vcx, key);
                wb.read_with(vcx, |wb, _| {
                    assert_eq!(wb.state.undo_len(), steps, "{key} in {box_}");
                    assert!(wb.state.editor().is_none(), "{key} in {box_}");
                });
            }
            press(vcx, "escape");
            wb.update_in(vcx, |wb, window, cx| window.focus(&wb.focus, cx));
        }
        // In the grid they are the grid's.
        press(vcx, "ctrl-y");
        assert_eq!(input(&wb, vcx, "D3"), "5");
    }

    /// F3 lists the names there are: the arrows choose one and Enter puts
    /// it in the cell, or in the formula being typed.
    #[gpui::test]
    fn f3_lists_the_names_and_pastes_the_one_chosen(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        wb.update(vcx, |wb, _| {
            wb.state.define_name("Alpha", None, "Sheet1!$B$2").unwrap();
            wb.state.define_name("Beta", None, "Sheet1!$B$3").unwrap();
        });
        go(&wb, vcx, "D2");
        press(vcx, "f3");
        assert!(wb.read_with(vcx, |wb, _| wb.is_modal()), "the list is up");
        press(vcx, "escape");
        assert!(!wb.read_with(vcx, |wb, _| wb.is_modal()));
        assert_eq!(input(&wb, vcx, "D2"), "");
        press(vcx, "f3 down enter");
        press(vcx, "enter");
        assert_eq!(input(&wb, vcx, "D2"), "=Beta");
        go(&wb, vcx, "D3");
        vcx.simulate_input("=1+");
        press(vcx, "f3 enter");
        press(vcx, "enter");
        assert_eq!(input(&wb, vcx, "D3"), "=1+Alpha");
    }

    /// Ctrl+Backspace scrolls back to the active cell and changes nothing.
    #[gpui::test]
    fn ctrl_backspace_brings_the_active_cell_back(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        go(&wb, vcx, "A2");
        let steps = wb.update(vcx, |wb, _| {
            wb.state.scroll_to(axcel_core::Axis::Rows, 5000);
            wb.state.scroll_to(axcel_core::Axis::Cols, 40);
            assert!(wb.state.origin().row > 1000);
            wb.state.undo_len()
        });
        press(vcx, "ctrl-backspace");
        wb.read_with(vcx, |wb, _| {
            assert!(wb.state.origin().row <= 1 && wb.state.origin().col == 0);
            assert_eq!(wb.state.undo_len(), steps);
        });
        assert_eq!(input(&wb, vcx, "A2"), "pen");
    }

    #[gpui::test]
    fn insert_and_delete_ask_what_to_move(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        go(&wb, vcx, "A2");
        press(vcx, "ctrl--");
        assert!(wb.read_with(vcx, |wb, _| wb.is_modal()), "Delete asks");
        assert_eq!(input(&wb, vcx, "A2"), "pen");
        press(vcx, "alt-u enter");
        assert_eq!(input(&wb, vcx, "A2"), "ink");
        assert_eq!(input(&wb, vcx, "B2"), "2", "only the cell went");
        press(vcx, "ctrl-shift-= escape");
        assert_eq!(input(&wb, vcx, "A2"), "ink");
        press(vcx, "ctrl-shift-= alt-r enter");
        assert_eq!(input(&wb, vcx, "A3"), "ink", "a row");
        assert_eq!(input(&wb, vcx, "B3"), "2");
        // Whole rows need no question.
        press(vcx, "shift-space ctrl--");
        assert_eq!(input(&wb, vcx, "A2"), "ink");
        assert!(!wb.read_with(vcx, |wb, _| wb.is_modal()));
    }

    #[gpui::test]
    fn selections_grow_by_block_mode_and_corner(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        go(&wb, vcx, "A2");
        press(vcx, "ctrl-a");
        assert_eq!(selected(&wb, vcx), "A1:B3");
        press(vcx, "ctrl-a");
        let all = wb.read_with(vcx, |wb, _| wb.state.whole_lines());
        assert_eq!(all, (true, true));
        go(&wb, vcx, "B2");
        press(vcx, "ctrl-shift-8");
        assert_eq!(selected(&wb, vcx), "A1:B3");
        press(vcx, "shift-backspace");
        assert_eq!(selected(&wb, vcx), "B2");
        press(vcx, "f8 down right f8");
        assert_eq!(selected(&wb, vcx), "B2:C3");
        go(&wb, vcx, "A1");
        press(vcx, "end down");
        assert_eq!(selected(&wb, vcx), "A3");
        go(&wb, vcx, "B3");
        press(vcx, "ctrl-[");
        assert_eq!(selected(&wb, vcx), "B2");
        press(vcx, "ctrl-]");
        assert_eq!(selected(&wb, vcx), "B3");
        // Several blocks: what takes one says so.
        go(&wb, vcx, "A1");
        press(vcx, "shift-f8");
        wb.update(vcx, |wb, _| wb.state.add_area("D9".parse().unwrap()));
        press(vcx, "ctrl-v");
        assert_eq!(notice(&wb, vcx), ONE_AREA);
    }

    #[gpui::test]
    fn commands_and_cells_above_are_repeated(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        let bold = |wb: &Entity<Workbook>, vcx: &mut VisualTestContext, cell: &str| {
            wb.read_with(vcx, |wb, _| wb.state.style_at(cell.parse().unwrap()).bold)
        };
        press(vcx, "ctrl-2 down f4 down ctrl-y");
        for cell in ["A1", "A2", "A3"] {
            assert!(bold(&wb, vcx, cell), "{cell}");
        }
        go(&wb, vcx, "B4");
        press(vcx, "ctrl-' enter");
        assert_eq!(input(&wb, vcx, "B4"), "=B2*3");
        go(&wb, vcx, "B5");
        press(vcx, "ctrl-shift-' enter");
        assert_eq!(input(&wb, vcx, "B5"), "6");
    }

    #[gpui::test]
    fn formulas_take_values_names_and_arguments(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        go(&wb, vcx, "D1");
        vcx.simulate_input("=B2+B3");
        press(vcx, "f9");
        let entry = |wb: &Entity<Workbook>, vcx: &mut VisualTestContext| {
            wb.read_with(vcx, |wb, _| {
                let editor = wb.state.editor();
                editor
                    .map(|e| e.buffer.text().to_owned())
                    .unwrap_or_default()
            })
        };
        assert_eq!(entry(&wb, vcx), "=8");
        press(vcx, "escape");
        vcx.simulate_input("=ROUND(");
        press(vcx, "ctrl-shift-a");
        assert_eq!(entry(&wb, vcx), "=ROUND(number,num_digits)");
        press(vcx, "escape");
        vcx.simulate_input("=ROUND(");
        press(vcx, "ctrl-a");
        assert!(wb.read_with(vcx, |wb, _| wb.is_modal()), "its arguments");
        press(vcx, "escape");
        press(vcx, "escape");

        // Names made of the labels, then one pasted.
        go(&wb, vcx, "A1");
        press(vcx, "ctrl-a ctrl-shift-f3 enter");
        assert!(notice(&wb, vcx).contains("created"), "{}", notice(&wb, vcx));
        go(&wb, vcx, "D1");
        vcx.simulate_input("=SUM(");
        press(vcx, "f3 enter");
        assert_eq!(entry(&wb, vcx), "=SUM(Cost");
    }

    #[gpui::test]
    fn borders_lists_charts_and_the_menu_key(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        let bordered = |wb: &Entity<Workbook>, vcx: &mut VisualTestContext| {
            wb.read_with(vcx, |wb, _| {
                wb.state
                    .style_at("A1".parse().unwrap())
                    .borders
                    .top
                    .is_some()
            })
        };
        press(vcx, "ctrl-shift-7");
        assert!(bordered(&wb, vcx));
        press(vcx, "ctrl-shift--");
        assert!(!bordered(&wb, vcx));
        go(&wb, vcx, "A4");
        press(vcx, "alt-down enter");
        assert_eq!(input(&wb, vcx, "A4"), "ink", "the first of the column's");
        press(vcx, "menu");
        assert!(wb.read_with(vcx, |wb, _| wb.menu_open()));
        press(vcx, "escape");
        go(&wb, vcx, "A1");
        press(vcx, "ctrl-q");
        assert!(wb.read_with(vcx, |wb, _| wb.menu_open()), "Quick Analysis");
        press(vcx, "escape");
        go(&wb, vcx, "A1");
        press(vcx, "f11");
        let (name, chart) = wb.read_with(vcx, |wb, _| {
            let name = wb.state.book.sheet_name(wb.state.sheet()).to_owned();
            (name, wb.state.selected_chart().is_some())
        });
        assert_eq!((name.as_str(), chart), ("Chart1", true));
        press(vcx, "ctrl-6");
        assert!(wb.read_with(vcx, |wb, _| wb.drawings.hidden));
        press(vcx, "ctrl-6 ctrl-z");
        assert_eq!(wb.read_with(vcx, |wb, _| wb.state.book.sheet_count()), 1);
        press(vcx, "ctrl-shift-z");
        let charts = wb.read_with(vcx, |wb, _| wb.state.drawings().count());
        assert_eq!(charts, 1, "it comes back with its sheet");
    }

    #[gpui::test]
    fn alt_tapped_takes_the_old_menus_letters_too(cx: &mut TestAppContext) {
        let (wb, vcx) = open(TABLE, cx);
        wb.update_in(vcx, |wb, window, cx| wb.focus_ribbon(window, cx));
        press(vcx, "d");
        press(vcx, "s");
        assert!(wb.read_with(vcx, |wb, _| wb.is_modal()), "Sort is open");
        press(vcx, "escape");
        go(&wb, vcx, "B2");
        wb.update_in(vcx, |wb, window, cx| wb.focus_ribbon(window, cx));
        press(vcx, "h k");
        let code = wb.read_with(vcx, |wb, _| {
            let format = wb.state.format_at("B2".parse().unwrap());
            format.map(|f| f.code().to_owned())
        });
        assert!(code.is_some_and(|c| c.contains("#,##0.00")), "Comma Style");
    }

    #[gpui::test]
    fn there_are_no_macros_and_axcel_says_so(cx: &mut TestAppContext) {
        let (_, vcx) = open(TABLE, cx);
        press(vcx, "alt-f11");
        assert!(vcx.has_pending_prompt());
    }
}
