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

## Changed in 0.3.2

Each is a commit of its own, after `5a30839`. All tests pass with them on
Windows and macOS. They were timed together, not one by one, by
`tools/perf/windows.ps1` in CI (280,000 cells, two machines of the same kind,
so roughly); the PC above has yet to time them.

| Step | 0.3.1 | 0.3.2 |
| --- | ---: | ---: |
| Open | 788 ms | 573 ms |
| Recalculate everything | 181 ms | 134 ms |
| Sort by number | 503 ms | 348 ms |
| Insert a row | 239 ms | 160 ms |
| Save | 964 ms | 791 ms |
| Peak memory, opening | 97 MB | 84 MB |

| Change | Should help |
| --- | --- |
| A panel over the grid while a file is read, with how far it is (`workbook/loading.rs`, `axcel_io::Progress`) | Knowing that it is loading |
| Loading no longer gathers an undo list nobody uses, and drops each formula's text once written (`Book::load_inputs`) | Opening: time and peak memory |
| Sorting finds rows with the engine's fast hash, and lists each moved cell once | Sorting |
| Recalculation keeps no entry for cells nothing reads | Sorting, inserting, opening |
| The mimalloc allocator on Windows, in the app and in `stress`, for the millions of small strings and lists a workbook makes | Opening, sorting, saving; watch the memory too |
| Windows share a copy's cells instead of each copying every text (`Clip`) | Copying and pasting: time and memory |

## Changed in 0.3.3

Sorting, inserting, deleting, undo and redo no longer freeze the window:
they run in the background (`workbook/working.rs`). Measured with
`AXCEL_TIME_COMMANDS=1` on an Apple M2:

| Command | 1.4 million cells | Frozen | 7 million cells | Frozen |
| --- | ---: | ---: | ---: | ---: |
| Sort | 1,495 ms | 33 ms | 12,060 ms | 116 ms |
| Undo it | 1,360 ms | 33 ms | 8,744 ms | 15 ms |
| Insert a row | 764 ms | 47 ms | 4,295 ms | 6 ms |
| Undo it | 776 ms | 28 ms | 4,226 ms | 4 ms |

`tools/perf/windows.ps1` measures the same on Windows.

## Changed in 0.3.4

The other commands that go over many cells run in the background too, and the
commands themselves are faster: formulas that moved along with all they read
keep their values, and formulas leave the run they share in one go
(`Book::leave_runs`). 1.4 million cells on an Apple M2 with 8 GB, one run each:

| Command | 0.3.3 | Frozen | 0.3.4 | Frozen |
| --- | ---: | ---: | ---: | ---: |
| Sort | 1,429 ms | 32 ms | 692 ms | 23 ms |
| Insert a row | 785 ms | 46 ms | 322 ms | 24 ms |
| Copy everything | 924 ms | 924 ms | 927 ms | 30 ms |
| Paste it | 1,999 ms | 1,999 ms | 2,095 ms | 46 ms |
| Undo it | 2,950 ms | 6 ms | 666 ms | 97 ms |
| Paste values | 3,438 ms | 3,438 ms | 1,146 ms | 43 ms |
| Paste a cut | 5,530 ms | 5,530 ms | 3,292 ms | 58 ms |
| Delete contents | 3,644 ms | 3,644 ms | 749 ms | 20 ms |
| Fit the columns | 198 ms | 198 ms | 203 ms | 24 ms |
| Calculate all | 673 ms | 673 ms | 617 ms | 39 ms |

With 7 million cells that Mac runs out of memory and swaps, so its times there
vary several times over and are not given.

## Changed in 0.3.5

Opening, saving, copying, pasting, filling, calculating and above all undoing
are faster, and an open workbook takes less than half the memory:
[performance.md](performance.md) has the times, taken on a Mac. This PC has yet
to time them.

- Sheets are read (`axcel_io/src/blocks.rs`) and written
  (`axcel_io/src/rows.rs`) in blocks of rows on several threads.
- Undoing a large command puts the book back as it was
  (`state/versions.rs`) instead of writing every cell again. Kept books are
  freed on a thread of their own.
- Copying hands cells over as they are (`book/held.rs`), and copied formulas
  share their trees.
- Entries that very many formulas read, and Find, run in the background.

## Changed in 0.3.6

This PC has yet to time these.

- A copy of the whole sheet, which took 12 seconds to paste here, is pasted
  only as far as there are cells to paste or to clear.
- Freed memory goes back to Windows after opening, saving and dropping old
  undo steps (`allocator.rs`); 0.3.5 held 1,168 MB with 7 million cells open.
- Sorting and shifting formulas run on several threads.
- Nothing wakes the app while it is idle: a second launch's files arrive
  through a channel.
- `tools/release/try-windows.ps1` checks that Axcel is in front before it
  types.

## Left to do, in this order

1. **Sorting and inserting columns** take 0.4 and 0.3 seconds for 1.4 million
   cells, in the background: formulas that read other rows are still written
   anew.
2. **Peak memory when opening**, about 230 bytes a cell: a sheet's blocks wait
   to be put in order while the next are read.
3. **The first start**, 1.8 seconds against 0.13 later. Probably the antivirus
   reading a new, unsigned program; signing the release would tell.

## Check on the building PC

```powershell
git switch main
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --locked -- -D warnings
# The same PC, before and after
git switch --detach 5a30839; powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label before
git switch main; powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label after -Against before
```

Then open a large workbook: the panel appears after a fifth of a second,
counts up to 100%, says "Calculating formulas", and gives way to the cells.
