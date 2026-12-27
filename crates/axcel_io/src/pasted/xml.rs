//! The "XML Spreadsheet" format, SpreadsheetML as Excel 2003 wrote it.

use std::collections::HashMap;

use axcel_core::formula::from_r1c1;
use axcel_core::{
    ArgumentValue, Book, BorderStyle, CellError, CellInput, CellRef, CellStyle, Color, Diagonal,
    FillPattern, FontFamily, FontSize, HAlign, MAX_COLS, MAX_ROWS, Note, NumberFormat,
    ReadingOrder, RichText, Rotation, RunFont, Script, TextRun, Underline, VAlign, VertAlign,
    format::date_serial,
};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::{Builder, Pasted, as_text, hex_color, line, not_black, outside_link};

type Attrs = HashMap<String, String>;

/// Attributes by their names without the namespace's prefix, which is the
/// writer's to choose.
fn attrs(e: &BytesStart<'_>) -> Attrs {
    crate::layout::attributes(e)
        .into_iter()
        .map(|(key, value)| (crate::package::local(&key).to_owned(), value))
        .collect()
}

fn number<T: std::str::FromStr>(attrs: &Attrs, name: &str) -> Option<T> {
    attrs.get(name)?.trim().parse().ok()
}

fn is_set(attrs: &Attrs, name: &str) -> bool {
    attrs.get(name).is_some_and(|v| v == "1" || v == "true")
}

/// A style as it is written: what it takes from its parent is put in when
/// it starts.
#[derive(Clone, Default)]
struct Style {
    look: CellStyle,
    format: Option<NumberFormat>,
    /// The font as written, to tell the book's own.
    family: Option<String>,
    size: Option<f32>,
}

/// The cell being read.
#[derive(Default)]
struct Cell {
    row: u32,
    col: u32,
    formula: Option<String>,
    /// It is one of an array's cells: the array's size is not one cell.
    array: bool,
    link: Option<String>,
    tip: Option<String>,
    kind: String,
    text: String,
    runs: Vec<TextRun>,
    comment: Option<(Option<String>, String)>,
}

/// Where in the document the reader is, where that matters.
#[derive(PartialEq, Clone, Copy)]
enum In {
    Nothing,
    Data,
    Comment,
}

