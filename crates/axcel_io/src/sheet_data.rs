//! The rows of a sheet, kept apart from its package while a file is
//! written.
//!
//! What the writer cannot say itself (links, tables, views, protection and
//! more) is put in by passes over the finished package, each of which reads
//! and rewrites every sheet. The rows are nearly all of a large sheet and
//! none of those passes looks at them, so they are lifted out first, a
//! marker standing in their place, and put back once at the end. Putting
//! them back is also the one time they are compressed, over all cores.

use std::io::{Cursor, Read, Write};

use flate2::{Compress, Compression, Crc, FlushCompress, Status};
use zip::write::SimpleFileOptions;

use axcel_core::threads::in_parts;

use crate::Error;

/// The entry with the text cells share.
const TEXTS: &str = "xl/sharedStrings.xml";

const OPEN: &str = "<sheetData>";
const CLOSE: &str = "</sheetData>";
const MARK: &str = "<!--axcel-rows:";
const MARK_END: &str = "-->";
/// How much each core compresses at a time. Each piece starts with an
/// empty window, which costs well under one percent at this size.
const PIECE: usize = 1 << 20;

/// The rows lifted out of a package, by the number in their marker.
#[derive(Default)]
pub(crate) struct Rows {
    sheets: Vec<Vec<Piece>>,
    /// Items to be added to the text the cells share, and how many there
    /// are and how many cells hold them.
    texts: String,
    texts_len: usize,
    text_cells: usize,
}

/// Rows of a sheet: as they are, or compressed already.
pub(crate) enum Piece {
    Plain(String),
    Packed { data: Vec<u8>, crc: Crc, len: usize },
}

impl Piece {
    pub fn new(rows: String, packed: bool) -> Self {
        if !packed {
            return Self::Plain(rows);
        }
        let (data, crc) = deflate_piece(rows.as_bytes(), false).expect("compressing in memory");
        Self::Packed {
            data,
            crc,
            len: rows.len(),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Plain(rows) => rows.len(),
            Self::Packed { len, .. } => *len,
        }
    }
}

/// A sheet in parts: up to its rows, the rows, and after them.
pub(crate) struct Lifted {
    pub head: String,
    pub rows: Vec<Piece>,
    pub tail: String,
}

impl Lifted {
    /// A sheet whose rows are left where they are in `xml`, or lifted when
    /// they can be found.
    pub fn whole(mut xml: String) -> Self {
        let Some((start, end)) = span(&xml) else {
            return Self {
                head: xml,
                rows: Vec::new(),
                tail: String::new(),
            };
        };
        let (head, tail) = (xml[..start].to_owned(), xml[end..].to_owned());
        // The rows keep the buffer they are in, rather than a copy.
        xml.truncate(end);
        xml.drain(..start);
        Self {
            head,
            rows: vec![Piece::Plain(xml)],
            tail,
        }
    }

    /// The whole sheet, when none of its rows are compressed yet.
    pub fn joined(self) -> String {
        let mut out = self.head;
        for piece in &self.rows {
            match piece {
                Piece::Plain(rows) => out.push_str(rows),
                Piece::Packed { .. } => unreachable!("only asked of plain rows"),
            }
        }
        out + &self.tail
    }
}

impl Rows {
    /// Has `items` (`len` of them, held by `cells` cells) added to the text
    /// the cells share.
    pub fn add_texts(&mut self, items: String, len: usize, cells: usize) {
        self.texts = items;
        self.texts_len = len;
        self.text_cells = cells;
    }

    /// The part holding the text the cells share, with the items added.
    fn with_texts(&self, xml: &str) -> String {
        let mut head_end = xml.find("<sst").unwrap_or(0);
        head_end += xml[head_end..].find('>').map_or(0, |i| i + 1);
        let mut head = xml[..head_end].to_owned();
        for (name, more) in [("count", self.text_cells), ("uniqueCount", self.texts_len)] {
            let tag = format!(" {name}=\"");
            if let Some(start) = head.find(&tag).map(|i| i + tag.len())
                && let Some(len) = head[start..].find('"')
                && let Ok(n) = head[start..start + len].parse::<usize>()
            {
                head.replace_range(start..start + len, &(n + more).to_string());
            }
        }
        let end = xml.rfind("</sst>").unwrap_or(xml.len());
        [&head, &xml[head_end..end], &self.texts, &xml[end..]].concat()
    }
}

fn zip_error(e: zip::result::ZipError) -> Error {
    Error::Xlsx(e.to_string())
}

