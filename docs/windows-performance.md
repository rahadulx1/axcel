# Axcel on Windows: what was measured, and what to optimise

Measured on 2026-12-26 with the published 0.3.1 release, following
[optimize-on-windows.md](optimize-on-windows.md). Nothing was built on the PC
measured, so the app was timed from outside, and the steps that need a build
(tests, `stress`, `perf_check`) are still to be run: see
[Check on the building PC](#check-on-the-building-pc).

## The PC

Intel Core i3-1315U (6 cores, 8 threads), 16 GB, Intel UHD Graphics, 1920 by
1080 at 125% and 60 Hz, Windows 11 Pro, Balanced power plan, plugged in.

The workbooks are made as `stress make` makes them: 14 columns, six of them
formulas. 100,000 rows are 1.4 million cells and 15 MB; 500,000 rows are 7
million cells and 76 MB.

## Results for 0.3.1

"Settles" is until the processor is quiet again. "Frozen" is the longest the
window did not answer Windows.

| Opening | Result |
| --- | ---: |
| Window, first start ever | 1,783 ms |
| Window, after that | 123 to 140 ms |
| 1.4 million cells (three runs) | 2,575 to 2,653 ms |
| The same, `AXCEL_CALC_THREADS` 1 / 4 / 8 | 2,807 / 2,699 / 2,634 ms |
| 7 million cells (one run) | 13,769 ms |
| Reading its 76 MB from the disk alone | 31 ms |
| Memory, empty workbook | 111 MB |
| Peak memory, 1.4 / 7 million cells | 577 / 2,193 MB |
| Processor when idle | 3.1 ms per s |

| Step, 1.4 million cells (one run) | Settles | Frozen |
| --- | ---: | ---: |
| Type a number | 78 ms | 62 ms |
| Open the filter menu | 48 ms | 6 ms |
| Filter by a search | 175 ms | 146 ms |
| Insert a row | 1,097 ms | **1,019 ms** |
| Undo it | 1,094 ms | **1,048 ms** |
| Sort | 2,249 ms | **2,176 ms** |
| Undo it | 2,251 ms | **1,931 ms** |
| Copy everything | 1,792 ms | **1,277 ms** |
| Save | 3,125 ms | 4 ms |

Scrolling a row a frame: frames 16.7 to 16.9 ms apart, as the 60 Hz screen
wants, with one of up to 38 ms in each two seconds. Building the grid takes 3
of the 16 ms.

The filter, the inserted row, the sort, both undos and the save looked right,
and nothing crashed. The Text Import window, dark cells, charts, PivotTables
and AutoFit were not tried.

## What it says

1. **Opening does not freeze the window, but did not say so.** For 14 seconds
   it showed an empty grid that said "Ready".
2. **Opening is one thread's work.** One calculation thread or eight differ by
   7%, and the disk takes next to nothing. Inflating, reading the XML, storing
   the cells and linking the formulas happen one after the other.
3. **Inserting, sorting and copying freeze the window**, since they run on the
   thread that draws. Saving shows how it should be: 3 seconds, 4 ms frozen.

## Changed, and still to be measured

Written without a build, so none of these has been compiled, tested or timed
yet. Each is a commit of its own on `perf/windows`: take out one that does not
show in the numbers.

| Change | Should help |
| --- | --- |
| A panel over the grid while a file is read, with how far it is (`workbook/loading.rs`, `axcel_io::Progress`) | Knowing that it is loading |
| Loading no longer gathers an undo list nobody uses, and drops each formula's text once written (`Book::load_inputs`) | Opening: time and peak memory |
| Sorting finds rows with the engine's fast hash, and lists each moved cell once | Sorting |
| Recalculation keeps no entry for cells nothing reads | Sorting, inserting, opening |
| Windows share a copy's cells instead of each copying every text (`Clip`) | Copying and pasting: time and memory |

## Left to do, in this order

1. **A faster allocator.** Loading makes millions of small strings and lists,
   and Windows' own allocator is slow at that. It is a new dependency, so it
   is the owner's decision. In `crates/axcel/Cargo.toml`, under the Windows
   dependencies, `mimalloc = { version = "0.1", default-features = false }`,
   and in `main.rs`:

   ```rust
   #[cfg(windows)]
   #[global_allocator]
   static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;
   ```

   Its licence, MIT, is in `deny.toml` already. Do the same in the `stress`
   example, or its numbers will not show it. Watch the memory too.
2. **Sort, insert, delete and large copies off the drawing thread.** The book
   is cheap to clone, so work on a clone in the background as saving does, put
   the result in when it is done, and hold the grid meanwhile as loading does.
   The panel in `loading.rs` can say what is going on.
3. **Do not compute formulas that only moved.** Inserting a row recalculates
   every formula below it (`touched` in `Book::shift_lines_as`). One that
   moved together with all it reads has the same result. Those that ask where
   they are (`ROW`, `COLUMN`, `CELL`, `OFFSET`, `INDIRECT`) and those reading a
   range that grew must still be computed.
4. **Read a sheet on two threads**: one inflating, one reading the XML
   (`Archive::stream`). Profile first: this pays only if inflating is a good
   part of the time.
5. **Peak memory when opening**, about 300 bytes a cell. Every formula waits
   as text in `formulas` (`read_archive`) until all sheets are read.
6. **Idle work.** `main.rs` wakes four times a second to look for files other
   launches hand over. A channel that wakes the task would need none of it.
7. **The first start**, 1.8 seconds against 0.13 later. Probably the antivirus
   reading a new, unsigned program; signing the release would tell.

`tools/release/try-windows.ps1` types into whatever window is in front. It
should check that this is Axcel before each key.

## Check on the building PC

```powershell
git switch perf/windows
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --locked -- -D warnings
# The same PC, before and after
git switch main;         powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label before
git switch perf/windows; powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label after -Against before
```

Then open a large workbook: the panel appears after a fifth of a second,
counts up to 100%, says "Calculating formulas", and gives way to the cells.
