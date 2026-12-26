//! Times what people do to a large workbook, checks that the results stay
//! right, and compares two sets of times:
//!
//!     cargo run --release -p axcel_io --example stress -- make book.xlsx [rows]
//!     cargo run --release -p axcel_io --example stress -- run book.xlsx [--runs 3] [--tsv times.tsv]
//!     cargo run --release -p axcel_io --example stress -- load book.xlsx
//!     cargo run --release -p axcel_io --example stress -- compare before.tsv after.tsv
//!
//! `make` writes made-up orders: 14 columns, six of them formulas, and a
//! sheet of totals over them. `run` works on any workbook: it takes the
//! sheet with the most cells, whose first row should be headings. It
//! exits with 1 when a result is wrong, never because a step is slow.
//! `compare` marks what changed by more than a tenth and two milliseconds.

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use axcel_core::{
    Axis, Book, CellRange, CellRef, CellValue, ColumnFilter, LineEdit, SheetId, SortKey,
};

/// As the app has it (`crates/axcel/src/main.rs`).
#[cfg(any(windows, target_os = "macos"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HEADINGS: [&str; 14] = [
    "ID", "Region", "Product", "Email", "Quantity", "Price", "Discount", "Cost", "Net", "Margin",
    "Size", "Running", "Share", "Label",
];
const REGIONS: [&str; 5] = ["North", "South", "East", "West", "Central"];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match args.as_slice() {
        ["make", out] => make(Path::new(out), 100_000),
        ["make", out, rows] => match rows.parse() {
            Ok(rows @ 10..=1_000_000) => make(Path::new(out), rows),
            _ => usage(),
        },
        ["load", file] => {
            let loaded = axcel_io::load(Path::new(file)).expect("load the workbook");
            println!("{} cells", cells(&loaded.book));
            0
        }
        ["run", file, options @ ..] => {
            let (mut runs, mut tsv) = (3, None);
            for option in options.chunks(2) {
                match option {
                    ["--runs", n] => runs = n.parse().unwrap_or(3).max(1),
                    ["--tsv", path] => tsv = Some(*path),
                    _ => return ExitCode::from(usage()),
                }
            }
            run(Path::new(file), runs, tsv)
        }
        ["compare", before, after] => compare(before, after),
        _ => usage(),
    };
    // Freeing millions of cells is no part of what is measured.
    std::process::exit(code.into())
}

fn usage() -> u8 {
    eprintln!("usage: stress make|run|load|compare (see the top of stress.rs)");
    2
}

fn cells(book: &Book) -> usize {
    book.sheet_ids().iter().map(|s| book.len(*s)).sum()
}

fn make(out: &Path, rows: u32) -> u8 {
    let mut book = Book::new();
    let sheet = book.first_sheet();
    book.rename_sheet(sheet, "Orders").expect("a new name");
    let mut seed = 42u64;
    let mut random = |below: u64| {
        // The same numbers on every machine: a linear congruential generator.
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    let mut edits: Vec<(SheetId, CellRef, String)> = Vec::new();
    for (col, heading) in (0..).zip(HEADINGS) {
        edits.push((sheet, CellRef::new(0, col), heading.to_owned()));
    }
    for row in 1..=rows {
        let r = row + 1;
        let values = [
            row.to_string(),
            REGIONS[random(5) as usize].to_owned(),
            format!("Product {}", random(200)),
            format!("user{}@example.com", random(u64::from(rows))),
            (1 + random(50)).to_string(),
            format!("{}.{:02}", 5 + random(500), random(100)),
            format!("0.{:02}", random(30)),
            format!("{}.{:02}", 2 + random(200), random(100)),
            format!("=E{r}*F{r}*(1-G{r})"),
            format!("=I{r}-E{r}*H{r}"),
            format!("=IF(I{r}>5000,\"large\",\"small\")"),
            match row {
                1 => "=I2".to_owned(),
                _ => format!("=L{row}+I{r}"),
            },
            format!("=ROUND(J{r}/I{r},4)"),
            format!("=B{r}&\"-\"&A{r}"),
        ];
        for (col, value) in (0..).zip(values) {
            edits.push((sheet, CellRef::new(row, col), value));
        }
    }
    book.apply(&edits);
    drop(edits);
    let totals = book.add_sheet(Some("Totals"), None).expect("a new name");
    let last = rows + 1;
    let mut row = 0;
    let mut put = |label: &str, formula: String| {
        book.set_input(totals, CellRef::new(row, 0), label)
            .expect("text");
        book.set_input(totals, CellRef::new(row, 1), &formula)
            .expect("a formula");
        row += 1;
    };
    for region in REGIONS {
        put(
            region,
            format!("=SUMIFS(Orders!I2:I{last},Orders!B2:B{last},\"{region}\")"),
        );
        put(
            region,
            format!("=COUNTIFS(Orders!B2:B{last},\"{region}\",Orders!K2:K{last},\"large\")"),
        );
    }
    put("Net", format!("=SUM(Orders!I2:I{last})"));
    put("Median", format!("=MEDIAN(Orders!I2:I{last})"));
    put(
        "Lookup",
        format!("=XLOOKUP({rows},Orders!A2:A{last},Orders!N2:N{last})"),
    );
    axcel_io::save(&book, sheet, out).expect("save the workbook");
    println!("{}: {} cells", out.display(), cells(&book));
    0
}

/// The times of each step in milliseconds, in the order first taken.
#[derive(Default)]
struct Times(Vec<(String, Vec<f64>)>);

impl Times {
    fn step<T>(&mut self, name: &str, f: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let out = f();
        let took = start.elapsed().as_secs_f64() * 1000.;
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some((_, times)) => times.push(took),
            None => self.0.push((name.to_owned(), vec![took])),
        }
        out
    }
}

