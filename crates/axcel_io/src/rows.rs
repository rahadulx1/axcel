//! The rows of the sheets axcel writes.
//!
//! `rust_xlsxwriter` makes everything of a workbook but most of its cells.
//! It takes one cell at a time, keeps each, and writes them all out on one
//! thread, which for a large sheet is most of the time saving takes. So it
//! is given only the cells that need what it does ([`Survey::by_writer`]:
//! arrays, rich text, characters to be escaped), and for each format in
//! use one blank cell, which tells the format's number once it has written
//! the styles. The other cells, numbers, text and plain formulas, are
//! written here, a run of rows on each thread, and merged with the rows it
//! wrote.
//!
//! A book is gone through twice: [`survey`] finds each cell's format,
//! string and shared formula before the writer runs, and
//! [`Survey::rows`] writes the cells once the numbers are known.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::hash::{BuildHasherDefault, Hasher};

use axcel_core::threads::{in_parts, thread_count};
use axcel_core::{
    Book, CellRange, CellRef, CellStyle, CellValue, CopyOf, MAX_ROWS, SheetId, StoredCell,
    column_name,
};

use crate::arrays;
use crate::shared_formulas::{self, Run, Runs};
use crate::sheet_data::{Lifted, Piece};

/// About how many cells are written together.
const CELLS_AT_ONCE: usize = 1 << 14;

/// A number format and style.
pub(crate) type Look = (Option<String>, CellStyle);

/// A cell the writer is given.
const BY_WRITER: u32 = u32::MAX;
/// A formula that is part of no run.
const ALONE: u32 = u32::MAX;

/// What was found of a cell written here.
#[derive(Clone, Copy)]
struct Noted {
    /// The number of its look, or [`BY_WRITER`].
    look: u32,
    /// The number of its text. For a formula nothing.
    text: u32,
}

/// Rows whose cells are written together.
struct Block<'a> {
    /// Its first row and its last.
    rows: (u32, u32),
    cells: Vec<Noted>,
    looks: Vec<(Look, CellRef)>,
    texts: Vec<&'a str>,
    by_writer: Vec<CellRef>,
    /// The kinds of formulas in it that may be shared, each with its text
    /// in the first cell holding it.
    kinds: Vec<(CopyOf, CellRef, String)>,
    /// Where they stand one below another: column, first row, how many,
    /// kind.
    stretches: Vec<(u32, u32, u32, u32)>,
}

/// A sheet gone through.
pub(crate) struct Survey<'a> {
    book: &'a Book,
    sheet: SheetId,
    blocks: Vec<Block<'a>>,
    /// The shared formulas of each column, by first row: their rows, and
    /// their number.
    shared: HashMap<u32, Vec<(u32, u32, u32)>>,
    runs: Vec<Run>,
    /// How many cells hold text written here.
    texts: usize,
}

/// The looks and texts of the cells written here, over all sheets.
#[derive(Default)]
pub(crate) struct Tables<'a> {
    looks: HashMap<Look, u32>,
    /// A cell of each look, on the sheet of that place in the book.
    samples: Vec<(usize, CellRef)>,
    texts: HashMap<&'a str, u32, BuildHasherDefault<TextHasher>>,
    in_order: Vec<&'a str>,
    /// The samples of looks the writer has no format for.
    unformatted: BTreeSet<(usize, CellRef)>,
    /// The cell the writer was given the first text in.
    given_text: Option<(usize, CellRef)>,
}

/// A quick hash for text, which needs none of the standard one's defences:
/// it only decides how fast a file is saved.
#[derive(Default)]
struct TextHasher(u64);

impl TextHasher {
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

impl Hasher for TextHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        for byte in rest {
            self.add(u64::from(*byte));
        }
    }

    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
}

