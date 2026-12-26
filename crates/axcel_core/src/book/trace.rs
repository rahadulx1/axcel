//! Precedents and dependents: the cells a formula reads and the formulas
//! that read a cell, as Trace Precedents, Trace Dependents and Go To
//! Special show them in Excel.
//!
//! These are queries; nothing here changes the book. They follow what a
//! formula's text says, as Excel's arrows do, not what it happened to
//! read when it last ran:
//!
//! - cells and ranges, on any sheet, and every sheet of a run of sheets;
//! - a defined name stands for what its definition reads, and a
//!   structured reference for the cells of its table it covers now;
//! - `A1#` stands for the cells the array spills into (on another sheet,
//!   for A1 alone, as Excel has it);
//! - two references with a space between them stand for the cells they
//!   share, so `SUM(A1:B3 B2:B5)` reads `B2:B3` alone;
//! - OFFSET and INDEX read the references written in their arguments and
//!   INDIRECT reads nothing, whatever cells they land on.
//!
//! A cell an array spills into has no formula of its own; it reads what
//! the formula that spills there reads, and a formula that reads another
//! is listed with all the cells it spills into. Excel does the same
//! (`Range.DirectPrecedents`, `Range.DirectDependents`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::special_cells::{areas, disjoint};
use super::{Addr, Book, Cell, cells_of};
use crate::formula::Expr;
use crate::{CellRange, CellRef, CellValue, SheetId};

/// `found` by sheet, in the sheets' order, each as blocks that do not
/// overlap: single cells gathered into blocks, and those in a larger block
/// not listed again.
fn by_sheet(found: HashSet<(SheetId, CellRange)>) -> Vec<(SheetId, Vec<CellRange>)> {
    let mut sheets: BTreeMap<SheetId, (Vec<CellRef>, Vec<CellRange>)> = BTreeMap::new();
    for (sheet, range) in found {
        let (cells, blocks) = sheets.entry(sheet).or_default();
        if range.is_single() {
            cells.push(range.start);
        } else {
            blocks.push(range);
        }
    }
    let size = |r: &CellRange| u64::from(r.rows()) * u64::from(r.cols());
    sheets
        .into_iter()
        .map(|(sheet, (mut cells, mut blocks))| {
            // The largest first: the rest mostly lie in them.
            blocks.sort_unstable_by_key(|r| (std::cmp::Reverse(size(r)), r.start));
            let mut out = disjoint(blocks);
            cells.retain(|at| !out.iter().any(|r| r.contains(*at)));
            cells.sort_unstable_by_key(|at| (at.row, at.col));
            out.extend(areas(cells));
            out.sort_unstable_by_key(|r| (r.start.row, r.start.col));
            (sheet, out)
        })
        .collect()
}

/// How many names deep a definition is followed, as when evaluating.
const MAX_NAME_DEPTH: u8 = 32;

impl Book {
    /// The cells the formula in `at` reads directly, as ranges, sorted and
    /// without repeats (ranges may overlap). Empty for a cell without a
    /// formula. For a cell an array spills into, what the spilling
    /// formula reads.
    pub fn direct_precedents(&self, sheet: SheetId, at: CellRef) -> Vec<(SheetId, CellRange)> {
        let anchor = self.formula_cell_of(Addr { sheet, at });
        let Some(formula) = self.cell(anchor).and_then(Cell::formula) else {
            return Vec::new();
        };
        let expr = formula.expr();
        let mut out = Vec::new();
        self.collect_read(anchor.sheet, Some(anchor.at), &expr, 0, &mut out);
        out.sort_unstable_by_key(|(s, r)| (*s, r.start, r.end));
        out.dedup();
        out
    }

    /// The formulas that read the cell `at` directly, each as the cells
    /// it shows in: one cell, or for an array that spills, its whole
    /// area, the formula's own cell first. Sorted by sheet and cell.
    pub fn direct_dependents(&self, sheet: SheetId, at: CellRef) -> Vec<(SheetId, CellRange)> {
        let cell = Addr { sheet, at };
        // Whatever is linked to the cell, by its text or by what it read
        // when it ran, is looked at; what its text reads decides.
        self.dependents_of(cell)
            .into_iter()
            .filter(|reader| {
                self.direct_precedents(reader.sheet, reader.at)
                    .iter()
                    .any(|(s, r)| *s == sheet && r.contains(at))
            })
            .map(|reader| (reader.sheet, self.shown_area(reader)))
            .collect()
    }

    /// The cells of the formulas that show in `range`: those in it, and
    /// those of the arrays that spill into it.
    pub fn formulas_shown_in(&self, sheet: SheetId, range: CellRange) -> Vec<CellRef> {
        let formulas = self.formula_cells_in(sheet, range);
        formulas.into_iter().map(|formula| formula.at).collect()
    }

