//! HTML as spreadsheets and browsers put it on the clipboard: enough of
//! it to find the tables, what is in their cells and how that looks.
//! Excel's says the rest in style properties of its own (`mso-…`).

use std::collections::HashMap;
use std::rc::Rc;

use axcel_core::{
    BorderStyle, Borders, CellInput, CellRange, CellRef, CellStyle, CellValue, Color, FontFamily,
    FontSize, HAlign, Hyperlink, MAX_COLS, MAX_ROWS, NumberFormat, RichText, Rotation, RunFont,
    Script, Side, TextRun, Underline, VAlign, VertAlign,
};

use super::{Builder, Pasted, as_text, hex_color, line, not_black, outside_link};

/// How deep elements are followed; those further in count as their
/// parent's text.
const MAX_DEPTH: usize = 400;

/// Reads the tables in `html`, one under the other, with the text between
/// them. `None` when it has no table: text with a look is not cells.
pub fn from_html(html: &str) -> Option<Pasted> {
    let mut reader = HtmlReader {
        out: Builder::new(CellRef::new(0, 0)),
        excel: html.contains("urn:schemas-microsoft-com:office:excel")
            || html.contains("Excel.Sheet"),
        rules: HashMap::new(),
        stack: vec![Element::default()],
        tables: 0,
        any_table: false,
        row: 0,
        col: 0,
        next_col: 0,
        in_row: false,
        taken: HashMap::new(),
        bottom: 0,
        cell: None,
    };
    reader.read(html);
    reader.end_cell();
    reader.any_table.then(|| reader.out.finish())?
}

/// How text looks, and what an element hands down to those in it.
#[derive(Clone, Default, PartialEq)]
struct Text {
    family: Option<Rc<str>>,
    size: Option<f32>,
    bold: bool,
    italic: bool,
    underline: Underline,
    strike: bool,
    color: Option<Color>,
    script: Script,
}

#[derive(Clone, Default)]
struct Look {
    text: Text,
    fill: Option<Color>,
    h_align: Option<HAlign>,
    v_align: Option<VAlign>,
    wrap: bool,
    /// Spaces and line breaks are kept as they are written.
    spaces: bool,
    hidden: bool,
    // What follows is the element's own.
    borders: Borders,
    format: Option<Rc<str>>,
    indent: u8,
    rotation: Rotation,
}

#[derive(Clone, Default)]
struct Element {
    tag: String,
    look: Look,
    /// The cell this one began, or else it is text in one.
    cell: bool,
}

/// The cell being read.
struct Cell {
    row: u32,
    col: u32,
    down: u32,
    across: u32,
    merge: bool,
    look: Look,
    runs: Vec<(String, Text)>,
    link: Option<Hyperlink>,
    /// `x:num`, the number in full, and `x:str`, which says it is text.
    number: Option<f64>,
    is_text: bool,
}

type Declarations = Vec<(String, String)>;

struct HtmlReader {
    out: Builder,
    excel: bool,
    /// The style sheet, by `tag`, `.class` and `tag.class`.
    rules: HashMap<String, Declarations>,
    stack: Vec<Element>,
    tables: usize,
    any_table: bool,
    row: u32,
    col: u32,
    /// Where the next cell of the row goes, if nothing is there.
    next_col: u32,
    in_row: bool,
    /// By column, the first row free of cells that reach down from above.
    taken: HashMap<u32, u32>,
    /// The first row below everything so far.
    bottom: u32,
    cell: Option<Cell>,
}