/// Whether text is written as it is but for `&`, `<` and `>`: the writer
/// knows how to escape control characters and what looks like an escape,
/// and refuses text longer than a cell takes.
fn is_plain(text: &str) -> bool {
    text.len() <= 32_767
        && !text.contains("_x")
        && !text
            .bytes()
            .any(|b| (b < 0x20 && b != b'\t' && b != b'\n') || b == 0xEF)
}

fn push_escaped(out: &mut String, text: &str) {
    let mut from = 0;
    for (i, b) in text.bytes().enumerate() {
        let escape = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            _ => continue,
        };
        out.push_str(&text[from..i]);
        out.push_str(escape);
        from = i + 1;
    }
    out.push_str(&text[from..]);
}

/// Goes through the cells of `sheet`, noting their looks and texts in
/// `tables`. `index` is its place in the book.
pub(crate) fn survey<'a>(
    book: &'a Book,
    sheet: SheetId,
    index: usize,
    tables: &mut Tables<'a>,
) -> Option<Survey<'a>> {
    let used = book.used_range(sheet)?;
    let count = book.len(sheet).max(1);
    let rows = (used.rows() as usize * CELLS_AT_ONCE / count).clamp(64, MAX_ROWS as usize);
    let starts: Vec<u32> = (used.start.row..=used.end.row).step_by(rows).collect();
    let mut blocks: Vec<Block<'a>> = in_parts(&starts, 1, thread_count(), |start| {
        let last = used.end.row.min(start[0] + (rows as u32 - 1));
        look_over(book, sheet, (start[0], last))
    });
    // The numbers each block gave become the book's.
    let mut kinds = Kinds::default();
    let mut runs = Runs::default();
    let mut texts = 0;
    for block in &mut blocks {
        let looks: Vec<u32> = std::mem::take(&mut block.looks)
            .into_iter()
            .map(|(look, at)| {
                let next = tables.samples.len() as u32;
                *tables.looks.entry(look).or_insert_with(|| {
                    tables.samples.push((index, at));
                    next
                })
            })
            .collect();
        let numbers: Vec<u32> = std::mem::take(&mut block.texts)
            .into_iter()
            .map(|text| {
                *tables.texts.entry(text).or_insert_with(|| {
                    tables.in_order.push(text);
                    tables.in_order.len() as u32 - 1
                })
            })
            .collect();
        for noted in block.cells.iter_mut().filter(|c| c.look != BY_WRITER) {
            noted.look = looks[noted.look as usize];
            if noted.text != ALONE {
                noted.text = numbers[noted.text as usize];
                texts += 1;
            }
        }
        let numbers: Vec<Option<u32>> = std::mem::take(&mut block.kinds)
            .into_iter()
            .map(|(copy, at, text)| kinds.number(copy, at, text))
            .collect();
        for (col, row, len, kind) in std::mem::take(&mut block.stretches) {
            if let Some(kind) = numbers[kind as usize] {
                runs.add(CellRef::new(row, col), len, kind);
            }
        }
    }
    let runs = runs.finish();
    let mut shared: HashMap<u32, Vec<(u32, u32, u32)>> = HashMap::new();
    for (i, run) in runs.iter().enumerate() {
        for col in run.start.col..=run.end.col {
            let rows = (run.start.row, run.end.row, i as u32);
            shared.entry(col).or_default().push(rows);
        }
    }
    for column in shared.values_mut() {
        column.sort_unstable();
    }
    Some(Survey {
        book,
        sheet,
        blocks,
        shared,
        runs,
        texts,
    })
}

/// The kinds of shared formulas on a sheet.
#[derive(Default)]
struct Kinds {
    numbers: HashMap<CopyOf, Option<u32>>,
    /// The first of each kind, by what does not change in a copy: copies
    /// need not all share one tree.
    alike: HashMap<Vec<u8>, Vec<(CellRef, String, u32)>>,
    count: u32,
}

/// How many kinds of formulas of one shape are compared with one more.
const ALIKE: usize = 16;

