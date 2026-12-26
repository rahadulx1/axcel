//! Times the tasks other people have published times of spreadsheets for,
//! as far as they can be made again (see `docs/performance.md`):
//!
//!     cargo run --release -p axcel_io --example published
//!
//! The data is made up, and the machines differ from theirs.

use std::time::Instant;

use axcel_core::{
    Book, CellInput, CellRange, CellRef, Search, SearchOptions, SheetId, SortKey, Within,
};

/// As the app has it (`crates/axcel/src/main.rs`).
#[cfg(any(windows, target_os = "macos"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn time<T>(what: &str, runs: usize, mut f: impl FnMut() -> T) -> T {
    let mut best = f64::MAX;
    let mut out = None;
    for _ in 0..runs {
        let start = Instant::now();
        let made = f();
        best = best.min(start.elapsed().as_secs_f64() * 1000.);
        out = Some(made);
    }
    println!("{what:<58} {best:>9.1} ms");
    out.expect("at least one run")
}

fn put(cells: &mut Vec<(SheetId, CellRef, CellInput)>, s: SheetId, row: u32, col: u32, v: String) {
    cells.push((s, CellRef::new(row, col), CellInput::Typed(v)));
}

/// "Benchmarking Spreadsheet Systems" (2020): 17 columns, seven of them
/// formulas looking for a word in the row's text.
fn weather(rows: u32, formulas: bool) -> Book {
    const WORDS: [&str; 7] = ["RAIN", "SNOW", "STORM", "HAIL", "WIND", "FOG", "SLEET"];
    let mut book = Book::new();
    let s = book.first_sheet();
    let mut cells = Vec::new();
    for row in 0..rows {
        let word = WORDS[(row * 7919 % 7) as usize];
        put(&mut cells, s, row, 0, (row * 7919 % rows).to_string());
        put(&mut cells, s, row, 1, format!("ST{}", row % 50));
        for col in 2..10 {
            put(&mut cells, s, row, col, format!("{word} {}", row % 97));
        }
        for (i, word) in WORDS.iter().enumerate() {
            let n = row + 1;
            let v = match formulas {
                true => format!("=COUNTIF(C{n}:J{n},\"{word}*\")"),
                false => (row % 2).to_string(),
            };
            put(&mut cells, s, row, 10 + i as u32, v);
        }
    }
    book.load_inputs(cells);
    book
}

/// A key of its own for each row, in no order.
fn key(row: u32) -> u64 {
    u64::from(row) * 7919 % 1_000_003
}

/// Microsoft's "Excel performance: Performance and limit improvements":
/// formulas over a million cells or rows.
fn million() -> (Book, SheetId, SheetId) {
    let mut book = Book::new();
    let data = book.first_sheet();
    let sums = book.add_sheet(Some("Sums"), None).expect("a second sheet");
    let mut cells = Vec::new();
    for row in 0..1_000_000u32 {
        let key = key(row);
        put(&mut cells, data, row, 0, key.to_string());
        put(&mut cells, data, row, 1, format!("G{}", row % 400));
        put(&mut cells, data, row, 2, (row % 1000).to_string());
    }
    book.load_inputs(cells);
    (book, data, sums)
}

fn main() {
    let dir = std::env::temp_dir().join(format!("axcel-published-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder to write in");
    for formulas in [true, false] {
        let kind = if formulas {
            "with formulas"
        } else {
            "values only"
        };
        let mut book = weather(90_000, formulas);
        let s = book.first_sheet();
        let path = dir.join("weather.xlsx");
        axcel_io::save(&book, s, &path).expect("save");
        time(&format!("open 90,000 rows by 17, {kind}"), 3, || {
            axcel_io::load(&path).expect("open")
        });
        let all = CellRange::new(CellRef::new(0, 0), CellRef::new(89_999, 16));
        let mut descending = false;
        time(&format!("sort them, {kind}"), 3, || {
            descending = !descending;
            let key = SortKey {
                descending,
                ..SortKey::ascending(0)
            };
            book.sort(s, all, &[key]).expect("sort")
        });
        let find = Search::new("ST49", SearchOptions::default()).expect("a query");
        time(&format!("find and replace in them, {kind}"), 1, || {
            let found = find.replacements(&book, Within::Sheet(s), "ST50");
            book.apply(&found.edits)
        });
    }
    let _ = std::fs::remove_dir_all(&dir);

    let (mut book, data, sums) = million();
    let first = CellRef::new(0, 2);
    for (what, count, searched, formula) in [
        (
            "1,200 SUMIFS, AVERAGEIFS and COUNTIFS over 1,000,000 rows",
            1200,
            1,
            None,
        ),
        (
            "500 VLOOKUPs, exact, in 1,000,000 rows",
            500,
            0,
            Some("VLOOKUP"),
        ),
    ] {
        let formulas: Vec<_> = (0..count)
            .map(|i| {
                let text = match (formula, i % 3) {
                    (Some(_), _) => {
                        format!("=VLOOKUP({},Sheet1!A1:C1000000,3,FALSE)", key(i * 1999))
                    }
                    (None, 0) => format!(
                        "=SUMIFS(Sheet1!C1:C1000000,Sheet1!B1:B1000000,\"G{}\")",
                        i / 3
                    ),
                    (None, 1) => format!(
                        "=AVERAGEIFS(Sheet1!C1:C1000000,Sheet1!B1:B1000000,\"G{}\")",
                        i / 3
                    ),
                    (None, _) => format!(
                        "=COUNTIFS(Sheet1!B1:B1000000,\"G{}\",Sheet1!C1:C1000000,\">500\")",
                        i / 3
                    ),
                };
                (sums, CellRef::new(i, 0), CellInput::Typed(text))
            })
            .collect();
        book.load_inputs(formulas);
        // Everything from nothing, then what an entry in the data takes.
        time(what, 3, || book.calculate_all());
        for (what, at) in [
            ("  the same after an entry in the values", first),
            (
                "  the same after one in the column searched",
                CellRef::new(999_999, searched),
            ),
        ] {
            let mut n = 2_000_000;
            time(what, 3, || {
                n += 1;
                book.apply_inputs(&[(data, at, CellInput::Typed(n.to_string()))])
            });
        }
        let shown = book.display(sums, CellRef::new(1, 0)).unwrap_or_default();
        assert!(!shown.is_empty() && !shown.starts_with('#'), "{shown}");
        book.apply_inputs(
            &(0..count)
                .map(|i| (sums, CellRef::new(i, 0), CellInput::Typed(String::new())))
                .collect::<Vec<_>>(),
        );
    }
}