/// Where the rows of a sheet's XML are, between the `sheetData` tags.
fn span(xml: &str) -> Option<(usize, usize)> {
    let start = xml.find(OPEN)? + OPEN.len();
    let end = xml.rfind(CLOSE)?;
    (start <= end).then_some((start, end))
}

/// A sheet's XML without its rows. Left as it is when they are not between
/// plain `sheetData` tags, as some other programs write them.
pub(crate) fn without_rows(mut xml: String) -> String {
    if let Some((start, end)) = span(&xml) {
        xml.replace_range(start..end, "");
    }
    xml
}

/// The XML of each worksheet of a package, by its entry's name.
pub(crate) fn sheets(bytes: &[u8]) -> Result<Vec<(String, String)>, Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(zip_error)?;
        let name = entry.name().map_err(zip_error)?.into_owned();
        if name.starts_with("xl/worksheets/sheet") {
            let mut xml = String::with_capacity(entry.size() as usize);
            entry.read_to_string(&mut xml)?;
            out.push((name, xml));
        }
    }
    Ok(out)
}

/// How many items the text the cells share has in a package.
pub(crate) fn texts_in(bytes: &[u8]) -> Result<usize, Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let Ok(mut entry) = zip.by_name(TEXTS) else {
        return Ok(0);
    };
    let mut xml = String::new();
    entry.read_to_string(&mut xml)?;
    Ok(xml.matches("<si>").count())
}

/// The package with `sheets` in place of its worksheets, their rows taken
/// out.
pub(crate) fn lift(bytes: &[u8], sheets: Vec<(String, Lifted)>) -> Result<(Vec<u8>, Rows), Error> {
    let mut sheets: std::collections::HashMap<String, Lifted> = sheets.into_iter().collect();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut rows = Rows::default();
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(zip_error)?;
        let name = entry.name().map_err(zip_error)?.into_owned();
        let Some(sheet) = sheets.remove(&name) else {
            out.raw_copy_file(entry).map_err(zip_error)?;
            continue;
        };
        let mut xml = sheet.head;
        if !sheet.rows.is_empty() {
            xml.push_str(&format!("{MARK}{}{MARK_END}", rows.sheets.len()));
            rows.sheets.push(sheet.rows);
        }
        xml.push_str(&sheet.tail);
        out.start_file(name, SimpleFileOptions::default())
            .map_err(zip_error)?;
        out.write_all(xml.as_bytes())?;
    }
    Ok((out.finish().map_err(zip_error)?.into_inner(), rows))
}

/// The package with the rows [`lift`] took out back in their sheets. Fails
/// if any would be left out, so that a sheet never loses its cells.
pub(crate) fn restore(bytes: &[u8], rows: Rows) -> Result<Vec<u8>, Error> {
    if rows.sheets.is_empty() && rows.texts_len == 0 {
        return Ok(bytes.to_vec());
    }
    let mut texts_left = rows.texts_len > 0;
    let mut sheets: Vec<bool> = vec![false; rows.sheets.len()];
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(zip_error)?;
        let name = entry.name().map_err(zip_error)?.into_owned();
        if name == TEXTS && (texts_left || entry.size() as usize >= PIECE) {
            // What the writer has of them it packed in haste, as the rows.
            let mut xml = String::with_capacity(entry.size() as usize);
            entry.read_to_string(&mut xml)?;
            if texts_left {
                xml = rows.with_texts(&xml);
                texts_left = false;
            }
            copy_packed(&mut out, &name, &[Part::Plain(xml.as_bytes())])?;
            continue;
        }
        if !name.ends_with(".xml") || !name.contains("worksheets/") {
            out.raw_copy_file(entry).map_err(zip_error)?;
            continue;
        }
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        drop(entry);
        let marker = xml.find(MARK).and_then(|at| {
            let digits = at + MARK.len();
            let end = digits + xml[digits..].find(MARK_END)?;
            let index: usize = xml[digits..end].parse().ok()?;
            Some((at, end + MARK_END.len(), index))
        });
        let Some((at, end, index)) = marker else {
            let entry = zip.by_index(i).map_err(zip_error)?;
            out.raw_copy_file(entry).map_err(zip_error)?;
            continue;
        };
        match sheets.get_mut(index) {
            Some(written) if !*written => *written = true,
            _ => {
                return Err(Error::Xlsx(format!(
                    "the rows of {name} were written twice"
                )));
            }
        }
        let data = &rows.sheets[index];
        let (head, tail) = (&xml.as_bytes()[..at], &xml.as_bytes()[end..]);
        let plain: Option<Vec<&str>> = data
            .iter()
            .map(|piece| match piece {
                Piece::Plain(rows) => Some(rows.as_str()),
                Piece::Packed { .. } => None,
            })
            .collect();
        match plain.filter(|_| data.iter().map(Piece::len).sum::<usize>() < PIECE) {
            Some(plain) => {
                out.start_file(name, SimpleFileOptions::default())
                    .map_err(zip_error)?;
                out.write_all(head)?;
                for rows in plain {
                    out.write_all(rows.as_bytes())?;
                }
                out.write_all(tail)?;
            }
            None => {
                let mut parts = vec![Part::Plain(head)];
                parts.extend(data.iter().map(|piece| match piece {
                    Piece::Plain(rows) => Part::Plain(rows.as_bytes()),
                    Piece::Packed { data, crc, len } => Part::Packed(data, crc, *len),
                }));
                parts.push(Part::Plain(tail));
                copy_packed(&mut out, &name, &parts)?;
            }
        }
    }
    if texts_left || sheets.iter().any(|written| !written) {
        return Err(Error::Xlsx("a sheet was left out of the file".to_owned()));
    }
    Ok(out.finish().map_err(zip_error)?.into_inner())
}

