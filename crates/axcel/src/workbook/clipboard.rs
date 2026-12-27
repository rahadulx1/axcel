//! The clipboard in the window: what Copy puts on the system clipboard,
//! how Paste tells its own copies (from this or another window) from
//! text written by other apps, and the Paste Special dialog.

use gpui::{
    App, ClipboardItem, Context, Div, FocusHandle, Global, KeyBinding, MenuItem, Stateful, Window,
    actions, div, prelude::*, px,
};

use super::dialog_field::{disabled_choice, heading};
use super::{CONTEXT, Cancel, Confirm, Workbook, dialog, formatted_clipboard, primary};
use crate::state::{Clip, Operation, PasteSpecial, PasteWhat};

actions!(
    axcel,
    [
        PasteSpecialDialog,
        PasteValues,
        PasteFormats,
        PasteTranspose
    ]
);

/// Excel's dialog is 450 wide with its frame; its choices stand in two
/// columns 209 apart, 25 from one row to the next.
const DIALOG_W: f32 = 450.;
const COLUMN_W: f32 = 209.;
const ROW_H: f32 = 25.;
const DIALOG_CONTEXT: &str = "PasteSpecial";

/// The last copy made in any window of this app. Its id travels with the
/// text on the system clipboard, so a paste can tell whether the text is
/// still that copy's.
pub(super) struct SharedClip(pub Clip);

impl Global for SharedClip {}

/// The clipboard while commands are timed: the user's own is left alone.
struct TimingClipboard(ClipboardItem);

impl Global for TimingClipboard {}

fn write_clipboard(item: ClipboardItem, cx: &mut App) {
    if super::frames::timing_commands() {
        cx.set_global(TimingClipboard(item));
    } else {
        cx.write_to_clipboard(item);
    }
}

fn read_clipboard(cx: &App) -> Option<ClipboardItem> {
    if super::frames::timing_commands() {
        cx.try_global::<TimingClipboard>().map(|c| c.0.clone())
    } else {
        cx.read_from_clipboard()
    }
}

/// The Paste Special dialog's choices while it is open.
pub(super) struct PasteSpecialUi {
    pub(super) dialog: Option<PasteSpecial>,
    /// The copy the clipboard held when the dialog opened.
    clip: Option<Clip>,
    pub(super) focus: FocusHandle,
}

impl PasteSpecialUi {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            dialog: None,
            clip: None,
            focus: cx.focus_handle(),
        }
    }
}

pub(super) fn key_bindings() -> Vec<KeyBinding> {
    let ctx = Some(CONTEXT);
    let mut bindings = vec![
        KeyBinding::new(primary("shift-v"), PasteValues, ctx),
        KeyBinding::new(primary("alt-v"), PasteSpecialDialog, ctx),
    ];
    // Cmd+Ctrl+V is Excel for Mac's Paste Special. Elsewhere the primary
    // key is Ctrl itself, so the same pattern would take Ctrl+V from Paste.
    if super::mac_keys() {
        bindings.push(KeyBinding::new("cmd-ctrl-v", PasteSpecialDialog, ctx));
    }
    bindings
}

pub(super) fn menu_items() -> Vec<MenuItem> {
    vec![
        MenuItem::action("Paste Special…", PasteSpecialDialog),
        MenuItem::action("Paste Values", PasteValues),
        MenuItem::action("Paste Formats", PasteFormats),
        MenuItem::action("Paste Transposed", PasteTranspose),
    ]
}

impl Workbook {
    /// Copy or Cut: the selection to the system clipboard as text, with
    /// the copy's id as metadata, and the copy itself shared with the
    /// app's other windows.
    pub(super) fn copy(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A selected picture is what is copied, as an image any
        // application can paste.
        if let Some(image) = self.selected_picture_image() {
            write_clipboard(ClipboardItem::new_image(&image), cx);
            if cut {
                self.update(cx, |s| {
                    s.delete_drawing();
                });
            }
            cx.notify();
            return;
        }
        if self.is_working() {
            return;
        }
        // Text of an entry is copied, and cut out, at once.
        if self.state.editor().is_some() {
            let text = self.state.copy(cut);
            self.copied(text, cx);
            return;
        }
        let what = if cut { "Cutting" } else { "Copying" };
        self.work(
            what,
            window,
            cx,
            move |s| s.copy(cut),
            |this, text, _, cx| this.copied(text, cx),
        );
    }

