//! Cells another program puts on the clipboard, with how they look. Excel
//! offers what is copied as "XML Spreadsheet" (the values in full, the
//! formulas and the styles; see [`from_xml`]) and, as browsers and other
//! spreadsheets do, as HTML, which has the cells as they are shown
//! ([`from_html`]).
//!
//! What is read here can come from any web page: nothing in it is trusted
//! to be well formed or of a sensible size, and what cannot be read is
//! left out. `None` means there are no cells in it, and the clipboard's
//! plain text is what to paste.

mod html;
mod xml;

use std::collections::{BTreeMap, HashMap};

use axcel_core::paint::CopiedFormats;
use axcel_core::{
    Border, Borders, CellInput, CellRange, CellRef, CellStyle, ColWidth, Color, Hyperlink,
    MAX_COLS, MAX_ROWS, Note, NumberFormat, RichText, text_input,
};

pub use html::from_html;
pub use xml::from_xml;

/// The most cells read: past it the rest of the clipboard is left out.
const MAX_CELLS: usize = 20_000_000;
/// The most rows merged cells are painted on, one by one.
const MAX_MERGED_ROWS: u64 = 1 << 18;

/// Cells read from the clipboard, all in `range`, each list in the order
/// of its rows and then its columns. Relative references are to where the
/// cells lie here.
#[derive(Debug, Clone)]
pub struct Pasted {
    pub range: CellRange,
    /// What was typed: the formulas, where they are known.
    pub cells: Vec<(CellRef, CellInput)>,
    /// The same with the formulas' results.
    pub values: Vec<(CellRef, CellInput)>,
    pub rich: Vec<(CellRef, RichText)>,
    pub links: Vec<(CellRange, Hyperlink)>,
    pub notes: Vec<(CellRef, Note)>,
    pub merges: Vec<CellRange>,
    pub formats: CopiedFormats,
    /// The columns' widths, `None` where nothing is said.
    pub col_widths: Vec<(u32, Option<ColWidth>)>,
}

/// How a cell looks, as a number: see [`Builder::look`].
type Look = u32;
/// A run of columns, first and last, that look alike.
type Run = (u32, u32, Look);

/// Collects the cells as they are read, at their final places.
struct Builder {
    origin: CellRef,
    /// The size of the block, at least what the cells take.
    rows: u32,
    cols: u32,
    cells: Vec<(CellRef, CellInput)>,
    values: Vec<(CellRef, CellInput)>,
    rich: Vec<(CellRef, RichText)>,
    links: Vec<(CellRange, Hyperlink)>,
    notes: Vec<(CellRef, Note)>,
    merges: Vec<CellRange>,
    widths: HashMap<u32, f32>,
    looks: Vec<(CellStyle, Option<NumberFormat>)>,
    known: HashMap<(CellStyle, Option<String>), Look>,
    /// The looks of the columns, for cells nothing else is said of.
    col_looks: BTreeMap<u32, Look>,
    /// The runs of each row that says something of its looks.
    row_runs: BTreeMap<u32, Vec<Run>>,
    merged_rows: u64,
}

impl Builder {
    fn new(origin: CellRef) -> Self {
        Self {
            origin,
            rows: 0,
            cols: 0,
            cells: Vec::new(),
            values: Vec::new(),
            rich: Vec::new(),
            links: Vec::new(),
            notes: Vec::new(),
            merges: Vec::new(),
            widths: HashMap::new(),
            // The first is a cell like any other.
            looks: vec![(CellStyle::default(), None)],
            known: HashMap::from([((CellStyle::default(), None), 0)]),
            col_looks: BTreeMap::new(),
            row_runs: BTreeMap::new(),
            merged_rows: 0,
        }
    }

    /// The cell `row` and `col` from the block's corner, if the sheet has
    /// it.
    fn at(&self, row: u32, col: u32) -> Option<CellRef> {
        let (row, col) = (
            self.origin.row.checked_add(row)?,
            self.origin.col.checked_add(col)?,
        );
        (row < MAX_ROWS && col < MAX_COLS).then(|| CellRef::new(row, col))
    }

    fn is_full(&self) -> bool {
        self.cells.len() >= MAX_CELLS
    }

    /// The number of a look. General is no format.
    fn look(&mut self, style: CellStyle, format: Option<NumberFormat>) -> Look {
        let format = format.filter(|f| !f.is_general());
        let key = (style, format.as_ref().map(|f| f.code().to_owned()));
        *self.known.entry(key).or_insert_with(|| {
            self.looks.push((style, format));
            self.looks.len() as Look - 1
        })
    }

    /// Notes that the block holds the cells up to `row` and `col`.
    fn reach(&mut self, row: u32, col: u32) {
        self.rows = self.rows.max(row + 1);
        self.cols = self.cols.max(col + 1);
    }