/// What every formula shows, sheet by sheet.
fn results(book: &Book) -> Vec<(CellRef, CellValue)> {
    let mut out = Vec::new();
    for sheet in book.sheet_ids() {
        if let Some(used) = book.used_range(sheet) {
            out.extend(
                book.values_in(sheet, used)
                    .filter(|(at, _)| book.is_formula(sheet, *at))
                    .map(|(at, value)| (at, value.clone())),
            );
        }
    }
    out
}

fn differing(a: &[(CellRef, CellValue)], b: &[(CellRef, CellValue)]) -> usize {
    let same = |x: &CellValue, y: &CellValue| match (x, y) {
        (CellValue::Number(x), CellValue::Number(y)) => (x - y).abs() <= 1e-9 * x.abs().max(1.),
        _ => x == y,
    };
    let pairs = a.iter().zip(b);
    a.len().abs_diff(b.len())
        + pairs
            .filter(|(x, y)| x.0 != y.0 || !same(&x.1, &y.1))
            .count()
}

fn run(file: &Path, runs: usize, tsv: Option<&str>) -> u8 {
    let mut times = Times::default();
    let mut wrong = 0;
    for n in 0..runs {
        wrong += once(file, &mut times, n == 0);
    }
    let mut text = String::from("step\tfastest_ms\tmedian_ms\n");
    println!("{:<34}{:>12}{:>12}", "step", "fastest ms", "median ms");
    for (name, all) in &mut times.0 {
        all.sort_by(f64::total_cmp);
        let (fastest, median) = (all[0], all[all.len() / 2]);
        println!("{name:<34}{fastest:>12.2}{median:>12.2}");
        text += &format!("{name}\t{fastest:.3}\t{median:.3}\n");
    }
    if let Some(path) = tsv {
        std::fs::write(path, text).expect("write the times");
    }
    println!("wrong results: {wrong}");
    u8::from(wrong > 0)
}

