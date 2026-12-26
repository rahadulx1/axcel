# Testing Axcel on Windows

A check by hand of a release on a real Windows PC, about 20 minutes. The
automated tests and the installer run on Windows for every release; what
they cannot judge is how the app looks and feels, so that is what this is
for.

You need 64-bit Windows 10 or 11. Excel is not needed, but helps to compare.
Work on copies of your files, not the originals.

## 1. Download and check

1. Open the [latest release](https://github.com/rahadulx1/axcel/releases/latest)
   and download `axcel-<version>-windows-x86_64-setup.exe` and `SHA256SUMS`.
2. In PowerShell, in the download folder:

   ```powershell
   Get-FileHash .\axcel-*-setup.exe -Algorithm SHA256
   Get-Content .\SHA256SUMS
   ```

   The two hashes for the setup file must be the same (capitals do not
   matter). If they differ, delete the file and download it again.

## 2. Install and start

| Do | Expect |
| --- | --- |
| Run the setup file | "Windows protected your PC", because the build is not signed. Choose **More info**, then **Run anyway** |
| Finish the setup | It does not need an administrator |
| Start Axcel from the Start menu | An empty workbook, with text that is sharp and not cut off |
| Move the window to a screen with another scaling, if you have one | Text and icons stay sharp |

To try it without installing, unzip `axcel-<version>-windows-x86_64.zip` and
run `axcel.exe`.

## 3. Make test data

This writes a file of 100,000 orders to your desktop:

```powershell
$r = [Random]::new(42)
$regions = 'North','South','East','West','Central'
$rows = foreach ($i in 1..100000) {
  '{0},{1},user{2}@example.com,{3},{4}' -f $i, $regions[$r.Next(5)], $r.Next(100000), $r.Next(1, 50), $r.Next(5, 500)
}
$file = Join-Path ([Environment]::GetFolderPath('Desktop')) 'axcel-test.csv'
[IO.File]::WriteAllLines($file, [string[]](@('ID,Region,Email,Quantity,Price') + $rows))
```

Open it in Axcel with **Ctrl+O**. A Text Import window shows a preview: choose
**Load**.

## 4. What to try

Tick each one, and note any that behaves otherwise.

**Filter**

- [ ] Click a cell in the data, press **Ctrl+Shift+L**: every heading gets an arrow.
- [ ] Click the arrow of Region, clear **(Select All)**, tick North, OK: only North shows. With column E selected, the count on the status bar is of the rows that show.
- [ ] With North still filtered, select a few prices, press **Delete**, then clear the filter: the prices in the rows that were hidden are still there. **Ctrl+Z** brings the others back.
- [ ] Copy a few filtered rows and paste them on a new sheet: only the rows that showed arrive.
- [ ] Click the arrow of Email, type `user12` in the search box, OK: only emails with `user12` show, at once.
- [ ] **Data > Clear**: every row is back. **Home > Sort & Filter > Clear** does the same.

**Column widths**

- [ ] Press **Ctrl+A**, then double-click the line between the headings A and B: every column fits its contents.
- [ ] **Ctrl+Z** puts the widths back.

**Copy and paste**

- [ ] Copy cells with **Ctrl+C**: the dashed outline moves. **Esc** removes it.
- [ ] **Ctrl+V** pastes them. Copy between Axcel and Notepad, and Excel if you have it.

**Formulas**

- [ ] In F1 type `Total`, in F2 type `=D2*E2`, then double-click the small square at the corner of F2: the column fills down.
- [ ] In H1 type `=SUM(F2:F100001)`. Change a quantity: H1 changes at once.
- [ ] In H2 type `=SUMIFS(F2:F100001,B2:B100001,"North")`.

**Sort**

- [ ] Click a cell in F, **Data > Sort Z to A**: about a second, and H1 stays the same.
- [ ] **Ctrl+Z** puts the order back.

**Dark mode**

- [ ] **File > Office Theme > Black**: the ribbon and the cells are dark, and all text is readable.
- [ ] Untick **View > Dark Cells**: the cells are white, the ribbon stays dark. Tick it again.

**Charts and PivotTables**

- [ ] Select A1:B10 of a small table, **Insert** a column chart. Move and resize it.
- [ ] **Insert > PivotTable** from the orders, Region in rows, Total in values.

**Save**

- [ ] **Ctrl+S** as `axcel-test.xlsx`, close Axcel, open the file again: values, widths, filter and chart are as you left them.
- [ ] Open the file in Excel, if you have it: no repair message.

**Closing**

- [ ] Change a cell and close the window: Axcel asks whether to save.
- [ ] Change a cell, wait a minute, end Axcel in Task Manager, start it again: it offers the unsaved work.

## 5. Your own large workbook

Open a copy of the largest workbook you have, and compare it with Excel:

1. The totals on its summary sheet are the same.
2. Time opening, sorting, filtering and saving. In Task Manager, note the memory.
3. Scroll with the wheel and by dragging the scroll bar: it does not stutter.

For scale, on an Apple M2 with 8 GB, a workbook of 3 million cells and
950,000 formulas opens in about 3 seconds, sorts 100,000 rows of 20 columns
in under 2 and saves in about 5.

## 6. Report a problem

[Open an issue](https://github.com/rahadulx1/axcel/issues/new) with:

- the Axcel version, and the Windows version (`winver`)
- the screen scaling (Settings > System > Display) and the graphics card
- what you did, what you expected, what happened, and a screenshot
- the file, only if it holds nothing private: issues are public

If Axcel closed by itself, include the last lines of its crash report:

```powershell
Get-Content "$env:APPDATA\axcel\recovery\crash.log" -Tail 5
```

If it does not start at all, look in Event Viewer > Windows Logs >
Application for an error naming `axcel.exe`, and include its text.

[Known limitations](limitations.md) lists what is missing already.

## 7. Remove it

Settings > Apps > Installed apps > Axcel > Uninstall. Settings and recovery
copies stay in `%APPDATA%\axcel`; delete that folder to remove them too.