impl HtmlReader {
    fn read(&mut self, html: &str) {
        let mut rest = html;
        while let Some(i) = rest.find('<') {
            self.text(&rest[..i]);
            rest = &rest[i..];
            if let Some(comment) = rest.strip_prefix("<!--") {
                rest = after(comment, "-->");
            } else if rest.starts_with("<!") || rest.starts_with("<?") {
                rest = after(rest, ">");
            } else if let Some(end) = rest.strip_prefix("</") {
                let name = end.split('>').next().unwrap_or("").trim();
                self.close(&name.to_ascii_lowercase());
                rest = after(end, ">");
            } else if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
                let (tag, attrs, left) = open_tag(&rest[1..]);
                rest = left;
                if ["style", "script", "title", "xml", "noscript", "template"]
                    .contains(&tag.as_str())
                {
                    let end = end_of(rest, &tag);
                    if tag == "style" {
                        self.style_sheet(&rest[..end]);
                    }
                    rest = after(&rest[end..], ">");
                    continue;
                }
                self.open(tag, &attrs);
            } else {
                self.text("<");
                rest = &rest[1..];
            }
            if self.out.is_full() {
                return;
            }
        }
        self.text(rest);
    }

    fn look(&self) -> &Look {
        &self.stack.last().expect("the root stays").look
    }

    /// The look of an element in the one that is open.
    fn look_of(&self, tag: &str, attrs: &Attrs) -> Look {
        let mut look = Look {
            borders: Borders::default(),
            format: None,
            indent: 0,
            rotation: Rotation::None,
            ..self.look().clone()
        };
        let cell = matches!(tag, "td" | "th");
        let text = &mut look.text;
        match tag {
            "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => text.bold = true,
            "i" | "em" | "cite" => text.italic = true,
            "u" | "ins" => text.underline = Underline::Single,
            "s" | "strike" | "del" => text.strike = true,
            "sup" => text.script = Script::Superscript,
            "sub" => text.script = Script::Subscript,
            "pre" => look.spaces = true,
            "table" => look.h_align = None,
            "th" => {
                text.bold = true;
                look.h_align = Some(HAlign::Center);
            }
            "a" if attrs.get("href").is_some_and(|h| outside_link(h).is_some()) => {
                text.underline = Underline::Single;
                text.color = Some(Color::rgb(0x0563C1));
            }
            _ => {}
        }
        // What HTML says without a style.
        if tag == "font" {
            if let Some(color) = attrs.get("color").and_then(|c| color(c)) {
                look.text.color = color;
            }
            if let Some(face) = attrs.get("face") {
                look.text.family = family(face);
            }
            if let Some(size) = attrs
                .get("size")
                .and_then(|s| s.trim().parse::<usize>().ok())
            {
                look.text.size = [7.5, 10., 12., 13.5, 18., 24., 36.]
                    .get(size.wrapping_sub(1))
                    .copied();
            }
        }
        if let Some(fill) = attrs.get("bgcolor").and_then(|c| color(c)) {
            look.fill = fill;
        }
        // Excel gives numbers one that says no more than that they are.
        if (cell && !self.excel) || tag == "tr" {
            if let Some(align) = attrs.get("align").and_then(|a| h_align(a)) {
                look.h_align = Some(align);
            }
            if let Some(align) = attrs.get("valign").and_then(|a| v_align(a)) {
                look.v_align = Some(align);
            }
        }
        let mut apply = |rule: &str| {
            for (name, value) in self.rules.get(rule).into_iter().flatten() {
                self.set(&mut look, name, value, cell);
            }
        };
        if !self.rules.is_empty() {
            apply(tag);
            let classes = attrs.get("class").map_or("", |c| c.as_str());
            for class in classes.split_ascii_whitespace() {
                apply(&format!(".{class}"));
                apply(&format!("{tag}.{class}"));
            }
        }
        if let Some(style) = attrs.get("style") {
            for (name, value) in declarations(style) {
                self.set(&mut look, &name, &value, cell);
            }
        }
        look
    }

    /// Applies a style property. `cell` is whether the element is a cell.
    fn set(&self, look: &mut Look, name: &str, value: &str, cell: bool) {
        let lower = value.to_ascii_lowercase();
        let value_is = |v: &str| lower == v;
        let text = &mut look.text;
        match name {
            "font-family" => text.family = family(value),
            "font-size" => {
                if let Some(size) = points(&lower, text.size.unwrap_or(11.)) {
                    text.size = Some(size);
                }
            }
            "font-weight" => {
                text.bold = lower.starts_with("bold")
                    || lower.parse::<f32>().is_ok_and(|weight| weight >= 600.);
            }
            "font-style" => text.italic = lower.contains("italic") || lower.contains("oblique"),
            "color" => {
                if let Some(color) = color(value) {
                    text.color = color;
                }
            }
            "text-decoration" | "text-decoration-line" => {
                if value_is("none") {
                    (text.underline, text.strike) = (Underline::None, false);
                }
                if lower.contains("underline") {
                    text.underline = Underline::Single;
                }
                if lower.contains("line-through") {
                    text.strike = true;
                }
            }
            "text-underline-style" | "mso-text-underline" => {
                text.underline = match lower.as_str() {
                    "double" => Underline::Double,
                    "single-accounting" => Underline::SingleAccounting,
                    "double-accounting" => Underline::DoubleAccounting,
                    "none" => Underline::None,
                    _ => Underline::Single,
                };
            }
            "vertical-align" => match lower.as_str() {
                "super" => text.script = Script::Superscript,
                "sub" => text.script = Script::Subscript,
                "baseline" => text.script = Script::None,
                _ => look.v_align = v_align(&lower).or(look.v_align),
            },
            "text-align" => look.h_align = h_align(&lower),
            "background" | "background-color" => {
                // White is a fill where Excel says so; on a page it is
                // what the page is.
                let page = |c: &Color| self.excel || *c != Color::rgb(0xFFFFFF);
                let found = lower_words(value).find_map(|word| color(&word));
                if let Some(found) = found {
                    look.fill = found.or(self.excel.then_some(Color::BLACK)).filter(page);
                } else if lower.contains("transparent") || value_is("none") {
                    look.fill = None;
                }
            }
            "white-space" => {
                // A cell on a page wraps unless told not to, which says
                // nothing; in Excel's own HTML it is Wrap Text.
                look.wrap = self.excel && value_is("normal");
                look.spaces = lower.starts_with("pre") || value_is("break-spaces");
            }
            "mso-spacerun" => look.spaces = value_is("yes"),
            "display" => look.hidden |= value_is("none"),
            "mso-number-format" if cell => look.format = Some(number_format(value).into()),
            "mso-char-indent-count" => {
                look.indent = lower.parse::<f32>().unwrap_or(0.).clamp(0., 250.) as u8;
            }
            "mso-rotate" => {
                let degrees = lower.parse::<f32>().unwrap_or(0.) as i16;
                look.rotation = match degrees {
                    0 => Rotation::None,
                    -90..=90 => Rotation::Degrees(degrees),
                    _ => look.rotation,
                };
            }
            "layout-flow" if value_is("vertical") => look.rotation = Rotation::Stacked,
            _ if cell && name.starts_with("border") => borders(&mut look.borders, name, value),
            _ => {}
        }
    }

    fn style_sheet(&mut self, css: &str) {
        let mut rest = css;
        while let Some(i) = rest.find('{') {
            let head = rest[..i].trim();
            let head = head.trim_start_matches("<!--").trim();
            // `@page` and its like style no element. One with rules in it
            // ends at the end of the last.
            if head.starts_with('@') {
                let mut depth = 0;
                let end = rest.char_indices().find(|(_, c)| {
                    depth += i32::from(*c == '{') - i32::from(*c == '}');
                    *c == '}' && depth <= 0
                });
                rest = end.map_or("", |(i, _)| &rest[i + 1..]);
                continue;
            }
            let body = &rest[i + 1..];
            let end = body.find('}').unwrap_or(body.len());
            let found = declarations(&body[..end]);
            for selector in head.split(',') {
                let selector = selector.trim();
                let simple = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
                if selector.is_empty() || !selector.chars().all(simple) {
                    continue;
                }
                let key = match selector.split_once('.') {
                    Some((tag, class)) => format!("{}.{class}", tag.to_ascii_lowercase()),
                    None => selector.to_ascii_lowercase(),
                };
                self.rules.entry(key).or_default().extend(found.clone());
            }
            rest = body.get(end + 1..).unwrap_or("");
        }
    }

    fn open(&mut self, tag: String, attrs: &Attrs) {
        match tag.as_str() {
            "br" => {
                if self.cell.is_some() {
                    self.push("\n", true);
                } else {
                    self.end_line();
                }
                return;
            }
            "col" => {
                self.column(attrs);
                return;
            }
            "img" | "hr" | "input" | "meta" | "link" | "base" | "wbr" | "area" | "embed"
            | "source" => return,
            _ => {}
        }
        // An end left out, as HTML lets it be.
        if self.tables == 1 {
            match tag.as_str() {
                "td" | "th" => self.close_open(&["td", "th"]),
                "tr" | "tbody" | "thead" | "tfoot" => self.close_open(&["tr"]),
                _ => {}
            }
        }
        if self.stack.len() >= MAX_DEPTH {
            return;
        }
        let look = self.look_of(&tag, attrs);
        let mut begins_cell = false;
        match tag.as_str() {
            "table" => {
                self.tables += 1;
                if self.tables == 1 {
                    self.end_line();
                    self.any_table = true;
                    self.row = self.bottom;
                    self.taken.clear();
                    self.in_row = false;
                }
            }
            "tr" if self.tables == 1 => {
                self.next_col = 0;
                self.in_row = true;
            }
            "td" | "th" if self.tables == 1 && !look.hidden => {
                begins_cell = self.begin_cell(&look, attrs);
            }
            _ => {}
        }
        if self.tables > 1 || !begins_cell {
            if is_block(&tag) {
                self.break_line();
            }
            if tag == "a"
                && let Some(cell) = &mut self.cell
                && cell.link.is_none()
            {
                cell.link = attrs.get("href").and_then(|href| {
                    let mut link = outside_link(href)?;
                    link.tooltip = attrs.get("title").filter(|t| !t.is_empty()).cloned();
                    Some(link)
                });
            }
        }
        self.stack.push(Element {
            tag,
            look,
            cell: begins_cell,
        });
    }

    /// Ends the innermost of `tags` in this table, and all in it.
    fn close_open(&mut self, tags: &[&str]) {
        let found = self
            .stack
            .iter()
            .rev()
            .take_while(|e| e.tag != "table")
            .find(|e| tags.contains(&e.tag.as_str()))
            .map(|e| e.tag.clone());
        if let Some(tag) = found {
            self.close(&tag);
        }
    }

    fn close(&mut self, tag: &str) {
        // An end of something in a cell or a table is not one outside it.
        let inner = !matches!(
            tag,
            "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" | "table"
        );
        let mut found = None;
        for (i, element) in self.stack.iter().enumerate().skip(1).rev() {
            if element.tag == tag {
                found = Some(i);
                break;
            }
            if element.tag == "table" || (inner && element.cell) {
                break;
            }
        }
        let Some(i) = found else {
            return;
        };
        while self.stack.len() > i {
            let element = self.stack.pop().expect("there are more");
            if element.cell {
                self.end_cell();
            }
            match element.tag.as_str() {
                "table" => {
                    self.tables = self.tables.saturating_sub(1);
                    if self.tables == 0 {
                        let reach = self.taken.values().copied().max().unwrap_or(0);
                        self.bottom = self.row.max(reach).max(self.bottom);
                    }
                }
                "tr" if self.tables == 1 && self.in_row => {
                    self.in_row = false;
                    if !element.look.hidden && self.row < MAX_ROWS {
                        self.out.reach(self.row, 0);
                        self.row += 1;
                    }
                }
                tag if self.tables == 0 && is_block(tag) => self.end_line(),
                tag if is_block(tag) => self.break_line(),
                _ => {}
            }
        }
    }

    fn column(&mut self, attrs: &Attrs) {
        if self.tables != 1 || self.bottom > 0 {
            return;
        }
        let css = attrs.get("style").map(|s| declarations(s));
        let css = css.iter().flatten().find(|(name, _)| name == "width");
        let width = css
            .and_then(|(_, w)| points(&w.to_ascii_lowercase(), 0.))
            .map(|points| points / 0.75)
            .or_else(|| attrs.get("width")?.trim().parse().ok())
            .filter(|px: &f32| px.is_finite() && *px >= 0.);
        for _ in 0..span(attrs, "span").min(MAX_COLS) {
            if self.col >= MAX_COLS {
                return;
            }
            if let Some(px) = width {
                self.out.widths.insert(self.col, px);
            }
            self.col += 1;
        }
    }

    fn begin_cell(&mut self, look: &Look, attrs: &Attrs) -> bool {
        self.end_cell();
        let row = self.row;
        let free = |col: &u32| self.taken.get(col).is_none_or(|until| *until <= row);
        let Some(col) = (self.next_col..MAX_COLS).find(free) else {
            return false;
        };
        if row >= MAX_ROWS {
            return false;
        }
        let across = span(attrs, "colspan").min(MAX_COLS - col);
        let down = span(attrs, "rowspan").min(MAX_ROWS - row);
        self.next_col = col + across;
        if down > 1 {
            for c in col..col + across {
                self.taken.insert(c, row + down);
            }
        }
        let has = |name: &str| attrs.contains_key(name);
        let number = attrs.get("x:num").and_then(|n| n.trim().parse().ok());
        // Excel spans text over the empty cells it runs over.
        let ignored = |s: &String| s.contains("mso-ignore:");
        self.cell = Some(Cell {
            row,
            col,
            down,
            across,
            merge: !attrs.get("style").is_some_and(ignored),
            look: look.clone(),
            runs: Vec::new(),
            link: None,
            number: number.filter(|n: &f64| n.is_finite()),
            is_text: has("x:str"),
        });
        true
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() || self.look().hidden || (self.tables > 0 && self.cell.is_none()) {
            return;
        }
        if self.cell.is_none() {
            if text.trim().is_empty() {
                return;
            }
            // Text outside a table is a line of its own.
            self.cell = Some(Cell {
                row: self.bottom,
                col: 0,
                down: 1,
                across: 1,
                merge: false,
                look: Look {
                    fill: None,
                    borders: Borders::default(),
                    ..self.look().clone()
                },
                runs: Vec::new(),
                link: None,
                number: None,
                is_text: false,
            });
        }
        let spaces = self.look().spaces;
        self.push(&unescaped(text), spaces);
    }

    /// Adds text to the cell; unless `spaces` are kept, any run of them is
    /// one, and none starts a line.
    fn push(&mut self, text: &str, spaces: bool) {
        let look = self.look().text.clone();
        let Some(cell) = &mut self.cell else { return };
        let mut last = cell.runs.last().and_then(|(t, _)| t.chars().next_back());
        let mut add = String::with_capacity(text.len());
        for c in text.chars() {
            let blank = matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c');
            if blank && !spaces {
                if last.is_none_or(|l| l == ' ' || l == '\n') {
                    continue;
                }
                add.push(' ');
            } else if c != '\r' {
                add.push(c);
            }
            last = add.chars().next_back().or(last);
        }
        if add.is_empty() {
            return;
        }
        match cell.runs.last_mut() {
            Some((text, l)) if *l == look => text.push_str(&add),
            _ => cell.runs.push((add, look)),
        }
    }

    /// Starts a new line in the cell, unless one was just started.
    fn break_line(&mut self) {
        let last = |c: &Cell| c.runs.last().and_then(|(t, _)| t.chars().next_back());
        if self.cell.as_ref().and_then(last).is_some_and(|c| c != '\n') {
            self.push("\n", true);
        }
    }

    /// Ends a line of text outside the tables.
    fn end_line(&mut self) {
        if self.tables == 0 && self.cell.is_some() {
            self.end_cell();
        }
    }

    fn end_cell(&mut self) {
        let Some(mut cell) = self.cell.take() else {
            return;
        };
        if self.tables == 0 && self.bottom == cell.row {
            self.bottom += 1;
        }
        // The space or line that ends it was the markup's.
        while let Some((text, _)) = cell.runs.last_mut() {
            let kept = text.trim_end_matches(['\n', ' ']).len();
            text.truncate(kept);
            if !text.is_empty() {
                break;
            }
            cell.runs.pop();
        }
        for (text, _) in &mut cell.runs {
            if text.contains('\u{a0}') {
                *text = text.replace('\u{a0}', " ");
            }
        }
        let text: String = cell.runs.iter().map(|(t, _)| t.as_str()).collect();
        // One look for all of the text is the cell's.
        let mut looks = cell.runs.iter().filter(|(t, _)| !t.trim().is_empty());
        let first = looks.next().map(|(_, look)| look.clone());
        let same = looks.all(|(_, look)| Some(look) == first.as_ref());
        if let Some(first) = first.filter(|_| same) {
            cell.look.text = first;
        }
        let mut format = cell.look.format.as_deref().map(NumberFormat::new);
        let input = if let Some(n) = cell.number {
            Some((
                CellInput::Number {
                    value: n,
                    format: None,
                },
                true,
            ))
        } else if text.trim().is_empty() {
            None
        } else if cell.is_text || format.as_ref().is_some_and(|f| f.code() == "@") {
            Some((as_text(&text), false))
        } else {
            Some(self.typed(&text, &mut format))
        };
        let style = self.cell_style(&cell.look, text.contains('\n'));
        let look = self.out.look(style, format);
        let (row, col) = (cell.row, cell.col);
        if !cell.merge {
            for c in col + 1..col + cell.across {
                self.out.place(row, c, 1, 1, look, false);
            }
            (cell.across, cell.down) = (1, 1);
        }
        if !self.out.place(row, col, cell.down, cell.across, look, true) {
            return;
        }
        let Some((input, is_number)) = input else {
            return;
        };
        let at = CellRef::new(row, col);
        if let Some(link) = cell.link {
            self.out.links.push((CellRange::single(at), link));
        }
        if !is_number && !same {
            let runs = cell.runs.into_iter().map(|(text, look)| TextRun {
                text,
                font: (look != cell.look.text).then(|| self.run_font(&look)),
            });
            self.out.rich.push((
                at,
                RichText {
                    runs: runs.collect(),
                    ..RichText::default()
                },
            ));
        }
        self.out.put(row, col, input.clone(), input);
    }

    /// What typing `text` as it is shown enters, and whether that is
    /// something other than text. The format it implies is the cell's if
    /// it has none.
    fn typed(&self, text: &str, format: &mut Option<NumberFormat>) -> (CellInput, bool) {
        let trimmed = text.trim();
        // An accounting format shows zero as a dash.
        let sign = |c: char| c.is_whitespace() || "$€£¥-".contains(c);
        if format.as_ref().is_some_and(|f| f.code().contains("\"-\""))
            && trimmed.ends_with('-')
            && trimmed.chars().all(sign)
        {
            return (CellInput::Typed("0".to_owned()), true);
        }
        match CellValue::parse_input_with_format(trimmed) {
            Some((CellValue::Text(_), _)) | None => {
                // Text that asks for a formula is one, as when it is
                // pasted as text.
                (CellInput::Typed(text.to_owned()), trimmed.starts_with('='))
            }
            Some((_, implied)) => {
                if format.is_none() {
                    *format = implied;
                }
                (CellInput::Typed(trimmed.to_owned()), true)
            }
        }
    }

    /// The family and size, unless they are those Excel's book has for
    /// every cell, which here are those of the book it is pasted in.
    fn font(&self, text: &Text) -> (Option<FontFamily>, Option<FontSize>) {
        let base = |name: &str| {
            let rules = self.rules.get("td").filter(|_| self.excel);
            let rule = rules?.iter().find(|(n, _)| n == name)?;
            Some(rule.1.as_str())
        };
        let same_family = base("font-family").is_some_and(|f| family(f) == text.family);
        let same_size = base("font-size").is_some_and(|s| points(s, 11.) == text.size);
        (
            text.family
                .as_deref()
                .filter(|_| !same_family)
                .map(FontFamily::named),
            text.size.filter(|_| !same_size).map(FontSize::from_points),
        )
    }

    fn cell_style(&self, look: &Look, lines: bool) -> CellStyle {
        let (font_family, font_size) = self.font(&look.text);
        CellStyle {
            font_family,
            font_size,
            bold: look.text.bold,
            italic: look.text.italic,
            underline: look.text.underline,
            strikethrough: look.text.strike,
            font_color: look.text.color,
            script: look.text.script,
            fill: look.fill,
            h_align: look.h_align.unwrap_or_default(),
            v_align: look.v_align.unwrap_or_default(),
            wrap: look.wrap || lines,
            indent: look.indent,
            rotation: look.rotation,
            borders: look.borders,
            ..CellStyle::default()
        }
    }

    fn run_font(&self, text: &Text) -> RunFont {
        let (family, size) = self.font(text);
        RunFont {
            family,
            size,
            bold: text.bold,
            italic: text.italic,
            underline: text.underline,
            strikethrough: text.strike,
            color: text.color,
            vert_align: match text.script {
                Script::None => VertAlign::Baseline,
                Script::Superscript => VertAlign::Superscript,
                Script::Subscript => VertAlign::Subscript,
            },
            ..RunFont::default()
        }
    }
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "li"
            | "ul"
            | "ol"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "tr"
            | "table"
            | "pre"
            | "blockquote"
            | "section"
            | "article"
            | "dt"
            | "dd"
            | "td"
            | "th"
            | "caption"
    )
}

