//! Times copying, pasting, cutting, filling and undoing on a large
//! workbook as the app does them, without its window:
//!
//!     cargo run --release -p axcel_io --example commands -- book.xlsx [name]
//!
//! With a name, only the commands holding it are timed. The app's grid
//! state is compiled in from its source, as in `benches/grid.rs`.

use std::path::Path;
use std::time::Instant;

use axcel_core::{CellRange, CellRef, MAX_ROWS};

#[allow(dead_code, unused_imports, clippy::all)]
#[path = "../../axcel/src"]
mod app {
    pub mod allocator;
    pub mod state;
}
use app::{allocator, state};
use state::{Clip, GridState, PasteSpecial};

/// As the app has it (`crates/axcel/src/main.rs`).
#[cfg(any(windows, target_os = "macos"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

thread_local! {
    /// What was copied last.
    static CLIP: std::cell::Cell<Option<Clip>> = const { std::cell::Cell::new(None) };
}

fn main() {
    let mut args = std::env::args().skip(1);
    let file = args.next().expect("a workbook");
    let only = args.next().unwrap_or_default();
    let loaded = axcel_io::load(Path::new(&file)).expect("load the workbook");
    let mut s = GridState::new(loaded.book);
    let sheets = s.book.sheet_ids();
    let largest = sheets.iter().copied().max_by_key(|id| s.book.len(*id));
    s.switch_sheet(largest.expect("a sheet"));
    let used = s.book.used_range(s.sheet()).expect("cells");
    let beside = CellRef::new(0, used.end.col + 2);

    type Command = (&'static str, Box<dyn Fn(&mut GridState)>);
    let whole = |s: &mut GridState, r: CellRange| {
        s.select(r.start, false);
        s.select(r.end, true);
    };
    let paste = |s: &mut GridState, special| {
        s.try_paste_from(CLIP.take(), None, &special)
            .expect("a paste");
    };
    let commands: Vec<Command> = vec![
        (
            "copy",
            Box::new(move |s| {
                whole(s, used);
                s.copy(false);
                s.select(beside, false);
            }),
        ),
        (
            "paste",
            Box::new(move |s| paste(s, PasteSpecial::default())),
        ),
        ("undo paste", Box::new(GridState::undo)),
        (
            "paste values",
            Box::new(move |s| paste(s, PasteSpecial::values())),
        ),
        ("undo paste values", Box::new(GridState::undo)),
        (
            "cut",
            Box::new(move |s| {
                whole(s, used);
                s.copy(true);
                s.select(beside, false);
            }),
        ),
        (
            "paste cut",
            Box::new(move |s| paste(s, PasteSpecial::default())),
        ),
        ("undo paste cut", Box::new(GridState::undo)),
        (
            "fill down",
            Box::new(move |s| {
                let last = used.end.row.min(MAX_ROWS - 1);
                whole(
                    s,
                    CellRange::new(CellRef::new(1, 0), CellRef::new(last, used.end.col)),
                );
                s.fill_down();
            }),
        ),
        ("undo fill down", Box::new(GridState::undo)),
        (
            "delete contents",
            Box::new(move |s| {
                whole(s, used);
                s.delete();
            }),
        ),
        ("undo delete contents", Box::new(GridState::undo)),
        ("redo delete contents", Box::new(GridState::redo)),
        ("undo again", Box::new(GridState::undo)),
    ];
    let mut last = None;
    for (name, command) in commands {
        // As `Workbook::work` runs one, on a copy of the state.
        let start = Instant::now();
        let mut copy = s.clone();
        let mark = copy.mark();
        command(&mut copy);
        copy.keep_version(mark);
        let took = start.elapsed();
        s = copy;
        // The window keeps the copy while the commands change the book.
        if let Some(clip) = s.clip() {
            last = Some(clip.clone());
        }
        CLIP.set(last.clone());
        if name.contains(&only) {
            println!("{name}\t{:.1}", took.as_secs_f64() * 1000.);
        }
    }
    std::process::exit(0);
}
