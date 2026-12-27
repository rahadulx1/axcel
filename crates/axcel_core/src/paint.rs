//! Painting formats: what the Format Painter, and Paste Special's
//! Formats, put on the cells painted over.
//!
//! Excel carries the cells' styles and number formats, their merged
//! cells and their conditional formats, and neither their values nor
//! their validation, notes or links (`Range.PasteSpecial(xlPasteFormats)`
//! on Excel for Windows). Painted on one cell the formats land on a block
//! the size of the source; painted on more they are repeated over exactly
//! the cells painted, cut off where those end. A merged cell painted over
//! with unmerged formats is unmerged, and the values under a merged cell
//! painted on are kept. Column widths come with whole columns and row
//! heights with whole rows, which the caller copies ([`line_sources`]),
//! since undoing them is the grid's.

use crate::{
    Book, CellRange, CellRef, CellStyle, ConditionalRule, MAX_COLS, MAX_ROWS, MergeError,
    NamedStyle, NumberFormat, SheetId, StylePatch,
};

/// What one block painted takes while it is laid and after, with its copy
/// for undo, in bytes: near enough to refuse what there is no memory for.
const PIECE: u64 = 3 * size_of::<(CellRange, StylePatch)>() as u64;

/// The cells painted when formats picked up from `source` are painted on
/// the selection `target`: a block of the source's size from a single
/// cell, else the selection itself.
pub fn painted_range(source: CellRange, target: CellRange) -> CellRange {
    if target.start != target.end {
        return target;
    }
    let end = CellRef::new(
        (u64::from(target.start.row) + u64::from(source.rows()) - 1).min(u64::from(MAX_ROWS) - 1)
            as u32,
        (u64::from(target.start.col) + u64::from(source.cols()) - 1).min(u64::from(MAX_COLS) - 1)
            as u32,
    );
    CellRange::new(target.start, end)
}

/// Where the lines `part` (first and last) of the source's lines `source`
/// land when the source is repeated along `dest`.
fn spans(source: (u32, u32), part: (u32, u32), dest: (u32, u32), join: bool) -> Vec<(u32, u32)> {
    // All of the source's lines repeated end to end cover everything.
    if join && part == source {
        return vec![dest];
    }
    let n = u64::from(source.1 - source.0) + 1;
    let mut out = Vec::new();
    let mut start = u64::from(dest.0) + u64::from(part.0 - source.0);
    while start <= u64::from(dest.1) {
        let end = (start + u64::from(part.1 - part.0)).min(u64::from(dest.1));
        out.push((start as u32, end as u32));
        start += n;
    }
    out
}

/// Where the cells `part` of `source` land when `source` is repeated over
/// `dest` from its top-left corner, cut off at its edges.
pub fn images(source: CellRange, dest: CellRange, part: CellRange) -> Vec<CellRange> {
    pieces(source, dest, part, true)
}

/// [`images`], and with `join` unset each repeat apart from the next
/// even where they touch, as merged cells are.
fn pieces(source: CellRange, dest: CellRange, part: CellRange, join: bool) -> Vec<CellRange> {
    let rows = spans(
        (source.start.row, source.end.row),
        (part.start.row, part.end.row),
        (dest.start.row, dest.end.row),
        join,
    );
    let cols = spans(
        (source.start.col, source.end.col),
        (part.start.col, part.end.col),
        (dest.start.col, dest.end.col),
        join,
    );
    let mut out = Vec::with_capacity(rows.len() * cols.len());
    for (r0, r1) in &rows {
        for (c0, c1) in &cols {
            out.push(CellRange::new(
                CellRef::new(*r0, *c0),
                CellRef::new(*r1, *c1),
            ));
        }
    }
    out
}

/// How many [`images`] the cells `part` have, or a few more.
fn images_count(source: CellRange, dest: CellRange, part: CellRange) -> u64 {
    let along = |n: u32, whole: bool, over: u32| match whole {
        true => 1,
        false => u64::from(over.div_ceil(n)),
    };
    along(source.rows(), part.rows() == source.rows(), dest.rows())
        * along(source.cols(), part.cols() == source.cols(), dest.cols())
}