fn span(attrs: &Attrs, name: &str) -> u32 {
    let n = attrs.get(name).and_then(|n| n.trim().parse().ok());
    n.unwrap_or(1u32).max(1)
}

/// What follows the first `end` in `text`: nothing when there is none.
fn after<'a>(text: &'a str, end: &str) -> &'a str {
    text.find(end).map_or("", |i| &text[i + end.len()..])
}

/// Where `</tag` is in `text`, whatever its case, or its end.
fn end_of(text: &str, tag: &str) -> usize {
    let mut from = 0;
    while let Some(i) = text[from..].find("</") {
        let at = from + i;
        let name = text.as_bytes().get(at + 2..at + 2 + tag.len());
        if name.is_some_and(|n| n.eq_ignore_ascii_case(tag.as_bytes())) {
            return at;
        }
        from = at + 2;
    }
    text.len()
}

type Attrs = HashMap<String, String>;

/// A start tag's name and attributes, from after its `<`, and what
/// follows it.
fn open_tag(text: &str) -> (String, Attrs, &str) {
    let name_end = |c: char| c.is_ascii_whitespace() || c == '>' || c == '/';
    let i = text.find(name_end).unwrap_or(text.len());
    let (name, mut rest) = text.split_at(i);
    let mut attrs = HashMap::new();
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            break;
        }
        if let Some(left) = rest.strip_prefix('>') {
            rest = left;
            break;
        }
        let end = |c: char| c.is_ascii_whitespace() || c == '>' || c == '=' || c == '/';
        // A stray `=` is taken as a name, so that there is an end.
        let i = rest[1..].find(end).map_or(rest.len(), |i| i + 1);
        let i = if rest.is_char_boundary(i) {
            i
        } else {
            rest.len()
        };
        let (key, left) = rest.split_at(i);
        rest = left.trim_start();
        let mut value = "";
        if let Some(left) = rest.strip_prefix('=') {
            let left = left.trim_start();
            (value, rest) = match left.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    let inner = &left[1..];
                    let end = inner.find(quote).unwrap_or(inner.len());
                    (&inner[..end], inner.get(end + 1..).unwrap_or(""))
                }
                _ => {
                    let end = |c: char| c.is_ascii_whitespace() || c == '>';
                    left.split_at(left.find(end).unwrap_or(left.len()))
                }
            };
        }
        attrs
            .entry(key.to_ascii_lowercase())
            .or_insert_with(|| unescaped(value));
    }
    (name.to_ascii_lowercase(), attrs, rest)
}