    /// The cells of `range` that show an error, in order.
    pub fn error_cells_in(&self, sheet: SheetId, range: CellRange) -> Vec<CellRef> {
        let Some(grid) = self.grid(sheet) else {
            return Vec::new();
        };
        grid.cells
            .range(range)
            .filter(|(_, cell)| matches!(cell.value(), CellValue::Error(_)))
            .map(|(at, _)| at)
            .collect()
    }

    /// The precedents of `at` level by level: first what its formula
    /// reads, then what the formulas among those cells read that was not
    /// reached before, and so on, on every sheet. Trace Precedents draws
    /// a level at each press.
    pub fn precedent_levels(&self, sheet: SheetId, at: CellRef) -> Vec<Vec<(SheetId, CellRange)>> {
        let mut levels = Vec::new();
        let mut seen: BTreeSet<Addr> = BTreeSet::new();
        let start = self.formula_cell_of(Addr { sheet, at });
        seen.insert(start);
        let mut formulas = vec![start];
        let mut listed: BTreeSet<(SheetId, CellRef, CellRef)> = BTreeSet::new();
        while !formulas.is_empty() {
            let mut level: Vec<(SheetId, CellRange)> = Vec::new();
            for formula in std::mem::take(&mut formulas) {
                for area in self.direct_precedents(formula.sheet, formula.at) {
                    if listed.insert((area.0, area.1.start, area.1.end)) {
                        level.push(area);
                    }
                }
            }
            if level.is_empty() {
                break;
            }
            for (on, range) in &level {
                for cell in self.formula_cells_in(*on, *range) {
                    if seen.insert(cell) {
                        formulas.push(cell);
                    }
                }
            }
            level.sort_unstable_by_key(|(s, r)| (*s, r.start, r.end));
            levels.push(level);
        }
        levels
    }

    /// The dependents of `at` level by level: first the formulas that
    /// read it, then the formulas that read those (or a cell they spill
    /// into) and were not reached before, and so on, on every sheet.
    pub fn dependent_levels(&self, sheet: SheetId, at: CellRef) -> Vec<Vec<(SheetId, CellRange)>> {
        let mut levels = Vec::new();
        let mut seen: BTreeSet<Addr> = BTreeSet::new();
        let mut cells = vec![Addr { sheet, at }];
        while !cells.is_empty() {
            let mut level: Vec<(SheetId, CellRange)> = Vec::new();
            for cell in std::mem::take(&mut cells) {
                for (on, area) in self.direct_dependents(cell.sheet, cell.at) {
                    let formula = Addr {
                        sheet: on,
                        at: area.start,
                    };
                    if seen.insert(formula) {
                        level.push((on, area));
                    }
                }
            }
            if level.is_empty() {
                break;
            }
            level.sort_unstable_by_key(|(s, r)| (*s, r.start, r.end));
            for (on, area) in &level {
                cells.extend(cells_of(area).map(|at| Addr { sheet: *on, at }));
            }
            levels.push(level);
        }
        levels
    }

    /// What the formulas in `areas` of `sheet` read, directly or with
    /// `all` at every remove, as blocks that do not overlap, by sheet.
    pub fn precedents_of(
        &self,
        sheet: SheetId,
        areas: &[CellRange],
        all: bool,
    ) -> Vec<(SheetId, Vec<CellRange>)> {
        let mut front: Vec<Addr> = areas
            .iter()
            .flat_map(|area| self.formula_cells_in(sheet, *area))
            .collect();
        let mut seen: HashSet<Addr> = front.iter().copied().collect();
        let mut read: HashSet<(SheetId, CellRange)> = HashSet::new();
        while !front.is_empty() {
            let mut next = Vec::new();
            for formula in front {
                for area in self.direct_precedents(formula.sheet, formula.at) {
                    if !read.insert(area) || !all {
                        continue;
                    }
                    for cell in self.formula_cells_in(area.0, area.1) {
                        if seen.insert(cell) {
                            next.push(cell);
                        }
                    }
                }
            }
            front = next;
        }
        by_sheet(read)
    }

