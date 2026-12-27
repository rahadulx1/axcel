//! Frame timing for performance work: with `AXCEL_FRAME_STATS=1` the
//! window scrolls down a row on every frame and prints, every so many
//! frames, how long building the grid took and how far apart the frames
//! were. A frame that misses the display's refresh shows up as an
//! interval of two refreshes or more.
//!
//! With `AXCEL_TIME_COMMANDS=1` the window runs the commands that go over a
//! whole sheet on the workbook opened, prints how long each took and the
//! longest the window did not answer meanwhile, and exits without saving.

use std::time::{Duration, Instant};

use axcel_core::CellRef;
use gpui::{Action, Context, Window};

use super::calc::CalculateAll;
use super::clipboard::PasteValues;
use super::sizes::AutoFitColumnWidth;
use super::styling::{ClearFormatting, ToggleBold};
use super::{
    ClearAll, Copy, Cut, Delete, DeleteRows, FillDown, FormatPercent, InsertColumns, InsertRows,
    Paste, SortDescending, ToggleFilter, Undo, Workbook,
};

/// Frames per printed line.
const REPORT_EVERY: u32 = 120;

#[derive(Debug, Default)]
pub(super) struct FrameStats {
    last: Option<Instant>,
    frames: u32,
    build: Duration,
    longest_build: Duration,
    interval: Duration,
    longest_interval: Duration,
}

/// Whether frame timing was asked for.
pub(super) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AXCEL_FRAME_STATS").is_some_and(|v| v == "1"))
}

/// The zoom to draw at meanwhile, in percent in `AXCEL_FRAME_ZOOM`.
pub(super) fn zoom() -> Option<f32> {
    static ZOOM: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *ZOOM.get_or_init(|| {
        let percent = std::env::var("AXCEL_FRAME_ZOOM").ok()?;
        percent.parse::<f32>().ok().map(|p| p / 100.)
    })
}

impl FrameStats {
    /// Notes a frame whose grid took `build` to put together.
    pub(super) fn frame(&mut self, build: Duration) {
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            let interval = now - last;
            self.interval += interval;
            self.longest_interval = self.longest_interval.max(interval);
        }
        self.frames += 1;
        self.build += build;
        self.longest_build = self.longest_build.max(build);
        if self.frames == REPORT_EVERY {
            eprintln!(
                "frames: grid built in {:.2?} (longest {:.2?}), {:.2?} apart (longest {:.2?})",
                self.build / REPORT_EVERY,
                self.longest_build,
                self.interval / REPORT_EVERY,
                self.longest_interval,
            );
            *self = Self {
                last: self.last,
                ..Self::default()
            };
        }
    }
}

/// How often the thread that draws is asked whether it answers.
const ASK_EVERY: Duration = Duration::from_millis(2);
/// How long a command's results are watched after it is done, while they
/// are drawn.
const WATCH_AFTER: Duration = Duration::from_millis(500);

/// Whether the commands are to be timed.
pub(super) fn timing_commands() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AXCEL_TIME_COMMANDS").is_some_and(|v| v == "1"))
}

/// What is selected as a timed command starts.
#[derive(Debug, Clone, Copy)]
enum On {
    /// The second row's first cell.
    Cell,
    /// Every cell the sheet uses.
    All,
    /// A cell to the right of them all.
    Beside,
}

/// The commands timed, in turn. Each works on what the one before left.
fn timed_commands() -> Vec<(&'static str, On, Box<dyn Action>)> {
    vec![
        ("sort", On::Cell, Box::new(SortDescending)),
        ("undo sort", On::Cell, Box::new(Undo)),
        ("insert a row", On::Cell, Box::new(InsertRows)),
        ("undo insert a row", On::Cell, Box::new(Undo)),
        ("delete a row", On::Cell, Box::new(DeleteRows)),
        ("undo delete a row", On::Cell, Box::new(Undo)),
        ("insert a column", On::Cell, Box::new(InsertColumns)),
        ("undo insert a column", On::Cell, Box::new(Undo)),
        ("copy everything", On::All, Box::new(Copy)),
        ("paste everything", On::Beside, Box::new(Paste)),
        ("undo paste", On::Cell, Box::new(Undo)),
        ("paste values", On::All, Box::new(PasteValues)),
        ("undo paste values", On::Cell, Box::new(Undo)),
        ("cut everything", On::All, Box::new(Cut)),
        ("paste the cut", On::Beside, Box::new(Paste)),
        ("undo the cut", On::Cell, Box::new(Undo)),
        ("fill down", On::All, Box::new(FillDown)),
        ("undo fill down", On::Cell, Box::new(Undo)),
        ("bold everything", On::All, Box::new(ToggleBold)),
        ("percent everywhere", On::All, Box::new(FormatPercent)),
        ("clear formats", On::All, Box::new(ClearFormatting)),
        ("delete contents", On::All, Box::new(Delete)),
        ("undo delete contents", On::Cell, Box::new(Undo)),
        ("clear everything", On::All, Box::new(ClearAll)),
        ("undo clear", On::Cell, Box::new(Undo)),
        ("fit the columns", On::All, Box::new(AutoFitColumnWidth)),
        ("undo fit", On::Cell, Box::new(Undo)),
        ("filter on", On::Cell, Box::new(ToggleFilter)),
        ("calculate all", On::Cell, Box::new(CalculateAll)),
    ]
}

impl Workbook {
    fn select_for_timing(&mut self, on: On, cx: &mut Context<Self>) {
        let used = self.state.book.used_range(self.state.sheet());
        self.update(cx, |s| match (on, used) {
            (On::All, Some(used)) => {
                s.select(used.start, false);
                s.select(used.end, true);
            }
            (On::Beside, Some(used)) => s.select(CellRef::new(0, used.end.col + 2), false),
            _ => s.select(CellRef::new(1, 0), false),
        });
    }

    /// Times the commands once the file is read, if that was asked for.
    pub(super) fn time_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        static STARTED: std::sync::Once = std::sync::Once::new();
        if self.loading.is_some() || self.path.is_none() || !timing_commands() {
            return;
        }
        STARTED.call_once(|| {
            let timer = cx.background_executor().clone();
            cx.spawn_in(window, async move |this, cx| {
                timer.timer(WATCH_AFTER).await;
                for (name, on, command) in timed_commands() {
                    let start = Instant::now();
                    let run = this.update_in(cx, |wb, window, cx| {
                        wb.select_for_timing(on, cx);
                        window.focus(&wb.focus, cx);
                        // Not while this window is being changed.
                        window.defer(cx, move |window, cx| window.dispatch_action(command, cx));
                    });
                    if run.is_err() {
                        return;
                    }
                    let (mut asked, mut longest) = (start, Duration::ZERO);
                    let mut done = None;
                    while done.is_none_or(|d: Instant| d.elapsed() < WATCH_AFTER) {
                        timer.timer(ASK_EVERY).await;
                        longest = longest.max(asked.elapsed());
                        asked = Instant::now();
                        let working = this.update(cx, |wb, _| wb.is_working());
                        if done.is_none() && working.is_ok_and(|w| !w) {
                            done = Some(Instant::now());
                        }
                    }
                    let took = done.map_or(Duration::ZERO, |d| d - start);
                    eprintln!(
                        "command: {name}\t{:.1}\t{:.1}",
                        took.as_secs_f64() * 1000.,
                        longest.as_secs_f64() * 1000.,
                    );
                }
                // Nothing here is to be saved, or asked about.
                std::process::exit(0);
            })
            .detach();
        });
    }
}