/// The source line each line of `dest` takes its size from, when the
/// source is whole lines (`source` and `dest` are first and last lines).
pub fn line_sources(source: (u32, u32), dest: (u32, u32)) -> impl Iterator<Item = (u32, u32)> {
    let n = source.1 - source.0 + 1;
    (dest.0..=dest.1).map(move |line| (line, source.0 + (line - dest.0) % n))
}

/// The formats of a block of cells as they were when it was copied, to
/// be painted any number of times ([`Book::copied_formats`]).
#[derive(Debug, Clone)]
pub struct CopiedFormats {
    source: CellRange,
    blocks: Vec<Block>,
    /// The named styles those cells are in, for a book without them.
    named: Vec<NamedStyle>,
    merges: Vec<CellRange>,
    rules: Vec<ConditionalRule>,
}

impl CopiedFormats {
    /// The formats of cells another program describes: `blocks` are ranges
    /// of `source` with no cell in common.
    pub fn of_blocks(
        source: CellRange,
        blocks: impl IntoIterator<Item = (CellRange, CellStyle, Option<NumberFormat>)>,
        merges: Vec<CellRange>,
    ) -> Self {
        let block = |(range, style, format)| Block {
            range,
            style,
            format,
        };
        Self {
            source,
            blocks: blocks.into_iter().map(block).collect(),
            named: Vec::new(),
            merges,
            rules: Vec::new(),
        }
    }

    /// Whether any of the cells had conditional formats.
    pub fn has_conditional(&self) -> bool {
        !self.rules.is_empty()
    }

    /// The named styles the cells are in.
    pub fn named_styles(&self) -> &[NamedStyle] {
        &self.named
    }

    /// The same with the rows `gone` (in order) taken out and those below
    /// them moved up. Conditional formats do not come.
    pub fn without_rows(&self, gone: &[u32]) -> Self {
        let closed = |r: CellRange| r.without_rows(gone);
        Self {
            source: closed(self.source).unwrap_or(self.source),
            blocks: self
                .blocks
                .iter()
                .filter_map(|b| {
                    Some(Block {
                        range: closed(b.range)?,
                        ..b.clone()
                    })
                })
                .collect(),
            named: self.named.clone(),
            merges: self
                .merges
                .iter()
                .filter_map(|m| closed(*m))
                .filter(|m| m.start != m.end)
                .collect(),
            rules: Vec::new(),
        }
    }

    /// The same with rows and columns changed over.
    pub fn transposed(&self) -> Self {
        let origin = self.source.start;
        let flipped = |r: CellRange| r.transposed(origin);
        Self {
            source: flipped(self.source),
            blocks: self
                .blocks
                .iter()
                .map(|b| Block {
                    range: flipped(b.range),
                    ..b.clone()
                })
                .collect(),
            named: self.named.clone(),
            merges: self.merges.iter().copied().map(flipped).collect(),
            rules: self
                .rules
                .iter()
                .filter_map(|r| crate::book::transposed_rule(r, self.source))
                .collect(),
        }
    }
}

/// What of the copied formats is painted. Number formats always are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintOptions {
    pub styles: bool,
    /// Borders with the styles; without them the cells painted keep
    /// their own.
    pub borders: bool,
    /// Merged cells: those of the cells painted go, the source's come.
    pub merges: bool,
    pub conditional: PaintConditional,
}

/// What happens to the conditional formats of the cells painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintConditional {
    /// They stay, and none come.
    Leave,
    /// The source's take their place.
    Replace,
    /// The source's come above them.
    Merge,
}

impl PaintOptions {
    /// Everything, as the Format Painter paints.
    pub const ALL: Self = Self {
        styles: true,
        borders: true,
        merges: true,
        conditional: PaintConditional::Replace,
    };
}

/// A block of the source with one style and number format.
#[derive(Debug, Clone)]
struct Block {
    range: CellRange,
    style: CellStyle,
    format: Option<NumberFormat>,
}

