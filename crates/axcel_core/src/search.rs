//! Find and replace: which cells match a query, in what order a search
//! visits them, and what replacing in their inputs produces.
//!
//! Queries take the wildcards other spreadsheets use: `*` for any run of
//! characters, `?` for any one character, and `~` before either (or
//! before `~`) for the character itself.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::formula::{FormulaLocale, Wildcards};
use crate::{Book, CellRange, CellRef, CellValue, FormulaError, MAX_COLS, SheetId};

/// What text of a cell a search reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LookIn {
    /// What was typed: formulas as written, numbers before formatting.
    #[default]
    Formulas,
    /// What the cell shows: formula results, numbers in their format.
    Values,
    /// Its note.
    Notes,
    /// Its threaded comment and the replies.
    Comments,
}

/// The order a search visits a sheet's cells in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchOrder {
    /// Across each row, then down to the next.
    #[default]
    ByRows,
    /// Down each column, then across to the next.
    ByColumns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    pub match_case: bool,
    /// The query must match the cell's whole text, not just part of it.
    pub whole_cell: bool,
    pub look_in: LookIn,
    pub order: SearchOrder,
    /// The language formulas are read and replaced in, as the formula bar
    /// shows them: `=SUMME(A1;2)` in German. Error values in what cells
    /// show are in it too.
    pub language: FormulaLocale,
}

/// Where a search looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Within {
    Sheet(SheetId),
    /// Every sheet, in tab order.
    Book,
}

/// A matching cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Found {
    pub sheet: SheetId,
    pub at: CellRef,
}

/// What replacing every match would write.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Replacements {
    /// New inputs for the cells that change, ready for [`Book::apply`].
    pub edits: Vec<(SheetId, CellRef, String)>,
    /// Matching cells left alone because the replacement would make a
    /// formula that does not parse.
    pub invalid: Vec<Found>,
}

/// How many rows a thread searches before it takes the next ones, and
/// looks whether it is to stop.
const ROWS_AT_A_TIME: u32 = 2048;
/// Sheets of fewer cells than this are searched on one thread.
const PARALLEL_MIN: usize = 20_000;

/// A query compiled with its options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    /// The query, lower-cased unless matching case.
    pattern: Wildcards,
    options: SearchOptions,
}