/// Every step once; returns how many results came out wrong.
fn once(file: &Path, times: &mut Times, tell: bool) -> usize {
    let mut wrong = 0;
    let mut check = |what: &str, count: usize| {
        if count > 0 {
            println!("WRONG: {what}: {count}");
        }
        wrong += count;
    };
    let mut book = times
        .step("open", || axcel_io::load(file))
        .expect("load the workbook")
        .book;
    let sheets = book.sheet_ids();
    let sheet = *sheets
        .iter()
        .max_by_key(|s| book.len(**s))
        .expect("a sheet");
    let used = book.used_range(sheet).expect("cells on the sheet");
    let stored = results(&book);
    if tell {
        let name = book.sheet_name(sheet);
        let (cells, formulas) = (cells(&book), stored.len());
        println!("{cells} cells, {formulas} formulas; working on {name} {used}");
    }
    times.step("recalculate everything", || book.calculate_all());
    check(
        "results that differ from the file's",
        differing(&stored, &results(&book)),
    );
    drop(stored);

    let (middle, last) = (used.end.row / 2, used.end);
    // The columns by how many different texts the first rows have.
    let sample = CellRange::new(
        CellRef::new(1, used.start.col),
        CellRef::new(last.row.min(2_000), last.col),
    );
    let mut texts = vec![std::collections::HashSet::new(); last.col as usize + 1];
    let mut numbers = vec![0usize; last.col as usize + 1];
    for (at, value) in book.values_in(sheet, sample) {
        match value {
            CellValue::Text(t) => {
                texts[at.col as usize].insert(t.to_string());
            }
            CellValue::Number(_) if !book.is_formula(sheet, at) => {
                numbers[at.col as usize] += 1;
            }
            _ => {}
        }
    }
    let number = (0..=last.col).find(|c| numbers[*c as usize] > 0);
    let few = (0..=last.col)
        .filter(|c| texts[*c as usize].len() > 1)
        .min_by_key(|c| texts[*c as usize].len());
    let many = (0..=last.col).max_by_key(|c| texts[*c as usize].len());

    if let Some(col) = number {
        let at = CellRef::new(middle, col);
        let was = book.input(sheet, at).unwrap_or_default().into_owned();
        times
            .step("edit one cell", || book.set_input(sheet, at, "123"))
            .expect("a number");
        book.set_input(sheet, at, &was).expect("as it was");
    }
    let before = results(&book);
    let data = CellRange::new(CellRef::new(1, used.start.col), last);
    for (name, col) in [("sort by number", number), ("sort by text", many)] {
        let Some(col) = col else { continue };
        let key = SortKey {
            descending: true,
            ..SortKey::ascending(col)
        };
        // Merged cells and the like cannot be sorted; the rest goes on.
        if let Ok(undo) = times.step(name, || book.sort(sheet, data, &[key])) {
            times.step(&format!("undo {name}"), || {
                book.undo_sort(undo);
            });
        }
    }
    check(
        "results after undoing sorts",
        differing(&before, &results(&book)),
    );

    times.step("turn the filter on", || book.add_auto_filter(sheet, used));
    for (name, col, take) in [("few", few, 1), ("many", many, usize::MAX)] {
        let Some(col) = col else { continue };
        let (values, _) = times.step(&format!("list {name} values"), || {
            book.filter_values(sheet, col)
        });
        let ticked = values[..take.min(values.len().div_ceil(2))].to_vec();
        let filter = Some(ColumnFilter::values(ticked, false));
        times.step(&format!("filter by {name} values"), || {
            book.set_column_filter(sheet, col, filter);
        });
        times.step(&format!("clear filter of {name}"), || {
            book.set_column_filter(sheet, col, None);
        });
    }
    book.remove_auto_filter(sheet);

    for (name, edit) in [
        ("insert a row", LineEdit::insert(Axis::Rows, middle, 1)),
        ("delete 100 rows", LineEdit::delete(Axis::Rows, middle, 100)),
        ("insert a column", LineEdit::insert(Axis::Cols, 1, 1)),
    ] {
        if let Ok(undo) = times.step(name, || book.edit_lines(sheet, edit)) {
            times.step(&format!("undo {name}"), || {
                book.undo_lines(undo);
            });
        }
    }
    check(
        "results after undoing rows and columns",
        differing(&before, &results(&book)),
    );

    times.step("read every cell as shown", || {
        let at: Vec<CellRef> = book.values_in(sheet, used).map(|(at, _)| at).collect();
        let shown = at.iter().filter_map(|at| book.display(sheet, *at));
        std::hint::black_box(shown.filter(|t| t.contains("zzz")).count())
    });
    let out = std::env::temp_dir().join(format!("axcel-stress-{}.xlsx", std::process::id()));
    times
        .step("save", || axcel_io::save_as(&book, sheet, &out, Some(file)))
        .expect("save the workbook");
    drop(book);
    let again = times
        .step("open what was saved", || axcel_io::load(&out))
        .expect("load what was saved")
        .book;
    check("results after saving", differing(&before, &results(&again)));
    let _ = std::fs::remove_file(&out);
    wrong
}

fn compare(before: &str, after: &str) -> u8 {
    let read = |path: &str| -> Vec<(String, f64)> {
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        text.lines()
            .skip(1)
            .filter_map(|line| {
                let mut parts = line.split('\t');
                Some((parts.next()?.to_owned(), parts.next()?.parse().ok()?))
            })
            .collect()
    };
    let (before, after) = (read(before), read(after));
    println!("| Step | Before (ms) | After (ms) | Change |");
    println!("| --- | ---: | ---: | --- |");
    for (name, now) in &after {
        let Some((_, was)) = before.iter().find(|(n, _)| n == name) else {
            println!("| {name} | | {now:.2} | new |");
            continue;
        };
        let change = (now / was.max(0.001) - 1.) * 100.;
        let mark = match (now - was).abs() > 2. && change.abs() > 10. {
            true if change < 0. => " faster",
            true => " SLOWER",
            false => "",
        };
        println!("| {name} | {was:.2} | {now:.2} | {change:+.0}%{mark} |");
    }
    0
}
