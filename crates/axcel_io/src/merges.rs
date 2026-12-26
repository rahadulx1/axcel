//! Merged cells in xlsx: read from, and written to, each worksheet's
//! `<mergeCells>`.

use std::fmt::Write as _;

use axcel_core::{Book, CellRange, SheetId};

use crate::archive::Archive;
use crate::cell_at;
use crate::layout::elements;
use crate::report::{LoadReport, NotUnderstood};

/// Merges the cells each worksheet merges (`<mergeCell ref>`); `sheets`
/// gives each sheet's name, zip entry and id. Merges that overlap one
/// already read, or that cannot be read, are left out and reported.
pub(crate) fn read_merges(
    archive: &Archive,
    sheets: &[(&str, &str, SheetId)],
    book: &mut Book,
    report: &mut LoadReport,
) {
    for &(name, entry, sheet) in sheets {
        let Some(xml) = archive.read_entry(entry) else {
            continue;
        };
        let mut skipped = 0;
        let mut merges = Vec::new();
        for merge in elements(&xml, "mergeCell") {
            let Some(text) = merge.get("ref") else {
                continue;
            };
            let (a, b) = text.split_once(':').unwrap_or((text, text));
            let corner = |s: &str| {
                let (row, col) = crate::cells::position(s)?;
                cell_at(row as usize, col as usize)
            };
            match (corner(a), corner(b)) {
                (Some(start), Some(end)) => merges.push(CellRange::new(start, end)),
                _ => skipped += 1,
            }
        }
        skipped += book.load_merges(sheet, merges);
        report.not_understood(NotUnderstood::Merges, Some(name), skipped);
    }
}

/// A worksheet's XML with `<mergeCells>` for the sheet's merged ranges. The
/// writer has a setting for them, but writes a blank cell for every cell
/// they cover, which for a few merged columns is millions.
pub(crate) fn with_merges(mut xml: String, book: &Book, sheet: SheetId) -> String {
    let mut merges = book.merges(sheet).to_vec();
    if merges.is_empty() {
        return xml;
    }
    merges.sort_unstable_by_key(|m| (m.start, m.end));
    let mut out = format!("<mergeCells count=\"{}\">", merges.len());
    for m in &merges {
        let _ = write!(out, "<mergeCell ref=\"{}:{}\"/>", m.start, m.end);
    }
    out.push_str("</mergeCells>");
    let rows_end = xml
        .rfind("</sheetData>")
        .map(|i| i + "</sheetData>".len())
        .or_else(|| xml.find("<sheetData/>").map(|i| i + "<sheetData/>".len()));
    let Some(rows_end) = rows_end else {
        return xml;
    };
    // The schema has a few things between the rows and the merged cells,
    // each of which the writer writes on its own.
    let mut at = rows_end;
    for before in ["sheetProtection", "protectedRanges", "autoFilter"] {
        if xml[at..].starts_with(&format!("<{before}")) {
            let close = format!("</{before}>");
            let own_end = xml[at..].find('>').map_or(xml.len(), |i| at + i + 1);
            at = if xml[..own_end].ends_with("/>") {
                own_end
            } else {
                xml[at..]
                    .find(&close)
                    .map_or(own_end, |i| at + i + close.len())
            };
        }
    }
    xml.insert_str(at, &out);
    xml
}

#[cfg(test)]
mod tests {
    use axcel_core::{Book, CellRange, CellRef, CellStyle, HAlign, SheetId, StylePatch};

    fn at(s: &str) -> CellRef {
        s.parse().unwrap()
    }

    fn range(s: &str) -> CellRange {
        let (a, b) = s.split_once(':').unwrap();
        CellRange::new(at(a), at(b))
    }

    fn sorted(book: &Book, sheet: SheetId) -> Vec<String> {
        let mut out: Vec<String> = book.merges(sheet).iter().map(ToString::to_string).collect();
        out.sort();
        out
    }

    #[test]
    fn merged_cells_round_trip() {
        let mut book = Book::new();
        let first = book.first_sheet();
        let second = book.add_sheet(Some("Other"), None).unwrap();
        book.set_input(first, at("A1"), "Title").unwrap();
        book.set_input(first, at("C3"), "=1+1").unwrap();
        book.merge(first, range("A1:D1")).unwrap();
        book.merge(first, range("C3:D6")).unwrap();
        book.merge(second, range("B2:B3")).unwrap();
        let centered = StylePatch {
            h_align: Some(HAlign::Center),
            ..StylePatch::default()
        };
        book.set_style(first, range("A1:D1"), centered);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("merged.xlsx");
        crate::save(&book, first, &path).unwrap();
        let again = crate::load(&path).unwrap().book;
        let (one, two) = (again.first_sheet(), again.sheet_by_name("Other").unwrap());
        assert_eq!(sorted(&again, one), ["A1:D1", "C3:D6"]);
        assert_eq!(sorted(&again, two), ["B2:B3"]);
        assert_eq!(again.input(one, at("A1")).as_deref(), Some("Title"));
        assert_eq!(again.input(one, at("C3")).as_deref(), Some("=1+1"));
        assert_eq!(again.len(one), 2, "the other merged cells stay empty");
        assert_eq!(again.style_at(one, at("A1")).h_align, HAlign::Center);
        assert_eq!(again.style_at(one, at("C4")), CellStyle::default());

        // CSV has no merged cells: it holds just the values.
        let csv = crate::read_csv(&crate::write_csv(&again, one)).unwrap();
        assert!(csv.merges(csv.first_sheet()).is_empty());
        assert_eq!(csv.len(csv.first_sheet()), 2);
    }

    #[test]
    fn very_many_and_very_large_merges_round_trip() {
        let mut book = Book::new();
        let s = book.first_sheet();
        // More than the million cells merging once stopped at, by one
        // block and by many.
        let mut merges = vec![range("D1:G1048576")];
        merges.extend(
            (0..30_000).map(|row| CellRange::new(CellRef::new(row, 0), CellRef::new(row, 2))),
        );
        assert_eq!(book.load_merges(s, merges), 0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("many.xlsx");
        crate::save(&book, s, &path).unwrap();
        let again = crate::load(&path).unwrap().book;
        assert_eq!(sorted(&again, again.first_sheet()), sorted(&book, s));
        assert!(std::fs::metadata(&path).unwrap().len() < 2_000_000);
    }
}
