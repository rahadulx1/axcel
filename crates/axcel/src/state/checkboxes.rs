//! Cells made checkboxes (Insert > Checkbox): a look of the cell, under
//! which TRUE shows as a ticked box and FALSE as an empty one. As in
//! Excel, Space or a press on a box turns it over, and Delete unticks the
//! boxes first and takes them away when none is ticked.

use axcel_core::{CellRef, CellValue, StylePatch};

use super::GridState;

/// The empty cells a new checkbox is given FALSE in at most: past them
/// (whole columns) a cell gets its box with its value.
const MOST_FILLED: u64 = 100_000;

impl GridState {
    /// Whether `at` shows a box: ticked or not, when it does.
    pub fn checkbox_at(&self, at: CellRef) -> Option<bool> {
        match self.value(at) {
            Some(CellValue::Bool(on)) if self.style_at(at).checkbox => Some(*on),
            _ => None,
        }
    }

    /// Makes the selected cells checkboxes; empty ones become FALSE.
    pub fn insert_checkboxes(&mut self) {
        if !self.commit() {
            return;
        }
        let len = self.undo.len();
        self.set_style(StylePatch {
            checkbox: Some(true),
            ..StylePatch::default()
        });
        let parts = self.shown_parts();
        let cells: u64 = parts
            .iter()
            .map(|r| u64::from(r.rows()) * u64::from(r.cols()))
            .sum();
        if self.undo.len() == len || cells > MOST_FILLED {
            return;
        }
        let sheet = self.sheet;
        let empty: Vec<_> = parts
            .iter()
            .flat_map(|part| {
                let cols = part.start.col..=part.end.col;
                let rows = part.start.row..=part.end.row;
                rows.flat_map(move |row| cols.clone().map(move |col| CellRef::new(row, col)))
            })
            .filter(|at| !self.is_occupied(*at))
            .map(|at| (sheet, at, "FALSE".to_owned()))
            .collect();
        if !empty.is_empty() {
            self.apply(empty);
            self.merge_changes_since(len);
        }
    }

    /// The boxes selected that are typed, not worked out by a formula.
    fn typed_boxes(&self) -> Vec<(CellRef, bool)> {
        let parts = self.shown_parts();
        let cells = parts.iter().flat_map(|part| self.values_in(*part));
        cells
            .filter_map(|(at, _)| Some((at, self.checkbox_at(at)?)))
            .filter(|(at, _)| !self.input(*at).is_some_and(|i| i.starts_with('=')))
            .collect()
    }

    /// Space: turns the active cell's box over, and gives the other boxes
    /// selected what it shows then. `false` when it has no box.
    pub fn toggle_checkboxes(&mut self) -> bool {
        if self.editor.is_some() {
            return false;
        }
        let Some(on) = self.checkbox_at(self.active) else {
            return false;
        };
        let word = if on { "FALSE" } else { "TRUE" };
        let boxes = self.typed_boxes();
        let edits: Vec<_> = boxes
            .into_iter()
            .filter(|(_, is)| *is == on)
            .map(|(at, _)| (self.sheet, at, word.to_owned()))
            .collect();
        self.apply(edits);
        true
    }

    /// A press on the box in `at`, which it turns over.
    pub fn press_checkbox(&mut self, at: CellRef) {
        self.click(at, false);
        self.toggle_checkboxes();
    }

    /// Delete over boxes alone: the ticked ones are unticked, or when none
    /// is the cells are emptied and are boxes no more. `false` when
    /// something else is selected too.
    pub(super) fn delete_checkboxes(&mut self) -> bool {
        // Nearly always the first cell settles it.
        let parts = self.shown_parts();
        let mut held = 0;
        for (at, _) in parts.iter().flat_map(|part| self.values_in(*part)) {
            if self.checkbox_at(at).is_none() {
                return false;
            }
            held += 1;
        }
        let boxes = self.typed_boxes();
        if boxes.is_empty() || held != boxes.len() {
            return false;
        }
        let sheet = self.sheet;
        let ticked: Vec<_> = boxes
            .iter()
            .filter(|(_, on)| *on)
            .map(|(at, _)| (sheet, *at, "FALSE".to_owned()))
            .collect();
        if !ticked.is_empty() {
            self.apply(ticked);
            return true;
        }
        let (len, refusals) = (self.undo.len(), self.refusal_count());
        self.apply(
            boxes
                .into_iter()
                .map(|(at, _)| (sheet, at, String::new()))
                .collect(),
        );
        if self.refusal_count() == refusals {
            self.set_style(StylePatch {
                checkbox: Some(false),
                ..StylePatch::default()
            });
            self.merge_changes_since(len);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::Book;

    use super::*;

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    #[test]
    fn boxes_are_made_ticked_unticked_and_taken_away() {
        let mut s = GridState::new(Book::new());
        s.set_cell(at("A3"), "word").unwrap();
        s.select(at("A1"), false);
        s.select(at("A3"), true);
        let steps = s.undo_len();
        s.insert_checkboxes();
        assert_eq!(s.undo_len(), steps + 1, "one step");
        assert_eq!(s.checkbox_at(at("A1")), Some(false));
        assert_eq!(s.checkbox_at(at("A3")), None, "text stays text");
        s.select(at("A1"), false);
        s.select(at("A2"), true);
        // Space, typed as a character, turns both over.
        s.type_text(" ");
        assert!(s.editor().is_none());
        assert_eq!(s.checkbox_at(at("A1")), Some(true));
        assert_eq!(s.checkbox_at(at("A2")), Some(true));
        s.press_checkbox(at("A2"));
        assert_eq!(s.checkbox_at(at("A2")), Some(false));
        assert_eq!(s.checkbox_at(at("A1")), Some(true));
        // Delete unticks, then takes the boxes away.
        s.select(at("A1"), false);
        s.select(at("A2"), true);
        s.delete();
        assert_eq!(s.checkbox_at(at("A1")), Some(false));
        s.delete();
        assert_eq!(s.checkbox_at(at("A1")), None);
        assert!(!s.style_at(at("A1")).checkbox && s.input(at("A1")).is_none());
        s.undo();
        assert_eq!(s.checkbox_at(at("A1")), Some(false));
        // A box a formula works out is not turned over.
        s.set_cell(at("A1"), "=1=1").unwrap();
        s.select(at("A1"), false);
        s.type_text(" ");
        assert_eq!(s.input(at("A1")).as_deref(), Some("=1=1"));
        assert!(s.editor().is_none());
    }
}
