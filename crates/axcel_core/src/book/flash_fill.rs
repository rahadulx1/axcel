//! Flash Fill (Data > Flash Fill, Ctrl+E): fills a column from what the
//! cells already typed in it take from the columns beside them.
//!
//! What is looked for is a run of parts, the same for every row: pieces
//! of the row's cells (a word, a run of digits, the text between two
//! marks, characters counted from an end, each perhaps in another case)
//! with fixed text between them. Of the runs that give every example
//! exactly, the one that explains it most simply is used. This is axcel's
//! own search: Excel does not say how its Flash Fill chooses, and the two
//! can differ where the examples leave a choice.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::fmt;

use super::{Book, SheetEdit, text_input};
use crate::{CellRange, CellRef, SheetId};

/// The marks text is split at.
const MARKS: &[char] = &[
    ' ', ',', '@', '.', '-', '/', '\\', ':', ';', '_', '(', ')', '|', '#', '&', '=',
];
/// The most examples looked at together, the longest one, and the most
/// states tried: a pattern is found long before, or not at all.
const MAX_EXAMPLES: usize = 40;
const MAX_LEN: usize = 200;
const MAX_STATES: usize = 50_000;

/// Why nothing was filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashFillError {
    /// The column has no example typed in it, or no data beside it.
    NoExample,
    /// The examples follow no pattern found.
    NoPattern,
}

impl fmt::Display for FlashFillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoExample => {
                "Type an example of what you want in a column beside the data, then run Flash \
                 Fill in that column."
            }
            Self::NoPattern => {
                "No pattern was found in the data beside the selection. Typing one or two more \
                 examples can help."
            }
        })
    }
}

impl std::error::Error for FlashFillError {}

