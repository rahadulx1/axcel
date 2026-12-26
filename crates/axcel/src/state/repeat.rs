//! Doing the last command again (F4 and Ctrl+Y), and doing one on every
//! sheet selected.
//!
//! A command that can be repeated notes what it did as a [`Repeat`]: the
//! format it gave, not the button that was pressed, so that repeating Bold
//! makes the next cells bold whatever they were. The same note is what
//! carries a command to the other sheets of a group (Ctrl+Shift+Page Down,
//! Ctrl or Shift with a press on a tab): it is done again on each, and all
//! of it is one step to undo.

use axcel_core::{Axis, CellRange, NamedStyle, NumberFormat, SheetId, StylePatch, TextBuffer};

use super::merges::MergeKind;
use super::styling::EdgeEdits;
use super::{Change, EditKind, GridState, PasteSpecial, View};

/// Something done to the selection that can be done to another.
#[derive(Debug, Clone)]
pub(super) enum Repeat {
    /// An entry in the active cell, as it is stored.
    Entry(String),
    /// Ctrl+Enter: an entry in every selected cell.
    EntryInAll(String),
    ClearContents,
    ClearAll,
    ClearFormats,
    Style(StylePatch),
    Number(NumberFormat),
    Edges(EdgeEdits),
    CellStyle(Option<Box<NamedStyle>>),
    Merge(MergeKind),
    Unmerge,
    InsertLines(Axis),
    DeleteLines(Axis),
    ShiftCells(bool, Axis),
    HideLines(Axis),
    UnhideLines(Axis),
    RowHeight(f32),
    ColumnWidth(f32),
    /// Fill Down, Right, Up or Left: along the rows, and backwards.
    Fill(bool, bool),
    Paste(PasteSpecial),
}

#[derive(Debug, Clone, Default)]
pub(super) struct Repeating {
    /// What the last command did.
    last: Vec<Repeat>,
    /// Several commands are being taken for one (Format Cells).
    several: bool,
    /// What was done since the last look, and where.
    fresh: Option<(View, Vec<CellRange>)>,
    /// Something is being done again: it is not noted anew.
    again: bool,
}

impl GridState {
    /// Notes what a command has just done, on what is selected now.
    pub(super) fn did(&mut self, what: Repeat) {
        if self.repeating.again {
            return;
        }
        if !self.repeating.several {
            self.repeating.last.clear();
        }
        self.repeating.last.push(what);
        if self.repeating.fresh.is_none() {
            self.repeating.fresh = Some((self.view(), self.other_areas().to_vec()));
        }
    }

    /// Takes what is done until [`GridState::end_several`] as one command.
    pub fn begin_several(&mut self) {
        self.repeating.last.clear();
        self.repeating.several = true;
    }

    pub fn end_several(&mut self) {
        self.repeating.several = false;
    }

    /// Whether there is something F4 would do again.
    pub fn can_repeat(&self) -> bool {
        !self.repeating.last.is_empty()
    }

    /// F4 and Ctrl+Y: takes back an undo, or does the last command again
    /// on what is selected now, as one undoable step.
    pub fn redo_or_repeat(&mut self) -> Result<(), String> {
        if self.editor.is_some() || self.can_redo() {
            self.redo();
            return Ok(());
        }
        let steps = self.repeating.last.clone();
        let undo_len = self.undo.len();
        self.repeating.several = true;
        self.repeating.last.clear();
        let result = steps.iter().try_for_each(|step| self.do_again(step));
        self.repeating.several = false;
        if steps.len() > 1 {
            self.merge_changes_since(undo_len);
        }
        // What was refused can still be tried elsewhere.
        self.repeating.last = steps;
        result
    }