/// Text with its character references read.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let name = rest[1..]
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '#')
            .next()
            .unwrap_or("");
        let found = match name.strip_prefix('#') {
            Some(n) => match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => n.parse().ok(),
            }
            .and_then(char::from_u32)
            .filter(|c| *c != '\0'),
            None => entity(name),
        };
        let Some(c) = found else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        out.push(c);
        rest = &rest[1 + name.len()..];
        rest = rest.strip_prefix(';').unwrap_or(rest);
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "nbsp" => '\u{a0}',
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "plusmn" => '±',
        "times" => '×',
        "divide" => '÷',
        "micro" => 'µ',
        "middot" => '·',
        "bull" => '•',
        "hellip" => '…',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "sect" => '§',
        "para" => '¶',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "sup2" => '²',
        "sup3" => '³',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        "larr" => '←',
        "rarr" => '→',
        "ensp" | "emsp" | "thinsp" => ' ',
        "shy" => '\u{ad}',
        _ => return None,
    })
}

/// `name:value` pairs, split at the semicolons outside quotes. Names are
/// in lower case.
fn declarations(css: &str) -> Declarations {
    let mut out = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let split = css.split(move |c: char| {
        if std::mem::take(&mut escaped) {
            return false;
        }
        match (quote, c) {
            (_, '\\') => escaped = true,
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            (None, ';') => return true,
            _ => {}
        }
        false
    });
    for part in split {
        let Some((name, value)) = part.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim_end();
        out.push((name.trim().to_ascii_lowercase(), value.to_owned()));
    }
    out
}