/// Part of an entry: bytes to be compressed, or compressed, with their
/// checksum and how many they were.
#[derive(Clone, Copy)]
enum Part<'a> {
    Plain(&'a [u8]),
    Packed(&'a [u8], &'a Crc, usize),
}

/// Adds the entry `name` holding `parts` in turn, compressed over all cores.
fn copy_packed(
    out: &mut zip::ZipWriter<Cursor<Vec<u8>>>,
    name: &str,
    parts: &[Part],
) -> Result<(), Error> {
    let packed = packed_entry(name, parts)?;
    let mut one = zip::ZipArchive::new(Cursor::new(packed)).map_err(zip_error)?;
    let entry = one.by_index(0).map_err(zip_error)?;
    out.raw_copy_file(entry).map_err(zip_error)
}

/// One piece of a deflate stream, ending on a byte so that the next can
/// follow it, with the checksum of what it holds.
fn deflate_piece(data: &[u8], last: bool) -> Result<(Vec<u8>, Crc), Error> {
    let mut crc = Crc::new();
    crc.update(data);
    let mut packer = Compress::new(Compression::default(), false);
    let mut out = Vec::with_capacity(data.len() / 4 + 64);
    let flush = if last {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };
    loop {
        let used = packer.total_in() as usize;
        let room = out.capacity() - out.len();
        let status = packer
            .compress_vec(&data[used..], &mut out, flush)
            .map_err(|e| Error::Xlsx(e.to_string()))?;
        let all_in = packer.total_in() as usize == data.len();
        match status {
            Status::StreamEnd => break,
            // A flush is complete once it leaves room it did not need.
            _ if !last && all_in && out.len() < out.capacity() && room > 0 => break,
            _ => out.reserve(data.len() / 8 + 1024),
        }
    }
    Ok((out, crc))
}