impl Kinds {
    fn number(&mut self, copy: CopyOf, at: CellRef, text: String) -> Option<u32> {
        if let Some(known) = self.numbers.get(&copy) {
            return *known;
        }
        let number = shared_formulas::shareable(&text).then(|| {
            let shape = text
                .bytes()
                .filter(|b| !b.is_ascii_alphanumeric())
                .collect();
            let alike = self.alike.entry(shape).or_default();
            let same = alike.iter().rev().take(ALIKE).find(|(from, src, _)| {
                let rows = i64::from(at.row) - i64::from(from.row);
                let cols = i64::from(at.col) - i64::from(from.col);
                axcel_core::formula::shift_references_checked(src, rows, cols).as_deref()
                    == Some(&text)
            });
            if let Some((_, _, number)) = same {
                return *number;
            }
            self.count += 1;
            alike.push((at, text, self.count));
            self.count
        });
        self.numbers.insert(copy, number);
        number
    }
}

fn look_over(book: &Book, sheet: SheetId, rows: (u32, u32)) -> Block<'_> {
    let mut block = Block {
        rows,
        cells: Vec::new(),
        looks: Vec::new(),
        texts: Vec::new(),
        by_writer: Vec::new(),
        kinds: Vec::new(),
        stretches: Vec::new(),
    };
    let mut looks: HashMap<Look, u32> = HashMap::new();
    // Most cells look like the one above.
    let mut latest: Vec<Option<(Look, u32)>> = Vec::new();
    let mut texts: HashMap<&str, u32, BuildHasherDefault<TextHasher>> = HashMap::default();
    let mut kinds: HashMap<CopyOf, u32> = HashMap::new();
    // The stretch of a kind each column is in.
    let mut open: Vec<Option<(u32, u32, u32)>> = Vec::new();
    let mut same_in_file = arrays::SameInFile::new();
    let has_tables = !book.tables().is_empty();
    for (at, cell) in book.stored_cells(sheet, whole_rows(rows)) {
        let mut noted = Noted {
            look: BY_WRITER,
            text: ALONE,
        };
        let col = at.col as usize;
        let mine = 'mine: {
            if cell.is_kept()
                || cell.rich().is_some()
                || has_tables && crate::package::header_text(book, sheet, at).is_some()
            {
                break 'mine false;
            }
            let plain = match cell.value() {
                CellValue::Number(n) => n.is_finite(),
                CellValue::Bool(_) => true,
                CellValue::Text(text) => is_plain(text),
                CellValue::Error(_) => cell.is_formula(),
            };
            if !plain {
                break 'mine false;
            }
            if cell.is_formula() {
                let Some(text) = arrays::plain_formula(book, sheet, at, cell, &mut same_in_file)
                else {
                    break 'mine false;
                };
                if let Some(copy) = cell.copy_of(at) {
                    let kind = *kinds.entry(copy).or_insert_with(|| {
                        let text = text.unwrap_or_else(|| arrays::file_text(book, sheet, at, cell));
                        block.kinds.push((copy, at, text));
                        block.kinds.len() as u32 - 1
                    });
                    if open.len() <= col {
                        open.resize(col + 1, None);
                    }
                    match &mut open[col] {
                        Some((first, len, k)) if *k == kind && *first + *len == at.row => *len += 1,
                        slot => {
                            if let Some((first, len, k)) = slot.replace((at.row, 1, kind)) {
                                block.stretches.push((at.col, first, len, k));
                            }
                        }
                    }
                }
            } else if let CellValue::Text(text) = cell.value() {
                if text.is_empty() {
                    break 'mine false;
                }
                noted.text = *texts.entry(text).or_insert_with(|| {
                    block.texts.push(text);
                    block.texts.len() as u32 - 1
                });
            }
            true
        };
        if !mine {
            block.by_writer.push(at);
            block.cells.push(noted);
            continue;
        }
        let code = book.format_at(sheet, at).map(|f| f.code());
        let style = book.style_at(sheet, at);
        if latest.len() <= col {
            latest.resize_with(col + 1, || None);
        }
        noted.look = match &latest[col] {
            Some(((c, s), number)) if c.as_deref() == code && *s == style => *number,
            _ => {
                let look = (code.map(str::to_owned), style);
                let number = *looks.entry(look.clone()).or_insert_with(|| {
                    block.looks.push((look.clone(), at));
                    block.looks.len() as u32 - 1
                });
                latest[col] = Some((look, number));
                number
            }
        };
        block.cells.push(noted);
    }
    for (col, stretch) in open.into_iter().enumerate() {
        if let Some((first, len, kind)) = stretch {
            block.stretches.push((col as u32, first, len, kind));
        }
    }
    block
}