/// The first of a list of families; `None` for the page's own.
fn family(list: &str) -> Option<Rc<str>> {
    let name = list.split(',').next()?.trim().trim_matches(['"', '\'']);
    let generic = [
        "inherit",
        "initial",
        "serif",
        "sans-serif",
        "monospace",
        "system-ui",
        "cursive",
        "fantasy",
    ];
    let named = !name.is_empty() && name.len() < 64 && !name.starts_with('-');
    (named && !generic.contains(&name)).then(|| name.into())
}

/// A length in points; `whole` is what a part of (`em`, `%`) is of.
fn points(length: &str, whole: f32) -> Option<f32> {
    let length = length.trim();
    let digits = length
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .unwrap_or(length.len());
    let n: f32 = length[..digits].parse().ok()?;
    let points = match length[digits..].trim() {
        "pt" => n,
        "px" => n * 0.75,
        "in" => n * 72.,
        "cm" => n * 72. / 2.54,
        "mm" => n * 72. / 25.4,
        "em" => n * whole,
        "rem" => n * 12.,
        "%" => n / 100. * whole,
        "" if n == 0. => 0.,
        _ => return None,
    };
    points.is_finite().then_some(points)
}

fn h_align(value: &str) -> Option<HAlign> {
    Some(match value.trim().to_ascii_lowercase().as_str() {
        "left" => HAlign::Left,
        "center" | "middle" | "-webkit-center" => HAlign::Center,
        "right" => HAlign::Right,
        "end" => HAlign::Right,
        "justify" => HAlign::Justify,
        "center-across" => HAlign::CenterAcross,
        "fill" => HAlign::Fill,
        _ => return None,
    })
}