/// Lower-cases one character to one character, so positions in folded
/// text are positions in the original.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl Search {
    /// A search for `query`, or `None` when it is empty.
    pub fn new(query: &str, options: SearchOptions) -> Option<Self> {
        if query.is_empty() {
            return None;
        }
        let pattern = if options.match_case {
            query.to_owned()
        } else {
            query.chars().map(fold).collect()
        };
        Some(Self {
            pattern: Wildcards::new(&pattern),
            options,
        })
    }

    pub fn options(&self) -> SearchOptions {
        self.options
    }

    /// `text` as the pattern sees it.
    fn chars(&self, text: &str) -> Vec<char> {
        if self.options.match_case {
            text.chars().collect()
        } else {
            text.chars().map(fold).collect()
        }
    }

    /// The first match in `chars` at or after `from`. Matching the whole
    /// cell, only a match covering all of it counts.
    fn span(&self, chars: &[char], from: usize) -> Option<Range<usize>> {
        let span = self.pattern.span(chars, from)?;
        if self.options.whole_cell && span != (0..chars.len()) {
            return None;
        }
        Some(span)
    }

    /// Whether `text` matches.
    pub fn is_match(&self, text: &str) -> bool {
        // Nearly every search is for plain text in plain text.
        if let Some(literal) = self.pattern.literal()
            && literal.is_ascii()
            && text.is_ascii()
        {
            return self.has_ascii(text.as_bytes(), literal.as_bytes());
        }
        self.span(&self.chars(text), 0).is_some()
    }

    /// [`Search::is_match`] for ASCII without wildcards; `pattern` is
    /// lower-cased unless matching case.
    fn has_ascii(&self, text: &[u8], pattern: &[u8]) -> bool {
        let same = |a: &[u8]| {
            if self.options.match_case {
                a == pattern
            } else {
                a.eq_ignore_ascii_case(pattern)
            }
        };
        if self.options.whole_cell {
            return !text.is_empty() && same(text);
        }
        !pattern.is_empty() && text.windows(pattern.len()).any(same)
    }

    /// `text` with every match replaced by `with`, taken literally, or
    /// `None` when nothing matches.
    pub fn replace(&self, text: &str, with: &str) -> Option<String> {
        let original: Vec<char> = text.chars().collect();
        let chars = self.chars(text);
        let mut out = String::new();
        let mut done = 0;
        while let Some(span) = self.span(&chars, done) {
            out.extend(&original[done..span.start]);
            out.push_str(with);
            done = span.end;
        }
        if done == 0 {
            return None;
        }
        out.extend(&original[done..]);
        Some(out)
    }

    /// The text of a cell this search reads.
    fn cell_text<'a>(&self, book: &'a Book, sheet: SheetId, at: CellRef) -> Option<Cow<'a, str>> {
        let language = self.options.language;
        match self.options.look_in {
            LookIn::Formulas => Some(localized(language, book.input(sheet, at)?)),
            LookIn::Values => match book.get(sheet, at)? {
                CellValue::Error(e) => Some(Cow::Borrowed(language.error_value(*e))),
                _ => book.display(sheet, at).map(Cow::Owned),
            },
            LookIn::Notes | LookIn::Comments => book
                .note_at(sheet, at)
                .map(|n| Cow::Borrowed(n.text.as_str())),
        }
    }

    /// Where `found` comes in the search's order: sheet, then cell.
    fn key(&self, book: &Book, found: Found) -> (usize, u32, u32) {
        let sheet = book.sheet_index(found.sheet).unwrap_or(usize::MAX);
        match self.options.order {
            SearchOrder::ByRows => (sheet, found.at.row, found.at.col),
            SearchOrder::ByColumns => (sheet, found.at.col, found.at.row),
        }
    }

    fn sheets(book: &Book, within: Within) -> Vec<SheetId> {
        match within {
            Within::Sheet(sheet) if book.contains_sheet(sheet) => vec![sheet],
            Within::Sheet(_) => Vec::new(),
            Within::Book => book.sheet_ids(),
        }
    }

    /// Every matching cell, in the order a search visits them.
    pub fn find_all(&self, book: &Book, within: Within) -> Vec<Found> {
        self.find_all_until(book, within, &AtomicBool::new(false))
            .unwrap_or_default()
    }

    /// [`Search::find_all`], given up once `stop` is set: `None` then.
    /// A large sheet is searched on several threads.
    pub fn find_all_until(
        &self,
        book: &Book,
        within: Within,
        stop: &AtomicBool,
    ) -> Option<Vec<Found>> {
        let mut found = Vec::new();
        for sheet in Self::sheets(book, within) {
            let from = found.len();
            self.find_on(book, sheet, stop, &mut found);
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if self.options.order == SearchOrder::ByColumns {
                found[from..].sort_unstable_by_key(|f| (f.at.col, f.at.row));
            }
        }
        Some(found)
    }

    /// Adds the matching cells of `sheet` to `found`, row by row.
    fn find_on(&self, book: &Book, sheet: SheetId, stop: &AtomicBool, found: &mut Vec<Found>) {
        let threads = match self.options.look_in {
            LookIn::Notes => Some(false),
            LookIn::Comments => Some(true),
            LookIn::Formulas | LookIn::Values => None,
        };
        if let Some(threaded) = threads {
            let notes = book.notes(sheet).into_iter().flatten();
            let says = |n: &crate::Note| {
                self.is_match(&n.text) || n.replies.iter().any(|r| self.is_match(&r.text))
            };
            let here = notes.filter(|(_, n)| n.threaded == threaded && says(n));
            found.extend(here.map(|(at, _)| Found { sheet, at: *at }));
            return;
        }
        let Some(used) = book.used_range(sheet) else {
            return;
        };
        let rows = used.end.row + 1;
        let next = AtomicU32::new(0);
        let search = || {
            let mut out: Vec<(u32, Vec<Found>)> = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                // Counted in blocks, which cannot run past what fits.
                let block = next.fetch_add(1, Ordering::Relaxed);
                let Some(first) = block
                    .checked_mul(ROWS_AT_A_TIME)
                    .filter(|first| *first < rows)
                else {
                    break;
                };
                let last = (first + ROWS_AT_A_TIME).min(rows) - 1;
                let range =
                    CellRange::new(CellRef::new(first, 0), CellRef::new(last, MAX_COLS - 1));
                let here: Vec<Found> = book
                    .values_in(sheet, range)
                    .filter(|(at, _)| {
                        self.cell_text(book, sheet, *at)
                            .is_some_and(|text| self.is_match(&text))
                    })
                    .map(|(at, _)| Found { sheet, at })
                    .collect();
                if !here.is_empty() {
                    out.push((block, here));
                }
            }
            out
        };
        let threads = if book.len(sheet) < PARALLEL_MIN {
            1
        } else {
            std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
        };
        let mut blocks = std::thread::scope(|scope| {
            let others: Vec<_> = (1..threads).map(|_| scope.spawn(search)).collect();
            let mut blocks = search();
            for other in others {
                match other.join() {
                    Ok(more) => blocks.extend(more),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            blocks
        });
        blocks.sort_unstable_by_key(|(block, _)| *block);
        for (_, here) in blocks {
            found.extend(here);
        }
    }

    /// Where `at` is in `matches` (from [`Search::find_all`]), if it is one.
    pub fn position(&self, book: &Book, matches: &[Found], at: Found) -> Option<usize> {
        let key = self.key(book, at);
        matches
            .binary_search_by_key(&key, |f| self.key(book, *f))
            .ok()
    }

    /// The match in `matches` (from [`Search::find_all`]) that comes after
    /// `from`, or before it going backwards, wrapping around at the end.
    /// `from` itself comes up again only when it is the only match.
    pub fn step(
        &self,
        book: &Book,
        matches: &[Found],
        from: Found,
        forward: bool,
    ) -> Option<usize> {
        if matches.is_empty() {
            return None;
        }
        let key = self.key(book, from);
        Some(if forward {
            let after = matches.partition_point(|f| self.key(book, *f) <= key);
            if after == matches.len() { 0 } else { after }
        } else {
            let before = matches.partition_point(|f| self.key(book, *f) < key);
            before.checked_sub(1).unwrap_or(matches.len() - 1)
        })
    }

    /// The next match after `from` (or before it), wrapping around.
    pub fn find_next(
        &self,
        book: &Book,
        within: Within,
        from: Found,
        forward: bool,
    ) -> Option<Found> {
        let matches = self.find_all(book, within);
        self.step(book, &matches, from, forward).map(|i| matches[i])
    }

    /// The input a cell would hold with its matches replaced: `None` when
    /// its input does not match, an error when the result would be a
    /// formula that does not parse. Replacing always works on inputs, so
    /// formulas can be rewritten, whatever the search looks in; a formula
    /// is replaced in as the search's language writes it, and comes back
    /// in the invariant form.
    pub fn replacement(
        &self,
        book: &Book,
        sheet: SheetId,
        at: CellRef,
        with: &str,
    ) -> Option<Result<String, FormulaError>> {
        let language = self.options.language;
        let new = self.replace(&localized(language, book.input(sheet, at)?), with)?;
        let new = language.delocalize_input(&new).into_owned();
        Some(match new.strip_prefix('=') {
            Some(src) => book.check_formula(src).map(|()| new),
            None => Ok(new),
        })
    }

    /// What replacing every match `within` would write. Cells whose
    /// input would not change are left out.
    pub fn replacements(&self, book: &Book, within: Within, with: &str) -> Replacements {
        let replacing = Self {
            options: SearchOptions {
                look_in: LookIn::Formulas,
                ..self.options
            },
            ..self.clone()
        };
        let mut out = Replacements::default();
        for found in replacing.find_all(book, within) {
            let (sheet, at) = (found.sheet, found.at);
            match replacing.replacement(book, sheet, at, with) {
                Some(Ok(new)) if Some(new.as_str()) != book.input(sheet, at).as_deref() => {
                    out.edits.push((sheet, at, new));
                }
                Some(Err(_)) => out.invalid.push(found),
                _ => {}
            }
        }
        out
    }
}

