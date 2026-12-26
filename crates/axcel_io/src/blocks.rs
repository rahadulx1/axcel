//! Reading a large sheet on several threads.
//!
//! The rows of a sheet can be read apart from each other, but for shared
//! formulas, whose first cell says what the others hold. So a sheet's XML
//! is cut where rows start as it inflates, each block is read on a thread
//! of its own, and what they hold goes into the book in the order of the
//! file on one thread more, which is where shared formulas are put
//! together ([`Shared`](crate::cells::Shared)).
//!
//! Only where nothing can go wrong is a sheet cut: before a `<row>` that
//! says its number, in a part with no comments or literal sections, which
//! could hold anything. The rest, which for a small or an unusual sheet is
//! all of it, is read as it comes by [`read_sheet`].

use std::io::{BufRead, BufReader, Read};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};

use axcel_core::threads::thread_count;

use crate::cells::{CellRecord, SharedStrings, SheetRead, read_rows, read_sheet};

/// About how much of a sheet is read together.
const BLOCK: usize = 512 << 10;
/// A sheet with no place to cut in this much is not cut.
const LONGEST_ROW: usize = 16 * BLOCK;

/// Reads a worksheet: `prepare` makes something of each cell with a value
/// or a formula, on any thread, and `fill` takes those in the order the
/// file has them. Stops at the first error `fill` returns.
pub(crate) fn read_in_blocks<T: Send, E: Send>(
    source: &mut dyn BufRead,
    strings: &SharedStrings,
    prepare: &(dyn Fn(&CellRecord<'_>) -> T + Sync),
    fill: &mut (dyn FnMut(T) -> Result<(), E> + Send),
) -> Result<SheetRead, E> {
    read_blocks_of(source, strings, prepare, fill, BLOCK, thread_count())
}

fn read_blocks_of<T: Send, E: Send>(
    source: &mut dyn BufRead,
    strings: &SharedStrings,
    prepare: &(dyn Fn(&CellRecord<'_>) -> T + Sync),
    fill: &mut (dyn FnMut(T) -> Result<(), E> + Send),
    block: usize,
    threads: usize,
) -> Result<SheetRead, E> {
    let mut cutter = Cutter {
        source,
        block,
        head: Vec::new(),
        ahead: Vec::new(),
        failed: None,
    };
    let first = if threads > 1 { cutter.next() } else { None };
    let mut out = SheetRead::default();
    if let Some(first) = first {
        out = read_cut(first, &mut cutter, strings, prepare, fill, threads)?;
    }
    // The rest: what is after the last cut, or everything.
    let Cutter {
        source,
        head,
        ahead,
        failed,
        ..
    } = cutter;
    let rest = ahead.as_slice().chain(Failed(failed)).chain(source);
    let rest: &mut dyn Read = match out.broken {
        // What comes after damage is not read.
        true => &mut std::io::empty(),
        false => &mut { rest },
    };
    let mut rest = BufReader::with_capacity(64 << 10, head.as_slice().chain(rest));
    let last = read_sheet(&mut rest, strings, &mut |cell| fill(prepare(cell)))?;
    out.append(last);
    Ok(out)
}

/// A block read: what it holds, and what is left for other readers.
type Block<T> = (Vec<T>, SheetRead);

fn read_cut<T: Send, E: Send>(
    first: Vec<u8>,
    cutter: &mut Cutter<'_>,
    strings: &SharedStrings,
    prepare: &(dyn Fn(&CellRecord<'_>) -> T + Sync),
    fill: &mut (dyn FnMut(T) -> Result<(), E> + Send),
    threads: usize,
) -> Result<SheetRead, E> {
    let (jobs, waiting) = channel::<(Vec<u8>, SyncSender<Block<T>>)>();
    let waiting = Mutex::new(waiting);
    // As many blocks at a time as keeps every thread busy, so a sheet far
    // larger than memory's share of it is never held as text.
    let (order, blocks) = sync_channel::<Receiver<Block<T>>>(2 * threads);
    std::thread::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(|| {
                loop {
                    let next = waiting.lock().expect("no thread panics holding it").recv();
                    let Ok((xml, done)) = next else { return };
                    let mut cells = Vec::new();
                    let read = read_rows(&xml, strings, &mut |cell| cells.push(prepare(cell)));
                    // Nobody waits for it once filling has failed.
                    let _ = done.send((cells, read));
                }
            });
        }
        let filling = scope.spawn(move || {
            let mut out = SheetRead::default();
            for block in blocks {
                let Ok((cells, read)) = block.recv() else {
                    break;
                };
                for cell in cells {
                    fill(cell)?;
                }
                out.append(read);
                if out.broken {
                    break;
                }
            }
            Ok(out)
        });
        let mut next = Some(first);
        while let Some(xml) = next {
            let (done, block) = sync_channel(1);
            // Filling has stopped, at an error or at damage.
            if order.send(block).is_err() || jobs.send((xml, done)).is_err() {
                break;
            }
            next = cutter.next();
        }
        drop((order, jobs));
        filling
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Cuts blocks of rows off a sheet's XML.
struct Cutter<'a> {
    source: &'a mut dyn BufRead,
    block: usize,
    /// The sheet up to its rows, once a block was cut off.
    head: Vec<u8>,
    /// What was read of the source and not cut off yet.
    ahead: Vec<u8>,
    /// The error the source ended with.
    failed: Option<std::io::Error>,
}

impl Cutter<'_> {
    /// The next block: whole rows, the first of which says its number.
    /// `None` when the rest is not to be cut.
    fn next(&mut self) -> Option<Vec<u8>> {
        loop {
            let wanted = self.block.saturating_sub(self.ahead.len()).max(64 << 10);
            let mut more = Read::take(&mut *self.source, wanted as u64);
            match more.read_to_end(&mut self.ahead) {
                Ok(0) => return None,
                Ok(_) => {}
                Err(e) => {
                    self.failed = Some(e);
                    return None;
                }
            }
            if self.ahead.len() < self.block {
                continue;
            }
            if let Some(cut) = last_row(&self.ahead) {
                return self.cut(cut);
            }
            if self.ahead.len() > LONGEST_ROW {
                return None;
            }
        }
    }

    fn cut(&mut self, cut: usize) -> Option<Vec<u8>> {
        const OPEN: &[u8] = b"<sheetData>";
        let start = match self.head.is_empty() {
            true => find(&self.ahead[..cut], OPEN)? + OPEN.len(),
            false => 0,
        };
        // Comments and the like, or the end of the rows.
        let block = &self.ahead[..cut];
        if find(block, b"<!").is_some() || find(block, b"</sheetData").is_some() {
            return None;
        }
        let rest = self.ahead.split_off(cut);
        let mut block = std::mem::replace(&mut self.ahead, rest);
        if start > 0 {
            self.head = block.drain(..start).collect();
        }
        Some(block)
    }
}

/// Where the last row that says its number starts, other than at the
/// start of `xml`.
fn last_row(xml: &[u8]) -> Option<usize> {
    const ROW: &[u8] = b"<row ";
    let mut end = xml.len();
    loop {
        let at = xml[..end].windows(ROW.len()).rposition(|w| w == ROW)?;
        if at == 0 {
            return None;
        }
        // Its start tag must be there whole.
        let numbered = xml[at..]
            .iter()
            .position(|b| *b == b'>')
            .is_some_and(|len| {
                let tag = &xml[at..at + len];
                find(tag, b" r=\"").is_some_and(|r| matches!(tag.get(r + 4), Some(b'1'..=b'9')))
            });
        if numbered {
            return Some(at);
        }
        end = at;
    }
}

fn find(text: &[u8], what: &[u8]) -> Option<usize> {
    let mut from = 0;
    loop {
        from += text[from..].iter().position(|b| *b == what[0])?;
        if text[from..].starts_with(what) {
            return Some(from);
        }
        from += 1;
    }
}

/// Fails once with the error it holds, if any, and is then at its end.
struct Failed(Option<std::io::Error>);

impl Read for Failed {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        self.0.take().map_or(Ok(0), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Seen = Vec<(u32, u32, Option<String>, Option<String>)>;

    /// The cells of a sheet, and what was left for other readers.
    fn read(xml: &str, block: usize, threads: usize) -> (Seen, SheetRead) {
        let mut seen = Vec::new();
        let read = read_blocks_of::<_, ()>(
            &mut xml.as_bytes(),
            &SharedStrings::default(),
            &|cell| {
                let value = cell.value.as_ref().map(|v| format!("{v:?}"));
                let formula = cell.formula.clone().or_else(|| {
                    let shared = cell.shared.as_ref()?;
                    Some(format!("{shared:?}"))
                });
                (cell.row, cell.col, value, formula)
            },
            &mut |cell| {
                seen.push(cell);
                Ok(())
            },
            block,
            threads,
        )
        .unwrap();
        (seen, read)
    }

    fn rows(count: u32) -> String {
        (1..=count)
            .map(|r| {
                let height = if r % 7 == 0 { " ht=\"30\"" } else { "" };
                format!(
                    "<row r=\"{r}\"{height}><c r=\"A{r}\" s=\"{}\"><v>{r}</v></c>\
                     <c r=\"B{r}\"><f t=\"shared\" si=\"0\"/><v>2</v></c><c><v>9</v></c></row>",
                    r % 3
                )
            })
            .collect()
    }

    #[test]
    fn cut_sheets_read_as_whole_ones() {
        let plain = rows(300);
        let commented = plain.replacen("<row r=\"150\"", "<!-- <row r=\"9\"> --><row r=\"150\"", 1);
        // Rows without a number go on from the one above.
        let unnumbered = plain.replace(" r=\"15", " x=\"15");
        let damaged = plain.replacen("<row r=\"200\">", "<row r=\"200\"></", 1);
        for (what, rows) in [
            ("plain", &plain),
            ("commented", &commented),
            ("unnumbered", &unnumbered),
            ("damaged", &damaged),
        ] {
            let xml = format!(
                "<worksheet><cols/><sheetData>{rows}</sheetData><mergeCells>\
                 <mergeCell ref=\"A1:B1\"/></mergeCells></worksheet>"
            );
            let (cells, whole) = read(&xml, BLOCK, 1);
            assert!(cells.len() > 300, "{what}");
            for block in [200, 1000, 5000, 20_000] {
                let (cut_cells, cut) = read(&xml, block, 4);
                let same = cut_cells.iter().zip(&cells).take_while(|(a, b)| a == b);
                let same = same.count();
                assert_eq!(cut_cells.get(same), cells.get(same), "{what} by {block}");
                assert_eq!(cut_cells.len(), cells.len(), "{what} by {block}");
                assert_eq!(cut.rows, whole.rows, "{what} by {block}");
                assert_eq!(cut.styles, whole.styles, "{what} by {block}");
                // An end tag too many does not cut off what is after the rows.
                if what != "damaged" {
                    assert_eq!(cut.skeleton, whole.skeleton, "{what} by {block}");
                }
            }
        }
    }

    #[test]
    fn an_error_filling_stops_the_reading() {
        let xml = format!(
            "<worksheet><sheetData>{}</sheetData></worksheet>",
            rows(500)
        );
        let mut taken = 0;
        let read = read_blocks_of(
            &mut xml.as_bytes(),
            &SharedStrings::default(),
            &|cell| cell.row,
            &mut |row| {
                taken += 1;
                if row == 90 { Err("full") } else { Ok(()) }
            },
            500,
            4,
        );
        assert_eq!(read.err(), Some("full"));
        assert_eq!(taken, 90 * 3 + 1);
    }

    #[test]
    fn an_error_of_the_source_reaches_the_reader_in_its_place() {
        let xml = format!("<worksheet><sheetData>{}", rows(100));
        let failed = Failed(Some(std::io::Error::other("damaged")));
        let mut source = BufReader::new(xml.as_bytes().chain(failed));
        let mut taken = 0;
        let read = read_blocks_of::<_, ()>(
            &mut source,
            &SharedStrings::default(),
            &|_| (),
            &mut |()| {
                taken += 1;
                Ok(())
            },
            500,
            4,
        );
        assert!(read.unwrap().skeleton.starts_with("<worksheet><sheetData>"));
        assert_eq!(taken, 300);
    }
}