/// Reads the first sheet's cells out of "XML Spreadsheet" text.
pub fn from_xml(xml: &str) -> Option<Pasted> {
    let mut reader = Reader::from_str(xml);
    let mut styles: HashMap<String, Style> = HashMap::new();
    let mut style: Option<(String, Style)> = None;
    let mut out: Option<Builder> = None;
    let mut looks: HashMap<String, u32> = HashMap::new();
    let (mut row, mut next_row) = (0u32, 0u32);
    let (mut next_col, mut next_width) = (0u32, 0u32);
    let mut row_look: Option<u32> = None;
    let mut table_look = 0;
    let mut cell: Option<Cell> = None;
    let mut within = In::Nothing;
    let mut fonts: Vec<RunFont> = Vec::new();
    let mut formulas = Formulas::default();
    let mut look_of = |out: &mut Builder, styles: &HashMap<String, Style>, id: &str| {
        if let Some(look) = looks.get(id) {
            return *look;
        }
        let look = match styles.get(id) {
            Some(style) => {
                let mut look = style.look;
                // The font of the book's Normal style is that of the book
                // it is pasted in.
                let normal = styles.get("Default");
                if normal.is_some_and(|n| n.family == style.family) {
                    look.font_family = None;
                }
                if normal.is_some_and(|n| n.size == style.size) {
                    look.font_size = None;
                }
                out.look(look, style.format.clone())
            }
            None => 0,
        };
        looks.insert(id.to_owned(), look);
        look
    };
    loop {
        let event = reader.read_event().ok()?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let name = e.local_name();
                let a = attrs(&e);
                if within != In::Nothing {
                    if within == In::Data && !empty {
                        let mut font = fonts.last().cloned().unwrap_or_default();
                        styled(&mut font, name.as_ref(), &a);
                        fonts.push(font);
                    }
                    continue;
                }
                match name.as_ref() {
                    "Style" => {
                        let from = a.get("Parent").and_then(|p| styles.get(p));
                        let from = from.or_else(|| styles.get("Default"));
                        let id = a.get("ID").cloned().unwrap_or_default();
                        let made = from.cloned().unwrap_or_default();
                        if empty {
                            styles.insert(id, made);
                        } else {
                            style = Some((id, made));
                        }
                    }
                    "Table" if out.is_none() => {
                        let size =
                            |name, most: u32| number(&a, name).unwrap_or(1u32).clamp(1, most);
                        let rows = size("ExpandedRowCount", MAX_ROWS);
                        let cols = size("ExpandedColumnCount", MAX_COLS);
                        // In the middle of the sheet relative references
                        // have room to every side.
                        let origin = CellRef::new(
                            (MAX_ROWS / 2).min(MAX_ROWS - rows),
                            (MAX_COLS / 2).min(MAX_COLS - cols),
                        );
                        let mut made = Builder::new(origin);
                        made.reach(rows - 1, cols - 1);
                        if let Some(id) = a.get("StyleID") {
                            table_look = look_of(&mut made, &styles, id);
                        }
                        if table_look != 0 {
                            made.col_looks.extend((0..cols).map(|c| (c, table_look)));
                        }
                        out = Some(made);
                    }
                    "Column" => {
                        let Some(out) = &mut out else { continue };
                        let first = number(&a, "Index").map_or(next_width, |i: u32| i.max(1) - 1);
                        let last = first
                            .saturating_add(number(&a, "Span").unwrap_or(0))
                            .min(MAX_COLS - 1);
                        next_width = last.saturating_add(1);
                        let width: Option<f32> = number(&a, "Width");
                        let look = a.get("StyleID").map(|id| look_of(out, &styles, id));
                        for col in first..=last {
                            if let Some(points) = width.filter(|w| *w >= 0.) {
                                out.widths.insert(col, points / 0.75);
                            }
                            if let Some(look) = look {
                                out.col_looks.insert(col, look);
                            }
                        }
                    }
                    "Row" => {
                        let Some(out) = &mut out else { continue };
                        row = number(&a, "Index").map_or(next_row, |i: u32| i.max(1) - 1);
                        // `Span` is how many more rows are like this one.
                        let span = number(&a, "Span").unwrap_or(0u32);
                        next_row = row.saturating_add(span).saturating_add(1);
                        next_col = 0;
                        row_look = a.get("StyleID").map(|id| look_of(out, &styles, id));
                        if let Some(look) = row_look
                            && span > 0
                        {
                            let last = out.cols - 1;
                            for r in row..=(next_row - 1).min(out.rows - 1) {
                                if r != row || empty {
                                    out.paint(r, (0, last), look);
                                }
                            }
                            row_look = (!empty).then_some(look);
                        } else if let Some(look) = row_look.filter(|_| empty) {
                            out.paint(row, (0, out.cols - 1), look);
                        }
                        if out.is_full() {
                            break;
                        }
                    }
                    "Cell" => {
                        let Some(out) = &mut out else { continue };
                        let col = number(&a, "Index").map_or(next_col, |i: u32| i.max(1) - 1);
                        if let Some(look) = row_look.filter(|_| col > next_col) {
                            out.paint(row, (next_col, (col - 1).min(MAX_COLS - 1)), look);
                        }
                        let more = |name| number(&a, name).unwrap_or(0u32).saturating_add(1);
                        let (across, down) = (more("MergeAcross"), more("MergeDown"));
                        next_col = col.saturating_add(across);
                        let look = match a.get("StyleID") {
                            Some(id) => look_of(out, &styles, id),
                            None => row_look
                                .or_else(|| out.col_looks.get(&col).copied())
                                .unwrap_or(table_look),
                        };
                        if !out.place(row, col, down, across, look, true) || empty {
                            continue;
                        }
                        cell = Some(Cell {
                            row,
                            col,
                            formula: a.get("Formula").cloned(),
                            array: a.get("ArrayRange").is_some_and(|r| r != "RC"),
                            link: a.get("HRef").cloned(),
                            tip: a.get("HRefScreenTip").cloned(),
                            ..Cell::default()
                        });
                    }
                    "Comment" => {
                        if let Some(cell) = &mut cell {
                            cell.comment = Some((a.get("Author").cloned(), String::new()));
                            within = if empty { In::Nothing } else { In::Comment };
                        }
                    }
                    "Data" => {
                        if let Some(cell) = &mut cell {
                            cell.kind = a.get("Type").cloned().unwrap_or_default();
                            within = if empty { In::Nothing } else { In::Data };
                            fonts.clear();
                        }
                    }
                    other => {
                        if let Some((_, style)) = &mut style {
                            style.set(other, &a);
                        }
                    }
                }
            }
            Event::Text(t) => push(&mut cell, within, &fonts, &t.xml10_content()),
            Event::CData(t) => push(&mut cell, within, &fonts, &t.xml10_content()),
            Event::GeneralRef(r) => {
                let mut text = String::new();
                crate::cells::push_reference(&mut text, &r);
                push(&mut cell, within, &fonts, &text);
            }
            Event::End(e) => match (e.local_name().as_ref(), within) {
                // The text of a note is a `Data` of its own.
                ("Comment", In::Comment) => within = In::Nothing,
                ("Data", In::Data) => within = In::Nothing,
                (_, In::Data) => {
                    fonts.pop();
                }
                (_, In::Comment) => {}
                ("Style", _) => {
                    if let Some((id, made)) = style.take() {
                        styles.insert(id, made);
                    }
                }
                ("Row", _) => {
                    if let (Some(out), Some(look)) = (&mut out, row_look.take())
                        && next_col < out.cols
                    {
                        out.paint(row, (next_col, out.cols - 1), look);
                    }
                }
                ("Cell", _) => {
                    if let (Some(out), Some(cell)) = (&mut out, cell.take()) {
                        finish_cell(out, cell, &mut formulas);
                    }
                }
                // Only one sheet is copied.
                ("Table", _) => break,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    out?.finish()
}

fn push(cell: &mut Option<Cell>, within: In, fonts: &[RunFont], text: &str) {
    let Some(cell) = cell else { return };
    match within {
        In::Nothing => {}
        In::Comment => {
            if let Some((_, note)) = &mut cell.comment {
                note.push_str(text);
            }
        }
        In::Data => {
            cell.text.push_str(text);
            let font = fonts.last();
            match cell.runs.last_mut() {
                Some(run) if run.font.as_ref() == font => run.text.push_str(text),
                _ => cell.runs.push(TextRun {
                    text: text.to_owned(),
                    font: font.cloned(),
                }),
            }
        }
    }
}

/// The formulas that were read, by their text: whether each means the
/// same here.
#[derive(Default)]
struct Formulas {
    book: Option<Book>,
    known: HashMap<String, bool>,
}

impl Formulas {
    /// The formula `src` in the A1 style for a cell `at`, unless it reads
    /// what does not come with it (another sheet or book, a name or a
    /// table) or calls what there is not here; then its value is kept.
    fn read(&mut self, src: &str, at: CellRef) -> Option<String> {
        let src = src.strip_prefix('=').unwrap_or(src);
        let src = crate::arrays::strip_prefixes(src);
        let a1 = from_r1c1(&src, at);
        if let Some(known) = self.known.get(&src) {
            return known.then(|| format!("={a1}"));
        }
        let book = self.book.get_or_insert_with(Book::new);
        let sheet = book.sheet_ids()[0];
        let good = !outside_text(&src).any(|c| c == '!')
            && !outside_text(&a1).any(|c| c == '[')
            && book.check_formula(&a1).is_ok()
            && !matches!(
                book.formula_result(sheet, at, &a1),
                ArgumentValue::Invalid | ArgumentValue::Error(CellError::Name)
            );
        self.known.insert(src, good);
        good.then(|| format!("={a1}"))
    }
}

/// The characters of a formula outside its texts.
fn outside_text(src: &str) -> impl Iterator<Item = char> + '_ {
    let mut quoted = false;
    src.chars().filter(move |c| {
        quoted ^= *c == '"';
        !quoted
    })
}

