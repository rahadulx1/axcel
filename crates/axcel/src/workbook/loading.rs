//! What the window shows while a file is read into it. A large workbook
//! takes seconds, and an empty grid meanwhile looks like an empty file: a
//! panel stands over the grid and the sheet tabs instead, with the file's
//! name, what is being done and how far it has come.
//!
//! It appears once reading has taken a moment, so that a small file opens
//! without a flash of it.

use std::time::{Duration, Instant};

use axcel_io::{LoadStage, Progress};
use gpui::accesskit::Role;
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*, px};

use super::a11y_shell::Access;
use super::status::STATUS_H;
use super::tokens::{self, TokenStyle};
use super::{Workbook, colors};

/// How often the panel looks how far reading has come.
const TICK: Duration = Duration::from_millis(100);
/// How many looks reading takes before the panel appears.
const SHOWN_AFTER: u32 = 2;
/// From when on the panel says how long it has been, in seconds.
const TELL_TIME_FROM: u64 = 2;

const PANEL_W: f32 = 361.;
const BAR_W: f32 = 320.;
const BAR_H: f32 = 4.;

/// The file being read ([`Workbook::loading`]), as the panel follows it.
#[derive(Default)]
pub(super) struct LoadingUi {
    progress: Progress,
    since: Option<Instant>,
    /// How many times the panel has looked.
    ticks: u32,
    /// Looks again while the file is read; dropping it stops that.
    _ticker: Option<gpui::Task<()>>,
}

/// What the panel says is being done, `seconds` after it began.
fn stage_text(stage: LoadStage, seconds: u64) -> String {
    let doing = match stage {
        LoadStage::Opening => "Reading the file".to_owned(),
        LoadStage::Reading(percent) => format!("Reading cells: {percent}%"),
        LoadStage::Calculating => "Calculating formulas".to_owned(),
    };
    if seconds < TELL_TIME_FROM {
        doing
    } else {
        format!("{doing} ({seconds} s)")
    }
}

/// How much of the bar is filled: what has been read. While formulas are
/// computed it is full, and the time goes on beside it.
fn filled(stage: LoadStage) -> f32 {
    match stage {
        LoadStage::Opening => 0.,
        LoadStage::Reading(percent) => f32::from(percent) / 100.,
        LoadStage::Calculating => 1.,
    }
}

impl Workbook {
    /// Notes that the file at `path` is being read into this window, and
    /// follows it until [`Workbook::loading`] is empty again. The reader
    /// says through what this returns how far it is.
    pub(super) fn begin_loading(
        &mut self,
        path: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) -> Progress {
        let progress = Progress::default();
        let timer = cx.background_executor().clone();
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                timer.timer(TICK).await;
                let reading = this.update(cx, |wb, cx| {
                    let reading = wb.loading.is_some();
                    if reading {
                        wb.loading_ui.ticks += 1;
                        cx.notify();
                    }
                    reading
                });
                if !matches!(reading, Ok(true)) {
                    break;
                }
            }
        });
        self.loading = Some(path);
        self.loading_ui = LoadingUi {
            progress: progress.clone(),
            since: Some(Instant::now()),
            ticks: 0,
            _ticker: Some(ticker),
        };
        cx.notify();
        progress
    }

    /// The panel, over everything between the formula bar and the status
    /// bar, while a file is read.
    pub(super) fn render_loading(&self) -> Option<Stateful<Div>> {
        if self.loading.is_none() || self.loading_ui.ticks < SHOWN_AFTER {
            return None;
        }
        let stage = self.loading_ui.progress.stage();
        let seconds = self.loading_ui.since.map_or(0, |s| s.elapsed().as_secs());
        let title = SharedString::from(format!("Opening {}\u{2026}", self.display_name()));
        let doing = SharedString::from(stage_text(stage, seconds));
        let bar = div()
            .w(px(BAR_W))
            .h(px(BAR_H))
            .radius_circular()
            .bg(colors::stroke1())
            .child(
                div()
                    .w(px(BAR_W * filled(stage)))
                    .h(px(BAR_H))
                    .radius_circular()
                    .bg(colors::brand_bg()),
            );
        let panel = Access::new(Role::ProgressIndicator, title.clone())
            .value(doing.clone())
            .apply(div().id("loading"))
            .w(px(PANEL_W))
            .p(px(tokens::SPACE_20))
            .flex()
            .flex_col()
            .gap(px(tokens::SPACE_12))
            .bg(colors::bg1())
            .border_1()
            .border_color(colors::stroke1())
            .radius_xlarge()
            .elevation(tokens::SHADOW16)
            .child(div().truncate().type_body_strong().child(title))
            .child(bar)
            .child(div().type_body().text_color(colors::fg3()).child(doing));
        Some(
            div()
                .id("loading-ground")
                .absolute()
                .top(px(self.formula_bar_top() + self.bar_height()))
                .bottom(px(STATUS_H))
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(colors::bg4())
                .occlude()
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use axcel_core::Book;
    use gpui::TestAppContext;

    use super::*;
    use crate::workbook::a11y_shell::seen;

    #[test]
    fn it_says_what_is_done_and_for_how_long() {
        assert_eq!(stage_text(LoadStage::Opening, 0), "Reading the file");
        assert_eq!(stage_text(LoadStage::Reading(43), 1), "Reading cells: 43%");
        assert_eq!(
            stage_text(LoadStage::Calculating, 8),
            "Calculating formulas (8 s)"
        );
        assert_eq!(filled(LoadStage::Opening), 0.);
        assert_eq!(filled(LoadStage::Reading(50)), 0.5);
        assert_eq!(filled(LoadStage::Calculating), 1.);
    }

    #[gpui::test]
    fn a_file_that_takes_a_while_is_shown_being_read(cx: &mut TestAppContext) {
        let (wb, vcx) = cx.add_window_view(|_, cx| Workbook::new(Book::new(), None, None, cx));
        vcx.run_until_parked();
        let shown = || {
            seen::last_frame()
                .into_iter()
                .find(|a| a.role == Role::ProgressIndicator)
        };
        assert!(shown().is_none());
        wb.update(vcx, |wb, cx| {
            wb.begin_loading("Big.xlsx".into(), cx);
        });
        vcx.run_until_parked();
        assert!(shown().is_none(), "a small file is read by now");
        for _ in 0..SHOWN_AFTER {
            vcx.executor().advance_clock(TICK);
            vcx.run_until_parked();
        }
        let panel = shown().expect("the panel");
        assert_eq!(panel.label.as_ref(), "Opening Big.xlsx\u{2026}");
        assert_eq!(panel.value.as_deref(), Some("Reading the file"));

        // Read: the panel goes, and nothing looks any longer.
        wb.update(vcx, |wb, cx| {
            wb.loading = None;
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(shown().is_none());
        let ticks = wb.read_with(vcx, |wb, _| wb.loading_ui.ticks);
        for _ in 0..3 {
            vcx.executor().advance_clock(TICK);
            vcx.run_until_parked();
        }
        assert_eq!(wb.read_with(vcx, |wb, _| wb.loading_ui.ticks), ticks);
    }
}
