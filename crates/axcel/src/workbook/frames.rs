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

use super::{DeleteRows, InsertColumns, InsertRows, SortDescending, Undo, Workbook};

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

impl Workbook {
    /// Times the commands once the file is read, if that was asked for.
    pub(super) fn time_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        static STARTED: std::sync::Once = std::sync::Once::new();
        if self.loading.is_some()
            || self.path.is_none()
            || std::env::var_os("AXCEL_TIME_COMMANDS").is_none_or(|v| v != "1")
        {
            return;
        }
        STARTED.call_once(|| {
            let timer = cx.background_executor().clone();
            cx.spawn_in(window, async move |this, cx| {
                timer.timer(WATCH_AFTER).await;
                let commands: [(&str, Box<dyn Action>); 8] = [
                    ("sort", Box::new(SortDescending)),
                    ("undo sort", Box::new(Undo)),
                    ("insert a row", Box::new(InsertRows)),
                    ("undo insert a row", Box::new(Undo)),
                    ("delete a row", Box::new(DeleteRows)),
                    ("undo delete a row", Box::new(Undo)),
                    ("insert a column", Box::new(InsertColumns)),
                    ("undo insert a column", Box::new(Undo)),
                ];
                for (name, command) in commands {
                    let start = Instant::now();
                    let run = this.update_in(cx, |wb, window, cx| {
                        wb.update(cx, |s| s.select(CellRef::new(1, 0), false));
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