/// A cell's input as the formula bar shows it in `language`.
fn localized(language: FormulaLocale, input: Cow<'_, str>) -> Cow<'_, str> {
    match language.localize_input(&input) {
        Cow::Owned(local) => Cow::Owned(local),
        Cow::Borrowed(_) => input,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_and_comments_are_searched_on_empty_cells_too() {
        let mut book = Book::new();
        let sheet = book.first_sheet();
        let at = CellRef::new(4, 2);
        book.apply(&[(sheet, CellRef::new(0, 0), "budget".to_owned())]);
        book.set_note(
            sheet,
            at,
            Some(crate::Note::new("The Budget is late", None)),
        );
        let look = |look_in| {
            let options = SearchOptions {
                look_in,
                ..SearchOptions::default()
            };
            let search = Search::new("budget", options).unwrap();
            search.find_all(&book, Within::Sheet(sheet))
        };
        assert_eq!(look(LookIn::Notes), [Found { sheet, at }]);
        assert!(look(LookIn::Comments).is_empty());
        assert_eq!(look(LookIn::Values).len(), 1);
    }

    #[test]
    fn a_large_sheet_is_searched_in_order_on_several_threads() {
        let mut book = Book::new();
        let sheet = book.first_sheet();
        let edits: Vec<_> = (0..PARALLEL_MIN as u32)
            .flat_map(|row| {
                let text = if row % 7 == 0 { "Grün Tee" } else { "Tea" };
                [
                    (sheet, CellRef::new(row, 0), text.to_owned()),
                    (sheet, CellRef::new(row, 3), format!("=A{}&\"x\"", row + 1)),
                ]
            })
            .collect();
        book.apply(&edits);
        let within = Within::Sheet(sheet);
        let want: Vec<CellRef> = (0..PARALLEL_MIN as u32)
            .filter(|row| row % 7 == 0)
            .map(|row| CellRef::new(row, 0))
            .collect();
        let at = |found: Vec<Found>| found.into_iter().map(|f| f.at).collect::<Vec<_>>();
        assert_eq!(at(search("GRÜN").find_all(&book, within)), want);
        assert_eq!(
            search("tea").find_all(&book, within).len(),
            PARALLEL_MIN - want.len()
        );
        let down = with("t", |o| {
            o.order = SearchOrder::ByColumns;
            o.look_in = LookIn::Values;
        });
        let found = at(down.find_all(&book, within));
        assert_eq!(found.len(), 2 * PARALLEL_MIN);
        assert!(found.is_sorted_by_key(|at| (at.col, at.row)));
        let stopped = search("t").find_all_until(&book, within, &AtomicBool::new(true));
        assert_eq!(stopped, None);
    }

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn search(query: &str) -> Search {
        Search::new(query, SearchOptions::default()).unwrap()
    }

    fn with(query: &str, f: impl FnOnce(&mut SearchOptions)) -> Search {
        let mut options = SearchOptions::default();
        f(&mut options);
        Search::new(query, options).unwrap()
    }

    fn book(cells: &[(&str, &str)]) -> Book {
        let mut book = Book::new();
        let sheet = book.first_sheet();
        for (cell, input) in cells {
            book.set_input(sheet, at(cell), input).unwrap();
        }
        book
    }

    fn names(found: &[Found]) -> Vec<String> {
        found.iter().map(|f| f.at.to_string()).collect()
    }

    #[test]
    fn matches_parts_of_cells_ignoring_case() {
        assert!(search("app").is_match("Pineapple"));
        assert!(!search("pear").is_match("Pineapple"));
        assert!(!with("app", |o| o.match_case = true).is_match("APPLE"));
        assert!(with("APP", |o| o.match_case = true).is_match("APPLE"));
        assert!(Search::new("", SearchOptions::default()).is_none());
    }

    #[test]
    fn whole_cell_and_wildcards() {
        let whole = |q| with(q, |o| o.whole_cell = true);
        assert!(whole("apple").is_match("Apple"));
        assert!(!whole("apple").is_match("Apple pie"));
        assert!(whole("a*e").is_match("apple"));
        assert!(!whole("a*e").is_match("apples"));
        assert!(whole("?pple").is_match("apple"));
        assert!(search("p?e").is_match("Apple pie"));
        assert!(search("2~*3").is_match("=2*3"));
        assert!(!search("2~*3").is_match("=2+3"));
        assert!(search("~?").is_match("why?"));
        assert!(!search("~?").is_match("why"));
        assert!(search("~~").is_match("a~b"));
    }

    #[test]
    fn replaces_every_match_literally() {
        assert_eq!(
            search("a").replace("Banana", "o").as_deref(),
            Some("Bonono")
        );
        assert_eq!(
            with("a", |o| o.match_case = true)
                .replace("AaA", "-")
                .as_deref(),
            Some("A-A")
        );
        assert_eq!(search("x").replace("Banana", "o"), None);
        // Wildcards take the longest run; the replacement is literal.
        assert_eq!(
            search("b*n").replace("a bun or a bin", "*").as_deref(),
            Some("a *")
        );
        assert_eq!(search("?n").replace("onion", "#").as_deref(), Some("#i#"));
        // Positions survive characters that change length when lower-cased.
        assert_eq!(search("i").replace("İi", "_").as_deref(), Some("__"));
        assert_eq!(
            with("pie", |o| o.whole_cell = true)
                .replace("Pie", "Tart")
                .as_deref(),
            Some("Tart")
        );
        assert_eq!(
            with("pie", |o| o.whole_cell = true).replace("Pies", "Tart"),
            None
        );
    }

    #[test]
    fn looks_in_formulas_or_values() {
        let mut book = book(&[("A1", "1200.5"), ("A2", "=A1*2"), ("A3", "total")]);
        let sheet = book.first_sheet();
        book.set_format(
            sheet,
            CellRange::single(at("A1")),
            crate::NumberFormat::new("$#,##0.00"),
        );
        let within = Within::Sheet(sheet);
        assert_eq!(names(&search("A1").find_all(&book, within)), ["A2"]);
        let values = |q| with(q, |o| o.look_in = LookIn::Values);
        assert_eq!(
            names(&values("A1").find_all(&book, within)),
            Vec::<String>::new()
        );
        assert_eq!(names(&values("2401").find_all(&book, within)), ["A2"]);
        assert_eq!(names(&values("$1,2").find_all(&book, within)), ["A1"]);
        assert_eq!(
            names(&search("$1,2").find_all(&book, within)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn steps_through_matches_in_order_wrapping() {
        let book = book(&[("A1", "x"), ("B1", "x"), ("A2", "x"), ("C3", "y")]);
        let sheet = book.first_sheet();
        let within = Within::Sheet(sheet);
        let here = |s: &str| Found { sheet, at: at(s) };

        let rows = search("x");
        let matches = rows.find_all(&book, within);
        assert_eq!(names(&matches), ["A1", "B1", "A2"]);
        let next = |from, forward| {
            rows.find_next(&book, within, here(from), forward)
                .map(|f| f.at.to_string())
        };
        assert_eq!(next("A1", true).as_deref(), Some("B1"));
        assert_eq!(
            next("C1", true).as_deref(),
            Some("A2"),
            "starts after any cell"
        );
        assert_eq!(
            next("A2", true).as_deref(),
            Some("A1"),
            "wraps to the start"
        );
        assert_eq!(next("A1", false).as_deref(), Some("A2"), "wraps to the end");
        assert_eq!(next("B1", false).as_deref(), Some("A1"));
        assert_eq!(rows.position(&book, &matches, here("A2")), Some(2));
        assert_eq!(rows.position(&book, &matches, here("C3")), None);

        let cols = with("x", |o| o.order = SearchOrder::ByColumns);
        assert_eq!(names(&cols.find_all(&book, within)), ["A1", "A2", "B1"]);
        assert_eq!(
            cols.find_next(&book, within, here("A2"), true)
                .map(|f| f.at),
            Some(at("B1"))
        );

        let only = search("y");
        assert_eq!(
            only.find_next(&book, within, here("C3"), true)
                .map(|f| f.at),
            Some(at("C3")),
            "the only match comes round again"
        );
        assert_eq!(search("z").find_next(&book, within, here("A1"), true), None);
    }

    #[test]
    fn searches_every_sheet_in_tab_order() {
        let mut book = book(&[("B2", "x")]);
        let first = book.first_sheet();
        let third = book.add_sheet(None, Some(first)).unwrap();
        let second = book.add_sheet(None, Some(first)).unwrap();
        book.set_input(second, at("A1"), "x").unwrap();
        book.set_input(third, at("C9"), "x").unwrap();
        let x = search("x");
        let found = x.find_all(&book, Within::Book);
        assert_eq!(
            found.iter().map(|f| f.sheet).collect::<Vec<_>>(),
            [first, second, third]
        );
        let from = Found {
            sheet: second,
            at: at("A1"),
        };
        assert_eq!(
            x.find_next(&book, Within::Book, from, true)
                .map(|f| f.sheet),
            Some(third)
        );
        let from = Found {
            sheet: third,
            at: at("C9"),
        };
        assert_eq!(
            x.find_next(&book, Within::Book, from, true),
            Some(Found {
                sheet: first,
                at: at("B2")
            })
        );
        assert_eq!(x.find_all(&book, Within::Sheet(second)).len(), 1);
    }

    #[test]
    fn replacements_rewrite_inputs_and_skip_broken_formulas() {
        let book = book(&[
            ("A1", "1"),
            ("A2", "=A1+1"),
            ("A3", "=SUM(A1:A2)"),
            ("B1", "A1 is the start"),
            ("B2", "a1"),
        ]);
        let sheet = book.first_sheet();
        let within = Within::Sheet(sheet);

        let r = search("A1").replacements(&book, within, "B9");
        assert_eq!(
            r.edits,
            [
                (sheet, at("B1"), "B9 is the start".to_owned()),
                (sheet, at("A2"), "=B9+1".to_owned()),
                (sheet, at("B2"), "B9".to_owned()),
                (sheet, at("A3"), "=SUM(B9:A2)".to_owned()),
            ]
        );
        assert!(r.invalid.is_empty());

        // "=A1+1" -> "=A1+(1" does not parse, so it is reported, not written.
        let r = search("+").replacements(&book, within, "+(");
        assert!(r.edits.is_empty());
        assert_eq!(
            r.invalid,
            [Found {
                sheet,
                at: at("A2")
            }]
        );
        assert!(matches!(
            search("+").replacement(&book, sheet, at("A2"), "+("),
            Some(Err(_))
        ));
        assert_eq!(search("zz").replacement(&book, sheet, at("A2"), "q"), None);

        // Replacing with the same text changes nothing.
        assert!(
            search("1")
                .replacements(&book, within, "1")
                .edits
                .is_empty()
        );
        // Replacing reads inputs even when the search looks in values.
        let values = with("A1", |o| o.look_in = LookIn::Values);
        assert_eq!(values.replacements(&book, within, "B9").edits.len(), 4);
    }

    #[test]
    fn find_and_replace_read_formulas_in_the_formula_language() {
        let book = book(&[
            ("A1", "=SUM(B1:B3)*1.5"),
            ("A2", "=IF(B1>0,\"SUM\",0)"),
            ("A3", "SUMME"),
            ("A4", "=NA()"),
        ]);
        let (sheet, within) = (book.first_sheet(), Within::Sheet(book.first_sheet()));
        let german = |q| with(q, |o| o.language = FormulaLocale::DeDe);
        // What the formula bar shows is what is found.
        assert_eq!(names(&german("SUMME(").find_all(&book, within)), ["A1"]);
        assert_eq!(names(&german("1,5").find_all(&book, within)), ["A1"]);
        assert_eq!(names(&german(";").find_all(&book, within)), ["A2"]);
        assert!(german("SUM(").find_all(&book, within).is_empty());
        // Text in quotes and plain text stay as typed.
        assert_eq!(names(&german("\"SUM\"").find_all(&book, within)), ["A2"]);
        assert_eq!(
            names(&german("summe").find_all(&book, within)),
            ["A1", "A3"]
        );
        // A replacement is typed in the language too, and stored invariant.
        assert_eq!(
            german("SUMME(").replacement(&book, sheet, at("A1"), "MITTELWERT("),
            Some(Ok("=AVERAGE(B1:B3)*1.5".to_owned()))
        );
        assert_eq!(
            german("1,5").replacement(&book, sheet, at("A1"), "2,5"),
            Some(Ok("=SUM(B1:B3)*2.5".to_owned()))
        );
        assert_eq!(
            german("summe").replacement(&book, sheet, at("A3"), "x;y"),
            Some(Ok("x;y".to_owned()))
        );
        let r = german("SUMME").replacements(&book, within, "PRODUKT");
        assert_eq!(r.edits.len(), 2);
        assert_eq!(r.edits[0].2, "=PRODUCT(B1:B3)*1.5");
        // Error values in what cells show are in the language as well.
        let values = |q| {
            with(q, |o| {
                o.look_in = LookIn::Values;
                o.language = FormulaLocale::DeDe;
            })
        };
        assert_eq!(names(&values("#NV").find_all(&book, within)), ["A4"]);
        assert!(values("#N/A").find_all(&book, within).is_empty());
        assert!(search("#N/A").find_all(&book, within).is_empty());
        assert_eq!(
            names(&with("#N/A", |o| o.look_in = LookIn::Values).find_all(&book, within)),
            ["A4"]
        );
    }
}