fn finish_cell(out: &mut Builder, cell: Cell, formulas: &mut Formulas) {
    let Some(at) = out.at(cell.row, cell.col) else {
        return;
    };
    if let Some((author, text)) = cell.comment {
        out.notes.push((at, Note::new(text, author.as_deref())));
    }
    if let Some(mut link) = cell.link.as_deref().and_then(outside_link) {
        link.tooltip = cell.tip.filter(|t| !t.is_empty());
        out.links.push((axcel_core::CellRange::single(at), link));
    }
    let number = |value| CellInput::Number {
        value,
        format: None,
    };
    let text = &cell.text;
    let value = match cell.kind.as_str() {
        "Number" => text
            .trim()
            .parse()
            .ok()
            .filter(|n: &f64| n.is_finite())
            .map(number),
        "DateTime" => serial(text.trim()).map(number),
        "Boolean" => Some(CellInput::Typed(
            if text.trim() == "1" { "TRUE" } else { "FALSE" }.to_owned(),
        )),
        "Error" => Some(CellInput::Typed(text.trim().to_owned())),
        _ => None,
    };
    let is_text = value.is_none();
    let value = value.unwrap_or_else(|| as_text(text));
    let formula = cell.formula.as_deref().filter(|_| !cell.array);
    if let Some(formula) = formula.and_then(|f| formulas.read(f, at)) {
        out.put(cell.row, cell.col, CellInput::Typed(formula), value);
    } else if !text.is_empty() {
        if is_text && cell.runs.iter().any(|r| r.font.is_some()) {
            out.rich.push((
                at,
                RichText {
                    runs: cell.runs,
                    ..RichText::default()
                },
            ));
        }
        out.put(cell.row, cell.col, value.clone(), value);
    }
}

