//! The system's own spelling checker, which knows the user's languages and
//! the words they have added: NSSpellChecker on macOS, ISpellChecker on
//! Windows (8 and later). Elsewhere there is none.
//!
//! Both count in UTF-16 units; what leaves this file is in bytes.
#![allow(unsafe_code)]

use std::ops::Range;

/// The bytes of `text` that the UTF-16 units `start..start + len` are.
#[cfg(any(target_os = "macos", windows, test))]
fn bytes(text: &str, start: usize, len: usize) -> Range<usize> {
    let at = |units: usize| {
        let mut seen = 0;
        text.char_indices()
            .find(|(_, c)| {
                let here = seen >= units;
                seen += c.len_utf16();
                here
            })
            .map_or(text.len(), |(i, _)| i)
    };
    at(start)..at(start + len)
}

#[cfg(target_os = "macos")]
mod system {
    use std::ops::Range;

    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSRange, NSString};

    use super::bytes;

    pub struct Dictionary {
        checker: objc2::rc::Retained<NSSpellChecker>,
        document: isize,
    }

    impl Dictionary {
        pub fn open() -> Option<Self> {
            Some(Self {
                checker: NSSpellChecker::sharedSpellChecker(),
                document: NSSpellChecker::uniqueSpellDocumentTag(),
            })
        }

        pub fn misspelt(&self, text: &str) -> Vec<Range<usize>> {
            let string = NSString::from_str(text);
            // Left to itself it guesses the language of each text, and
            // what is misspelt is a word in some language: "teh" is.
            let language = self.checker.language();
            let mut out = Vec::new();
            let mut from = 0;
            loop {
                // SAFETY: the word count is not asked for.
                let found = unsafe {
                    self.checker
                        .checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(
                            &string,
                            from,
                            Some(&language),
                            false,
                            self.document,
                            std::ptr::null_mut(),
                        )
                };
                if found.length == 0 {
                    return out;
                }
                out.push(bytes(text, found.location, found.length));
                from = (found.location + found.length) as isize;
            }
        }

        pub fn guesses(&self, word: &str) -> Vec<String> {
            let string = NSString::from_str(word);
            let range = NSRange::new(0, string.length());
            self.checker
                .guessesForWordRange_inString_language_inSpellDocumentWithTag(
                    range,
                    &string,
                    Some(&self.checker.language()),
                    self.document,
                )
                .map(|guesses| guesses.iter().map(|g| g.to_string()).collect())
                .unwrap_or_default()
        }

        pub fn learn(&self, word: &str) {
            self.checker.learnWord(&NSString::from_str(word));
        }
    }
}

#[cfg(windows)]
mod system {
    use std::ops::Range;

    use windows::Win32::Globalization::{ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree,
    };
    use windows::core::{HSTRING, PWSTR};

    use super::bytes;

    pub struct Dictionary {
        checker: ISpellChecker,
    }

    impl Dictionary {
        /// The checker of the user's language, or of English where Windows
        /// has none for it.
        pub fn open() -> Option<Self> {
            let own = sys_locale::get_locale().unwrap_or_default();
            // SAFETY: COM calls as documented, on the window's thread. That
            // COM is started already (GPUI starts it) is not an error.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let factory: ISpellCheckerFactory =
                    CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
                [own.as_str(), "en-US", "en-GB"].iter().find_map(|tag| {
                    let tag = HSTRING::from(*tag);
                    let known = factory.IsSupported(&tag).is_ok_and(|b| b.as_bool());
                    let checker = known.then(|| factory.CreateSpellChecker(&tag).ok())??;
                    Some(Self { checker })
                })
            }
        }

