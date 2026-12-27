//! What another program put on the system clipboard beside plain text: the
//! cells as Excel's "XML Spreadsheet" or as HTML. GPUI's clipboard has only
//! text and images, so the system is asked here. What it gives is read by
//! `axcel_io::pasted`; it can be of any origin.
#![allow(unsafe_code)]
// Elsewhere nothing is read.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]

use gpui::App;

use crate::state::Clip;

/// More than this is left alone, and its text pasted.
#[cfg(any(target_os = "macos", windows))]
const MOST_BYTES: usize = 1 << 29;

/// The cells, as their program describes them.
#[derive(Clone)]
pub(super) enum Formatted {
    Xml(String),
    Html(String),
}

impl Formatted {
    /// The cells as a copy to paste, with their plain `text`; `None` when
    /// there are none in it.
    pub(super) fn clip(self, text: &str) -> Option<Clip> {
        let pasted = match self {
            Self::Xml(xml) => axcel_io::pasted::from_xml(&xml),
            Self::Html(html) => axcel_io::pasted::from_html(&html),
        };
        pasted.map(|p| Clip::from_pasted(p, text))
    }
}

/// What tests say is on the clipboard: the system's is never read there.
#[cfg(test)]
pub(super) struct TestClipboard(pub(super) Option<Formatted>);

#[cfg(test)]
impl gpui::Global for TestClipboard {}

/// Formatted cells on offer, not read yet.
pub(super) enum Offer {
    #[cfg(not(test))]
    System(system::Offer),
    #[cfg(test)]
    Test(Formatted),
}

impl Offer {
    /// The cells. The program they were copied in may only now write them
    /// out, which takes a while for many: not for the window's thread.
    pub(super) fn read(self) -> Option<Formatted> {
        match self {
            #[cfg(not(test))]
            Self::System(offer) => offer.read(),
            #[cfg(test)]
            Self::Test(formatted) => Some(formatted),
        }
    }
}

/// Whether the clipboard has formatted cells, or may have: HTML can turn
/// out to hold none.
#[cfg(test)]
pub(super) fn offered(cx: &App) -> Option<Offer> {
    let test = cx.try_global::<TestClipboard>()?;
    test.0.clone().map(Offer::Test)
}

/// Whether the clipboard has formatted cells, or may have: HTML can turn
/// out to hold none.
#[cfg(not(test))]
pub(super) fn offered(_: &App) -> Option<Offer> {
    // Timed commands leave the user's clipboard alone.
    if super::frames::timing_commands() {
        return None;
    }
    system::offered().map(Offer::System)
}

#[cfg(any(target_os = "macos", windows, test))]
fn text_of(bytes: &[u8]) -> String {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|b| of(*b));
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    };
    match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::Formatted;

    pub(crate) struct Offer;

    impl Offer {
        pub(crate) fn read(self) -> Option<Formatted> {
            None
        }
    }

    pub(crate) fn offered() -> Option<Offer> {
        None
    }
}

#[cfg(target_os = "macos")]
mod system {
    use objc2_app_kit::{NSPasteboard, NSPasteboardType, NSPasteboardTypeHTML};

    use super::{Formatted, MOST_BYTES, text_of};

    /// AppKit's pasteboard is the main thread's to read, so it is read at
    /// once.
    pub(crate) struct Offer(Formatted);

    impl Offer {
        pub(crate) fn read(self) -> Option<Formatted> {
            Some(self.0)
        }
    }

    #[cfg(not(test))]
    pub(crate) fn offered() -> Option<Offer> {
        offered_on(&NSPasteboard::generalPasteboard())
    }

    pub(crate) fn offered_on(board: &NSPasteboard) -> Option<Offer> {
        let read = |kind: &NSPasteboardType| {
            let data = board.dataForType(kind)?.to_vec();
            (!data.is_empty() && data.len() <= MOST_BYTES).then(|| text_of(&data))
        };
        let types = board.types()?;
        // Excel names it as on Windows, if it offers it.
        let xml = types.iter().find(|t| {
            let name = t.to_string().to_ascii_lowercase();
            name.contains("xml") && name.contains("spreadsheet") && !name.contains("openxml")
        });
        if let Some(xml) = xml
            .and_then(|t| read(&t))
            .filter(|x| x.contains("Workbook"))
        {
            return Some(Offer(Formatted::Xml(xml)));
        }
        // SAFETY: a constant string of AppKit's.
        let html = read(unsafe { NSPasteboardTypeHTML })?;
        // Most HTML copied is text, with no cells to look for.
        html.to_ascii_lowercase()
            .contains("<table")
            .then_some(Offer(Formatted::Html(html)))
    }
}

#[cfg(windows)]
mod system {
    use std::time::Duration;

    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    use super::{Formatted, MOST_BYTES, text_of};

    /// The clipboard as it was when the paste was asked for.
    pub(crate) struct Offer {
        sequence: u32,
        format: u32,
        xml: bool,
    }

    /// The number Windows has for a format by its name, the same for all
    /// programs.
    fn format(name: &str) -> u32 {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: `name` ends with a zero and outlives the call.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    }

