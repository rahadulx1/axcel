//! Cells taken from a book to be put back or copied as they are: what
//! undoing an edit holds, and what is copied to be pasted. A number or
//! text goes back without being written out and read again, and a copy of
//! a formula shares the tree it has, moved along (see [`SharedTree`]).

use std::borrow::Cow;
use std::sync::Arc;

use super::copies::Copied;
use super::deps::FastSet;
use super::{Addr, Book, Cell, CellInput, Content};
use crate::formula::{self, SharedTree};
use crate::{CellRange, CellRef, CellValue, SheetId};

/// A cell holding a number, text or another value, or a formula sharing
/// its tree with copies of it.
#[derive(Debug, Clone)]
pub struct HeldCell(pub(super) Cell);

impl HeldCell {
    fn copied(&self) -> Option<&Copied> {
        match &self.0.content {
            Content::Copy(copy) => Some(copy),
            _ => None,
        }
    }

    /// This formula `offset` from the one its tree was made from.
    fn at(copy: &Copied, offset: (i64, i64)) -> Option<Self> {
        Self::of(&copy.tree, offset)
    }

    /// The copy `offset` from the formula `tree` was made from.
    pub(super) fn of(tree: &Arc<SharedTree>, offset: (i64, i64)) -> Option<Self> {
        let (rows, cols) = offset;
        tree.stays_at(rows, cols).then(|| {
            Self(Cell {
                content: Content::Copy(Box::new(Copied {
                    tree: tree.clone(),
                    offset: (rows as i32, cols as i32),
                    value: CellValue::Number(0.),
                    deps: None,
                })),
                extra: None,
            })
        })
    }
}

/// The formula trees among some inputs that read in this book as they did
/// where they come from: sheets may have been renamed since, or be
/// another book's.
#[derive(Debug, Default)]
pub struct KnownTrees(FastSet<usize>);

impl KnownTrees {
    fn has(&self, tree: &Arc<SharedTree>) -> bool {
        self.0.contains(&(Arc::as_ptr(tree) as usize))
    }
}

impl CellInput {
    /// What the input reads as: the text typed, a formula's text with its
    /// `=`, or a value written out.
    pub fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Typed(text) => Cow::Borrowed(text),
            Self::Held(held) => held.0.input(),
            Self::Kept(kept) => Cow::Owned(format!("={}", kept.formula)),
            Self::Array { formula, .. } => Cow::Borrowed(formula),
            Self::Rich(rich) => Cow::Owned(rich.text()),
            Self::Number { value, .. } => Cow::Owned(value.to_string()),
        }
    }

    pub fn is_formula(&self) -> bool {
        match self {
            Self::Typed(text) => text.starts_with('='),
            Self::Held(held) => held.copied().is_some(),
            Self::Kept(_) | Self::Array { .. } => true,
            Self::Rich(_) | Self::Number { .. } => false,
        }
    }

    /// Whether it is text to be typed.
    pub fn is_typed(&self) -> bool {
        matches!(self, Self::Typed(_))
    }

    /// Whether it is a value with a format its text implied.
    pub fn implies_format(&self) -> bool {
        matches!(self, Self::Held(held) if held.0.implicit().is_some())
    }

    /// A value to be stored as it is, not as its text would be read.
    pub fn value(value: CellValue) -> Self {
        Self::Held(HeldCell(Cell {
            content: Content::Value(value),
            extra: None,
        }))
    }

    /// The input as text to be typed, for a book its format or date
    /// system may mean something else in.
    pub fn typed(&self) -> Self {
        match self {
            Self::Held(held) if held.0.implicit().is_some() => {
                Self::Typed(self.text().into_owned())
            }
            _ => self.clone(),
        }
    }

    /// The input that copying this one `rows` down and `cols` across
    /// writes, when that is known without going through its text.
    pub fn copied(&self, rows: i64, cols: i64, known: &KnownTrees) -> Option<Self> {
        let Self::Held(held) = self else {
            return None;
        };
        let Some(copy) = held.copied() else {
            return Some(self.clone());
        };
        if !known.has(&copy.tree) {
            return None;
        }
        let (r, c) = copy.offset;
        HeldCell::at(copy, (i64::from(r) + rows, i64::from(c) + cols)).map(Self::Held)
    }

    /// The input that moving this one along with all the cells of `source`
    /// on its sheet writes: as [`formula::move_references`] has it, when
    /// that is known without going through its text. `stays` says whether
    /// it lands on the sheet it is from.
    pub fn moved(
        &self,
        source: CellRange,
        (rows, cols): (i64, i64),
        stays: bool,
        known: &KnownTrees,
    ) -> Option<Self> {
        let Self::Held(held) = self else {
            return None;
        };
        let Some(copy) = held.copied() else {
            return Some(self.clone());
        };
        if !known.has(&copy.tree) || copy.tree.reads_more() || !copy.tree.reads_all() {
            return None;
        }
        let from = (i64::from(copy.offset.0), i64::from(copy.offset.1));
        let to = (from.0 + rows, from.1 + cols);
        let follows = copy.tree.reads().iter().all(|read| {
            let Some(was) = read.at(from.0, from.1).filter(|_| read.sheet.is_none()) else {
                return false;
            };
            let inside = source.contains(was.start) && source.contains(was.end);
            let wanted = match inside {
                true => formula::translated(was, rows, cols),
                false => stays.then_some(was),
            };
            wanted.is_some() && read.at(to.0, to.1) == wanted
        });
        follows
            .then(|| HeldCell::at(copy, to).map(Self::Held))
            .flatten()
    }
}