        pub fn misspelt(&self, text: &str) -> Vec<Range<usize>> {
            let mut out = Vec::new();
            // SAFETY: the string outlives the call, and each error is an
            // object of its own that is released when dropped.
            unsafe {
                let Ok(errors) = self.checker.Check(&HSTRING::from(text)) else {
                    return out;
                };
                loop {
                    let mut error = None;
                    if errors.Next(&mut error).is_err() {
                        break;
                    }
                    let Some(error) = error else { break };
                    if let (Ok(start), Ok(len)) = (error.StartIndex(), error.Length()) {
                        out.push(bytes(text, start as usize, len as usize));
                    }
                }
            }
            out
        }

        pub fn guesses(&self, word: &str) -> Vec<String> {
            let mut out = Vec::new();
            // SAFETY: each string returned is freed once, after it is read.
            unsafe {
                let Ok(guesses) = self.checker.Suggest(&HSTRING::from(word)) else {
                    return out;
                };
                loop {
                    let mut next = [PWSTR::null()];
                    let mut count = 0;
                    let _ = guesses.Next(&mut next, Some(&mut count));
                    if count == 0 || next[0].is_null() {
                        break;
                    }
                    out.extend(next[0].to_string());
                    CoTaskMemFree(Some(next[0].0 as *const _));
                }
            }
            // For a word it knows it suggests the word itself.
            out.retain(|g| g != word);
            out
        }

        pub fn learn(&self, word: &str) {
            // SAFETY: the string outlives the call.
            let _ = unsafe { self.checker.Add(&HSTRING::from(word)) };
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use std::ops::Range;

    pub struct Dictionary;

    impl Dictionary {
        pub fn open() -> Option<Self> {
            None
        }

        pub fn misspelt(&self, _: &str) -> Vec<Range<usize>> {
            Vec::new()
        }

        pub fn guesses(&self, _: &str) -> Vec<String> {
            Vec::new()
        }

        pub fn learn(&self, _: &str) {}
    }
}

/// The checker of the user's language.
pub(super) struct Dictionary(system::Dictionary);

impl Dictionary {
    pub(super) fn open() -> Option<Self> {
        system::Dictionary::open().map(Self)
    }

    /// The words of `text` that are not in the dictionary. Those with a
    /// digit, in capitals throughout or in an address are left alone, as
    /// Excel leaves them.
    pub(super) fn misspelt(&self, text: &str) -> Vec<Range<usize>> {
        if !text.contains(|c: char| c.is_lowercase()) {
            return Vec::new();
        }
        let mut found = self.0.misspelt(text);
        found.retain(|r| is_checked(text, r));
        found
    }

    pub(super) fn guesses(&self, word: &str) -> Vec<String> {
        self.0.guesses(word)
    }

    /// Adds `word` to the user's dictionary, for every program.
    pub(super) fn learn(&self, word: &str) {
        self.0.learn(word);
    }
}

fn is_checked(text: &str, word: &Range<usize>) -> bool {
    let start = text[..word.start]
        .rfind(char::is_whitespace)
        .map_or(0, |i| i + 1);
    let end = text[word.end..]
        .find(char::is_whitespace)
        .map_or(text.len(), |i| word.end + i);
    let around = text.get(start..end).unwrap_or("");
    let address =
        ["@", "://", "\\"].iter().any(|sign| around.contains(sign)) || around.starts_with("www.");
    let word = &text[word.clone()];
    !address
        && !word.is_empty()
        && !word.contains(|c: char| c.is_ascii_digit())
        && word.contains(char::is_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_places_are_bytes() {
        let text = "é😀 wrod";
        let at = bytes(text, 4, 4);
        assert_eq!(&text[at], "wrod");
        assert_eq!(bytes("ab", 1, 9), 1..2);
    }

    #[test]
    fn addresses_codes_and_capitals_are_left_alone() {
        let checked = |text: &str, word: &str| {
            let at = text.find(word).unwrap();
            is_checked(text, &(at..at + word.len()))
        };
        assert!(checked("the wrod is", "wrod"));
        assert!(!checked("to jhon@example.com", "jhon"));
        assert!(!checked("see www.exmple.com", "exmple"));
        assert!(!checked("part ab12", "ab12"));
        assert!(!checked("a WROD b", "WROD"));
    }
}