fn whole_rows((first, last): (u32, u32)) -> CellRange {
    CellRange::new(
        CellRef::new(first, 0),
        CellRef::new(last, axcel_core::MAX_COLS - 1),
    )
}

impl<'a> Tables<'a> {
    /// A cell of each look first met on the `index`th sheet.
    pub fn samples_on(&self, index: usize) -> Vec<CellRef> {
        let here = self.samples.iter().filter(|(sheet, _)| *sheet == index);
        here.map(|(_, at)| *at).collect()
    }

    /// Notes that the look sampled in `at` is of cells with no format. The
    /// writer would give a cell without one its row's or column's.
    pub fn set_unformatted(&mut self, index: usize, at: CellRef) {
        self.unformatted.insert((index, at));
    }

    /// Notes that the writer has the first text, in `at`.
    pub fn set_given_text(&mut self, index: usize, at: CellRef) {
        self.given_text = Some((index, at));
    }

    /// Whether any text is written here. The writer then has to be given
    /// some too, for it to make the part text is in.
    pub fn has_text(&self) -> bool {
        !self.in_order.is_empty()
    }

    /// How many texts there are but the first, which the writer has.
    pub fn texts_added(&self) -> usize {
        self.in_order.len().saturating_sub(1)
    }

    /// The items for the part text is in, after what the writer put there.
    pub fn text_items(&self) -> String {
        in_parts(
            self.in_order.get(1..).unwrap_or_default(),
            CELLS_AT_ONCE,
            thread_count(),
            |texts| {
                let mut out = String::new();
                for text in texts {
                    let space = |c: char| matches!(c, '\t' | '\n' | ' ');
                    out.push_str(if text.starts_with(space) || text.ends_with(space) {
                        "<si><t xml:space=\"preserve\">"
                    } else {
                        "<si><t>"
                    });
                    push_escaped(&mut out, text);
                    out.push_str("</t></si>");
                }
                out
            },
        )
        .concat()
    }
}

/// What the writer numbered.
pub(crate) struct Numbers {
    /// The `s` attribute of each look.
    looks: Vec<String>,
    /// The number of the first text, which the writer has.
    first_text: usize,
    /// How many texts the writer has.
    texts_before: usize,
}

impl Numbers {
    /// Reads them from the sheets the writer wrote, by place in the book.
    pub fn read(tables: &Tables, sheets: &[&str], texts_before: usize) -> Self {
        let written: Vec<HashMap<CellRef, &str>> = sheets
            .iter()
            .enumerate()
            .map(|(i, xml)| {
                let wanted: BTreeSet<CellRef> = {
                    let texts = tables.given_text.filter(|(sheet, _)| *sheet == i);
                    let looks = tables.samples_on(i).into_iter();
                    looks.chain(texts.map(|(_, at)| at)).collect()
                };
                let rows = written_rows(xml);
                let wanted_rows: BTreeSet<u32> = wanted.iter().map(|at| at.row).collect();
                rows.iter()
                    .filter(|row| wanted_rows.contains(&row.row))
                    .flat_map(|row| row.cells())
                    .filter(|(at, _)| wanted.contains(at))
                    .collect()
            })
            .collect();
        let looks = tables
            .samples
            .iter()
            .map(|(sheet, at)| {
                if tables.unformatted.contains(&(*sheet, *at)) {
                    return String::new();
                }
                let tag = written.get(*sheet).and_then(|cells| cells.get(at));
                tag.and_then(|cell| {
                    let open = &cell[..cell.find('>')?];
                    let start = open.find(" s=\"")?;
                    let len = open[start + 4..].find('"')?;
                    Some(open[start..start + 5 + len].to_owned())
                })
                .unwrap_or_default()
            })
            .collect();
        let first_text = tables.given_text.and_then(|(sheet, at)| {
            let cell = written.get(sheet)?.get(&at)?;
            let (_, number) = cell.split_once("<v>")?;
            number.split_once("</v>")?.0.parse().ok()
        });
        Self {
            looks,
            first_text: first_text.unwrap_or_default(),
            texts_before,
        }
    }

