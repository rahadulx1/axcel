//! Data > Sort & Filter: Clear, Reapply and the advanced filter over the
//! current sheet, each as one undoable step.

use axcel_core::{AdvancedFilterError, AutoFilter, CellRange, ColumnFilter, FilterScope, SheetId};

use super::GridState;
use super::data::DataStep;

/// The boxes of the Advanced Filter dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvancedBox {
    List,
    Criteria,
    CopyTo,
}

/// What the Advanced Filter dialog asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdvancedRun<'a> {
    pub list: &'a str,
    pub criteria: &'a str,
    /// Where the records are copied; `None` filters the list in place.
    pub copy_to: Option<&'a str>,
    pub unique: bool,
}

const NOT_A_REFERENCE: &str = "Reference isn't valid.";
const OTHER_SHEET: &str = "A list can be filtered in place, and records copied, only on the \
                           active sheet.";
const PROTECTED: &str = "The sheet is protected.";

impl GridState {
    /// The filter Clear and Reapply work on: the one around the active
    /// cell, or else the sheet's own.
    fn filter_here(&self) -> Option<(FilterScope, &AutoFilter)> {
        self.filter_at(self.active)
            .or_else(|| Some((FilterScope::Sheet, self.auto_filter()?)))
    }

    /// Whether Clear has a filter to clear.
    pub fn can_clear_filter(&self) -> bool {
        self.filter_here()
            .is_some_and(|(_, f)| !f.columns.is_empty())
            || self
                .book
                .advanced_filter(self.sheet)
                .is_some_and(|f| f.active)
    }

    /// Whether Reapply has a filter to run again.
    pub fn can_reapply_filter(&self) -> bool {
        self.filter_here()
            .is_some_and(|(_, f)| !f.columns.is_empty())
    }

    fn filter_step(&self, scope: &FilterScope) -> DataStep {
        match scope {
            FilterScope::Sheet => {
                DataStep::Filter(self.sheet, self.book.filter_snapshot(self.sheet))
            }
            FilterScope::Table(_) => DataStep::Tables(Box::new(self.tables_undo())),
        }
    }

    /// Clear: every row of the filtered list shows, its buttons staying.
    pub fn clear_filter(&mut self) {
        if !self.commit() {
            return;
        }
        let (sheet, view) = (self.sheet, self.view());
        let here = self
            .filter_here()
            .filter(|(_, f)| !f.columns.is_empty())
            .map(|(scope, f)| (scope, f.columns.keys().copied().collect::<Vec<u32>>()));
        if let Some((scope, columns)) = here {
            let step = self.filter_step(&scope);
            for col in columns {
                self.book
                    .set_column_filter_in(sheet, &scope, col, None::<ColumnFilter>);
            }
            self.record(step, view);
        } else {
            let before = self.book.filter_snapshot(sheet);
            if self.book.clear_advanced_filter(sheet).is_some() {
                self.record(DataStep::Filter(sheet, before), view);
            }
        }
    }

    /// Reapply: the filter looks at its rows again, as they are now.
    pub fn reapply_filter(&mut self) {
        if !self.commit() {
            return;
        }
        let Some(scope) = self.filter_here().map(|(scope, _)| scope) else {
            return;
        };
        let (step, view) = (self.filter_step(&scope), self.view());
        self.book.filter_rows_in(self.sheet, &scope);
        self.record(step, view);
    }

    /// The list the Advanced Filter dialog starts with: the data around
    /// the active cell, or the selection.
    pub fn advanced_filter_list(&self) -> Option<CellRange> {
        if self.selection_is_cell() {
            self.data_region().filter(|r| r.rows() > 1)
        } else {
            Some(self.selection())
        }
    }