fn v_align(value: &str) -> Option<VAlign> {
    Some(match value.trim().to_ascii_lowercase().as_str() {
        "top" | "text-top" => VAlign::Top,
        "middle" | "center" | "justify" => VAlign::Center,
        "bottom" | "text-bottom" => VAlign::Bottom,
        _ => return None,
    })
}

/// The words of a value in lower case, with what is in brackets kept in
/// one.
fn lower_words(value: &str) -> impl Iterator<Item = String> {
    let mut depth = 0;
    let lower = value.to_ascii_lowercase();
    let words: Vec<String> = lower
        .split(move |c: char| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth <= 0 && c.is_ascii_whitespace()
        })
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    words.into_iter()
}

/// A colour: `Some(None)` for black and the window's text, which follow
/// the theme; `None` for what is no colour or shows nothing.
fn color(value: &str) -> Option<Option<Color>> {
    let value = value.trim().to_ascii_lowercase();
    if value.starts_with('#') {
        return hex_color(&value).map(not_black);
    }
    if let Some(parts) = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))
    {
        let mut parts = parts
            .trim_end_matches(')')
            .split([',', ' ', '/'])
            .filter(|p| !p.is_empty());
        let mut next = || parts.next()?.trim_end_matches('%').parse::<f32>().ok();
        let (r, g, b) = (next()?, next()?, next()?);
        if next() == Some(0.) {
            return None;
        }
        let byte = |n: f32| n.clamp(0., 255.) as u32;
        return Some(not_black(Color::rgb(
            byte(r) << 16 | byte(g) << 8 | byte(b),
        )));
    }
    let rgb = match value.as_str() {
        "windowtext" | "black" => return Some(None),
        "white" | "window" => 0xFFFFFF,
        "red" => 0xFF0000,
        "lime" => 0x00FF00,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "aqua" | "cyan" => 0x00FFFF,
        "fuchsia" | "magenta" => 0xFF00FF,
        "maroon" => 0x800000,
        "green" => 0x008000,
        "navy" => 0x000080,
        "olive" => 0x808000,
        "purple" => 0x800080,
        "teal" => 0x008080,
        "silver" => 0xC0C0C0,
        "gray" | "grey" => 0x808080,
        "orange" => 0xFFA500,
        "pink" => 0xFFC0CB,
        "brown" => 0xA52A2A,
        "gold" => 0xFFD700,
        "lightgray" | "lightgrey" => 0xD3D3D3,
        "darkgray" | "darkgrey" => 0xA9A9A9,
        "whitesmoke" => 0xF5F5F5,
        "lightblue" => 0xADD8E6,
        "lightgreen" => 0x90EE90,
        "lightyellow" => 0xFFFFE0,
        "darkblue" => 0x00008B,
        "darkgreen" => 0x006400,
        "darkred" => 0x8B0000,
        _ => return None,
    };
    Some(Some(Color::rgb(rgb)))
}