    pub(crate) fn offered() -> Option<Offer> {
        // SAFETY: the calls take no pointers.
        let has = |format: u32| format != 0 && unsafe { IsClipboardFormatAvailable(format) } != 0;
        let sequence = unsafe { GetClipboardSequenceNumber() };
        [("XML Spreadsheet", true), ("HTML Format", false)]
            .into_iter()
            .map(|(name, xml)| (format(name), xml))
            .find(|(format, _)| has(*format))
            .map(|(format, xml)| Offer {
                sequence,
                format,
                xml,
            })
    }

    /// Closes the clipboard, which other programs wait for.
    struct Open;

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: this thread opened it.
            unsafe { CloseClipboard() };
        }
    }

    impl Offer {
        pub(crate) fn read(self) -> Option<Formatted> {
            // Another program may have it open for a moment.
            // SAFETY: no window is named, so the clipboard is this thread's.
            let open = (0..10).find_map(|i| {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(20));
                }
                (unsafe { OpenClipboard(std::ptr::null_mut()) } != 0).then_some(Open)
            })?;
            if unsafe { GetClipboardSequenceNumber() } != self.sequence {
                return None;
            }
            // SAFETY: the clipboard is open, and the memory is its own: it
            // is copied before it is closed, up to the size it has.
            let bytes = unsafe {
                let handle = GetClipboardData(self.format);
                if handle.is_null() {
                    return None;
                }
                let size = GlobalSize(handle);
                let start = GlobalLock(handle).cast::<u8>();
                if start.is_null() || size > MOST_BYTES {
                    return None;
                }
                let bytes = std::slice::from_raw_parts(start, size).to_vec();
                GlobalUnlock(handle);
                bytes
            };
            drop(open);
            let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
            // UTF-16 has zeros in it, and says that it is.
            let wide = bytes.starts_with(&[0xff, 0xfe]);
            let text = text_of(if wide { &bytes } else { &bytes[..end] });
            if self.xml {
                return Some(Formatted::Xml(text));
            }
            // Offsets come before the HTML itself.
            let html = &text[text.find('<')?..];
            Some(Formatted::Html(html.to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_read_in_the_encoding_it_says() {
        assert_eq!(text_of("é<table>".as_bytes()), "é<table>");
        assert_eq!(text_of(&[0xff, 0xfe, b'a', 0, 0xe9, 0]), "aé");
        assert_eq!(text_of(&[0xfe, 0xff, 0, b'a']), "a");
        assert_eq!(text_of(&[b'a', 0xff]), "a\u{fffd}");
        assert_eq!(text_of(&[]), "");
    }

    /// The formats go through a pasteboard of the test's own, as another
    /// program leaves them.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_pasteboard_gives_excels_formats() {
        use objc2_app_kit::NSPasteboard;
        use objc2_foundation::{NSData, NSString};

        let board = NSPasteboard::pasteboardWithUniqueName();
        let put = |kind: &str, text: &str| {
            let (kind, data) = (
                NSString::from_str(kind),
                NSData::with_bytes(text.as_bytes()),
            );
            assert!(board.setData_forType(Some(&data), &kind));
        };
        let read = || system::offered_on(&board).and_then(system::Offer::read);
        board.clearContents();
        put("public.utf8-plain-text", "a");
        assert!(read().is_none());
        put("public.html", "<p>a</p>");
        assert!(read().is_none());
        board.clearContents();
        put("public.html", "<TABLE><tr><td>é</TABLE>");
        assert!(matches!(read(), Some(Formatted::Html(h)) if h.contains('é')));
        put("XML Spreadsheet", "<Workbook/>");
        assert!(matches!(read(), Some(Formatted::Xml(x)) if x == "<Workbook/>"));
        board.clearContents();
    }

    /// The same on Windows, where there is but one clipboard: only the
    /// build server's is written.
    #[cfg(windows)]
    #[test]
    fn the_clipboard_gives_excels_formats() {
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW,
            SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{
            GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
        };

        if std::env::var_os("CI").is_none() {
            return;
        }
        let put = |formats: &[(&str, &str)]| {
            // SAFETY: the clipboard is opened first; each block is as long
            // as what is copied to it, and is the clipboard's once set.
            unsafe {
                assert_ne!(OpenClipboard(std::ptr::null_mut()), 0);
                EmptyClipboard();
                for (name, text) in formats {
                    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
                    let block = GlobalAlloc(GMEM_MOVEABLE, text.len() + 1);
                    let to = GlobalLock(block).cast::<u8>();
                    std::ptr::copy_nonoverlapping(text.as_ptr(), to, text.len());
                    to.add(text.len()).write(0);
                    GlobalUnlock(block);
                    let format = RegisterClipboardFormatW(name.as_ptr());
                    assert!(!SetClipboardData(format, block).is_null());
                }
                CloseClipboard();
            }
        };
        let read = || system::offered().and_then(system::Offer::read);
        put(&[]);
        assert!(read().is_none());
        let html = "Version:1.0\r\nStartHTML:0000000055\r\n<html><table><tr><td>é</table></html>";
        put(&[("HTML Format", html)]);
        assert!(
            matches!(read(), Some(Formatted::Html(h)) if h.starts_with("<html>") && h.contains('é'))
        );
        put(&[("HTML Format", html), ("XML Spreadsheet", "<Workbook/>")]);
        assert!(matches!(read(), Some(Formatted::Xml(x)) if x == "<Workbook/>"));
    }
}