/// Inputs are the same when typing them would be.
impl PartialEq for CellInput {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Typed(a), Self::Typed(b)) => a == b,
            (Self::Kept(a), Self::Kept(b)) => a == b,
            (Self::Rich(a), Self::Rich(b)) => a == b,
            (
                Self::Array {
                    formula,
                    rows,
                    cols,
                },
                Self::Array {
                    formula: f,
                    rows: r,
                    cols: c,
                },
            ) => (formula, rows, cols) == (f, r, c),
            (
                Self::Number { value, format },
                Self::Number {
                    value: v,
                    format: f,
                },
            ) => (value, format) == (v, f),
            (Self::Held(held), other) | (other, Self::Held(held)) => match other {
                Self::Held(other) => {
                    held.0.input() == other.0.input() && held.0.implicit() == other.0.implicit()
                }
                Self::Typed(text) => held.0.input() == *text,
                Self::Number { value, format } => {
                    matches!(held.0.value(), CellValue::Number(n) if n == value)
                        && held.0.implicit() == format.as_ref()
                }
                _ => false,
            },
            _ => false,
        }
    }
}

impl Cell {
    /// The input that puts this cell back.
    pub(super) fn into_input(self) -> CellInput {
        match self.content {
            Content::Kept(k) => CellInput::Kept(k),
            Content::Rich(r) => CellInput::Rich(Box::new(r.text)),
            Content::Formula(ref f) => {
                let formula = self.text().to_owned();
                match f.fixed {
                    Some((rows, cols)) => CellInput::Array {
                        formula,
                        rows,
                        cols,
                    },
                    None => CellInput::Typed(formula),
                }
            }
            Content::Copy(_) | Content::Value(_) => CellInput::Held(HeldCell(self)),
        }
    }

    pub(super) fn to_input(&self) -> CellInput {
        self.clone().into_input()
    }
}

impl Book {
    /// What copying the cells of `range` that hold something copies, in
    /// row-major order. Rich text and formulas kept from a file are here
    /// as the text they read as.
    pub fn inputs_to_copy(&self, sheet: SheetId, range: CellRange) -> Vec<(CellRef, CellInput)> {
        self.grid(sheet)
            .into_iter()
            .flat_map(|g| g.cells.range(range))
            .map(|(at, cell)| {
                let input = match &cell.content {
                    Content::Copy(_) | Content::Value(_) => CellInput::Held(HeldCell(cell.clone())),
                    _ => CellInput::Typed(cell.input().into_owned()),
                };
                (at, input)
            })
            .collect()
    }

    /// `input`, sharing its tree with what is copied from it when it is a
    /// formula that can.
    pub fn input_to_share(&self, sheet: SheetId, input: CellInput) -> CellInput {
        let CellInput::Typed(text) = &input else {
            return input;
        };
        let Some(src) = text.strip_prefix('=') else {
            return input;
        };
        if *self.with_bare_tables(sheet, text) != **text {
            return input;
        }
        let Some(tree) = SharedTree::new(src, &|name| self.sheet_by_name(name)) else {
            return input;
        };
        CellInput::Held(HeldCell(Cell {
            content: Content::Copy(Box::new(Copied {
                tree: Arc::new(tree),
                offset: (0, 0),
                value: CellValue::Number(0.),
                deps: None,
            })),
            extra: None,
        }))
    }