/// Applies `border`, `border-left`, `border-left-style` and their like.
fn borders(borders: &mut Borders, name: &str, value: &str) {
    let name = name.strip_prefix("border").unwrap_or(name);
    let (side, part) = match name.trim_start_matches('-').split_once('-') {
        Some((side, part)) => (side, part),
        None => (name.trim_start_matches('-'), ""),
    };
    let (sides, part): (&[Side], &str) = match side {
        "left" => (&[Side::Left], part),
        "right" => (&[Side::Right], part),
        "top" => (&[Side::Top], part),
        "bottom" => (&[Side::Bottom], part),
        "" => (&[Side::Top, Side::Right, Side::Bottom, Side::Left], ""),
        "width" | "style" | "color" => (&[Side::Top, Side::Right, Side::Bottom, Side::Left], side),
        _ => return,
    };
    let words: Vec<String> = lower_words(value).collect();
    match part {
        "" => {
            let border = border(&words);
            for side in sides {
                borders.set(*side, border);
            }
        }
        // One word for each side, or for two or all four. Without a style
        // before it there is no line to change.
        "width" | "style" | "color" if !words.is_empty() => {
            for (i, side) in sides.iter().enumerate() {
                let word = words.get(i).or(words.get(i % 2)).unwrap_or(&words[0]);
                let was = borders.get(*side);
                let new = match part {
                    "color" => was.map(|b| line(b.style, color(word).flatten())),
                    "style" if word == "none" || word == "hidden" => None,
                    "style" => border(&["1px".to_owned(), word.clone()])
                        .map(|b| line(b.style, was.and_then(|b| b.color))),
                    _ => match points(word, 0.) {
                        Some(0.) => None,
                        Some(_) => was.map(|b| {
                            let style = match b.style {
                                BorderStyle::Thin | BorderStyle::Medium | BorderStyle::Thick => {
                                    solid(word)
                                }
                                other => other,
                            };
                            line(style, b.color)
                        }),
                        None => was,
                    },
                };
                borders.set(*side, new);
            }
        }
        _ => {}
    }
}