    /// The formulas that read a cell in `areas` of `sheet`, directly or
    /// with `all` at every remove, as [`Book::precedents_of`] gives what
    /// is read.
    pub fn dependents_in(
        &self,
        sheet: SheetId,
        areas: &[CellRange],
        all: bool,
    ) -> Vec<(SheetId, Vec<CellRange>)> {
        // An empty cell may be read too, but there is no going through all
        // those of a whole column: past what is used, only those of a
        // small block are looked at.
        let used = self.used_range(sheet);
        let mut front: Vec<Addr> = areas
            .iter()
            .flat_map(|area| {
                let few = u64::from(area.rows()) * u64::from(area.cols()) <= 4096;
                let part = if few {
                    Some(*area)
                } else {
                    used.and_then(|u| u.intersection(area))
                };
                part.into_iter()
                    .flat_map(|p| cells_of(&p).collect::<Vec<_>>())
            })
            .map(|at| Addr { sheet, at })
            .collect();
        let mut seen: HashSet<Addr> = HashSet::new();
        let mut readers: HashSet<(SheetId, CellRange)> = HashSet::new();
        while !front.is_empty() {
            let mut next = Vec::new();
            for cell in front {
                for (on, area) in self.direct_dependents(cell.sheet, cell.at) {
                    let formula = Addr {
                        sheet: on,
                        at: area.start,
                    };
                    if !seen.insert(formula) {
                        continue;
                    }
                    readers.insert((on, area));
                    if all {
                        next.extend(cells_of(&area).map(|at| Addr { sheet: on, at }));
                    }
                }
            }
            front = next;
        }
        by_sheet(readers)
    }

    /// The cell holding the formula that shows in `cell`: itself, or the
    /// cell of the array spilling into it.
    fn formula_cell_of(&self, cell: Addr) -> Addr {
        self.calc.spills.anchor_of(cell).unwrap_or(cell)
    }

    /// The cells a formula shows in: its own, or all it spills into.
    fn shown_area(&self, formula: Addr) -> CellRange {
        self.calc
            .spills
            .active_area(formula)
            .unwrap_or(CellRange::single(formula.at))
    }