    /// Says how the cells `row`, `cols` look.
    fn paint(&mut self, row: u32, cols: (u32, u32), look: Look) {
        self.row_runs
            .entry(row)
            .or_default()
            .push((cols.0, cols.1, look));
    }

    /// A cell over `down` rows and `across` columns that looks like
    /// `look`; more than one of either merges them if `merge` says so.
    /// `false` when it is not on the sheet.
    fn place(
        &mut self,
        row: u32,
        col: u32,
        down: u32,
        across: u32,
        look: Look,
        merge: bool,
    ) -> bool {
        let (Some(start), true) = (self.at(row, col), down > 0 && across > 0) else {
            return false;
        };
        let end = CellRef::new(
            start.row.saturating_add(down - 1).min(MAX_ROWS - 1),
            start.col.saturating_add(across - 1).min(MAX_COLS - 1),
        );
        let (last_row, last_col) = (end.row - self.origin.row, end.col - self.origin.col);
        self.reach(last_row, last_col);
        if start == end || !merge {
            self.paint(row, (col, col), look);
            return true;
        }
        self.merges.push(CellRange::new(start, end));
        self.merged_rows += u64::from(end.row - start.row) + 1;
        if self.merged_rows > MAX_MERGED_ROWS {
            self.paint(row, (col, col), look);
            return true;
        }
        // The borders are around the whole, not each of its cells.
        let (style, format) = self.looks[look as usize].clone();
        for r in row..=last_row {
            let mut edge = |first: bool, last: bool| {
                let b = style.borders;
                let borders = Borders {
                    left: b.left.filter(|_| first),
                    right: b.right.filter(|_| last),
                    top: b.top.filter(|_| r == row),
                    bottom: b.bottom.filter(|_| r == last_row),
                    diagonal: b.diagonal,
                };
                self.look(CellStyle { borders, ..style }, format.clone())
            };
            if col == last_col {
                let only = edge(true, true);
                self.paint(r, (col, col), only);
                continue;
            }
            let (first, middle, last) = (edge(true, false), edge(false, false), edge(false, true));
            self.paint(r, (col, col), first);
            if last_col - col > 1 {
                self.paint(r, (col + 1, last_col - 1), middle);
            }
            self.paint(r, (last_col, last_col), last);
        }
        true
    }

    /// Puts something in a cell that was placed.
    fn put(&mut self, row: u32, col: u32, input: CellInput, value: CellInput) {
        if let Some(at) = self.at(row, col) {
            self.cells.push((at, input));
            self.values.push((at, value));
        }
    }

    /// The blocks of cells that look alike, but for those that look like
    /// any other: no two have a cell in common.
    fn blocks(&mut self) -> Vec<(CellRange, CellStyle, Option<NumberFormat>)> {
        let last_col = self.cols - 1;
        // What the columns say, where a row says nothing.
        let mut plain: Vec<Run> = Vec::new();
        for (&col, &look) in self.col_looks.range(..=last_col) {
            match plain.last_mut() {
                Some(run) if run.1 + 1 == col && run.2 == look => run.1 = col,
                _ => plain.push((col, col, look)),
            }
        }
        plain.retain(|run| run.2 != 0);
        let mut done: Vec<(CellRange, Look)> = Vec::new();
        // The runs of the row above, with the row each began on.
        let mut open: Vec<(u32, Run)> = Vec::new();
        let mut next = 0;
        let origin = self.origin;
        let mut close = |from: u32, to: u32, run: Run| {
            let corner = |row, col| CellRef::new(origin.row + row, origin.col + col);
            done.push((
                CellRange::new(corner(from, run.0), corner(to, run.1)),
                run.2,
            ));
        };
        let mut step = |row: u32, runs: &[Run], open: &mut Vec<(u32, Run)>| {
            let mut now = Vec::with_capacity(runs.len());
            let mut above = std::mem::take(open).into_iter().peekable();
            for run in runs {
                while let Some((from, old)) = above.next_if(|(_, old)| old.0 < run.0) {
                    close(from, row - 1, old);
                }
                match above.next_if(|(_, old)| old == run) {
                    Some((from, _)) => now.push((from, *run)),
                    None => now.push((row, *run)),
                }
            }
            for (from, old) in above {
                close(from, row - 1, old);
            }
            // One that starts where another did, but is not it, is closed
            // by the next run or the end of the row.
            *open = now;
        };
        for (row, mut runs) in std::mem::take(&mut self.row_runs) {
            if row >= self.rows {
                break;
            }
            if row > next {
                step(next, &plain, &mut open);
            }
            runs.sort_by_key(|run| run.0);
            step(row, &filled(&runs, &plain), &mut open);
            next = row + 1;
        }
        if next < self.rows {
            step(next, &plain, &mut open);
        }
        step(self.rows, &[], &mut open);
        done.into_iter()
            .map(|(range, look)| {
                let (style, format) = self.looks[look as usize].clone();
                (range, style, format)
            })
            .collect()
    }