    /// The trees of the formulas among `inputs` that read the same typed
    /// on `sheet` of this book.
    pub fn known_trees<'a>(
        &self,
        sheet: SheetId,
        inputs: impl Iterator<Item = &'a CellInput>,
    ) -> KnownTrees {
        let mut known = KnownTrees::default();
        let mut seen: FastSet<usize> = FastSet::default();
        for input in inputs {
            let CellInput::Held(held) = input else {
                continue;
            };
            let Some(copy) = held.copied() else {
                continue;
            };
            let id = Arc::as_ptr(&copy.tree) as usize;
            if !seen.insert(id) {
                continue;
            }
            let text = format!("={}", copy.tree.text());
            let expr = formula::parse_with(copy.tree.text(), &|name| self.sheet_by_name(name));
            if *self.with_bare_tables(sheet, &text) == *text
                && expr.as_ref() == Ok(copy.tree.expr())
            {
                known.0.insert(id);
            }
        }
        known
    }

    /// The formulas on `sheet` with a reference to cells of `source` on
    /// `source_sheet` in their text, but for those in cells `skip` picks,
    /// and some without one: what [`formula::move_references`] may change.
    pub fn formulas_naming(
        &self,
        sheet: SheetId,
        source_sheet: SheetId,
        source: CellRange,
        skip: impl Fn(CellRef) -> bool,
    ) -> Vec<(CellRef, Cow<'_, str>)> {
        let may_name = |cell: &Cell| match &cell.content {
            Content::Value(_) | Content::Rich(_) => false,
            Content::Copy(copy) if !copy.tree.reads_more() && copy.tree.reads_all() => {
                let (rows, cols) = (i64::from(copy.offset.0), i64::from(copy.offset.1));
                copy.tree.reads().iter().any(|read| {
                    read.sheet.unwrap_or(sheet) == source_sheet
                        && read
                            .at(rows, cols)
                            .is_none_or(|r| source.contains(r.start) && source.contains(r.end))
                })
            }
            _ => true,
        };
        self.grid(sheet)
            .into_iter()
            .flat_map(|g| g.cells.iter())
            .filter(|(at, cell)| may_name(cell) && !skip(*at))
            .map(|(at, cell)| (at, cell.input()))
            .collect()
    }

    /// Writes a cell held, without recalculating.
    pub(super) fn write_held(&mut self, addr: Addr, held: &HeldCell) {
        let content = match &held.0.content {
            Content::Copy(copy) => {
                let (rows, cols) = (i64::from(copy.offset.0), i64::from(copy.offset.1));
                let deps = match copy.tree.reads_more() {
                    false => None,
                    true => copy
                        .tree
                        .at(rows, cols)
                        .map(|expr| Box::new(self.dependencies(addr.sheet, Some(addr.at), &expr))),
                };
                Content::Copy(Box::new(Copied {
                    tree: copy.tree.clone(),
                    offset: copy.offset,
                    value: CellValue::Number(0.),
                    deps,
                }))
            }
            _ => {
                self.remove(addr);
                if let Some(grid) = self.grid_mut(addr.sheet) {
                    grid.cells.insert(addr.at, held.0.clone());
                }
                if self.precision_as_displayed {
                    self.store_as_displayed(addr);
                }
                return;
            }
        };
        self.write(addr, "", Some((content, None)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::cells_of;
    use super::*;

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    /// Formulas of every way of referring, each twice so they share.
    const FORMULAS: &[&str] = &[
        "=A1",
        "=A1+$B$2",
        "=SUM(A1:C3)*2",
        "=SUM($A1:C$3)",
        "=IF(B2>1,\"A1\",Other!A1)",
        "=Other!$A$1+D4",
        "=SUM(A:A)",
        "=SUM(2:2)",
        "=Rate*B2",
        "=LET(x,B2,x+C3)",
        "=-B3%",
        "=B1-C1",
        "={1,2;3,4}+A4",
        "=NoSuch(A1)",
        "=OFFSET(B2,1,1)",
        "=ROW(B7)",
    ];

    fn book() -> (Book, SheetId, SheetId) {
        let mut book = Book::new();
        let s = book.first_sheet();
        let other = book.add_sheet(Some("Other"), None).unwrap();
        book.define_name("Rate", None, "=Sheet1!$A$1").unwrap();
        for (i, f) in FORMULAS.iter().enumerate() {
            let first = CellRef::new(9, i as u32 * 3 + 6);
            book.set_input(s, first, f).unwrap();
            let src = f.strip_prefix('=').unwrap();
            let next = formula::shift_references(src, 1, 0);
            book.set_input(
                s,
                first.step(crate::Direction::Down).unwrap(),
                &format!("={next}"),
            )
            .unwrap();
        }
        for (cell, v) in [
            ("A1", "2026-01-02"),
            ("B2", "3"),
            ("C3", "'5"),
            ("D4", "5%"),
        ] {
            book.set_input(s, at(cell), v).unwrap();
        }
        (book, s, other)
    }

    #[test]
    fn copying_and_moving_a_held_input_write_what_rewriting_its_text_does() {
        let (book, s, _) = book();
        let inputs = book.inputs_to_copy(s, book.used_range(s).unwrap());
        let known = book.known_trees(s, inputs.iter().map(|(_, i)| i));
        let mut held = 0;
        for (from, input) in &inputs {
            let text = input.text();
            for (rows, cols) in [(0, 0), (5, 2), (-1, 0), (0, -1), (-9, -6), (1_048_570, 0)] {
                let want = match text.strip_prefix('=') {
                    Some(src) => format!("={}", formula::shift_references(src, rows, cols)),
                    None => text.to_string(),
                };
                if let Some(copy) = input.copied(rows, cols, &known) {
                    held += 1;
                    assert_eq!(copy.text(), want, "{from} by {rows},{cols}");
                }
                let source = CellRange::new(at("A1"), at("C5"));
                let on_source = |sheet: Option<&str>| sheet.is_none_or(|n| n == "Sheet1");
                for stays in [true, false] {
                    let want = match text.strip_prefix('=') {
                        Some(src) => format!(
                            "={}",
                            formula::move_references(
                                src,
                                &on_source,
                                source,
                                (rows, cols),
                                None,
                                (!stays).then_some("Sheet1"),
                            )
                        ),
                        None => text.to_string(),
                    };
                    if let Some(moved) = input.moved(source, (rows, cols), stays, &known) {
                        held += 1;
                        assert_eq!(moved.text(), want, "{from} moved by {rows},{cols}");
                    }
                }
            }
        }
        assert!(held > 100, "{held}");
    }

    #[test]
    fn writing_a_held_input_is_typing_it() {
        let (mut book, s, other) = book();
        let inputs = book.inputs_to_copy(s, book.used_range(s).unwrap());
        let mut typed = book.clone();
        let edit = |input: &dyn Fn(&CellInput) -> CellInput| -> Vec<_> {
            let on = |sheet| {
                let inputs = inputs.iter();
                inputs.map(move |(at, i)| (sheet, CellRef::new(at.row + 30, at.col), input(i)))
            };
            on(s).chain(on(other)).collect()
        };
        let undo = book.apply_inputs(&edit(&CellInput::clone));
        typed.apply_inputs(&edit(&|i| CellInput::Typed(i.text().into_owned())));
        for sheet in [s, other] {
            for cell in cells_of(&typed.used_range(sheet).unwrap()) {
                assert_eq!(book.get(sheet, cell), typed.get(sheet, cell), "{cell}");
                assert_eq!(book.input(sheet, cell), typed.input(sheet, cell), "{cell}");
                assert_eq!(
                    book.format_at(sheet, cell),
                    typed.format_at(sheet, cell),
                    "{cell}"
                );
            }
        }
        // They are linked: a change reaches them.
        for book in [&mut book, &mut typed] {
            book.set_input(s, at("A31"), "100").unwrap();
            book.set_input(s, at("A1"), "7").unwrap();
        }
        for cell in cells_of(&typed.used_range(s).unwrap()) {
            assert_eq!(book.get(s, cell), typed.get(s, cell), "{cell}");
        }
        book.apply_inputs(&undo);
        assert!(book.used_range(other).is_none());
    }

    #[test]
    fn a_tree_naming_a_sheet_renamed_since_is_not_known() {
        let (mut book, s, other) = book();
        let inputs = book.inputs_to_copy(s, book.used_range(s).unwrap());
        let trees = |book: &Book| book.known_trees(s, inputs.iter().map(|(_, i)| i)).0.len();
        let before = trees(&book);
        book.rename_sheet(other, "Another").unwrap();
        assert!(trees(&book) < before);
    }
}