    /// Puts what was copied, with its `text`, on the clipboard.
    fn copied(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        let Some(text) = text else {
            return;
        };
        match self.state.clip().filter(|c| c.text() == text) {
            Some(clip) => {
                let clip = clip.clone();
                write_clipboard(
                    ClipboardItem::new_string_with_metadata(text, clip.id.to_string()),
                    cx,
                );
                cx.set_global(SharedClip(clip));
            }
            // Text selected in the entry: plain text.
            None => write_clipboard(ClipboardItem::new_string(text), cx),
        }
        cx.notify();
    }

    /// Pastes the clipboard as `special` says: this window's own copy
    /// while the clipboard still holds its text, another window's copy
    /// when the text is that copy's, else the text itself.
    pub(super) fn paste_with(
        &mut self,
        special: PasteSpecial,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = read_clipboard(cx);
        let text = item.as_ref().and_then(ClipboardItem::text);
        // An image on the clipboard, with no text beside it, goes on the
        // sheet as a picture at the active cell.
        if text.is_none()
            && let Some(image) = item.as_ref().and_then(|i| {
                i.entries().iter().find_map(|e| match e {
                    gpui::ClipboardEntry::Image(image) => Some(image),
                    gpui::ClipboardEntry::String(_) => None,
                    gpui::ClipboardEntry::ExternalPaths(_) => None,
                })
            })
            && let Some(picture) = axcel_core::Picture::from_bytes(
                image.bytes.clone(),
                Some(match image.format {
                    gpui::ImageFormat::Png => "png",
                    gpui::ImageFormat::Jpeg => "jpeg",
                    gpui::ImageFormat::Webp => "webp",
                    gpui::ImageFormat::Gif => "gif",
                    gpui::ImageFormat::Svg => "svg",
                    gpui::ImageFormat::Bmp => "bmp",
                    gpui::ImageFormat::Tiff => "tiff",
                    gpui::ImageFormat::Ico => "ico",
                    gpui::ImageFormat::Pnm => "pnm",
                }),
            )
        {
            self.update(cx, |s| {
                s.insert_picture(picture, None);
            });
            return;
        }
        let clip = self.copy_on(item.as_ref(), cx);
        // What another program copied may have more to it than its text.
        // An entry takes the text alone.
        let formatted = match &clip {
            None if self.state.editor().is_none() => formatted_clipboard::offered(cx),
            _ => None,
        };
        // Text from elsewhere is counted by its length: a cell takes a few
        // characters at least.
        self.expect_cells(match (&clip, &text) {
            (Some(clip), _) => clip.len() as u64,
            (None, text) => text.as_ref().map_or(0, |t| t.len() as u64 / 4),
        });
        self.work_refusable("Pasting", window, cx, move |s| {
            let clip = clip.or_else(|| formatted?.read()?.clip(text.as_deref().unwrap_or("")));
            s.try_paste_from(clip, text.as_deref(), &special)
        });
    }

    /// The copy of cells the clipboard's `item` is: this window's own, or
    /// another window's; `None` for text from elsewhere.
    fn copy_on(&self, item: Option<&ClipboardItem>, cx: &App) -> Option<Clip> {
        let text = item.and_then(ClipboardItem::text);
        match (self.state.clip(), text.as_deref()) {
            (Some(clip), Some(text)) if clip.text() == text => {
                // The same text can be another program's, which says how
                // it looks and does not have our id.
                let ours = item.is_some_and(|i| i.metadata().is_some());
                if ours || formatted_clipboard::offered(cx).is_none() {
                    return Some(clip.clone());
                }
            }
            (Some(clip), None) => return Some(clip.clone()),
            _ => {}
        }
        let id: u64 = item?.metadata()?.parse().ok()?;
        let shared = cx.try_global::<SharedClip>()?;
        (shared.0.id == id).then(|| shared.0.clone().foreign())
    }

