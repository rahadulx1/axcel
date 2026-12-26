//! Keeps `docs/shortcuts.md` in step with [`super::key_bindings`]. The
//! page is generated from the Windows and Linux bindings, on any system
//! ([`super::mac_keys`]): run `just docs` (or this test with
//! `AXCEL_UPDATE_DOCS=1`) to rewrite it after changing a shortcut. How a
//! Mac differs is written out by hand in [`MACOS`] below.

use std::path::PathBuf;

use gpui::{KeyBinding, KeybindingKeystroke, Menu, MenuItem};

/// What changes on macOS. Keep this in step with the `cfg!(target_os =
/// "macos")` branches of the key bindings.
const MACOS: &str = "\
## On macOS

The same keys do the same on a Mac, with either Ctrl or Cmd held where the \
tables show Ctrl. Option is the Mac's Alt. What differs is what macOS keeps \
for itself:

- Ctrl with an arrow, with Space or with <kbd>F1</kbd> to <kbd>F8</kbd> \
belongs to the system: hold Cmd. \
<kbd>Cmd</kbd>+<kbd>Q</kbd>, <kbd>Cmd</kbd>+<kbd>H</kbd>, \
<kbd>Cmd</kbd>+<kbd>M</kbd>, <kbd>Cmd</kbd>+<kbd>Space</kbd>, \
<kbd>Cmd</kbd>+<kbd>Tab</kbd> and <kbd>Cmd</kbd>+<kbd>`</kbd> do too: hold \
Ctrl for the command of the table.
- For the ribbon's letters tap Option and let go, then type them \
(<kbd>Option</kbd>, <kbd>H</kbd>, <kbd>K</kbd>). Option held with a letter \
types a character, as in every Mac app.
- F1 to F12 need <kbd>Fn</kbd> on a keyboard set to control brightness and \
sound with them, and <kbd>F11</kbd> shows the desktop until it is freed in \
System Settings > Keyboard > Keyboard Shortcuts.
- Excel for Mac's own keys work as well: <kbd>Cmd</kbd>+<kbd>Alt</kbd>+\
<kbd>F</kbd> replaces, <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>X</kbd> strikes \
through, <kbd>Cmd</kbd>+<kbd>Ctrl</kbd>+<kbd>V</kbd> is Paste Special, \
<kbd>Cmd</kbd>+<kbd>Ctrl</kbd>+<kbd>U</kbd> searches and \
<kbd>Alt</kbd>+<kbd>Backspace</kbd> deletes the previous word.
";

/// What Excel for Windows has on these keys and Axcel has not.
const NOTES: &str = "\
## The ribbon's letters

Tap <kbd>Alt</kbd> and let go, then type the letters shown on the ribbon: \
<kbd>Alt</kbd>, <kbd>H</kbd>, <kbd>K</kbd> is Comma Style. The letters of \
Excel's old menus work too, tapped or with Alt held on the first: \
<kbd>Alt</kbd>, <kbd>D</kbd>, <kbd>S</kbd> sorts and <kbd>Alt</kbd>, \
<kbd>E</kbd>, <kbd>S</kbd> is Paste Special.

## What a key cannot do

- <kbd>Alt</kbd>+<kbd>F8</kbd> and <kbd>Alt</kbd>+<kbd>F11</kbd> say that \
Axcel has no macros, and <kbd>Shift</kbd>+<kbd>F7</kbd> that it has no \
thesaurus.
- <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>0</kbd> may never reach Axcel: \
Windows takes it to switch keyboard layouts, from Excel too. To free it, set \
Switch Keyboard Layout to Not Assigned under Settings > Time & language > \
Typing > Advanced keyboard settings > Input language hot keys. Home > \
Format > Hide & Unhide > Unhide Columns works either way.
";

thread_local! {
    static RENDERING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the page is being made on this thread.
pub(super) fn rendering() -> bool {
    RENDERING.get()
}

/// One command and the keys bound to it, in the order first bound.
struct Command {
    action: &'static str,
    label: String,
    menu: Option<String>,
    keys: Vec<String>,
}

fn render() -> String {
    let labels = menu_labels(&super::menus());
    let mut commands: Vec<Command> = Vec::new();
    RENDERING.set(true);
    let bindings = super::key_bindings();
    RENDERING.set(false);
    for binding in bindings {
        let action = short_name(binding.action().name());
        let keys = keys(&binding);
        match commands.iter_mut().find(|c| c.action == action) {
            Some(command) if command.keys.contains(&keys) => {}
            Some(command) => command.keys.push(keys),
            None => {
                let (menu, label) = match labels.iter().find(|(_, _, a)| *a == action) {
                    Some((menu, label, _)) => (Some(menu.clone()), label.clone()),
                    None => (None, said(action)),
                };
                commands.push(Command {
                    action,
                    label,
                    menu,
                    keys: vec![keys],
                });
            }
        }
    }
    for command in &mut commands {
        drop_shifted_aliases(&mut command.keys);
        // The usual key is bound last, as the menus show it.
        command.keys.reverse();
    }

    let mut out = String::from(
        "# Keyboard shortcuts\n\
         \n\
         <!-- Generated from the key bindings by \
         crates/axcel/src/workbook/shortcut_docs.rs; run `just docs` to update. -->\n\
         \n\
         These are axcel's shortcuts on Windows and Linux; macOS differences \
         are listed [at the end](#on-macos). Commands without a shortcut are \
         in the menus. Where a command has several shortcuts, any of them \
         works.\n",
    );
    // Commands with no menu entry move around the grid or edit a cell;
    // the rest follow the menu bar's order.
    let mut sections: Vec<Option<String>> = vec![None];
    for (menu, _, _) in &labels {
        if !sections.contains(&Some(menu.clone())) {
            sections.push(Some(menu.clone()));
        }
    }
    for section in sections {
        let rows: Vec<_> = commands.iter().filter(|c| c.menu == section).collect();
        if rows.is_empty() {
            continue;
        }
        let title = section
            .as_deref()
            .unwrap_or("Moving, selecting and editing");
        out.push_str(&format!(
            "\n## {title}\n\n| Command | Shortcut |\n| --- | --- |\n"
        ));
        for command in rows {
            out.push_str(&format!(
                "| {} | {} |\n",
                command.label.trim_end_matches('…'),
                command.keys.join(", ")
            ));
        }
    }
    out.push('\n');
    out.push_str(NOTES);
    out.push('\n');
    out.push_str(MACOS);
    out
}

/// `(menu, label, action)` for every action in the menu bar, in order.
fn menu_labels(menus: &[Menu]) -> Vec<(String, String, &'static str)> {
    fn walk(
        top: &str,
        prefix: &str,
        items: &[MenuItem],
        out: &mut Vec<(String, String, &'static str)>,
    ) {
        for item in items {
            match item {
                MenuItem::Action { name, action, .. } => {
                    // "Font Size: Increase Font Size" says it twice.
                    let topic = prefix.trim_end_matches(": ").to_lowercase();
                    let label = if !topic.is_empty() && name.to_lowercase().contains(&topic) {
                        name.to_string()
                    } else {
                        format!("{prefix}{name}")
                    };
                    out.push((top.to_owned(), label, short_name(action.name())));
                }
                MenuItem::Submenu(menu) => {
                    let name = menu.name.trim_end_matches('…');
                    walk(top, &format!("{prefix}{name}: "), &menu.items, out);
                }
                MenuItem::Separator | MenuItem::SystemMenu(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    for menu in menus {
        walk(&menu.name, "", &menu.items, &mut out);
    }
    out
}

/// `workbook::FillDown` becomes `FillDown`.
fn short_name(name: &'static str) -> &'static str {
    name.rsplit("::").next().unwrap_or(name)
}

/// What the page calls a command of no menu: its name, or more where its
/// key does more.
fn said(action: &str) -> String {
    match action {
        "ToggleAbsolute" => "Repeat the last command; in a formula, step through `$`".into(),
        "FormatCellsOn" => "Format Cells, on its Font page".into(),
        "ShowListChoices" => "Choose from the column's entries, or a cell's list".into(),
        "InsertLines" => "Insert cells, rows or columns".into(),
        "DeleteLines" => "Delete cells, rows or columns".into(),
        "End" => "End mode: the next arrow goes to the edge of the data".into(),
        _ => sentence(action),
    }
}

/// `FillDown` becomes `Fill down`.
fn sentence(action: &str) -> String {
    let mut out = String::new();
    for (i, c) in action.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push(' ');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn keys(binding: &KeyBinding) -> String {
    binding
        .keystrokes()
        .iter()
        .map(keystroke)
        .collect::<Vec<_>>()
        .join(" ")
}

fn keystroke(stroke: &KeybindingKeystroke) -> String {
    let inner = stroke.inner();
    let m = inner.modifiers;
    let mut parts = Vec::new();
    for (on, name) in [
        // Cmd, as a Mac reads the bindings' main key, is Ctrl elsewhere.
        (m.control || m.platform, "Ctrl"),
        (m.alt, "Alt"),
        (m.shift, "Shift"),
        (m.function, "Fn"),
    ] {
        if on {
            parts.push(name.to_owned());
        }
    }
    parts.push(key_name(&inner.key));
    parts
        .iter()
        .map(|p| format!("<kbd>{p}</kbd>"))
        .collect::<Vec<_>>()
        .join("+")
}

fn key_name(key: &str) -> String {
    match key {
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        "left" => "←".to_owned(),
        "right" => "→".to_owned(),
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        "escape" => "Esc".to_owned(),
        "|" => "\\|".to_owned(),
        key if key.len() > 1 && key.starts_with('f') => key.to_ascii_uppercase(),
        key => {
            let mut chars = key.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    }
}

/// Some platforms report Shift+1 as `!`, so a shortcut on a shifted key is
/// bound both ways. The page lists only the Shift form.
fn drop_shifted_aliases(keys: &mut Vec<String>) {
    const SHIFTED: &str = "~!@#$%^&*()_+:<>{}\"";
    let has_shift_form = keys.iter().any(|k| k.contains("<kbd>Shift</kbd>"));
    if has_shift_form {
        keys.retain(|k| {
            let last = k.rsplit("<kbd>").next().unwrap_or("");
            let key = last.trim_end_matches("</kbd>");
            !(key.chars().count() == 1 && SHIFTED.contains(key) && !k.contains("Shift"))
        });
    }
}

#[test]
fn shortcuts_page_is_up_to_date() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/shortcuts.md");
    let expected = render();
    if std::env::var_os("AXCEL_UPDATE_DOCS").is_some() {
        std::fs::write(&path, &expected).expect("write docs/shortcuts.md");
        return;
    }
    let actual = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        actual == expected,
        "docs/shortcuts.md is out of date with the key bindings; run `just docs`"
    );
}

#[test]
fn shifted_aliases_are_dropped_only_beside_a_shift_form() {
    let mut keys = vec![
        "<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>1</kbd>".to_owned(),
        "<kbd>Ctrl</kbd>+<kbd>!</kbd>".to_owned(),
    ];
    drop_shifted_aliases(&mut keys);
    assert_eq!(keys.len(), 1);
    let mut keys = vec!["<kbd>Ctrl</kbd>+<kbd>:</kbd>".to_owned()];
    drop_shifted_aliases(&mut keys);
    assert_eq!(keys.len(), 1);
    assert_eq!(sentence("FillDown"), "Fill down");
}