    /// The cells holding the formulas that show in `range`.
    fn formula_cells_in(&self, sheet: SheetId, range: CellRange) -> Vec<Addr> {
        let Some(grid) = self.grid(sheet) else {
            return Vec::new();
        };
        let mut out: Vec<Addr> = grid
            .cells
            .range(range)
            .filter(|(_, cell)| cell.formula().is_some())
            .map(|(at, _)| Addr { sheet, at })
            .collect();
        for (at, _) in self.calc.spills.covered_in(sheet, range) {
            if let Some(anchor) = self.calc.spills.anchor_of(Addr { sheet, at }) {
                out.push(anchor);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Adds what `expr`, in a formula in `origin` on `sheet`, reads.
    fn collect_read(
        &self,
        sheet: SheetId,
        origin: Option<CellRef>,
        expr: &Expr,
        depth: u8,
        out: &mut Vec<(SheetId, CellRange)>,
    ) {
        if let Some(areas) = self.reference_areas(sheet, origin, expr, depth) {
            out.extend(areas);
            return;
        }
        let mut each = |e: &Expr| self.collect_read(sheet, origin, e, depth, out);
        match expr {
            Expr::Unary(_, e) => each(e),
            Expr::Binary(_, l, r) | Expr::Intersect(l, r) | Expr::RangeOf(l, r) => {
                each(l);
                each(r);
            }
            Expr::Call(_, args) | Expr::Union(args) => args.iter().for_each(each),
            Expr::Apply(callee, args) => {
                each(callee);
                args.iter().for_each(each);
            }
            Expr::Array(rows) => rows.iter().flatten().for_each(each),
            Expr::Name(name) => self.collect_name(sheet, origin, name, depth, out),
            Expr::SheetName(on, name) => self.collect_name(*on, origin, name, depth, out),
            _ => {}
        }
    }

    /// Adds what the definition of `name` reads, for a name that does not
    /// stand for a reference alone (see [`Book::reference_areas`]).
    fn collect_name(
        &self,
        sheet: SheetId,
        origin: Option<CellRef>,
        name: &str,
        depth: u8,
        out: &mut Vec<(SheetId, CellRange)>,
    ) {
        if depth >= MAX_NAME_DEPTH {
            return;
        }
        if let Some(definition) = self.name_expr_at(sheet, name, origin) {
            self.collect_read(sheet, origin, &definition, depth + 1, out);
        }
    }

    /// The cells `name` stands for when it is defined as a reference.
    fn name_areas(
        &self,
        sheet: SheetId,
        origin: Option<CellRef>,
        name: &str,
        depth: u8,
    ) -> Option<Vec<(SheetId, CellRange)>> {
        if depth >= MAX_NAME_DEPTH {
            return None;
        }
        let definition = self.name_expr_at(sheet, name, origin)?;
        self.reference_areas(sheet, origin, &definition, depth + 1)
    }

    /// The cells `expr` stands for when it is a reference written out: a
    /// cell, a range, a spill, a structured reference, a name defined as
    /// one, or a union or intersection of such. `None` for anything
    /// computed.
    fn reference_areas(
        &self,
        sheet: SheetId,
        origin: Option<CellRef>,
        expr: &Expr,
        depth: u8,
    ) -> Option<Vec<(SheetId, CellRange)>> {
        Some(match expr {
            Expr::Ref(at) => vec![(sheet, CellRange::single(*at))],
            Expr::Range(r) => vec![(sheet, *r)],
            Expr::SheetRef(on, r) => vec![(*on, *r)],
            Expr::SheetSpan(first, last, r) => self
                .sheets_between(*first, *last)
                .into_iter()
                .map(|s| (s, *r))
                .collect(),
            // Excel draws the arrow of `Sheet2!A1#` to A1 alone, and does
            // not count the formula among the dependents of the other
            // cells of the array; on the formula's own sheet the whole
            // array is read.
            Expr::Spill(Some(on), at) if *on != sheet => vec![(*on, CellRange::single(*at))],
            Expr::Spill(_, at) => {
                let area = self
                    .calc
                    .spills
                    .active_area(Addr { sheet, at: *at })
                    .unwrap_or(CellRange::single(*at));
                vec![(sheet, area)]
            }
            Expr::Structured(sref) => self
                .resolve_structured(sref, sheet, origin)
                .ok()
                .into_iter()
                .collect(),
            Expr::Name(name) => return self.name_areas(sheet, origin, name, depth),
            Expr::SheetName(on, name) => return self.name_areas(*on, origin, name, depth),
            Expr::Union(parts) => {
                let mut all = Vec::new();
                for part in parts.iter() {
                    all.extend(self.reference_areas(sheet, origin, part, depth)?);
                }
                all
            }
            Expr::Intersect(l, r) => {
                let l = self.reference_areas(sheet, origin, l, depth)?;
                let r = self.reference_areas(sheet, origin, r, depth)?;
                l.iter()
                    .flat_map(|(s, a)| {
                        r.iter()
                            .filter(move |(t, _)| t == s)
                            .filter_map(move |(_, b)| a.intersection(b).map(|shared| (*s, shared)))
                    })
                    .collect()
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{Book, CellRange, CellRef, SheetId};

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn areas(book: &Book, found: &[(SheetId, CellRange)]) -> Vec<String> {
        found
            .iter()
            .map(|(s, r)| format!("{}!{r}", book.sheet_name(*s)))
            .collect()
    }

    #[test]
    fn levels_go_through_other_sheets_and_spills() {
        let mut book = Book::new();
        let s = book.first_sheet();
        let data = book.add_sheet(Some("Data"), None).unwrap();
        for (sheet, cell, input) in [
            (s, "A1", "1"),
            (s, "A2", "2"),
            (data, "A1", "=Sheet1!A1*2"),
            (s, "B1", "=Data!A1+A2"),
            (s, "C1", "=B1:B1*{1;2}"),
            (s, "D1", "=SUM(C1#)"),
            (s, "D2", "=C2"),
        ] {
            book.set_input(sheet, at(cell), input).unwrap();
        }
        let levels: Vec<Vec<String>> = book
            .precedent_levels(s, at("D1"))
            .iter()
            .map(|l| areas(&book, l))
            .collect();
        assert_eq!(
            levels,
            [
                vec!["Sheet1!C1:C2"],
                vec!["Sheet1!B1"],
                vec!["Sheet1!A2", "Data!A1"],
                vec!["Sheet1!A1"],
            ]
        );
        let levels: Vec<Vec<String>> = book
            .dependent_levels(s, at("A1"))
            .iter()
            .map(|l| areas(&book, l))
            .collect();
        assert_eq!(
            levels,
            [
                vec!["Data!A1"],
                vec!["Sheet1!B1"],
                vec!["Sheet1!C1:C2"],
                vec!["Sheet1!D1", "Sheet1!D2"],
            ]
        );
        // A cell an array spills into reads what the array's formula reads.
        assert_eq!(
            areas(&book, &book.direct_precedents(s, at("C2"))),
            ["Sheet1!B1"]
        );
        assert!(book.direct_precedents(s, at("A1")).is_empty());
        assert!(book.direct_dependents(s, at("D1")).is_empty());
    }

    #[test]
    fn a_reference_loop_ends() {
        let mut book = Book::new();
        let s = book.first_sheet();
        book.set_input(s, at("A1"), "=B1+1").unwrap();
        book.set_input(s, at("B1"), "=A1+1").unwrap();
        assert_eq!(book.precedent_levels(s, at("A1")).len(), 2);
        assert_eq!(book.dependent_levels(s, at("A1")).len(), 2);
    }
}