    /// The number a file has for a text.
    fn text(&self, number: u32) -> usize {
        match number as usize {
            0 => self.first_text,
            n => self.texts_before + n - 1,
        }
    }
}

/// A row the writer wrote.
struct WrittenRow<'x> {
    row: u32,
    /// Its attributes but for the number and the span, which the cells
    /// written here change.
    attributes: String,
    body: &'x str,
}

impl<'x> WrittenRow<'x> {
    /// Each cell's place and element.
    fn cells(&self) -> impl Iterator<Item = (CellRef, &'x str)> {
        let mut rest = self.body;
        std::iter::from_fn(move || {
            let name = rest.strip_prefix("<c r=\"")?;
            let at = name[..name.find('"')?].parse().ok()?;
            let open = rest.find('>')?;
            let end = if rest[..open].ends_with('/') {
                open + 1
            } else {
                rest.find("</c>")? + "</c>".len()
            };
            let (cell, after) = rest.split_at(end);
            rest = after;
            Some((at, cell))
        })
    }
}

/// The rows of a sheet the writer wrote.
fn written_rows(xml: &str) -> Vec<WrittenRow<'_>> {
    let mut out = Vec::new();
    let Some(start) = xml.find("<sheetData>") else {
        return out;
    };
    let mut rest = &xml[start + "<sheetData>".len()..];
    while let Some(tag) = rest.strip_prefix("<row ") {
        let Some(open) = tag.find('>') else {
            break;
        };
        let (attributes, empty) = match tag[..open].strip_suffix('/') {
            Some(attributes) => (attributes, true),
            None => (&tag[..open], false),
        };
        let after = &tag[open + 1..];
        let body = match empty {
            true => "",
            false => &after[..after.find("</row>").unwrap_or(after.len())],
        };
        rest = match empty {
            true => after,
            false => after[body.len()..].trim_start_matches("</row>"),
        };
        let mut row = None;
        let mut kept = String::new();
        // No value here holds a space or a quote.
        for attribute in attributes.split(' ').filter(|a| !a.is_empty()) {
            if let Some(number) = attribute.strip_prefix("r=\"") {
                row = number.trim_end_matches('"').parse::<u32>().ok();
            } else if !attribute.starts_with("spans=") {
                kept.push(' ');
                kept.push_str(attribute);
            }
        }
        if let Some(row) = row.and_then(|r| r.checked_sub(1)) {
            out.push(WrittenRow {
                row,
                attributes: kept,
                body,
            });
        }
    }
    out
}