impl Book {
    /// The last row and column of `sheet` that anything is known about:
    /// cells, formats applied to ranges that do not run to the sheet's
    /// edge, merged cells and conditional formats.
    fn formatted_extent(&self, sheet: SheetId) -> CellRef {
        let mut end = self.used_range(sheet).map_or(CellRef::new(0, 0), |u| u.end);
        let mut take = |r: &CellRange| {
            if r.end.row < MAX_ROWS - 1 {
                end.row = end.row.max(r.end.row);
            }
            if r.end.col < MAX_COLS - 1 {
                end.col = end.col.max(r.end.col);
            }
            // A band of whole lines still starts somewhere.
            end.row = end.row.max(r.start.row);
            end.col = end.col.max(r.start.col);
        };
        self.style_layers(sheet).iter().for_each(|(r, _)| take(r));
        self.format_layers(sheet).iter().for_each(|(r, _)| take(r));
        self.merges(sheet).iter().for_each(&mut take);
        for rule in self.conditional_rules(sheet) {
            rule.ranges.iter().for_each(&mut take);
        }
        for (row, _) in self.row_styles(sheet) {
            end.row = end.row.max(row);
        }
        for (col, _) in self.col_styles(sheet) {
            end.col = end.col.max(col);
        }
        end
    }

    /// The styles and number formats of `source` as blocks of equal
    /// cells. Past the last row and column anything is known about, the
    /// cells are all alike along that way, so one more line stands for
    /// the rest.
    fn format_blocks(&self, sheet: SheetId, source: CellRange) -> Vec<Block> {
        let extent = self.formatted_extent(sheet);
        let read = CellRange::new(
            source.start,
            CellRef::new(
                source.end.row.min(extent.row.max(source.start.row) + 1),
                source.end.col.min(extent.col.max(source.start.col) + 1),
            ),
        );
        let mut done: Vec<Block> = Vec::new();
        // Blocks still growing downwards: those of the row above.
        let mut open: Vec<Block> = Vec::new();
        // Only the rows that may differ from the one above are read.
        for row in self.rows_of_new_looks(sheet, read) {
            for block in &mut open {
                block.range.end.row = row - 1;
            }
            let mut runs: Vec<Block> = Vec::new();
            for col in read.start.col..=read.end.col {
                let at = CellRef::new(row, col);
                let style = self.style_at(sheet, at);
                let format = self.format_at(sheet, at).cloned();
                match runs.last_mut() {
                    Some(run) if run.style == style && run.format == format => {
                        run.range.end.col = col;
                    }
                    _ => runs.push(Block {
                        range: CellRange::single(at),
                        style,
                        format,
                    }),
                }
            }
            // Both are in the order of the columns.
            let mut above = std::mem::take(&mut open).into_iter().peekable();
            for mut run in runs {
                while let Some(b) = above.next_if(|b| b.range.start.col < run.range.start.col) {
                    done.push(b);
                }
                if let Some(b) = above.next_if(|b| {
                    b.range.start.col == run.range.start.col
                        && b.range.end.col == run.range.end.col
                        && b.style == run.style
                        && b.format == run.format
                }) {
                    run.range.start.row = b.range.start.row;
                }
                open.push(run);
            }
            done.extend(above);
        }
        for block in &mut open {
            block.range.end.row = read.end.row;
        }
        done.append(&mut open);
        // The last line read stands for the lines after it.
        for block in &mut done {
            if block.range.end.row == read.end.row {
                block.range.end.row = source.end.row;
            }
            if block.range.end.col == read.end.col {
                block.range.end.col = source.end.col;
            }
        }
        done
    }

    /// The formats of `source`, to paint later: styles, number formats,
    /// the merged cells inside it and conditional formats.
    pub fn copied_formats(&self, sheet: SheetId, source: CellRange) -> CopiedFormats {
        let merges = self.merges(sheet).iter();
        let rules = self.conditional_rules(sheet).iter();
        let blocks = self.format_blocks(sheet, source);
        let mut named: Vec<NamedStyle> = Vec::new();
        for name in blocks.iter().filter_map(|b| b.style.named_style) {
            if !named.iter().any(|n| n.name == name) {
                named.extend(self.named_style(name.name()));
            }
        }
        CopiedFormats {
            source,
            blocks,
            named,
            merges: merges
                .filter(|m| source.intersection(m) == Some(**m))
                .copied()
                .collect(),
            rules: rules
                .filter(|r| r.ranges.iter().any(|r| r.intersection(&source).is_some()))
                .cloned()
                .collect(),
        }
    }

