# What to fix after 0.3.5

Found by testing the released 0.3.5 on Windows 11 (i3-1315U, 16 GB) on
2026-12-27, with real key presses. Line numbers are those of `e2e813a`.
The fixes below came from reading the code. **All are in 0.3.6**, each but
the memory with a test. The memory is less on a Mac; neither it nor the times
have been measured on Windows again.

## To do

- [x] 1. Pasting a copy of the whole sheet takes 12 seconds
- [x] 2. Esc does not close a message that has only an OK button
- [x] 3. Alt, H, V, V does not paste values
- [x] 4. Lower priority: memory held once a large file is open
- [x] 5. Check by hand: F3 and Ctrl+Backspace (F3 worked; Ctrl+Backspace did not)

## 1. Pasting a copy of the whole sheet takes 12 seconds

**To see it:** open a workbook of 1.4 million cells (`stress make`, 100,000
rows), press Ctrl+A twice, Ctrl+C, Ctrl+V.

| Selected before copying | 0.3.4 | 0.3.5 |
| --- | ---: | ---: |
| The data only (Ctrl+Home, Ctrl+Shift+End) | 3.0-3.8 s | 1.4-1.8 s |
| The whole sheet | not finished after 5 minutes | 12.3 s, 82 s of processor time |

**Cause:** `GridState::pasted_inputs`, `crates/axcel/src/state/clipboard.rs:1143`.
It goes through every row and column of `clip.source`, empty ones too:

- line 1173 lists every row of the source, 1,048,576 of them;
- line 1190 goes through every column for each, 16,384 of them;
- line 1208 asks `book.is_occupied` about each empty cell.

That is 17 billion cells for a whole sheet. 0.3.5 shares the work between
threads, which shortens the wait but leaves the work. Copying whole columns or
rows should suffer from it too, in proportion (not timed).

**Fix:** go only as far as there is something to paste or to clear. For each
origin, the last row and column needed are the larger of:

- the last row and column of the copied cells (`source_cells`), and
- the last used row and column of the sheet pasted on (`book.used_range(sheet)`),
  taken back to the source by `origin` and `clip.source.start`.

Beyond both, the source has nothing to paste and the destination nothing to
clear, and an operation (Add, Multiply) on two blanks leaves a blank. Cap both
at `clip.source.end`. `copy_lines` in the same file already limits its rows by
`used_range` in this way.

**Keep working:** a blank in the copy still clears an occupied cell it lands
on, unless Skip Blanks is on; also when the sheet pasted on has data further
down or right than the copy.

**Test to add:** copy a whole sheet holding a few cells, paste it on a sheet
with data beyond them, and check that this data is cleared. It should finish
at once.

## 2. Esc does not close a message that has only an OK button

**To see it:** press F7 on a sheet with no mistakes ("Spelling check
complete."), Alt+F8 or Shift+F7, then Esc. The message stays, and every key but
Enter and Space is ignored. In Excel, Esc closes it.

**Cause:** `step`, `crates/axcel/src/workbook/prompt.rs:118`. Escape answers the
Cancel button, and does nothing where there is none:

```rust
"escape" => cancel.map_or(Step::Nothing, Step::Answer),
```

**Fix:** with a single button, Escape answers it:

```rust
"escape" => match cancel {
    Some(at) => Step::Answer(at),
    None if count == 1 => Step::Answer(0),
    None => Step::Nothing,
},
```

Two or more buttons without a Cancel should stay open as now: the test at line
332 says so, and choosing for the user there would be wrong.

**Test to add,** beside it:

```rust
assert_eq!(step(1, 0, None, "escape", false), Step::Answer(0));
```

The note at the top of the file ("Escape answers Cancel where there is one")
needs the same addition.

## 3. Alt, H, V, V does not paste values

**To see it:** copy a cell, go to another, tap Alt, then H, V, V. The Paste menu
opens and stays open. In Excel the second V pastes the values.

**Cause:** the Paste menu has no entry in `LETTERS`,
`crates/axcel/src/ribbon/letters.rs`, so `access_keys_given`
(`crates/axcel/src/workbook/menu.rs`) picks its letters. Paste Values gets P,
the first letter of its first word, and nothing gets V.

**Fix:** give the menu Excel's letters:

```rust
(
    "home.clipboard.paste",
    &[
        ("Paste Special", 's'),
        ("Paste Values", 'v'),
        ("Paste Formats", 'r'),
        ("Paste Transposed", 't'),
    ],
),
```

V, S and T are Excel's as far as we know; R is Excel's for Formatting. The
other letters in that file were read from Excel itself, so check these there
too.

**Test to add:** `alt-h v v` after a copy pastes the value, in
`crates/axcel/src/workbook/ribbon_view/tests.rs`.

## 4. Lower priority: memory held once a large file is open

With 7 million cells open, in megabytes:

| | 0.3.1 | 0.3.4 | 0.3.5 |
| --- | ---: | ---: | ---: |
| Held once open | 740-827 | 1,446 | 1,168 |
| The most while opening | about 2,200 | 1,779 | 1,412 |

0.3.5 is better than 0.3.4, but still holds more than 0.3.1. It did not fall in
the ten seconds after opening. mimalloc came in between and may be keeping
freed memory, which is a guess: measure with and without it before changing
anything.

## 5. Check by hand

- **F3 (Paste Name)** answered "The workbook has no names to paste." The list
  itself was not seen: the test workbook had no names.
- **Ctrl+Backspace** should scroll back to the active cell. Not tested.

## Not a fault of Axcel

**Ctrl+Shift+0** did not unhide columns here. Windows can take this key before
Axcel gets it; [docs/shortcuts.md](docs/shortcuts.md) says how to free it.

## What already works

- The other shortcuts reported against 0.3.4, among them Ctrl+-, Ctrl+Shift+=,
  Ctrl+Q, Ctrl+Shift+-, Ctrl+G and Ctrl+A.
- All 1.4 million cells were as they should be after editing, sorting, pasting,
  filling, clearing, undoing and saving.
- Speed on this PC, two runs of each version, 1.4 million cells unless noted:

| | 0.3.4 | 0.3.5 |
| --- | ---: | ---: |
| Open | 2.0-2.1 s | 0.85-1.1 s |
| Open 7 million cells | 10.7 s | 3.8 s |
| Save | 2.7 s | 0.26 s |
| Sort | 0.94 s | 0.81-0.84 s |
| Insert a row | 0.40-0.43 s | 0.29 s |
| Fill down | 1.3-1.6 s | 0.6-0.8 s |
| Undo a paste or a fill | 2.1-2.4 s | almost at once |

Before releasing, run `just ci`.