impl Survey<'_> {
    /// The cells the writer is to be given, in order.
    pub fn by_writer(&self) -> impl Iterator<Item = CellRef> + '_ {
        self.blocks.iter().flat_map(|b| b.by_writer.iter().copied())
    }

    /// The first cell with text written here, and the text.
    pub fn first_text<'t>(&self, tables: &Tables<'t>) -> Option<(CellRef, &'t str)> {
        self.blocks.iter().find_map(|block| {
            let i = block
                .cells
                .iter()
                .position(|c| c.look != BY_WRITER && c.text != ALONE)?;
            let mut cells = self.book.stored_cells(self.sheet, whole_rows(block.rows));
            let text = tables.in_order[block.cells[i].text as usize];
            Some((cells.nth(i)?.0, text))
        })
    }

    /// How many cells hold text written here.
    pub fn text_cells(&self) -> usize {
        self.texts
    }

    /// The sheet the writer wrote as `xml` with every cell of the book:
    /// its parts before and after the rows, and the rows, packed unless
    /// they are to be changed (`packed`). `default_row` is what the writer
    /// puts on each row without settings of its own.
    pub fn rows(&self, xml: &str, numbers: &Numbers, default_row: &str, packed: bool) -> Lifted {
        let written = written_rows(xml);
        let (open, close) = ("<sheetData>", "</sheetData>");
        let (head, tail) = match (xml.find(open), xml.rfind(close)) {
            (Some(start), Some(end)) => (&xml[..start], &xml[end + close.len()..]),
            _ => xml
                .split_once("<sheetData/>")
                .expect("the writer writes the rows' element"),
        };
        // As the writer has them on every row once a sheet uses extensions.
        let extended = head.contains("x14ac:dyDescent=");
        let default_row = match extended {
            true => &format!(" x14ac:dyDescent=\"0.25\"{default_row}"),
            false => default_row,
        };
        let names: Vec<String> = (0..=self.last_col()).map(column_name).collect();
        let numbered: Vec<usize> = (0..self.blocks.len()).collect();
        let pieces = in_parts(&numbered, 1, thread_count(), |i| {
            let i = i[0];
            // Rows above the first block and below the last are its.
            let from = if i == 0 { 0 } else { self.blocks[i].rows.0 };
            let to = self.blocks.get(i + 1).map_or(MAX_ROWS, |b| b.rows.0);
            let first = written.partition_point(|r| r.row < from);
            let last = written.partition_point(|r| r.row < to);
            let rows = &written[first..last];
            let out = self.block(&self.blocks[i], rows, &names, numbers, default_row);
            Piece::new(out, packed)
        });
        Lifted {
            head: format!("{}{open}", self.with_dimension(head)),
            rows: pieces,
            tail: format!("{close}{tail}"),
        }
    }

    fn last_col(&self) -> u32 {
        self.book
            .used_range(self.sheet)
            .map_or(0, |used| used.end.col)
    }

    /// `head` with the range of all the cells in its `<dimension>`.
    fn with_dimension(&self, head: &str) -> String {
        let tag = "<dimension ref=\"";
        let found = head.find(tag).and_then(|i| {
            let start = i + tag.len();
            Some((start, start + head[start..].find('"')?))
        });
        let Some(((start, end), used)) = found.zip(self.book.used_range(self.sheet)) else {
            return head.to_owned();
        };
        let mut range = used;
        // The writer says `A1` of a sheet it wrote nothing on.
        if &head[start..end] != "A1" {
            let (a, b) = head[start..end]
                .split_once(':')
                .unwrap_or((&head[start..end], &head[start..end]));
            if let (Ok(a), Ok(b)) = (a.parse(), b.parse()) {
                range = range.union(&CellRange::new(a, b));
            }
        }
        format!("{}{range}{}", &head[..start], &head[end..])
    }

    fn block(
        &self,
        block: &Block,
        written: &[WrittenRow],
        names: &[String],
        numbers: &Numbers,
        default_row: &str,
    ) -> String {
        let mut out = String::with_capacity(block.cells.len() * 48);
        let mut mine = self
            .book
            .stored_cells(self.sheet, whole_rows(block.rows))
            .zip(&block.cells)
            .filter(|(_, noted)| noted.look != BY_WRITER)
            .peekable();
        let mut written = written.iter().peekable();
        // Where in each column's shared formulas the rows are.
        let mut places: Vec<usize> = vec![0; names.len()];
        let mut number = String::new();
        loop {
            let next = mine.peek().map(|((at, _), _)| at.row);
            let theirs = written.peek().map(|r| r.row);
            let Some(row) = next.into_iter().chain(theirs).min() else {
                return out;
            };
            let theirs = written.next_if(|r| r.row == row);
            number.clear();
            let _ = write!(number, "{}", row + 1);
            out.push_str("<row r=\"");
            out.push_str(&number);
            out.push('"');
            out.push_str(theirs.map_or(default_row, |r| &r.attributes));
            if next != Some(row) && theirs.is_some_and(|r| r.body.is_empty()) {
                out.push_str("/>");
                continue;
            }
            out.push('>');
            let mut cells = theirs.into_iter().flat_map(WrittenRow::cells).peekable();
            while let Some(((at, cell), noted)) = mine.next_if(|((at, _), _)| at.row == row) {
                while let Some((_, xml)) = cells.next_if(|(other, _)| other.col < at.col) {
                    out.push_str(xml);
                }
                // A sample of a look, or what an array was thought to fill.
                cells.next_if(|(other, _)| other.col == at.col);
                let place = &mut places[at.col as usize];
                out.push_str("<c r=\"");
                out.push_str(&names[at.col as usize]);
                out.push_str(&number);
                out.push('"');
                out.push_str(&numbers.looks[noted.look as usize]);
                self.cell(&mut out, at, cell, noted.text, numbers, place);
            }
            for (_, xml) in cells {
                out.push_str(xml);
            }
            out.push_str("</row>");
        }
    }

    /// The rest of a cell's element, after its place and look.
    fn cell(
        &self,
        out: &mut String,
        at: CellRef,
        cell: StoredCell<'_>,
        text: u32,
        numbers: &Numbers,
        place: &mut usize,
    ) {
        let value = cell.value();
        if !cell.is_formula() {
            match value {
                CellValue::Bool(b) => {
                    let _ = write!(out, " t=\"b\"><v>{}</v></c>", u8::from(*b));
                }
                CellValue::Text(_) => {
                    let text = numbers.text(text);
                    let _ = write!(out, " t=\"s\"><v>{text}</v></c>");
                }
                _ => {
                    out.push_str("><v>");
                    out.push_str(&arrays::result_text(value));
                    out.push_str("</v></c>");
                }
            }
            return;
        }
        out.push_str(match value {
            CellValue::Number(_) => ">",
            CellValue::Bool(_) => " t=\"b\">",
            CellValue::Text(_) => " t=\"str\">",
            CellValue::Error(e) if arrays::is_file_error(e) => " t=\"e\">",
            CellValue::Error(_) => " t=\"str\">",
        });
        let run = self.shared.get(&at.col).and_then(|column| {
            *place += column[*place..]
                .iter()
                .take_while(|(_, last, _)| *last < at.row)
                .count();
            column.get(*place).filter(|(first, ..)| *first <= at.row)
        });
        match run {
            Some((_, _, i)) if self.runs[*i as usize].start != at => {
                let _ = write!(out, "<f t=\"shared\" si=\"{i}\"/>");
            }
            run => {
                match run {
                    Some((_, _, i)) => {
                        let run = &self.runs[*i as usize];
                        let _ = write!(
                            out,
                            "<f t=\"shared\" ref=\"{}:{}\" si=\"{i}\">",
                            run.start, run.end
                        );
                    }
                    None => out.push_str("<f>"),
                }
                let text = arrays::file_text(self.book, self.sheet, at, cell);
                push_escaped(out, &text);
                out.push_str("</f>");
            }
        }
        out.push_str("<v>");
        match value {
            CellValue::Bool(b) => out.push(if *b { '1' } else { '0' }),
            CellValue::Text(text) => push_escaped(out, text),
            _ => out.push_str(&arrays::result_text(value)),
        }
        out.push_str("</v></c>");
    }
}
