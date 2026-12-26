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

use crate::Error;

const OPEN: &str = "<sheetData>";
const CLOSE: &str = "</sheetData>";
const MARK: &str = "<!--axcel-rows:";
const MARK_END: &str = "-->";
/// How much each core compresses at a time. Each piece starts with an
/// empty window, which costs well under one percent at this size.
const PIECE: usize = 1 << 20;

/// The rows lifted out of a package, by the number in their marker.
#[derive(Debug, Default)]
pub(crate) struct Rows(Vec<String>);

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

/// The package with the rows of every sheet taken out, after `finish` has
/// had each sheet's whole XML (given its entry's name) to change.
pub(crate) fn lift(
    bytes: &[u8],
    finish: impl Fn(&str, String) -> String,
) -> Result<(Vec<u8>, Rows), Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut rows = Rows::default();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(zip_error)?;
        let name = entry.name().map_err(zip_error)?.into_owned();
        if !name.starts_with("xl/worksheets/sheet") {
            out.raw_copy_file(entry).map_err(zip_error)?;
            continue;
        }
        let mut xml = String::with_capacity(entry.size() as usize);
        entry.read_to_string(&mut xml)?;
        let mut xml = finish(&name, xml);
        if let Some((start, end)) = span(&xml) {
            let tail = format!("{MARK}{}{MARK_END}{}", rows.0.len(), &xml[end..]);
            let head = xml[..start].to_owned();
            // The rows keep the buffer they are in, rather than a copy.
            xml.truncate(end);
            xml.drain(..start);
            rows.0.push(xml);
            xml = head + &tail;
        }
        out.start_file(name, SimpleFileOptions::default())
            .map_err(zip_error)?;
        out.write_all(xml.as_bytes())?;
    }
    Ok((out.finish().map_err(zip_error)?.into_inner(), rows))
}

/// The package with the rows [`lift`] took out back in their sheets. Fails
/// if any would be left out, so that a sheet never loses its cells.
pub(crate) fn restore(bytes: &[u8], rows: Rows) -> Result<Vec<u8>, Error> {
    if rows.0.is_empty() {
        return Ok(bytes.to_vec());
    }
    let mut rows: Vec<Option<String>> = rows.0.into_iter().map(Some).collect();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(zip_error)?;
        let name = entry.name().map_err(zip_error)?.into_owned();
        if name == "xl/sharedStrings.xml" && entry.size() as usize >= PIECE {
            // Packed in haste by the writer, as the rows were.
            let mut xml = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut xml)?;
            copy_packed(&mut out, &name, &[&xml])?;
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
        let data = rows
            .get_mut(index)
            .and_then(Option::take)
            .ok_or_else(|| Error::Xlsx(format!("the rows of {name} were written twice")))?;
        let parts = [
            &xml.as_bytes()[..at],
            data.as_bytes(),
            &xml.as_bytes()[end..],
        ];
        if data.len() < PIECE {
            out.start_file(name, SimpleFileOptions::default())
                .map_err(zip_error)?;
            for part in parts {
                out.write_all(part)?;
            }
        } else {
            copy_packed(&mut out, &name, &parts)?;
        }
    }
    if rows.iter().any(Option::is_some) {
        return Err(Error::Xlsx("a sheet was left out of the file".to_owned()));
    }
    Ok(out.finish().map_err(zip_error)?.into_inner())
}

/// Adds the entry `name` holding `parts` in turn, compressed over all cores.
fn copy_packed(
    out: &mut zip::ZipWriter<Cursor<Vec<u8>>>,
    name: &str,
    parts: &[&[u8]],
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
/// compressed over all cores.
fn packed_entry(name: &str, parts: &[&[u8]]) -> Result<Vec<u8>, Error> {
    let pieces: Vec<&[u8]> = parts.iter().flat_map(|p| p.chunks(PIECE)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let mut done: Vec<(usize, Vec<u8>, Crc)> = std::thread::scope(|scope| {
        let work = || -> Result<Vec<(usize, Vec<u8>, Crc)>, Error> {
            let mut mine = Vec::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(piece) = pieces.get(i) else {
                    return Ok(mine);
                };
                let (packed, crc) = deflate_piece(piece, i + 1 == pieces.len())?;
                mine.push((i, packed, crc));
            }
        };
        let workers: Vec<_> = (0..cores.min(pieces.len()))
            .map(|_| scope.spawn(work))
            .collect();
        let mut all = Vec::with_capacity(pieces.len());
        for worker in workers {
            all.extend(worker.join().expect("a compressing thread panicked")?);
        }
        Ok::<_, Error>(all)
    })?;
    done.sort_unstable_by_key(|(i, ..)| *i);
    let mut crc = Crc::new();
    for (_, _, piece) in &done {
        crc.combine(piece);
    }
    let size: usize = pieces.iter().map(|p| p.len()).sum();
    let packed: usize = done.iter().map(|(_, d, _)| d.len()).sum();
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
    for (_, data, _) in done {
        out.extend(data);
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
            let (lifted, kept) = lift(&package(&xml), |_, xml| xml).unwrap();
            assert!(sheet_of(&lifted).len() < 100, "the rows are out");
            assert_eq!(sheet_of(&restore(&lifted, kept).unwrap()), xml);
        }
    }

    #[test]
    fn a_sheet_without_rows_is_left_alone() {
        let xml = "<worksheet><sheetData/></worksheet>";
        let (lifted, kept) = lift(&package(xml), |_, xml| xml).unwrap();
        assert_eq!(sheet_of(&restore(&lifted, kept).unwrap()), xml);
    }

    #[test]
    fn losing_a_sheet_fails_the_save() {
        let xml = "<worksheet><sheetData><row/></sheetData></worksheet>";
        let (_, kept) = lift(&package(xml), |_, xml| xml).unwrap();
        assert!(restore(&package("<worksheet/>"), kept).is_err());
    }
}