/// The solid line of a width: Excel writes half a point, one and one and a
/// half for its three, and pages count pixels.
fn solid(width: &str) -> BorderStyle {
    let n = points(width, 0.).unwrap_or(match width {
        "medium" => 1.,
        "thick" => 2.,
        _ => 0.5,
    });
    let pixels = width.ends_with("px");
    match n {
        _ if pixels && n < 1.5 => BorderStyle::Thin,
        _ if pixels && n < 2.25 => BorderStyle::Medium,
        _ if pixels => BorderStyle::Thick,
        _ if n < 0.75 => BorderStyle::Thin,
        _ if n < 1.5 => BorderStyle::Medium,
        _ => BorderStyle::Thick,
    }
}

/// The line `width style color` says, in any order.
fn border(words: &[String]) -> Option<axcel_core::Border> {
    let width = words
        .iter()
        .find(|w| points(w, 0.).is_some() || matches!(w.as_str(), "thin" | "medium" | "thick"));
    if width.and_then(|w| points(w, 0.)) == Some(0.) {
        return None;
    }
    let width = width.map_or("medium", String::as_str);
    let heavy = solid(width) != BorderStyle::Thin;
    let style = words.iter().find_map(|w| {
        Some(match w.as_str() {
            "solid" | "inset" | "outset" | "groove" | "ridge" => solid(width),
            "double" => BorderStyle::Double,
            "hairline" => BorderStyle::Hair,
            "dotted" => BorderStyle::Dotted,
            "dashed" if heavy => BorderStyle::MediumDashed,
            "dashed" => BorderStyle::Dashed,
            "dot-dash" if heavy => BorderStyle::MediumDashDot,
            "dot-dash" => BorderStyle::DashDot,
            "dot-dot-dash" if heavy => BorderStyle::MediumDashDotDot,
            "dot-dot-dash" => BorderStyle::DashDotDot,
            "dot-dash-slanted" => BorderStyle::SlantDashDot,
            _ => return None,
        })
    })?;
    Some(line(style, words.iter().find_map(|w| color(w)).flatten()))
}

/// The format code in an `mso-number-format`: a name, or a code in quotes
/// with a backslash before what CSS would take for its own and `"` as
/// `\0022`.
fn number_format(value: &str) -> String {
    let value = value.trim();
    let quoted = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
    let value = quoted.unwrap_or(value);
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        // Always four digits, whatever follows them.
        let hex = rest
            .get(..4)
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
        if let Some(c) = hex
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .and_then(char::from_u32)
        {
            out.push(c);
            rest = &rest[4..];
        } else if let Some(c) = rest.chars().next() {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out.push_str(rest);
    super::xml::code(&out).to_owned()
}
