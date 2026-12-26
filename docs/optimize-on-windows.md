# Test and optimise Axcel on Windows

Instructions for Claude Code, in a clone of this repository on a Windows PC.
To start, open Claude Code in the clone and say:

> Follow docs/optimize-on-windows.md.

To measure with a workbook of your own as well, add its path to the message.

---

Your job is to find out how Axcel performs on this PC, prove that it works,
and make it faster and lighter one measured change at a time. Everything
below was written from work on a Mac, so expect Windows to differ: trust what
you measure here over what this page says.

## Rules

- **Correct first.** No speed-up is worth a wrong result or a lost cell. A
  step that says `WRONG`, or a failing test, stops the work until it is
  understood.
- **Measure before and after**, on the same PC, power plan and workbook. A
  change that does not show in the numbers is taken out again.
- **One change at a time**, each in its own commit with its before and after
  in the message. Work on a branch: `git switch -c perf/windows`.
- Do not weaken or delete a test, or raise a budget, to get past it.
- Behaviour stays as Excel has it. What differs is in
  [limitations.md](limitations.md).
- Work on copies of the user's workbooks. Never commit them, or write their
  names, paths or contents in the repository, a commit or an issue.
- Ask the user before installing anything, changing the power plan or an
  antivirus setting, pushing, opening a pull request or making a release.
- Close only the programs you started, by process id.

## 1. Set up

Check what is there, and ask before installing what is missing:

| Need | Check | Install |
| --- | --- | --- |
| Rust | `rustc --version` | <https://rustup.rs> (`rust-toolchain.toml` picks the version) |
| C++ build tools and a Windows SDK | the first build links | Visual Studio Build Tools, "Desktop development with C++" |
| Git | `git --version` | <https://git-scm.com> |

Excel, PowerShell 7 and Inno Setup are optional: see steps 2 and 7. The
`justfile` has shorter names for the commands here; its recipes run in Git
Bash.

The first release build takes several minutes. If a build fails on a path
that is too long, clone nearer the drive's root.

## 2. Prove that it works

These do not depend on each other, but share a build folder, so run them in
turn:

```powershell
cargo test --workspace --locked --no-fail-fast
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --release --locked -p axcel_io --example compare_cached -- (Get-ChildItem crates\axcel_io\tests\fixtures\corpus\*.xls*).FullName
```

The last compares Axcel's results with those Excel saved in the test
workbooks. Write down anything that fails before you change any code: it is
the first thing to fix.

Then try the app itself. `try-windows.ps1` opens a made-up workbook, filters,
fits columns, copies and deletes with the keyboard, and keeps a picture of
each step. It types into the window in front, so tell the user not to touch
the PC for a minute:

```powershell
cargo build --release --locked -p axcel
powershell -ExecutionPolicy Bypass -File tools\release\try-windows.ps1 -Exe target\release\axcel.exe -Out target\pictures
```

Look at every picture. In the last, regions in the rows that were hidden must
still be there. What needs a person is in
[testing-on-windows.md](testing-on-windows.md); give the user that list for
what you could not judge, such as whether scrolling feels smooth.