/// A package of the single entry `name` holding `parts` in turn,
/// compressed over all cores. The last of them is plain.
fn packed_entry(name: &str, parts: &[Part]) -> Result<Vec<u8>, Error> {
    let pieces: Vec<Part> = parts
        .iter()
        .flat_map(|part| match part {
            Part::Plain(bytes) => bytes.chunks(PIECE).map(Part::Plain).collect(),
            packed => vec![*packed],
        })
        .collect();
    let plain: Vec<(&[u8], bool)> = pieces
        .iter()
        .enumerate()
        .filter_map(|(i, piece)| match piece {
            Part::Plain(bytes) => Some((*bytes, i + 1 == pieces.len())),
            Part::Packed(..) => None,
        })
        .collect();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let mut made = in_parts(&plain, 1, cores, |piece| {
        let (bytes, last) = piece[0];
        deflate_piece(bytes, last)
    })
    .into_iter();
    let mut done: Vec<std::borrow::Cow<[u8]>> = Vec::with_capacity(pieces.len());
    let mut crc = Crc::new();
    let mut size = 0;
    for piece in &pieces {
        match piece {
            Part::Plain(bytes) => {
                let (data, own) = made.next().expect("one for each")?;
                done.push(data.into());
                crc.combine(&own);
                size += bytes.len();
            }
            Part::Packed(data, own, len) => {
                done.push((*data).into());
                crc.combine(own);
                size += len;
            }
        }
    }
    let packed: usize = done.iter().map(|d| d.len()).sum();
    let (Ok(size), Ok(packed)) = (u32::try_from(size), u32::try_from(packed)) else {
        return Err(Error::Xlsx(format!(
            "{name} holds more than 4 GB, which is more than Excel opens"
        )));
    };

    // The entry's header, its data, and the directory of one entry.
    let name_len = name.len() as u16;
    let mut fields = Vec::new();
    for v in [20u16, 0, 8, 0, 0x21] {
        fields.extend(v.to_le_bytes()); // version, flags, deflate, 1980-01-01
    }
    for v in [crc.sum(), packed, size] {
        fields.extend(v.to_le_bytes());
    }
    fields.extend(name_len.to_le_bytes());
    fields.extend(0u16.to_le_bytes());
    let mut out = Vec::with_capacity(packed as usize + 256);
    out.extend(b"PK\x03\x04");
    out.extend(&fields);
    out.extend(name.as_bytes());
    for data in done {
        out.extend_from_slice(&data);
    }
    let directory = out.len() as u32;
    out.extend(b"PK\x01\x02");
    out.extend(20u16.to_le_bytes());
    out.extend(&fields);
    out.extend([0u8; 14]); // no comment, first disk, no attributes, at 0
    out.extend(name.as_bytes());
    let length = out.len() as u32 - directory;
    out.extend(b"PK\x05\x06");
    out.extend([0, 0, 0, 0, 1, 0, 1, 0]);
    out.extend(length.to_le_bytes());
    out.extend(directory.to_le_bytes());
    out.extend([0, 0]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = "xl/worksheets/sheet1.xml";

    fn package(sheet: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in [("xl/workbook.xml", "<workbook/>"), (SHEET, sheet)] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn whole(xml: &str) -> Vec<(String, Lifted)> {
        vec![(SHEET.to_owned(), Lifted::whole(xml.to_owned()))]
    }

    fn sheet_of(bytes: &[u8]) -> String {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut out = String::new();
        // Reading to the end checks the checksum and the sizes too.
        zip.by_name(SHEET)
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn rows_come_back_as_they_were() {
        // Rows that hardly compress, past several pieces, and small ones.
        let mut n = 7u64;
        let long: String = (0..400_000)
            .map(|_| {
                n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                format!("<c><v>{}</v></c>", n >> 20)
            })
            .collect();
        for rows in [&long, "<row r=\"1\"/>", ""] {
            let xml = format!("<worksheet><a/><sheetData>{rows}</sheetData><b/></worksheet>");
            let (lifted, kept) = lift(&package(&xml), whole(&xml)).unwrap();
            assert!(sheet_of(&lifted).len() < 100, "the rows are out");
            assert_eq!(sheet_of(&restore(&lifted, kept).unwrap()), xml);
        }
    }

    #[test]
    fn a_sheet_without_rows_is_left_alone() {
        let xml = "<worksheet><sheetData/></worksheet>";
        let (lifted, kept) = lift(&package(xml), whole(xml)).unwrap();
        assert_eq!(sheet_of(&restore(&lifted, kept).unwrap()), xml);
    }

    #[test]
    fn losing_a_sheet_fails_the_save() {
        let xml = "<worksheet><sheetData><row/></sheetData></worksheet>";
        let (_, kept) = lift(&package(xml), whole(xml)).unwrap();
        assert!(restore(&package("<worksheet/>"), kept).is_err());
    }

    #[test]
    fn compressed_rows_and_added_text_are_put_in() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let texts = r#"<sst count="3" uniqueCount="2"><si><t>a</t></si><si><t>b</t></si></sst>"#;
        for (name, text) in [
            (TEXTS, texts),
            (SHEET, "<worksheet><sheetData/></worksheet>"),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let package = zip.finish().unwrap().into_inner();
        assert_eq!(texts_in(&package).unwrap(), 2);
        let sheet = Lifted {
            head: "<worksheet><sheetData>".to_owned(),
            rows: vec![
                Piece::new("<row r=\"1\"/>".to_owned(), true),
                Piece::new(String::new(), true),
                Piece::new("<row r=\"2\"/>".to_owned(), true),
            ],
            tail: "</sheetData></worksheet>".to_owned(),
        };
        let (lifted, mut kept) = lift(&package, vec![(SHEET.to_owned(), sheet)]).unwrap();
        kept.add_texts("<si><t>c</t></si>".to_owned(), 1, 4);
        let saved = restore(&lifted, kept).unwrap();
        assert_eq!(
            sheet_of(&saved),
            r#"<worksheet><sheetData><row r="1"/><row r="2"/></sheetData></worksheet>"#
        );
        let mut zip = zip::ZipArchive::new(Cursor::new(&saved)).unwrap();
        let mut out = String::new();
        zip.by_name(TEXTS)
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(
            out,
            r#"<sst count="7" uniqueCount="3"><si><t>a</t></si><si><t>b</t></si><si><t>c</t></si></sst>"#
        );
    }
}