    fn do_again(&mut self, step: &Repeat) -> Result<(), String> {
        match step {
            Repeat::Entry(text) | Repeat::EntryInAll(text) => {
                self.type_text("");
                let shown = self.formula_locale.localize_input(text).into_owned();
                let Some(e) = &mut self.editor else {
                    return Ok(());
                };
                e.buffer = TextBuffer::new(shown);
                e.kind = EditKind::Edit;
                if matches!(step, Repeat::Entry(_)) {
                    self.commit();
                } else {
                    self.confirm_all();
                }
            }
            Repeat::ClearContents => self.delete(),
            Repeat::ClearAll => self.clear_all(),
            Repeat::ClearFormats => self.clear_formatting(),
            Repeat::Style(patch) => self.set_style(*patch),
            Repeat::Number(format) => self.set_number_format(format.clone()),
            Repeat::Edges(edits) => self.set_edges(edits),
            Repeat::CellStyle(style) => self.apply_cell_style(style.as_deref()),
            Repeat::Merge(kind) => {
                self.merge_cells(*kind).map_err(|e| e.to_string())?;
            }
            Repeat::Unmerge => self.unmerge_cells(),
            Repeat::InsertLines(axis) => self.insert_lines(*axis).map_err(|e| e.to_string())?,
            Repeat::DeleteLines(axis) => self.delete_lines(*axis).map_err(|e| e.to_string())?,
            Repeat::ShiftCells(insert, axis) => self.shift_cells(*insert, *axis)?,
            Repeat::HideLines(axis) => self.hide_lines(*axis).map_err(|e| e.to_string())?,
            Repeat::UnhideLines(axis) => self.unhide_lines(*axis),
            Repeat::RowHeight(points) => self.set_selected_row_points(*points),
            Repeat::ColumnWidth(chars) => self.set_selected_col_chars(*chars),
            Repeat::Fill(vertical, back) => self.fill_selection(*vertical, *back),
            Repeat::Paste(special) => {
                let clip = self.clip.clone();
                self.try_paste_from(clip, None, special)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    // ---- Several sheets --------------------------------------------------

    /// The sheets selected together, the one shown among them; empty when
    /// only that one is.
    pub fn grouped(&self) -> &[SheetId] {
        &self.group
    }

    /// Whether `sheet` is selected with the one shown.
    pub fn is_grouped(&self, sheet: SheetId) -> bool {
        self.group.contains(&sheet)
    }

    pub fn ungroup_sheets(&mut self) {
        self.group.clear();
    }

    /// Select All Sheets, on a tab's menu.
    pub fn group_all(&mut self) {
        self.set_group(self.book.visible_sheet_ids());
    }

    fn set_group(&mut self, sheets: Vec<SheetId>) {
        self.group = if sheets.len() > 1 { sheets } else { Vec::new() };
    }

    /// What going to `sheet` leaves of the group: all of it when the
    /// sheet is in it, unless every sheet was, and else nothing.
    pub(super) fn settle_group(&mut self, sheet: SheetId) {
        if !self.group.contains(&sheet) || self.group.len() >= self.book.visible_sheet_ids().len() {
            self.group.clear();
        }
    }

    /// Ctrl+Shift+Page Down and Page Up: goes to the next sheet or the one
    /// before and selects it with this one, or going back, lets go of
    /// this one.
    pub fn extend_group(&mut self, forward: bool) {
        let tabs = self.book.visible_sheet_ids();
        let here = self.sheet;
        let Some(at) = tabs.iter().position(|s| *s == here) else {
            return;
        };
        let next = if forward {
            tabs.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|i| tabs.get(i))
        };
        let Some(&next) = next else { return };
        let mut group = std::mem::take(&mut self.group);
        if group.contains(&next) {
            group.retain(|s| *s != here);
        } else {
            if group.is_empty() {
                group.push(here);
            }
            group.push(next);
        }
        self.switch_sheet(next);
        if self.sheet == next {
            self.set_group(group);
        }
    }

    /// Ctrl and a press on a tab: selects its sheet with the others, or
    /// lets go of it.
    pub fn toggle_grouped(&mut self, sheet: SheetId) {
        let mut group = std::mem::take(&mut self.group);
        if group.is_empty() {
            group.push(self.sheet);
        }
        if let Some(i) = group.iter().position(|s| *s == sheet) {
            if group.len() > 1 {
                group.remove(i);
            }
            if sheet == self.sheet {
                self.switch_sheet(group[0]);
            }
        } else {
            group.push(sheet);
            self.switch_sheet(sheet);
        }
        if group.contains(&self.sheet) {
            self.set_group(group);
        }
    }

    /// Shift and a press on a tab: selects every sheet from the one shown
    /// to `sheet`.
    pub fn group_through(&mut self, sheet: SheetId) {
        let tabs = self.book.visible_sheet_ids();
        let at = |s: SheetId| tabs.iter().position(|t| *t == s);
        if let (Some(a), Some(b)) = (at(self.sheet), at(sheet)) {
            self.set_group(tabs[a.min(b)..=a.max(b)].to_vec());
        }
    }

    /// Does what was just done on the sheet shown on the others of its
    /// group too, as part of the same step.
    pub fn carry_to_group(&mut self) {
        let Some((at, others)) = self.repeating.fresh.take() else {
            return;
        };
        if self.group.is_empty() || self.editor.is_some() || at.sheet != self.sheet {
            return;
        }
        let steps = self.repeating.last.clone();
        // A cut is pasted once.
        if matches!(steps[..], [Repeat::Paste(_)]) && self.clip.is_none() {
            return;
        }
        let shown = self.book.visible_sheet_ids();
        let sheets: Vec<SheetId> = self
            .group
            .iter()
            .copied()
            .filter(|s| *s != at.sheet && shown.contains(s))
            .collect();
        let (home, home_others) = (self.view(), self.other_areas().to_vec());
        let (origin, tab_origin, clip) = (self.origin, self.tab_origin, self.clip.clone());
        self.repeating.again = true;
        for sheet in sheets {
            self.sheet = sheet;
            (self.active, self.anchor, self.extent) = (at.active, at.anchor, at.extent);
            self.put_others(others.clone());
            for step in &steps {
                // Each step goes with the one on the sheet shown.
                let main = self.undo.pop();
                let below = self.undo.len();
                self.clip.clone_from(&clip);
                if let Err(e) = self.do_again(step) {
                    self.refuse(&e);
                }
                self.editor = None;
                let made: Vec<Change> = self.undo.split_off(below.min(self.undo.len()));
                match main {
                    Some(mut main) => {
                        main.also.extend(made);
                        self.undo.push(main);
                    }
                    None => made.into_iter().for_each(|c| self.undo.push(c)),
                }
            }
        }
        self.repeating.again = false;
        self.sheet = home.sheet;
        (self.active, self.anchor, self.extent) = (home.active, home.anchor, home.extent);
        self.put_others(home_others);
        (self.origin, self.tab_origin, self.clip) = (origin, tab_origin, clip);
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::{Book, CellRef};

    use super::super::styling::FontToggle;
    use super::*;

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn state() -> GridState {
        let mut s = GridState::new(Book::new());
        s.set_viewport(400., 800.);
        s
    }

    fn input(s: &GridState, cell: &str) -> Option<String> {
        s.input(at(cell)).map(|i| i.into_owned())
    }

    #[test]
    fn f4_gives_the_same_format_whatever_the_cell_had() {
        let mut s = state();
        s.select(at("B1"), false);
        s.toggle_font(FontToggle::Bold);
        s.select(at("A1"), false);
        s.toggle_font(FontToggle::Bold);
        s.select(at("B1"), false);
        s.redo_or_repeat().unwrap();
        assert!(s.style_at(at("B1")).bold, "not switched off again");
        s.select(at("C1"), false);
        s.redo_or_repeat().unwrap();
        assert!(s.style_at(at("C1")).bold);
        // After an undo it is Redo, as Ctrl+Y was.
        s.undo();
        assert!(!s.style_at(at("C1")).bold);
        s.select(at("D1"), false);
        s.redo_or_repeat().unwrap();
        assert!(s.style_at(at("C1")).bold && !s.style_at(at("D1")).bold);
    }

    #[test]
    fn f4_repeats_entries_lines_and_several_formats_as_one_step() {
        let mut s = state();
        s.type_text("total");
        s.confirm(true);
        s.redo_or_repeat().unwrap();
        assert_eq!(input(&s, "A2").as_deref(), Some("total"));
        s.select(at("A1"), false);
        s.insert_lines(Axis::Rows).unwrap();
        s.redo_or_repeat().unwrap();
        assert_eq!(input(&s, "A3").as_deref(), Some("total"));

        s.select(at("C1"), false);
        s.begin_several();
        s.toggle_font(FontToggle::Italic);
        s.set_number_format(NumberFormat::new("0.00"));
        s.end_several();
        s.select(at("D1"), false);
        let steps = s.undo_len();
        s.redo_or_repeat().unwrap();
        assert!(s.style_at(at("D1")).italic);
        assert_eq!(s.format_at(at("D1")).unwrap().code(), "0.00");
        assert_eq!(s.undo_len(), steps + 1);
    }

    #[test]
    fn what_is_done_on_a_group_is_done_on_each_sheet_and_undone_at_once() {
        let mut s = state();
        let first = s.sheet();
        s.add_sheet();
        let second = s.sheet();
        s.add_sheet();
        let third = s.sheet();
        s.switch_sheet(first);
        s.extend_group(true);
        assert_eq!((s.sheet(), s.grouped().len()), (second, 2));
        s.type_text("=1+1");
        s.confirm(true);
        s.carry_to_group();
        assert_eq!((s.sheet(), s.active()), (second, at("A2")));
        s.select(at("A1"), false);
        s.toggle_font(FontToggle::Bold);
        s.carry_to_group();
        for (sheet, there) in [(first, true), (second, true), (third, false)] {
            assert_eq!(s.book.input(sheet, at("A1")).is_some(), there);
            assert_eq!(s.book.style_at(sheet, at("A1")).bold, there);
        }
        s.undo();
        assert!(!s.book.style_at(first, at("A1")).bold);
        assert!(!s.book.style_at(second, at("A1")).bold);
        s.undo();
        assert!(s.book.input(first, at("A1")).is_none());
        assert_eq!(s.sheet(), second);
        s.redo();
        assert_eq!(s.book.input(first, at("A1")).as_deref(), Some("=1+1"));
        // Going back lets go of the sheet left; another ends the group.
        s.extend_group(false);
        assert!(s.grouped().is_empty() && s.sheet() == first);
        s.extend_group(true);
        s.switch_sheet(third);
        assert!(s.grouped().is_empty());
    }

    #[test]
    fn tabs_are_grouped_with_ctrl_and_shift() {
        let mut s = state();
        let first = s.sheet();
        s.add_sheet();
        let second = s.sheet();
        s.add_sheet();
        let third = s.sheet();
        s.toggle_grouped(first);
        assert!(s.is_grouped(first) && s.is_grouped(third) && !s.is_grouped(second));
        s.toggle_grouped(first);
        assert!(s.grouped().is_empty());
        s.switch_sheet(first);
        s.group_through(third);
        assert_eq!((s.grouped().len(), s.sheet()), (3, first));
        // Every sheet selected: going to one selects it alone.
        s.switch_sheet(second);
        assert!(s.grouped().is_empty());
    }
}