If Excel is installed, `tools/oracle/windows/open-check.ps1` tells whether it
opens a file Axcel saved without repairing it. Read
[its notes](../tools/oracle/README.md#excel-for-windows) first: it drives the
real Excel, so ask the user to close theirs.

## 3. Measure

Plug the PC in, close heavy programs and leave it alone while this runs:

```powershell
powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label before
```

It builds the release, then keeps in `target\perf\before`:

| File | Holds |
| --- | --- |
| `machine.txt` | Commit, processor, memory, power plan |
| `budget.txt` | A million cells against the performance budget |
| `stress.tsv` | Each step on a large workbook: open, edit, sort, filter, insert, save |
| `app.tsv` | Time to a window, memory, processor use when idle |
| `frames.txt` | How long frames took while scrolling |
| `commands.txt` | Sort, insert, delete and undo in the app: how long each took, and the longest the window did not answer (also in `app.tsv`) |

Run it a second time as `-Label before2 -Against before`. What differs
between two runs of the same code is noise: only count a change as real when
it is clearly larger.

More, as needed:

```powershell
# The size that hurts: about 7 million cells
powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label before-big -Rows 500000 -Runs 1
# The user's own workbook, if they gave one
powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label before-own -Workbook C:\path\to\copy.xlsx
# Small pieces: single functions, one frame of the grid
cargo bench --locked -p axcel_io
# Bytes per cell of each kind
cargo run --release --locked -p axcel_io --example heap_probe
# Copying, pasting, filling and undoing, without the window
cargo run --release --locked -p axcel_io --example commands -- target\perf\made-100000.xlsx
# What threads bring: one, then the default
$env:AXCEL_CALC_THREADS = '1'; target\release\examples\stress.exe run target\perf\made-100000.xlsx; Remove-Item Env:AXCEL_CALC_THREADS
```

A workbook that uses `RAND`, `NOW` or `TODAY` reports results that differ
from the file's: that is expected of those cells only.

For scale, an Apple M2 with 8 GB, on the workbook the script makes (1.4
million cells, 600,000 formulas):

| Step | ms |
| --- | ---: |
| Open | 1,710 |
| Recalculate everything | 460 |
| Edit one cell | 2 |
| Sort 100,000 rows | 1,270 |
| Filter by 50,000 values | 24 |
| Insert a row | 610 |
| Insert a column | 930 |
| Save | 2,380 |

## 4. Choose what to work on

Give the user a short table of what you measured and what you would do first.
Weigh how long a step takes, how often people do it, and how far it is from
what it should be:

| What | Aim |
| --- | --- |
| Typing in a cell, moving about, scrolling | Within a frame: 16 ms, or 8 ms at 120 Hz |
| Filter, insert or delete a row, undo | Under 100 ms |
| Sort, recalculate everything | Under a second |
| Open and save | As fast as can be, and never a window that hangs |
| Idle | No processor use |

What one Windows PC measured, and what to do about it, is in
[windows-performance.md](windows-performance.md).

Known to be slow or heavy, and good places to start:

- **Inserting or deleting a row or column** goes over the whole sheet
  (`Book::edit_lines` in `crates/axcel_core/src/book.rs`). Deleting filtered
  rows does so once for every separate place, and is refused beyond a limit
  (`MAX_SPLIT_DELETE` in `crates/axcel/src/state.rs`). Deleting many places
  in one pass would help both.
- **Sorting** and undoing a sort (`crates/axcel_core/src/book/sort.rs`).
- **Saving**, in time and in memory at its peak (`crates/axcel_io/src`).
- **Memory** per cell ([Cell storage](architecture.md#cell-storage)).

Likely to be different on Windows, so check these early:

- the allocator: Windows' own is slow with many small allocations from
  several threads. A faster one is a new dependency: measure what it brings,
  check its licence against `deny.toml`, and ask the user.
- antivirus scanning when files are opened and saved: compare a second run,
  and time reading the file apart from parsing it.
- laptops with slow and fast cores: compare `AXCEL_CALC_THREADS` of 1, 4 and
  8. The default is one per processor, up to eight.
- scrolling at 125% or 150% scaling, or on a 120 Hz screen: in `frames.txt`
  the frames should be as far apart as the screen's refresh, and the longest
  not much more.

## 5. Find the cause

Read [architecture.md](architecture.md) first: it explains how cells are
stored, how copies of a formula share one tree, how recalculation is ordered
and how the grid is drawn. Then profile rather than guess. Release builds
carry no symbols, so ask for them:

```powershell
cargo install samply --locked      # ask the user first
$env:CARGO_PROFILE_RELEASE_STRIP = 'none'; $env:CARGO_PROFILE_RELEASE_DEBUG = '1'
cargo build --release --locked -p axcel_io --example stress
samply record target\release\examples\stress.exe run target\perf\made-100000.xlsx --runs 1
Remove-Item Env:CARGO_PROFILE_RELEASE_STRIP, Env:CARGO_PROFILE_RELEASE_DEBUG
```

samply may need an administrator's terminal: ask the user to run it there.
Without it, time the parts with `std::time::Instant` and take the timing out
again afterwards.

What has paid off so far: working something out once instead of for every
row or cell, looking up instead of searching, moving many cells in one go
instead of one by one, sharing between copies of a formula, and going over
rows on several threads.

## 6. Change, check, keep or drop

For each change:

1. Write a test that holds the behaviour, and fails if the change breaks it.
   For a sort, a filter or a row edit, include undo and redo.
2. Make the change, as small as it can be.
3. Run the tests of the crates it touches, for example
   `cargo test --locked -p axcel_core -p axcel_io`.
4. Measure again:

   ```powershell
   powershell -ExecutionPolicy Bypass -File tools\perf\windows.ps1 -Label after -Against before
   ```

5. Keep it only if it is clearly faster or lighter, nothing else is marked
   `SLOWER`, and there are no wrong results. Then commit, with the numbers,
   and measure the next change against this one.

Stop when what is left is small, or needs a decision from the user, such as a
new dependency or a change in behaviour.

## 7. Finish

1. Run all of step 2 again, and step 3 as `-Label final -Against before`.
2. Add what users will notice to `CHANGELOG.md`, under `## [Unreleased]`.
   Update [architecture.md](architecture.md) if you changed how something
   works, and [limitations.md](limitations.md) if a limit went away.
3. To give the user something to install, run `tools/bundle/windows.sh` in Git
   Bash. It needs Inno Setup 6.
4. Report to the user, in plain words:
   - the PC it was measured on, from `machine.txt`
   - the table from `target\perf\final\compared.md`
   - what you changed and why, and what you tried and dropped
   - bugs you found, fixed or not
   - what you could not check, and what you would do next
5. Ask before pushing the branch, opening a pull request or making a release.
   A release is a `vX.Y.Z` tag that matches the version in `Cargo.toml`; it
   builds and publishes for both Windows and macOS, so the Mac tests must pass
   too.
