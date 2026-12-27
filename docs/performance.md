# How fast Axcel is

Measured on 2026-12-27 on an Apple M2 with 8 GB, the same day and with nothing
else running, for the two versions of each table. The workbook is the one `stress make`
writes: 1.4 million cells, 600,000 of them formulas. Windows is measured in
[windows-performance.md](windows-performance.md).

## 0.3.7 against 0.3.8

The commands take what they took (two runs each, one version after the other),
and so does the most memory they need: 1,573 MB against 1,558 for all of the
commands below in a row. What changed is how many large steps are taken back
at once. Filling one column of a sheet of 100,000 rows by 14 columns counts as
90 MB, where it counted as 280, and what the steps may take is an eighth of the
computer's memory, where on Windows it was an eighth of what was free.

A million cells copied in Excel are read in 1.0 s (73 MB of XML Spreadsheet) or
1.2 s (40 MB of HTML), in the background, before they are pasted.

## 0.3.6 against 0.3.7

In the app, on the same workbook, the commands take what they took. What
changed is undo: a large step is taken back at once for as many steps as an
eighth of the memory there is holds, where it was for the last four. Opening
the workbook of 1.4 million cells peaks at 378 to 392 MB where it peaked at 409
to 415 (two runs each).

## 0.3.5 against 0.3.6

As below, in the app, one run each, one after the other:

| Command | 0.3.5 | 0.3.6 |
| --- | ---: | ---: |
| Sort | 662 ms | 395 ms |
| Insert a row | 309 ms | 268 ms |
| Delete a row | 307 ms | 262 ms |
| Insert a column | 335 ms | 302 ms |
| Copy | 150 ms | 119 ms |
| Paste | 554 ms | 483 ms |
| Paste the cut | 830 ms | 737 ms |
| Calculate all | 265 ms | 239 ms |

The window was held for at most 48 ms at a time (0.3.5: 46). An open workbook
of 7 million cells holds 618 MB where it held 645, and at most 1,381 while
opening where it took 1,576; one of 1.4 million holds the same as before, and
peaks at 409 MB where it peaked at 373.

Subtotals of 200,000 rows in 20,000 groups, without the window: replacing them
takes 1.6 s where it took 58, removing them 0.2 s where it took 23.

## 0.3.4 against 0.3.5

In the app (`AXCEL_TIME_COMMANDS=1`), one run each, on everything in the sheet:

| Command | 0.3.4 | 0.3.5 |
| --- | ---: | ---: |
| Copy | 947 ms | 148 ms |
| Paste | 2,119 ms | 569 ms |
| Undo it | 472 ms | 7 ms |
| Paste values | 1,094 ms | 364 ms |
| Undo it | 1,779 ms | 3 ms |
| Cut | 964 ms | 155 ms |
| Paste the cut | 2,950 ms | 820 ms |
| Undo it | 1,958 ms | 3 ms |
| Fill down | 1,202 ms | 462 ms |
| Undo it | 1,926 ms | 2 ms |
| Delete contents | 747 ms | 418 ms |
| Undo it | 1,568 ms | 3 ms |
| Sort | 735 ms | 701 ms |
| Undo it | 620 ms | 28 ms |
| Insert a row | 329 ms | 330 ms |
| Undo it | 326 ms | 3 ms |
| Calculate all | 661 ms | 279 ms |

These run in the background. The window was held for at most 28 ms at a time,
where 0.3.4 held it for up to 54.

Without the window (`stress run`, the faster of two runs), and memory as macOS
counts it for the app:

| Step | 0.3.4 | 0.3.5 |
| --- | ---: | ---: |
| Open | 1,664 ms | 434 ms |
| Save | 2,436 ms | 213 ms |
| Open 7 million cells (one run) | 9.7 s | 2.5 s |
| Memory once open, 1.4 million cells | 414 MB | 180 MB |
| The most while opening | 420 MB | 370 MB |
| Memory once open, 7 million cells | 1,700 MB | 648 MB |
| The most while opening | 1,842 MB | 1,578 MB |

Undo is this fast for the last four large steps, as long as nothing else was
changed after them; older ones are undone cell by cell, as in 0.3.4.

Sorting and inserting are about as fast as before; only undoing them changed.
Where a file writes each formula out instead of sharing it, as openpyxl does,
opening gains less: 800,000 cells take 578 ms where they took 1,167.

## Against published times of other spreadsheets

**A rough guide only.** The times of others are their authors', from other
machines, older versions and other data; Axcel's are from
`cargo run --release -p axcel_io --example published` on the Mac above, on
made-up data of the same size. Nobody has run them side by side, Axcel's leave
out drawing the window, and we found no published times for copying and pasting
in today's Excel. To know, time the same workbook in both on one computer.

| Task | Published | Axcel 0.3.5 |
| --- | --- | ---: |
| Open 17 columns with formulas | [2020 study][study]: over a minute from 40,000 rows in Excel and 6,000 in LibreOffice Calc; about 40 s for 90,000 rows in Google Sheets | 0.3 s for 90,000 rows |
| Sort 17 columns with formulas | [2020 study][study]: over 0.5 s from fewer than 10,000 rows in all three | 0.6 s for 90,000 rows |
| Find and replace in them | [2020 study][study]: over 0.5 s above 10,000 rows in all three | 0.04 s for 90,000 rows |
| 1,200 SUMIFS, AVERAGEIFS and COUNTIFS over a million cells | [Microsoft][ms]: 20 s in Excel 2010, 8 s in Microsoft 365 version 2006, on four 2 GHz cores | 0.1 s; 0.3 s after a change to the column searched |
| 500 VLOOKUPs over a million rows | [Microsoft][ms]: 37 s in Excel 2010, 12 s in Excel 2016; versions since 1809 keep an index and are faster | 0.01 s; 0.04 s after a change to the column searched |

The formula times are so short because formulas that search the same column
share one index of it.

[study]: https://people.eecs.berkeley.edu/~adityagp/papers/spreadsheet_bench.pdf
[ms]: https://learn.microsoft.com/en-us/office/vba/excel/concepts/excel-performance/excel-performance-and-limit-improvements