    /// Runs the advanced filter, or says which box is wrong and why.
    pub fn advanced_filter(&mut self, run: AdvancedRun<'_>) -> Result<(), (AdvancedBox, String)> {
        let range = |field: AdvancedBox, text: &str| -> Result<(SheetId, CellRange), _> {
            let text = text.trim();
            let text = text.strip_prefix('=').unwrap_or(text);
            self.reference_target(text)
                .1
                .ok_or((field, NOT_A_REFERENCE.to_owned()))
        };
        let (list_sheet, list) = range(AdvancedBox::List, run.list)?;
        let criteria = match run.criteria.trim() {
            "" => None,
            text => Some(range(AdvancedBox::Criteria, text)?),
        };
        let copy_to = run
            .copy_to
            .map(|text| range(AdvancedBox::CopyTo, text))
            .transpose()?;
        let refused = |e: AdvancedFilterError| {
            let field = match e {
                AdvancedFilterError::NoRecords => AdvancedBox::List,
                AdvancedFilterError::NoCriteria => AdvancedBox::Criteria,
                _ => AdvancedBox::CopyTo,
            };
            (field, e.to_string())
        };
        if !self.commit() {
            return Ok(());
        }
        let sheet = self.sheet;
        let on_sheet = copy_to.map_or(list_sheet, |(s, _)| s) == sheet;
        if !on_sheet {
            let field = match copy_to {
                Some(_) => AdvancedBox::CopyTo,
                None => AdvancedBox::List,
            };
            return Err((field, OTHER_SHEET.to_owned()));
        }
        if self.sheet_protection().is_some() {
            return Err((AdvancedBox::List, PROTECTED.to_owned()));
        }
        if let Some(to) = copy_to {
            let edits = self
                .book
                .filter_copy_edits((list_sheet, list), criteria, to, run.unique)
                .map_err(refused)?;
            return self.run_batch(edits).map_err(|e| (AdvancedBox::CopyTo, e));
        }
        let (before, view) = (self.book.filter_snapshot(sheet), self.view());
        self.book
            .filter_in_place(sheet, list, criteria, run.unique)
            .map_err(refused)?;
        self.record(DataStep::Filter(sheet, before), view);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::CellRef;

    use super::super::tests::state;
    use super::*;

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn list() -> GridState {
        let mut s = state();
        for (cell, input) in [
            ("A1", "Name"),
            ("B1", "Score"),
            ("A2", "cat"),
            ("B2", "7"),
            ("A3", "ant"),
            ("B3", "9"),
            ("D1", "Score"),
            ("D2", ">8"),
        ] {
            s.set_cell(at(cell), input).unwrap();
        }
        s.select(at("A2"), false);
        s
    }

    const RUN: AdvancedRun<'_> = AdvancedRun {
        list: "$A$1:$B$3",
        criteria: "D1:D2",
        copy_to: None,
        unique: false,
    };

    #[test]
    fn an_advanced_filter_is_run_cleared_and_undone() {
        let mut s = list();
        assert_eq!(s.advanced_filter_list().unwrap().to_string(), "A1:B3");
        assert!(!s.can_clear_filter());
        s.advanced_filter(RUN).unwrap();
        assert!(s.is_row_hidden(1) && !s.is_row_hidden(2));
        assert!(s.can_clear_filter() && !s.can_reapply_filter());
        s.clear_filter();
        assert!(!s.is_row_hidden(1) && !s.can_clear_filter());
        s.undo();
        assert!(s.is_row_hidden(1) && s.can_clear_filter());
        s.undo();
        assert!(!s.is_row_hidden(1) && !s.can_clear_filter());
        s.redo();
        assert!(s.is_row_hidden(1));

        let copy = AdvancedRun {
            copy_to: Some("F1"),
            ..RUN
        };
        s.advanced_filter(copy).unwrap();
        assert_eq!(s.display(at("F2")).as_deref(), Some("ant"));
        assert_eq!(s.display(at("G2")).as_deref(), Some("9"));
        s.undo();
        assert_eq!(s.display(at("F1")), None);

        let wrong = |s: &mut GridState, run| s.advanced_filter(run).unwrap_err().0;
        assert_eq!(
            wrong(&mut s, AdvancedRun { list: "?", ..RUN }),
            AdvancedBox::List
        );
        let run = AdvancedRun {
            criteria: "D1",
            ..RUN
        };
        assert_eq!(wrong(&mut s, run), AdvancedBox::Criteria);
        let run = AdvancedRun {
            copy_to: Some(""),
            ..RUN
        };
        assert_eq!(wrong(&mut s, run), AdvancedBox::CopyTo);
    }

    #[test]
    fn a_filter_is_reapplied_and_cleared_with_its_buttons_left() {
        let mut s = list();
        s.toggle_filter().unwrap();
        assert!(!s.can_reapply_filter());
        s.set_column_filter(0, Some(ColumnFilter::values(vec!["ant".into()], false)));
        assert!(s.is_row_hidden(1));
        s.set_cell(at("A2"), "ant").unwrap();
        assert!(s.is_row_hidden(1), "not until it is asked");
        s.reapply_filter();
        assert!(!s.is_row_hidden(1));
        s.undo();
        assert!(s.is_row_hidden(1));
        s.select(at("H20"), false);
        s.clear_filter();
        assert!(!s.is_row_hidden(1) && s.auto_filter().is_some());
        s.undo();
        assert!(s.is_row_hidden(1));
    }
}
