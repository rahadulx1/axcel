<img src="assets/icon/hicolor/128.png" width="96" alt="">

# Axcel

A fast, native spreadsheet for macOS and Windows, written in Rust. It opens
your Excel files, computes what Excel computes, and keeps what is in the file
when it saves.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/dark.png">
  <img alt="A workbook with a table, formulas, conditional formatting and a stacked column chart" src="assets/screenshots/light.png">
</picture>

<sub>The interface on Windows, pictured in ZCEL, which Axcel is a fork of.</sub>

> **Early software.** Keep a copy of workbooks that matter, and read
> [Known limitations](docs/limitations.md) first: it lists what is missing and
> what can be lost on save.

## Download

From the [latest release](https://github.com/rahadulx1/axcel/releases/latest):

- **macOS** (Apple silicon and Intel): the `.dmg`. Drag Axcel to Applications.
- **Windows** (64-bit): the `-setup.exe`, or the `.zip` to run without installing.

The builds are not signed with a paid certificate, so the system warns the
first time. On macOS, try to open it, then choose Open Anyway in System
Settings > Privacy & Security. On Windows, choose More info > Run anyway.
`SHA256SUMS` in the release lets you check the download.

## What it does

- 514 worksheet functions, dynamic arrays, LET and LAMBDA, structured
  references ([the list](docs/functions.md))
- Charts, PivotTables, tables, sparklines, conditional formatting, data
  validation, filters, subtotals, Goal Seek
- `.xlsx`, `.xlsm`, `.csv` and `.tsv`, and `.xls`, `.xlsb` and `.ods` to read
- Advanced Filter, Flash Fill, Text to Columns, Remove Duplicates, data tables
- Workbooks encrypted with a password, which stay encrypted
- What it does not model, such as VBA projects, is kept in the file
- Saves that are checked on disk before they replace your file, and recovery
  of unsaved work

It does not run macros, and it does not do everything Excel does.

## Large files

One run each on an Apple M2 with 8 GB of memory:

| | 10 million values | 1 million formulas, 2 million values |
| --- | --- | --- |
| Open | 3.9 s | 3.1 s |
| Recalculate everything | | 0.35 s |
| Fit every column | 1.1 s | |
| Insert a row in the middle | 0.17 s | 0.75 s |
| Save | 9.0 s | 5.9 s |
| Memory once open | 620 MB | 940 MB |

## Building

Rust 1.89 or newer:

```sh
cargo run --release -- book.xlsx
cargo test --workspace
```

On a Mac without the full Xcode, add `--features gpui_platform/runtime_shaders`.
`tools/bundle/macos.sh --dmg` makes the Mac app and `tools/bundle/windows.sh`
the Windows installer. The code also builds on Linux, but no Linux release is
made or tested by hand.

| Crate | Purpose |
| --- | --- |
| [`crates/axcel`](crates/axcel) | The desktop app, drawn with [GPUI](https://gpui.rs) |
| [`crates/axcel_core`](crates/axcel_core) | The engine: cells, formulas, recalculation |
| [`crates/axcel_io`](crates/axcel_io) | File formats |

More for contributors: [architecture](docs/architecture.md),
[keyboard shortcuts](docs/shortcuts.md), [how fast it is](docs/performance.md),
[testing on Windows](docs/testing-on-windows.md),
[optimising on Windows with Claude Code](docs/optimize-on-windows.md), [testing against
Excel](tools/oracle/README.md), [changelog](CHANGELOG.md). Report security
problems privately, as [SECURITY.md](SECURITY.md) describes.

## Credits

Axcel is a fork of [**ZCEL**](https://github.com/RAGTUX-COM/ZCEL) by the zcel
authors, who wrote nearly all of it: the engine, the file formats and the
interface. Its history is in its own repository. The changes made since are in the
[changelog](CHANGELOG.md).

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option, as ZCEL.
Icons are from Microsoft's Fluent UI System Icons
([MIT](assets/icons/fluent/LICENSE)); some of those in `assets/icons/axcel/`
are [composed from them](assets/icons/axcel/SOURCE).

Axcel is an independent project, not affiliated with, endorsed or sponsored by
Microsoft. Microsoft and Excel are trademarks of Microsoft Corporation.