/// How a cell's text is cut into pieces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Cut {
    Whole,
    /// Runs of letters and digits.
    Words,
    Letters,
    Digits,
    /// What stands between one mark and the next.
    Between(char),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Case {
    Same,
    Lower,
    Upper,
    /// The first letter of each word upper case, the others lower.
    Proper,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Part {
    Fixed(String),
    /// Of the column `col`, the piece `nth` (from the end when
    /// `from_end`), or only its first `first` characters.
    Piece {
        col: usize,
        cut: Cut,
        nth: usize,
        from_end: bool,
        first: Option<usize>,
        case: Case,
    },
    /// `len` characters of the column `col` from the `from`th, counted
    /// from the end when `from_end`.
    Chars {
        col: usize,
        from: usize,
        len: usize,
        from_end: bool,
        case: Case,
    },
}

impl Case {
    const ALL: [Self; 4] = [Self::Same, Self::Lower, Self::Upper, Self::Proper];

    fn of(self, text: &str) -> String {
        match self {
            Self::Same => text.to_owned(),
            Self::Lower => text.to_lowercase(),
            Self::Upper => text.to_uppercase(),
            Self::Proper => {
                let mut inside = false;
                let mut out = String::with_capacity(text.len());
                for c in text.chars() {
                    if inside {
                        out.extend(c.to_lowercase());
                    } else {
                        out.extend(c.to_uppercase());
                    }
                    inside = c.is_alphanumeric();
                }
                out
            }
        }
    }

    fn cost(self) -> u32 {
        if self == Self::Same { 0 } else { 4 }
    }
}

fn pieces(text: &str, cut: Cut) -> Vec<&str> {
    let runs = |keep: fn(char) -> bool| -> Vec<&str> {
        text.split(|c| !keep(c)).filter(|p| !p.is_empty()).collect()
    };
    match cut {
        Cut::Whole => vec![text.trim()],
        Cut::Words => runs(char::is_alphanumeric),
        Cut::Letters => runs(char::is_alphabetic),
        Cut::Digits => runs(|c| c.is_ascii_digit()),
        Cut::Between(mark) => text.split(mark).map(str::trim).collect(),
    }
}

/// The first `n` characters of `text`, when it has as many.
fn first_chars(text: &str, n: usize) -> Option<&str> {
    match text.char_indices().nth(n) {
        Some((end, _)) => Some(&text[..end]),
        None if text.chars().count() == n => Some(text),
        None => None,
    }
}

impl Part {
    /// What the part gives for a row's cells; `None` where the row has no
    /// such piece.
    fn of(&self, row: &[String]) -> Option<String> {
        match self {
            Self::Fixed(text) => Some(text.clone()),
            Self::Piece {
                col,
                cut,
                nth,
                from_end,
                first,
                case,
            } => {
                let all = pieces(row.get(*col)?, *cut);
                let at = match from_end {
                    true => all.len().checked_sub(nth + 1)?,
                    false => *nth,
                };
                let piece = all.get(at)?;
                let piece = match first {
                    Some(n) => first_chars(piece, *n)?,
                    None => piece,
                };
                (!piece.is_empty()).then(|| case.of(piece))
            }
            Self::Chars {
                col,
                from,
                len,
                from_end,
                case,
            } => {
                let chars: Vec<char> = row.get(*col)?.chars().collect();
                let start = match from_end {
                    true => chars.len().checked_sub(*from)?,
                    false => *from,
                };
                let text: String = chars.get(start..start + len)?.iter().collect();
                Some(case.of(&text))
            }
        }
    }

    /// How much the part takes to believe: pieces that stand on their own
    /// are likelier than characters counted off, and those than letters
    /// that happen to be the same in every row.
    fn cost(&self) -> u32 {
        match self {
            Self::Fixed(text) => {
                16 + text
                    .chars()
                    .map(|c| if c.is_alphanumeric() { 40 } else { 2 })
                    .sum::<u32>()
            }
            Self::Piece {
                col,
                cut,
                nth,
                from_end,
                first,
                case,
            } => {
                let cut = match cut {
                    Cut::Whole => 18,
                    Cut::Words => 20,
                    Cut::Letters | Cut::Digits => 21,
                    Cut::Between(_) => 22,
                };
                let at = 4 * *nth as u32 + u32::from(*from_end);
                let first = if first.is_some() { 7 } else { 0 };
                cut + at + first + case.cost() + (*col as u32).min(5)
            }
            Self::Chars {
                col,
                from,
                from_end,
                case,
                ..
            } => {
                36 + (*from as u32).min(8)
                    + 2 * u32::from(*from_end)
                    + case.cost()
                    + (*col as u32).min(5)
            }
        }
    }
}

/// Every piece the cells of `row` can be cut into, with the text it is.
fn candidates(row: &[String]) -> Vec<(Part, String)> {
    let mut out = Vec::new();
    for (col, text) in row.iter().enumerate() {
        if text.is_empty() || text.chars().count() > MAX_LEN {
            continue;
        }
        let marks = MARKS.iter().filter(|m| text.contains(**m));
        let cuts = [Cut::Whole, Cut::Words, Cut::Letters, Cut::Digits]
            .into_iter()
            .chain(marks.map(|m| Cut::Between(*m)));
        for cut in cuts {
            let all = pieces(text, cut);
            for (i, piece) in all.iter().enumerate() {
                for (nth, from_end) in [(i, false), (all.len() - 1 - i, true)] {
                    // Counted from the end a whole cell is the same cell.
                    if from_end && cut == Cut::Whole {
                        continue;
                    }
                    let part = Part::Piece {
                        col,
                        cut,
                        nth,
                        from_end,
                        first: None,
                        case: Case::Same,
                    };
                    out.push((part, (*piece).to_owned()));
                }
            }
        }
    }
    out
}

/// The parts that can come next where the first example still has `rest`
/// to say.
fn next_parts(row: &[String], cut: &[(Part, String)], rest: &str, fixed: bool) -> Vec<Part> {
    let mut out: HashSet<Part> = HashSet::new();
    let rest_chars: Vec<char> = rest.chars().collect();
    let agrees = |text: &str| {
        text.chars()
            .zip(&rest_chars)
            .take_while(|(a, b)| a == *b)
            .count()
    };
    for (part, piece) in cut {
        for of in Case::ALL {
            let text = of.of(piece);
            let len = text.chars().count();
            let same = agrees(&text);
            if same == 0 {
                continue;
            }
            let Part::Piece {
                col,
                cut,
                nth,
                from_end,
                ..
            } = *part
            else {
                continue;
            };
            let whole = same == len;
            // The start of a word: an initial, or a short code.
            for first in (whole.then_some(None).into_iter())
                .chain((cut == Cut::Words && !whole || same > 1).then_some(Some(1)))
                .chain((cut == Cut::Words && !whole && same > 1).then_some(Some(same)))
                .chain((cut == Cut::Words && whole && len == 1).then_some(Some(1)))
            {
                out.insert(Part::Piece {
                    col,
                    cut,
                    nth,
                    from_end,
                    first,
                    case: of,
                });
            }
        }
    }
    for (col, text) in row.iter().enumerate() {
        let chars: Vec<char> = text.chars().take(MAX_LEN).collect();
        for from in 0..chars.len() {
            for case in Case::ALL {
                let tail: String = chars[from..].iter().collect();
                let same = agrees(&case.of(&tail));
                for len in 1..=same.min(chars.len() - from) {
                    for from_end in [false, true] {
                        let from = if from_end { chars.len() - from } else { from };
                        out.insert(Part::Chars {
                            col,
                            from,
                            len,
                            from_end,
                            case,
                        });
                    }
                }
            }
        }
    }
    // Two runs of fixed text in a row are one.
    if !fixed {
        for len in 1..=rest_chars.len() {
            out.insert(Part::Fixed(rest_chars[..len].iter().collect()));
        }
    }
    out.into_iter().collect()
}

/// Whether `at` in `text` is between two letters or two digits. Fixed text
/// that meets a piece there is a coincidence: the last letter of "zebra"
/// is not the "a" of a name beside it.
fn inside_a_word(text: &str, at: usize) -> bool {
    let (before, after) = text.split_at(at);
    match (before.chars().next_back(), after.chars().next()) {
        (Some(a), Some(b)) => {
            (a.is_alphabetic() && b.is_alphabetic()) || (a.is_numeric() && b.is_numeric())
        }
        _ => false,
    }
}

/// The simplest run of parts that gives each example's output from its
/// row, the pieces of at least one cell among them.
fn pattern(examples: &[(Vec<String>, String)]) -> Option<Vec<Part>> {
    let (first_row, first) = examples.first()?;
    if examples
        .iter()
        .any(|(_, out)| out.is_empty() || out.chars().count() > MAX_LEN)
    {
        return None;
    }
    let cut = candidates(first_row);
    // A state is how far into every example the parts so far have come;
    // the parts themselves are links back through `made`.
    let mut made: Vec<(Option<usize>, Option<Part>)> = vec![(None, None)];
    let mut queue = BinaryHeap::from([Reverse((
        0u32,
        0usize,
        vec![0usize; examples.len()],
        false,
        false,
    ))]);
    let mut done = HashSet::new();
    while let Some(Reverse((cost, link, at, fixed, taken))) = queue.pop() {
        if examples
            .iter()
            .zip(&at)
            .all(|((_, out), at)| *at == out.len())
        {
            if !taken {
                continue;
            }
            let mut parts = Vec::new();
            let mut link = Some(link);
            while let Some(i) = link {
                parts.extend(made[i].1.clone());
                link = made[i].0;
            }
            parts.reverse();
            return Some(parts);
        }
        if done.len() > MAX_STATES || !done.insert((at.clone(), fixed, taken)) {
            continue;
        }
        for part in next_parts(first_row, &cut, &first[at[0]..], fixed) {
            let after: Option<Vec<usize>> = examples
                .iter()
                .zip(&at)
                .map(|((row, out), at)| {
                    let text = part.of(row)?;
                    out[*at..].starts_with(&text).then_some(at + text.len())
                })
                .collect();
            let Some(after) = after else {
                continue;
            };
            let is_fixed = matches!(part, Part::Fixed(_));
            if is_fixed != fixed && at[0] > 0 && inside_a_word(first, at[0]) {
                continue;
            }
            let cost = cost + part.cost();
            if done.contains(&(after.clone(), is_fixed, taken || !is_fixed)) {
                continue;
            }
            made.push((Some(link), Some(part)));
            queue.push(Reverse((
                cost,
                made.len() - 1,
                after,
                is_fixed,
                taken || !is_fixed,
            )));
        }
    }
    None
}

impl Book {
    /// Plans Flash Fill in the column of `at`: the empty cells beside the
    /// data are filled as the ones typed there show.
    pub fn flash_fill_edits(
        &self,
        sheet: SheetId,
        at: CellRef,
    ) -> Result<Vec<SheetEdit>, FlashFillError> {
        let region = self.current_region(sheet, at);
        // The cells beside it: the region without this column, which the
        // cell can stand just outside of.
        let columns: Vec<u32> = (region.start.col..=region.end.col)
            .filter(|col| *col != at.col)
            .collect();
        if columns.is_empty() {
            return Err(FlashFillError::NoExample);
        }
        let shown = |row: u32, col: u32| {
            self.display(sheet, CellRef::new(row, col))
                .unwrap_or_default()
        };
        let source = |row: u32| -> Vec<String> { columns.iter().map(|c| shown(row, *c)).collect() };
        let column = CellRange::new(
            CellRef::new(region.start.row, at.col),
            CellRef::new(region.end.row, at.col),
        );
        let typed: Vec<u32> = self
            .inputs_in(sheet, column)
            .into_iter()
            .map(|(at, _)| at.row)
            .collect();
        let examples = |rows: &[u32]| -> Vec<(Vec<String>, String)> {
            rows.iter()
                .map(|row| (source(*row), shown(*row, at.col)))
                .filter(|(_, out)| !out.is_empty())
                .take(MAX_EXAMPLES)
                .collect()
        };
        // The first row can be headings, which follow no pattern.
        let headed = typed.first() == Some(&region.start.row) && typed.len() > 1;
        let tries: Vec<Vec<(Vec<String>, String)>> = std::iter::once(examples(&typed))
            .chain(headed.then(|| examples(&typed[1..])))
            .collect();
        if tries[0].is_empty() {
            return Err(FlashFillError::NoExample);
        }
        let parts = tries
            .iter()
            .find_map(|examples| pattern(examples))
            .ok_or(FlashFillError::NoPattern)?;
        let has: HashSet<u32> = typed.into_iter().collect();
        let mut cells = Vec::new();
        for row in region.start.row..=region.end.row {
            // Nothing goes in over the first example's headings.
            if has.contains(&row)
                || (row == region.start.row && self.reads_as_heading(sheet, region))
            {
                continue;
            }
            let from = source(row);
            let made: Option<String> = parts.iter().map(|p| p.of(&from)).collect();
            if let Some(text) = made {
                // What reads as a number becomes one; nothing becomes a
                // formula.
                let input = match text.starts_with(['=', '+', '-', '@', '\'']) {
                    true => text_input(&text),
                    false => text,
                };
                cells.push((CellRef::new(row, at.col), input));
            }
        }
        if cells.is_empty() {
            return Err(FlashFillError::NoPattern);
        }
        Ok(vec![SheetEdit::Inputs(cells)])
    }

    fn reads_as_heading(&self, sheet: SheetId, region: CellRange) -> bool {
        region.rows() > 1 && self.has_header_row(sheet, region, region.start.col)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: SheetId = SheetId(0);

    /// Fills the last column of `rows`, `""` where it is empty, and
    /// returns that column.
    fn filled(rows: &[&[&str]]) -> Result<Vec<String>, FlashFillError> {
        let mut book = Book::new();
        for (r, cells) in (0u32..).zip(rows) {
            for (c, text) in (0u32..).zip(*cells) {
                let input = text_input(text);
                book.set_input(S, CellRef::new(r, c), &input).unwrap();
            }
        }
        let col = rows[0].len() as u32 - 1;
        let edits = book.flash_fill_edits(S, CellRef::new(1, col))?;
        book.apply_batch(S, edits).unwrap();
        Ok((0..rows.len() as u32)
            .map(|r| book.display(S, CellRef::new(r, col)).unwrap_or_default())
            .collect())
    }

    #[test]
    fn names_are_taken_apart_and_put_together() {
        let first = filled(&[&["Ann Lee", "Ann"], &["Bob Ray", ""], &["Cy Van Orr", ""]]);
        assert_eq!(first.unwrap(), ["Ann", "Bob", "Cy"]);
        let last = filled(&[
            &["Ann Lee", "Lee"],
            &["Bob Q. Ray", "Ray"],
            &["Cy Van Orr", ""],
        ]);
        assert_eq!(last.unwrap(), ["Lee", "Ray", "Orr"]);
        let swapped = filled(&[&["Ann Lee", "Lee, Ann"], &["Bob Ray", ""]]);
        assert_eq!(swapped.unwrap(), ["Lee, Ann", "Ray, Bob"]);
        let initials = filled(&[&["Ann", "Lee", "A. Lee"], &["Bob", "Ray", ""]]);
        assert_eq!(initials.unwrap(), ["A. Lee", "B. Ray"]);
        let mail = filled(&[&["Ann", "Lee", "ann.lee@acme.com"], &["Bob", "Ray", ""]]);
        assert_eq!(mail.unwrap(), ["ann.lee@acme.com", "bob.ray@acme.com"]);
    }

    #[test]
    fn codes_are_cut_at_marks_and_by_place() {
        let host = filled(&[&["ann@acme.com", "acme"], &["bo@zed.org", ""]]);
        assert_eq!(host.unwrap(), ["acme", "zed"]);
        let phone = filled(&[&["5551234567", "555-123-4567"], &["4449876543", ""]]);
        assert_eq!(phone.unwrap(), ["555-123-4567", "444-987-6543"]);
        let year = filled(&[&["INV-2024-001", "2024"], &["INV-2025-117", ""]]);
        assert_eq!(year.unwrap(), ["2024", "2025"]);
        let upper = filled(&[&["red pen", "RED PEN"], &["ink", ""]]);
        assert_eq!(upper.unwrap(), ["RED PEN", "INK"]);
    }

    #[test]
    fn a_second_example_settles_what_the_first_leaves_open() {
        let rows: [&[&str]; 3] = [
            &["Ann Mary Lee", "AL"],
            &["Bob Ray", "BR"],
            &["Cy Van Orr", ""],
        ];
        assert_eq!(filled(&rows).unwrap(), ["AL", "BR", "CO"]);
    }

    #[test]
    fn headings_are_left_out_and_rows_without_the_piece_stay_empty() {
        let rows: [&[&str]; 4] = [
            &["Mail", "User"],
            &["ann@acme.com", "ann"],
            &["", ""],
            &["bob@zed.org", ""],
        ];
        // The empty row ends the data beside the cell.
        assert_eq!(filled(&rows[..2]), Err(FlashFillError::NoPattern));
        let rows: [&[&str]; 4] = [rows[0], rows[1], &["-", ""], rows[3]];
        assert_eq!(filled(&rows).unwrap(), ["User", "ann", "", "bob"]);
    }

    #[test]
    fn what_follows_no_pattern_is_refused() {
        let none = filled(&[&["Ann", "zebra"], &["Bob", ""]]);
        assert_eq!(none, Err(FlashFillError::NoPattern));
        assert_eq!(
            filled(&[&["Ann", ""], &["Bob", ""]]),
            Err(FlashFillError::NoExample)
        );
        // Nothing typed by it becomes a formula.
        let sum = filled(&[&["a x", "=a"], &["b y", ""]]);
        assert_eq!(sum.unwrap(), ["=a", "=b"]);
    }

    #[test]
    fn long_texts_are_given_up_on_in_time() {
        let long = "lorem ipsum dolor sit amet ".repeat(6);
        let turned: String = long.chars().rev().collect();
        let start = std::time::Instant::now();
        let rows: [&[&str]; 2] = [&[&long, &turned], &["x", ""]];
        let _ = filled(&rows);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