/// The serial number of `2026-01-31T13:30:00.000`.
fn serial(text: &str) -> Option<f64> {
    let (date, time) = text.split_once('T').unwrap_or((text, ""));
    let mut parts = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    if !(0..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut seconds = 0.;
    for (part, unit) in time
        .trim_end_matches('Z')
        .splitn(3, ':')
        .zip([3600., 60., 1.])
    {
        if !part.is_empty() {
            seconds += part
                .parse::<f64>()
                .ok()
                .filter(|n| (0. ..60.).contains(n))?
                * unit;
        }
    }
    Some(date_serial(y, m, d) + seconds / 86_400.)
}

impl Style {
    fn set(&mut self, name: &str, a: &Attrs) {
        let get = |name| a.get(name).map(String::as_str);
        let look = &mut self.look;
        match name {
            "Alignment" => {
                look.h_align = match get("Horizontal") {
                    Some("Left") => HAlign::Left,
                    Some("Center") => HAlign::Center,
                    Some("Right") => HAlign::Right,
                    Some("Fill") => HAlign::Fill,
                    Some("Justify") => HAlign::Justify,
                    Some("Distributed" | "JustifyDistributed") => HAlign::Distributed,
                    Some("CenterAcrossSelection") => HAlign::CenterAcross,
                    _ => HAlign::General,
                };
                look.v_align = match get("Vertical") {
                    Some("Top") => VAlign::Top,
                    Some("Center" | "Justify" | "Distributed") => VAlign::Center,
                    _ => VAlign::Bottom,
                };
                look.reading_order = match get("ReadingOrder") {
                    Some("LeftToRight") => ReadingOrder::LeftToRight,
                    Some("RightToLeft") => ReadingOrder::RightToLeft,
                    _ => ReadingOrder::Context,
                };
                look.wrap = is_set(a, "WrapText");
                look.shrink = is_set(a, "ShrinkToFit");
                look.indent = number(a, "Indent").unwrap_or(0u8).min(250);
                look.rotation = match number(a, "Rotate").unwrap_or(0f64) as i16 {
                    _ if is_set(a, "VerticalText") => Rotation::Stacked,
                    n if n != 0 && (-90..=90).contains(&n) => Rotation::Degrees(n),
                    _ => Rotation::None,
                };
            }
            // The style's own borders, not its parent's with them.
            "Borders" => look.borders = Default::default(),
            "Border" => {
                let weight = number(a, "Weight").unwrap_or(1u8);
                let style = match (get("LineStyle"), weight) {
                    (Some("Continuous"), 0) => BorderStyle::Hair,
                    (Some("Continuous"), 1) => BorderStyle::Thin,
                    (Some("Continuous"), 2) => BorderStyle::Medium,
                    (Some("Continuous"), _) => BorderStyle::Thick,
                    (Some("Dash"), 0..=1) => BorderStyle::Dashed,
                    (Some("Dash"), _) => BorderStyle::MediumDashed,
                    (Some("Dot"), _) => BorderStyle::Dotted,
                    (Some("DashDot"), 0..=1) => BorderStyle::DashDot,
                    (Some("DashDot"), _) => BorderStyle::MediumDashDot,
                    (Some("DashDotDot"), 0..=1) => BorderStyle::DashDotDot,
                    (Some("DashDotDot"), _) => BorderStyle::MediumDashDotDot,
                    (Some("SlantDashDot"), _) => BorderStyle::SlantDashDot,
                    (Some("Double"), _) => BorderStyle::Double,
                    _ => return,
                };
                let border = line(style, get("Color").and_then(hex_color));
                let borders = &mut look.borders;
                match get("Position") {
                    Some("Left") => borders.left = Some(border),
                    Some("Right") => borders.right = Some(border),
                    Some("Top") => borders.top = Some(border),
                    Some("Bottom") => borders.bottom = Some(border),
                    Some(side @ ("DiagonalLeft" | "DiagonalRight")) => {
                        let was = borders.diagonal;
                        let up = side == "DiagonalRight";
                        borders.diagonal = Some(Diagonal {
                            border,
                            up: up || was.is_some_and(|d| d.up),
                            down: !up || was.is_some_and(|d| d.down),
                        });
                    }
                    _ => {}
                }
            }
            "Font" => {
                if let Some(name) = get("FontName").filter(|n| !n.trim().is_empty()) {
                    self.family = Some(name.to_owned());
                    look.font_family = Some(FontFamily::named(name));
                }
                if let Some(size) = number(a, "Size").filter(|s: &f32| s.is_finite()) {
                    self.size = Some(size);
                    look.font_size = Some(FontSize::from_points(size));
                }
                look.font_color = get("Color").and_then(hex_color).and_then(not_black);
                look.bold = is_set(a, "Bold");
                look.italic = is_set(a, "Italic");
                look.strikethrough = is_set(a, "StrikeThrough");
                look.underline = match get("Underline") {
                    Some("Single") => Underline::Single,
                    Some("Double") => Underline::Double,
                    Some("SingleAccounting") => Underline::SingleAccounting,
                    Some("DoubleAccounting") => Underline::DoubleAccounting,
                    _ => Underline::None,
                };
                look.script = match get("VerticalAlign") {
                    Some("Superscript") => Script::Superscript,
                    Some("Subscript") => Script::Subscript,
                    _ => Script::None,
                };
            }
            "Interior" => {
                let color = get("Color").and_then(hex_color);
                let pattern = match get("Pattern") {
                    None | Some("None") => {
                        look.fill = None;
                        look.fill_background = None;
                        look.fill_pattern = FillPattern::Solid;
                        return;
                    }
                    Some("Gray75") => FillPattern::DarkGray,
                    Some("Gray50") => FillPattern::MediumGray,
                    Some("Gray25") => FillPattern::LightGray,
                    Some("Gray125") => FillPattern::Gray125,
                    Some("Gray0625") => FillPattern::Gray0625,
                    Some("HorzStripe") => FillPattern::DarkHorizontal,
                    Some("VertStripe") => FillPattern::DarkVertical,
                    Some("ReverseDiagStripe") => FillPattern::DarkDown,
                    Some("DiagStripe") => FillPattern::DarkUp,
                    Some("DiagCross") => FillPattern::DarkGrid,
                    Some("ThickDiagCross") => FillPattern::DarkTrellis,
                    Some("ThinHorzStripe") => FillPattern::LightHorizontal,
                    Some("ThinVertStripe") => FillPattern::LightVertical,
                    Some("ThinReverseDiagStripe") => FillPattern::LightDown,
                    Some("ThinDiagStripe") => FillPattern::LightUp,
                    Some("ThinHorzCross") => FillPattern::LightGrid,
                    Some("ThinDiagCross") => FillPattern::LightTrellis,
                    Some(_) => FillPattern::Solid,
                };
                look.fill_pattern = pattern;
                (look.fill, look.fill_background) = if pattern == FillPattern::Solid {
                    (color, None)
                } else {
                    // The colour is what is behind the pattern.
                    let lines = get("PatternColor").and_then(hex_color);
                    (Some(lines.unwrap_or(Color::BLACK)), color)
                };
            }
            "NumberFormat" => self.format = get("Format").map(|f| NumberFormat::new(code(f))),
            "Protection" => {
                look.unlocked = get("Protected") == Some("0");
                look.formula_hidden = is_set(a, "HideFormula");
            }
            _ => {}
        }
    }
}

/// The format code a name stands for; anything else is a code.
pub(super) fn code(name: &str) -> &str {
    match name {
        "General Number" => "General",
        "General Date" => "m/d/yyyy h:mm",
        "Long Date" => "[$-F800]dddd, mmmm d, yyyy",
        "Medium Date" => "d-mmm-yy",
        "Short Date" => "m/d/yyyy",
        "Long Time" => "[$-F400]h:mm:ss AM/PM",
        "Medium Time" => "h:mm AM/PM",
        "Short Time" => "h:mm",
        "Currency" => "\"$\"#,##0.00_);[Red]\\(\"$\"#,##0.00\\)",
        "Euro Currency" => "[$€-2] #,##0.00_);[Red]\\([$€-2] #,##0.00\\)",
        "Fixed" => "0.00",
        "Standard" => "#,##0.00",
        "Percent" => "0.00%",
        "Scientific" => "0.00E+00",
        "Yes/No" => "\"Yes\";\"Yes\";\"No\"",
        "True/False" => "\"True\";\"True\";\"False\"",
        "On/Off" => "\"On\";\"On\";\"Off\"",
        code => code,
    }
}

/// What the HTML element `name` in a cell's text makes of its font.
fn styled(font: &mut RunFont, name: &str, a: &Attrs) {
    match name {
        "B" => font.bold = true,
        "I" => font.italic = true,
        "U" => {
            let double = a.get("Style").is_some_and(|s| s.contains("double"));
            font.underline = if double {
                Underline::Double
            } else {
                Underline::Single
            };
        }
        "S" => font.strikethrough = true,
        "Sup" => font.vert_align = VertAlign::Superscript,
        "Sub" => font.vert_align = VertAlign::Subscript,
        "Font" => {
            if let Some(face) = a.get("Face").filter(|f| !f.trim().is_empty()) {
                font.family = Some(FontFamily::named(face));
            }
            if let Some(size) = number(a, "Size").filter(|s: &f32| s.is_finite()) {
                font.size = Some(FontSize::from_points(size));
            }
            if let Some(color) = a.get("Color").and_then(|c| hex_color(c)) {
                font.color = not_black(color);
            }
        }
        _ => {}
    }
}