    /// Everything collected, or `None` when there are no cells.
    fn finish(mut self) -> Option<Pasted> {
        if self.rows == 0 || self.cols == 0 {
            return None;
        }
        let last = self.at(self.rows - 1, self.cols - 1)?;
        let range = CellRange::new(self.origin, last);
        let blocks = self.blocks();
        // Two that overlap are in no file a spreadsheet writes.
        let mut merges: Vec<CellRange> = std::mem::take(&mut self.merges);
        merges.sort_by_key(|m| (m.start.row, m.start.col));
        let merges = apart(merges);
        let col_widths = (0..self.cols)
            .map(|col| {
                let chars = self.widths.get(&col).map(|px| width_in_chars(*px));
                (self.origin.col + col, chars.map(ColWidth::custom))
            })
            .collect();
        for list in [&mut self.cells, &mut self.values] {
            list.sort_by_key(|(at, _)| (at.row, at.col));
            list.dedup_by_key(|(at, _)| *at);
        }
        Some(Pasted {
            range,
            formats: CopiedFormats::of_blocks(range, blocks, merges.clone()),
            cells: self.cells,
            values: self.values,
            rich: self.rich,
            links: self.links,
            notes: self.notes,
            merges,
            col_widths,
        })
    }
}

/// The runs of a row, in order, with what the columns say between them,
/// joined where they look alike and without those that say nothing.
fn filled(runs: &[Run], plain: &[Run]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    let mut push = |run: Run| match out.last_mut() {
        _ if run.0 > run.1 => {}
        Some(last) if last.1 + 1 == run.0 && last.2 == run.2 => last.1 = run.1,
        _ => out.push(run),
    };
    let between = |from: u32, to: Option<u32>, push: &mut dyn FnMut(Run)| {
        for run in plain {
            let end = to.map_or(run.1, |to| run.1.min(to));
            if run.0.max(from) <= end {
                push((run.0.max(from), end, run.2));
            }
        }
    };
    let mut next = 0;
    for run in runs {
        if run.0 > next {
            between(next, Some(run.0 - 1), &mut push);
        }
        // One over another counts from where that ends.
        push((run.0.max(next), run.1, run.2));
        next = next.max(run.1 + 1);
    }
    between(next, None, &mut push);
    out.retain(|run| run.2 != 0);
    out
}

/// `merges`, sorted by their top left cells, without those that overlap
/// one before them.
fn apart(merges: Vec<CellRange>) -> Vec<CellRange> {
    let mut out: Vec<CellRange> = Vec::with_capacity(merges.len());
    // By column, the last row that is taken.
    let mut taken: HashMap<u32, u32> = HashMap::new();
    for m in merges {
        let cols = m.start.col..=m.end.col;
        if cols
            .clone()
            .any(|c| taken.get(&c).is_some_and(|row| *row >= m.start.row))
        {
            continue;
        }
        for c in cols {
            taken.insert(c, m.end.row);
        }
        out.push(m);
    }
    out
}

/// The width in characters of a column of `px` pixels, by the 7 pixel
/// digits of the font new books are in.
fn width_in_chars(px: f32) -> f32 {
    let chars = if px < 12. { px / 12. } else { (px - 5.) / 7. };
    ((chars * 100.).round() / 100.).clamp(0., 255.)
}

/// Text as text, whatever it looks like.
fn as_text(text: &str) -> CellInput {
    CellInput::Typed(text_input(text))
}

/// `#RRGGBB` or `#RGB`.
fn hex_color(text: &str) -> Option<Color> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(Color::rgb(n)),
        3 => {
            let (r, g, b) = (n >> 8, n >> 4 & 15, n & 15);
            Some(Color::rgb((r * 17) << 16 | (g * 17) << 8 | (b * 17)))
        }
        _ => None,
    }
}

/// A colour that is not black: black is what text and lines are in when
/// nothing is said, and follows the app's theme.
fn not_black(color: Color) -> Option<Color> {
    (color != Color::BLACK).then_some(color)
}

/// A link that leads out of the clipboard's book, to a page or a mail
/// address: files and scripts are not brought in from other programs.
fn outside_link(address: &str) -> Option<Hyperlink> {
    let address = address.trim();
    let scheme = address.split(':').next()?.to_ascii_lowercase();
    ["http", "https", "mailto", "ftp"]
        .contains(&scheme.as_str())
        .then(|| Hyperlink::to(address))
}

fn line(style: axcel_core::BorderStyle, color: Option<Color>) -> Border {
    Border {
        style,
        color: color.and_then(not_black),
    }
}

#[cfg(test)]
mod tests;