    /// Paints the formats of `source` on sheet `from` over `dest` on
    /// sheet `to` (see [`painted_range`]): styles, number formats, merged
    /// cells and conditional formats, replacing those `dest` had. Refused,
    /// with nothing changed, when `dest` holds part of a merged cell.
    pub fn paint_formats(
        &mut self,
        from: SheetId,
        source: CellRange,
        to: SheetId,
        dest: CellRange,
    ) -> Result<(), MergeError> {
        if !self.contains_sheet(from) {
            return Err(MergeError::NoSuchSheet);
        }
        // Read everything of the source before anything is written: the
        // two may overlap.
        let copied = self.copied_formats(from, source);
        self.paint_copied(&copied, to, dest, PaintOptions::ALL)
    }

    /// Paints formats copied before over `dest` on sheet `to`, as
    /// [`Book::paint_formats`] does.
    pub fn paint_copied(
        &mut self,
        copied: &CopiedFormats,
        to: SheetId,
        dest: CellRange,
        options: PaintOptions,
    ) -> Result<(), MergeError> {
        if !self.contains_sheet(to) {
            return Err(MergeError::NoSuchSheet);
        }
        let source = copied.source;
        let pieces_of = |r: &CellRange| images_count(source, dest, *r);
        let count = copied
            .blocks
            .iter()
            .map(|b| pieces_of(&b.range))
            .sum::<u64>()
            + copied.merges.iter().map(pieces_of).sum::<u64>();
        // The system is asked only about what may be too much.
        if count > 1 << 20
            && crate::available_memory().is_some_and(|left| count.saturating_mul(PIECE) > left)
        {
            return Err(MergeError::NoMemory);
        }
        let mut merges: Vec<CellRange> = Vec::new();
        if options.merges {
            for m in self.merges(to) {
                match dest.intersection(m) {
                    None => merges.push(*m),
                    Some(part) if part == *m => {}
                    Some(_) => return Err(MergeError::PartOfMerge),
                }
            }
        }
        let patch = |mut patch: StylePatch| {
            if !options.borders {
                patch = patch.without_borders();
            }
            patch
        };
        if options.styles {
            self.set_style(to, dest, patch(StylePatch::clear()));
        }
        self.set_format(to, dest, NumberFormat::general());
        // Nothing in `dest` is left to hide, and no two blocks share a cell.
        let (mut styles, mut formats) = (Vec::new(), Vec::new());
        for block in &copied.blocks {
            let style = patch(StylePatch::from_style(block.style));
            let styled = options.styles && !block.style.is_default() && !style.is_empty();
            if !styled && block.format.is_none() {
                continue;
            }
            let ranges = images(source, dest, block.range);
            if let Some(format) = &block.format {
                formats.extend(ranges.iter().map(|r| (*r, format.clone())));
            }
            if styled {
                styles.extend(ranges.into_iter().map(|r| (r, style)));
            }
        }
        self.lay_styles_apart(to, styles);
        self.lay_formats_apart(to, formats);
        if options.merges {
            for m in &copied.merges {
                for image in pieces(source, dest, *m, false) {
                    // A merged cell cut off by the edge is left out.
                    if image.rows() == m.rows() && image.cols() == m.cols() {
                        merges.push(image);
                    }
                }
            }
            merges.sort_by_key(|m| (m.start.row, m.start.col));
            if merges != self.merges(to) {
                self.set_merges(to, merges);
            }
        }
        if options.conditional != PaintConditional::Leave {
            let keep = options.conditional == PaintConditional::Merge;
            self.place_conditional_rules(&copied.rules, source, to, dest, keep);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conditional::Rule;
    use crate::{Color, ConditionalRule};

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn range(s: &str) -> CellRange {
        match s.split_once(':') {
            Some((a, b)) => CellRange::new(at(a), at(b)),
            None => CellRange::single(at(s)),
        }
    }

    /// A1 bold, B1 italic and filled, A2 shown with two decimals, B2
    /// plain: the source of the Excel run these tests repeat.
    fn book() -> (Book, SheetId) {
        let mut book = Book::new();
        let s = book.first_sheet();
        let patch = |f: fn(&mut StylePatch)| {
            let mut p = StylePatch::default();
            f(&mut p);
            p
        };
        book.set_style(s, range("A1"), patch(|p| p.bold = Some(true)));
        book.set_style(s, range("B1"), patch(|p| p.italic = Some(true)));
        book.set_style(
            s,
            range("B1"),
            patch(|p| p.fill = Some(Some(Color::rgb(0xFF0000)))),
        );
        book.set_format(s, range("A2"), NumberFormat::new("0.00"));
        (book, s)
    }

    /// B for bold, I for italic, F for a fill, N for a number format.
    fn look(book: &Book, s: SheetId, cells: &str) -> String {
        let r = range(cells);
        let mut out = Vec::new();
        for row in r.start.row..=r.end.row {
            for col in r.start.col..=r.end.col {
                let c = CellRef::new(row, col);
                let style = book.style_at(s, c);
                let mut f = String::new();
                if style.bold {
                    f.push('B');
                }
                if style.italic {
                    f.push('I');
                }
                if style.fill.is_some() {
                    f.push('F');
                }
                if book.format_at(s, c).is_some() {
                    f.push('N');
                }
                out.push(if f.is_empty() { "-".to_owned() } else { f });
            }
        }
        out.join(" ")
    }

    fn paint(book: &mut Book, s: SheetId, source: &str, target: &str) -> CellRange {
        let dest = painted_range(range(source), range(target));
        book.paint_formats(s, range(source), s, dest).unwrap();
        dest
    }

    #[test]
    fn one_cell_takes_a_block_of_the_sources_size() {
        let (mut book, s) = book();
        let dest = paint(&mut book, s, "A1:B2", "D1");
        assert_eq!(dest.to_string(), "D1:E2");
        assert_eq!(look(&book, s, "D1:F3"), "B IF - N - - - - -");
    }

    #[test]
    fn a_larger_target_repeats_the_formats_and_cuts_them_off_at_its_edge() {
        let (mut book, s) = book();
        paint(&mut book, s, "A1:B2", "D5:F7");
        assert_eq!(look(&book, s, "D5:G8"), "B IF B - N - N - B IF B - - - - -");
        paint(&mut book, s, "A1:B2", "D10:F10");
        assert_eq!(look(&book, s, "D10:G11"), "B IF B - - - - -");
        paint(&mut book, s, "A1:B2", "I1:L4");
        assert_eq!(
            look(&book, s, "I1:L4"),
            "B IF B IF N - N - B IF B IF N - N -"
        );
    }

    #[test]
    fn painting_replaces_the_formats_that_were_there() {
        let (mut book, s) = book();
        paint(&mut book, s, "B2", "A1:B1");
        assert_eq!(look(&book, s, "A1:B2"), "- - N -");
    }

    #[test]
    fn merged_cells_come_with_the_formats_and_plain_formats_unmerge() {
        let (mut book, s) = book();
        book.merge(s, range("A20:B20")).unwrap();
        book.apply(&[(s, at("D24"), "x".into()), (s, at("E24"), "y".into())]);
        paint(&mut book, s, "A20:B20", "D20");
        paint(&mut book, s, "A20:B20", "D22:G22");
        paint(&mut book, s, "A20:B20", "D24");
        let merges: Vec<String> = book.merges(s).iter().map(ToString::to_string).collect();
        assert_eq!(
            merges,
            ["A20:B20", "D20:E20", "D22:E22", "F22:G22", "D24:E24"]
        );
        // The value under the merged cell stays, as in Excel.
        assert_eq!(book.input(s, at("E24")).as_deref(), Some("y"));
        // An unmerged format painted on a merged cell unmerges it.
        paint(&mut book, s, "A1", "D22:E22");
        assert_eq!(look(&book, s, "D22:E22"), "B B");
        assert!(!book.merges(s).contains(&range("D22:E22")));
        // Part of a merged cell cannot be painted.
        assert_eq!(
            book.paint_formats(s, range("A1"), s, range("G22")),
            Err(MergeError::PartOfMerge)
        );
    }

    #[test]
    fn conditional_formats_come_with_their_formulas_rewritten() {
        let (mut book, s) = book();
        let rule = ConditionalRule::new(
            vec![range("A1:B2")],
            Rule::Expression("A1>$C$1".into()),
            StylePatch::default(),
        );
        book.add_conditional_rule(s, rule).unwrap();
        paint(&mut book, s, "A1:B2", "D5:F5");
        let rules = book.conditional_rules(s);
        assert_eq!(rules.len(), 2);
        let painted = rules
            .iter()
            .find(|r| r.ranges == [range("D5:F5")])
            .expect("a rule over the painted cells");
        assert_eq!(painted.rule, Rule::Expression("D5>$C$1".into()));
        // Painting plain cells over them takes the rule away again.
        paint(&mut book, s, "H9", "D5:F5");
        assert_eq!(book.conditional_rules(s).len(), 1);
    }

    #[test]
    fn whole_columns_paint_whole_columns() {
        let (mut book, s) = book();
        let dest = painted_range(CellRange::columns(0, 0), CellRange::columns(5, 6));
        book.paint_formats(s, CellRange::columns(0, 0), s, dest)
            .unwrap();
        assert_eq!(look(&book, s, "F1:G3"), "B B N N - -");
        // The cells below what the sheet uses are painted as one block.
        assert!(book.style_layers(s).len() < 20);
        let sizes: Vec<(u32, u32)> = line_sources((0, 1), (5, 9)).collect();
        assert_eq!(sizes, [(5, 0), (6, 1), (7, 0), (8, 1), (9, 0)]);
    }

    /// Once the first million cells were read and a hundred thousand
    /// blocks laid, and the rest left as it was without a word.
    #[test]
    fn formats_are_painted_however_many_blocks_they_make() {
        let (mut book, s) = book();
        let dest = CellRange::columns(3, 4);
        book.paint_formats(s, range("A1:B2"), s, dest).unwrap();
        assert_eq!(look(&book, s, "D1048575:E1048576"), "B IF N -");
        // A source of many cells is read to its end.
        book.set_style(
            s,
            range("H900000"),
            StylePatch {
                bold: Some(true),
                ..StylePatch::default()
            },
        );
        let source = range("G1:Z1000000");
        let copied = book.copied_formats(s, source);
        assert!(copied.blocks.len() < 8, "{:?}", copied.blocks);
        let to = range("AG1:AZ1000000");
        book.paint_formats(s, source, s, to).unwrap();
        assert_eq!(look(&book, s, "AG900000:AI900001"), "- B - - - -");
    }

    /// Blocks read by the rows that differ are those read row by row.
    #[test]
    fn every_cell_is_in_the_block_of_its_looks() {
        let (mut book, s) = book();
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for i in 0..60 {
            let a = CellRef::new(next(40), next(8));
            let b = CellRef::new(a.row + next(6), a.col + next(3));
            let p = StylePatch {
                bold: Some(next(2) == 0),
                ..StylePatch::default()
            };
            match i % 3 {
                0 => drop(book.set_style(s, CellRange::new(a, b), p)),
                1 => book.set_format(s, CellRange::new(a, b), NumberFormat::new("0.0")),
                _ => {
                    let style = CellStyle {
                        italic: true,
                        ..CellStyle::default()
                    };
                    book.set_cell_style(s, a, Some(style));
                    book.set_row_style(s, a.row + 60, Some(style));
                }
            }
        }
        for source in ["A1:J120", "B3:F47", "A1:XFD1048576", "C5"] {
            let source = range(source);
            let blocks = book.format_blocks(s, source);
            for row in source.start.row..=source.end.row.min(130) {
                for col in source.start.col..=source.end.col.min(12) {
                    let at = CellRef::new(row, col);
                    let of: Vec<_> = blocks.iter().filter(|b| b.range.contains(at)).collect();
                    assert_eq!(of.len(), 1, "{at}");
                    assert_eq!(of[0].style, book.style_at(s, at), "{at}");
                    assert_eq!(of[0].format.as_ref(), book.format_at(s, at), "{at}");
                }
            }
        }
    }
}