    pub(super) fn open_paste_special(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.commit() {
            cx.notify();
            return;
        }
        let clip = self.copy_on(read_clipboard(cx).as_ref(), cx);
        self.paste_special.clip = clip;
        self.paste_special.dialog = Some(PasteSpecial::default());
        window.focus(&self.paste_special.focus, cx);
        cx.notify();
    }

    fn close_paste_special(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_special.dialog = None;
        self.paste_special.clip = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn apply_paste_special(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(special) = self.paste_special.dialog else {
            return;
        };
        self.close_paste_special(window, cx);
        self.paste_with(special, window, cx);
    }

    fn apply_paste_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let clip = self.paste_special.clip.take();
        self.close_paste_special(window, cx);
        if let Some(clip) = clip {
            self.expect_cells(clip.len() as u64);
            self.work_unless_modal("Pasting", window, cx, move |s| s.paste_link(&clip));
        }
    }

    fn edit_paste_special(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut PasteSpecial)) {
        if let Some(d) = &mut self.paste_special.dialog {
            f(d);
            cx.notify();
        }
    }

    pub(super) fn render_paste_special(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let special = self.paste_special.dialog?;
        let clip = self.paste_special.clip.as_ref();
        // Excel's twelve, down its two columns; `None` is one that has
        // nothing to paste now.
        let conditional = clip
            .is_some_and(Clip::has_conditional)
            .then_some(PasteWhat::MergeConditional);
        let whats: [(&str, Option<PasteWhat>); 12] = [
            ("&All", Some(PasteWhat::All)),
            ("&Formulas", Some(PasteWhat::Formulas)),
            ("&Values", Some(PasteWhat::Values)),
            ("Forma&ts", Some(PasteWhat::Formats)),
            ("&Comments and Notes", Some(PasteWhat::Notes)),
            ("Validatio&n", Some(PasteWhat::Validation)),
            ("All using Source t&heme", Some(PasteWhat::SourceTheme)),
            ("All e&xcept borders", Some(PasteWhat::ExceptBorders)),
            ("Column &widths", Some(PasteWhat::ColumnWidths)),
            (
                "Fo&rmulas and number formats",
                Some(PasteWhat::FormulasAndFormats),
            ),
            (
                "Val&ues and number formats",
                Some(PasteWhat::ValuesAndFormats),
            ),
            ("All mer&ging conditional formats", conditional),
        ];
        let whats = whats.map(|(label, what)| match what {
            Some(w) => dialog::choice(label, w == special.what, cx, move |this, _, cx| {
                this.edit_paste_special(cx, |d| d.what = w);
            }),
            None => disabled_choice(label, false),
        });
        let ops = [
            ("N&one", Operation::None),
            ("A&dd", Operation::Add),
            ("&Subtract", Operation::Subtract),
            ("&Multiply", Operation::Multiply),
            ("D&ivide", Operation::Divide),
        ]
        .map(|(label, op)| {
            if !special.operates() {
                return disabled_choice(label, op == special.operation);
            }
            dialog::choice(label, op == special.operation, cx, move |this, _, cx| {
                this.edit_paste_special(cx, |d| d.operation = op);
            })
        });
        // A set stands in two columns: its first half down the left, the
        // rest down the right, `rows` to a column.
        let columns = |name: &'static str, choices: Vec<Stateful<Div>>, rows: f32| {
            dialog::group(
                name,
                choices.into_iter().map(|c| c.w(px(COLUMN_W)).h(px(ROW_H))),
            )
            .mt_1()
            .pl_2()
            .h(px(rows * ROW_H + 2.))
            .flex_col()
            .flex_wrap()
            .items_start()
            .gap_y_0()
            .gap_x_0()
        };
        let boxes = div()
            .mt_2()
            .pl_2()
            .flex()
            .child(
                dialog::checkbox("Skip &blanks", special.skip_blanks, cx, |this, _, cx| {
                    this.edit_paste_special(cx, |d| d.skip_blanks ^= true)
                })
                .w(px(COLUMN_W)),
            )
            .child(dialog::checkbox(
                "Transpos&e",
                special.transpose,
                cx,
                |this, _, cx| this.edit_paste_special(cx, |d| d.transpose ^= true),
            ));
        let body = div()
            .flex()
            .flex_col()
            .child(heading("Paste"))
            .child(columns("Paste", whats.into(), 6.))
            .child(heading("Operation").mt_1())
            .child(columns("Operation", ops.into(), 3.))
            .child(boxes);
        // Paste Link stands at the left, apart.
        let link = match clip.is_some_and(Clip::links) && special.links() {
            true => dialog::button("Paste &Link", cx, Self::apply_paste_link),
            false => dialog::disabled_button("Paste &Link"),
        };
        let buttons = div()
            .flex()
            .items_end()
            .justify_between()
            .child(link)
            .child(dialog::buttons([
                dialog::default_button("OK", cx, Self::apply_paste_special),
                dialog::button("Cancel", cx, Self::close_paste_special),
            ]));
        let panel = dialog::panel(
            "Paste Special",
            DIALOG_W,
            self.bar_height() + 24.,
            window,
            cx,
        )
        .key_context(DIALOG_CONTEXT)
        .track_focus(&self.paste_special.focus)
        .child(body)
        .child(buttons)
        .on_action(
            cx.listener(|this, _: &Confirm, window, cx| this.apply_paste_special(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &Cancel, window, cx| this.close_paste_special(window, cx)),
        );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(dialog::modal_backdrop(cx))
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::Book;
    use gpui::accesskit::{Role, Toggled};
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::super::formatted_clipboard::{Formatted, TestClipboard};
    use super::*;
    use crate::workbook::a11y_shell::{Access, seen};
    use crate::workbook::key_bindings;

    fn open(cx: &mut TestAppContext) -> (Entity<Workbook>, &mut VisualTestContext) {
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(Book::new(), None, None, cx));
        vcx.update(|window, cx| {
            let focus = wb.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        vcx.dispatch_action(PasteSpecialDialog);
        vcx.run_until_parked();
        (wb, vcx)
    }

    fn radio(name: &str) -> Access {
        seen::last_frame()
            .into_iter()
            .find(|a| a.role == Role::RadioButton && a.label == name)
            .unwrap_or_else(|| panic!("no {name}"))
    }

    #[gpui::test]
    fn the_dialog_lists_excels_choices(cx: &mut TestAppContext) {
        let (wb, vcx) = open(cx);
        let names: Vec<String> = seen::last_frame()
            .into_iter()
            .filter(|a| a.role == Role::RadioButton)
            .map(|a| a.label.to_string())
            .collect();
        assert_eq!(
            names,
            [
                "All",
                "Formulas",
                "Values",
                "Formats",
                "Comments and Notes",
                "Validation",
                "All using Source theme",
                "All except borders",
                "Column widths",
                "Formulas and number formats",
                "Values and number formats",
                "All merging conditional formats",
                "None",
                "Add",
                "Subtract",
                "Multiply",
                "Divide"
            ]
        );
        // Nothing copied has conditional formats to merge.
        assert!(radio("All merging conditional formats").disabled);
        assert!(!radio("Comments and Notes").disabled);
        assert_eq!(radio("All").toggled, Some(Toggled::True));
        assert_eq!(radio("None").toggled, Some(Toggled::True));
        let paste_link = seen::last_frame()
            .into_iter()
            .find(|a| a.role == Role::Button && a.label == "Paste Link")
            .unwrap();
        assert!(paste_link.disabled);
        // Excel's access keys choose: Values, Multiply, Transpose.
        assert_eq!(radio("Values").shortcut.as_deref(), Some("Alt+V"));
        vcx.simulate_keystrokes("alt-v alt-m alt-e");
        vcx.run_until_parked();
        let special = wb.read_with(vcx, |wb, _| wb.paste_special.dialog.unwrap());
        assert_eq!(special.what, PasteWhat::Values);
        assert_eq!(special.operation, Operation::Multiply);
        assert!(special.transpose && !special.skip_blanks);
        // The arrows go down the set: from Values to Formats, then to
        // Comments and Notes and to Validation.
        vcx.simulate_keystrokes("alt-v down down down");
        vcx.run_until_parked();
        let special = wb.read_with(vcx, |wb, _| wb.paste_special.dialog.unwrap());
        assert_eq!(special.what, PasteWhat::Validation);
    }

    /// Paste Link is there for a copy of cells, with everything chosen.
    #[gpui::test]
    fn paste_link_writes_formulas_reading_the_copied_cells(cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(Book::new(), None, None, cx));
        wb.update_in(vcx, |wb, window, cx| {
            let a1 = "A1".parse().unwrap();
            wb.state.set_cell(a1, "5").unwrap();
            wb.copy(false, window, cx);
            wb.state.select("C3".parse().unwrap(), false);
            wb.open_paste_special(window, cx);
        });
        vcx.run_until_parked();
        let link = || {
            seen::last_frame()
                .into_iter()
                .find(|a| a.role == Role::Button && a.label == "Paste Link")
                .unwrap()
        };
        assert!(!link().disabled);
        vcx.simulate_keystrokes("alt-v");
        vcx.run_until_parked();
        assert!(link().disabled);
        vcx.simulate_keystrokes("alt-a alt-l");
        vcx.run_until_parked();
        wb.read_with(vcx, |wb, _| {
            assert!(wb.paste_special.dialog.is_none());
            let c3 = wb.state.input("C3".parse().unwrap());
            assert_eq!(c3.as_deref(), Some("=$A$1"));
        });
    }

    /// Another program's cells, as Excel's clipboard has them.
    const EXCEL: &str = r##"<Workbook xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet">
      <Styles><Style ss:ID="h"><Font ss:Bold="1"/><Interior ss:Color="#FFFF00" ss:Pattern="Solid"/></Style>
      <Style ss:ID="n"><NumberFormat ss:Format="0.0"/></Style></Styles>
      <Worksheet><Table ss:ExpandedColumnCount="2" ss:ExpandedRowCount="2">
      <Row><Cell ss:StyleID="h" ss:MergeAcross="1"><Data ss:Type="String">Head</Data></Cell></Row>
      <Row><Cell ss:StyleID="n"><Data ss:Type="Number">2.25</Data></Cell>
      <Cell ss:StyleID="n" ss:Formula="=RC[-1]*2"><Data ss:Type="Number">4.5</Data></Cell></Row>
      </Table></Worksheet></Workbook>"##;
    const EXCEL_TEXT: &str = "Head\t\n2.3\t4.5";

    /// Pastes what Excel copied at C3, as `special` says.
    fn pasted_from_excel<'a>(
        cx: &'a mut TestAppContext,
        special: PasteSpecial,
        text: &str,
        formatted: Option<Formatted>,
    ) -> (Entity<Workbook>, &'a mut VisualTestContext) {
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(Book::new(), None, None, cx));
        wb.update_in(vcx, |wb, window, cx| {
            // The same text copied here before is not what is pasted.
            wb.state.set_cell("A1".parse().unwrap(), text).unwrap();
            wb.copy(false, window, cx);
        });
        vcx.run_until_parked();
        wb.update_in(vcx, |wb, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            cx.set_global(TestClipboard(formatted));
            wb.state.select("C3".parse().unwrap(), false);
            wb.paste_with(special, window, cx);
        });
        vcx.run_until_parked();
        (wb, vcx)
    }

    fn cell(wb: &Entity<Workbook>, cx: &VisualTestContext, at: &str) -> (String, String, bool) {
        wb.read_with(cx, |wb, _| {
            let (book, at) = (&wb.state.book, at.parse().unwrap());
            let sheet = wb.state.sheet();
            let input = book.input(sheet, at).map(|i| i.into_owned());
            (
                input.unwrap_or_default(),
                book.display(sheet, at).unwrap_or_default(),
                book.style_at(sheet, at).bold,
            )
        })
    }

    fn is(input: &str, shown: &str, bold: bool) -> (String, String, bool) {
        (input.to_owned(), shown.to_owned(), bold)
    }

    #[gpui::test]
    fn cells_copied_in_excel_paste_with_their_look(cx: &mut TestAppContext) {
        let xml = Formatted::Xml(EXCEL.to_owned());
        let (wb, vcx) = pasted_from_excel(cx, PasteSpecial::default(), EXCEL_TEXT, Some(xml));
        assert_eq!(cell(&wb, vcx, "C3"), is("Head", "Head", true));
        assert_eq!(cell(&wb, vcx, "C4"), is("2.25", "2.3", false));
        assert_eq!(cell(&wb, vcx, "D4"), is("=C4*2", "4.5", false));
        wb.update(vcx, |wb, _| {
            let sheet = wb.state.sheet();
            assert_eq!(wb.state.book.merges(sheet).len(), 1);
            // One step takes it all back.
            wb.state.undo();
            assert!(wb.state.book.merges(sheet).is_empty());
        });
        assert_eq!(cell(&wb, vcx, "C3"), is("", "", false));
        assert_eq!(cell(&wb, vcx, "D4"), is("", "", false));
    }

    #[gpui::test]
    fn paste_special_takes_parts_of_what_excel_copied(cx: &mut TestAppContext) {
        let xml = || Some(Formatted::Xml(EXCEL.to_owned()));
        let part = |what, transpose| PasteSpecial {
            what,
            transpose,
            ..PasteSpecial::default()
        };
        let (wb, vcx) = pasted_from_excel(cx, part(PasteWhat::Values, false), EXCEL_TEXT, xml());
        assert_eq!(cell(&wb, vcx, "C3"), is("Head", "Head", false));
        assert_eq!(cell(&wb, vcx, "D4"), is("4.5", "4.5", false));
        let (wb, vcx) = pasted_from_excel(cx, part(PasteWhat::Formats, false), EXCEL_TEXT, xml());
        assert_eq!(cell(&wb, vcx, "C3"), is("", "", true));
        let (wb, vcx) = pasted_from_excel(cx, part(PasteWhat::All, true), EXCEL_TEXT, xml());
        assert_eq!(cell(&wb, vcx, "C3"), is("Head", "Head", true));
        assert_eq!(cell(&wb, vcx, "D4"), is("=D3*2", "4.5", false));
    }

    /// A page's table brings its look, and what has none is pasted as the
    /// text it is.
    #[gpui::test]
    fn html_pastes_as_cells_where_it_has_a_table(cx: &mut TestAppContext) {
        let html = |text: &str| Some(Formatted::Html(text.to_owned()));
        let table = html("<table><tr><td><b>a</b><td>1/31/2026</table>");
        let all = PasteSpecial::default();
        let (wb, vcx) = pasted_from_excel(cx, all, "a\t1/31/2026", table);
        assert_eq!(cell(&wb, vcx, "C3"), is("a", "a", true));
        assert_eq!(cell(&wb, vcx, "D3").1, "1/31/2026");
        let (wb, vcx) = pasted_from_excel(cx, all, "x\ty", html("<p><b>x</b> y</p>"));
        assert_eq!(cell(&wb, vcx, "D3"), is("y", "y", false));
        // Into an entry goes the text.
        let xml = Formatted::Xml(EXCEL.to_owned());
        wb.update_in(vcx, |wb, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("plain".to_owned()));
            cx.set_global(TestClipboard(Some(xml)));
            wb.state.select("F6".parse().unwrap(), false);
            wb.state.type_text("so ");
            wb.paste_with(all, window, cx);
            assert!(wb.state.commit());
        });
        assert_eq!(cell(&wb, vcx, "F6"), is("so plain", "so plain", false));
    }
}
