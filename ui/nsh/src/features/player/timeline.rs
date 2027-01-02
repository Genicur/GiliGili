//! Part-scoped metadata and scrubbing. Never bind preview pixels to the
//! playback clock. Movement within a sheet changes two offsets only.
use ui_nsh_widgets::player::timeline;

use app_core::timeline::{Chapter, Heatmap, Storyboard, TimeRange};
use nsh_client::timeline::{Sheet, Timeline, decode_sheet};
use nsh_client::watched::{self, Tracker as WatchedTracker};
use nsh_core::{ResizeMode, element::ImageSrc};

use super::*;
use crate::features::output::{self, PinchGesture, in_edge_guard};
use crate::policy::Experience;

#[derive(Clone, Copy)]
pub(super) struct Watched {
    pub(super) tracker: Stored<WatchedTracker>,
    pub(super) ranges: Signal<Arc<[TimeRange]>>,
    load: Task,
    epoch: Stored<u64>,
}

impl Watched {
    pub(super) fn new(epoch: u64) -> Self {
        Self {
            tracker: stored(WatchedTracker::default()),
            ranges: signal_with(Arc::from([]), SignalEquals::Never),
            load: Task::new(),
            epoch: stored(epoch),
        }
    }

    pub(super) fn reset(self) {
        self.load.cancel();
        self.tracker.replace(WatchedTracker::default());
        self.ranges.set(Arc::from([]));
    }

    fn clear(self) {
        self.load.cancel();
        self.tracker.with(WatchedTracker::clear);
        self.ranges.set(Arc::from([]));
    }

    fn finish_write(
        self,
        watched_epoch: Signal<u64>,
        epoch: u64,
        write: &watched::PendingWrite,
        result: &Result<app_core::history::WatchedSave, RequestError>,
    ) -> bool {
        let current_epoch = watched_epoch.get_untracked();
        if current_epoch != epoch {
            if self.epoch.get() != current_epoch {
                self.clear();
                return true;
            }
            return false;
        }
        let cleared = self
            .tracker
            .with(|tracker| tracker.finish_write(write, result));
        if cleared {
            self.load.cancel();
            self.ranges.set(Arc::from([]));
            watched_epoch.update(|value| *value = value.wrapping_add(1));
        }
        cleared
    }
}

#[derive(Clone)]
enum SheetCache {
    Empty,
    Fetching { url: String },
    Ready { url: String, image: ImageSrc },
    Terminal { url: String, sheet: Arc<Sheet> },
    Failed { url: String },
}

impl SheetCache {
    fn image(&self) -> Option<ImageSrc> {
        match self {
            Self::Ready { image, .. } => Some(image.clone()),
            Self::Empty | Self::Fetching { .. } | Self::Failed { .. } | Self::Terminal { .. } => {
                None
            }
        }
    }

    fn matches_url(&self, url: &str) -> bool {
        match self {
            Self::Empty => false,
            Self::Fetching { url: current }
            | Self::Ready { url: current, .. }
            | Self::Terminal { url: current, .. }
            | Self::Failed { url: current } => current == url,
        }
    }

    fn is_fetching(&self) -> bool {
        matches!(self, Self::Fetching { .. })
    }

    fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. } | Self::Terminal { .. })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviewPoint {
    Pointer(u64),
    Keyboard(u64),
}

#[derive(Clone, Copy)]
pub(super) struct Guide {
    started: Stored<bool>,
    chapters: Signal<Option<Result<Arc<[Chapter]>, ()>>>,
    heat_data: Stored<Option<Heatmap>>,
    heat_duration_ms: Stored<u64>,
    heat: Signal<Option<ImageSrc>>,
    board: Stored<Option<Storyboard>>,
    load_chapters: Task,
    load_heat: Task,
    load_board: Task,
    load_sheet: Task,
    sheet_cache: Signal<SheetCache>,
    cell: Signal<Option<(u32, u32)>>,
    terminal_hover: Option<Signal<Option<PreviewPoint>>>,
    clear: Task,
    discard: Task,
    gesture: Stored<ActiveGesture>,
    pinch_by_touch: Stored<bool>,
    scrub_chapter: Stored<Option<usize>>,
}

impl Guide {
    pub(super) fn new() -> Self {
        Self {
            started: stored(false),
            chapters: signal(None),
            heat_data: stored(None),
            heat_duration_ms: stored(0),
            heat: signal(None),
            board: stored(None),
            load_chapters: Task::new(),
            load_heat: Task::new(),
            load_board: Task::new(),
            load_sheet: Task::new(),
            sheet_cache: signal_with(SheetCache::Empty, SignalEquals::Never),
            cell: signal(None),
            terminal_hover: crate::terminal().then(|| signal(None)),
            clear: Task::new(),
            discard: Task::new(),
            gesture: stored(ActiveGesture::Idle {
                suppress_click: false,
            }),
            pinch_by_touch: stored(false),
            scrub_chapter: stored(None),
        }
    }

    pub(super) fn reset(self) {
        self.load_chapters.cancel();
        self.load_heat.cancel();
        self.load_board.cancel();
        self.load_sheet.cancel();
        self.clear.cancel();
        self.discard.cancel();
        self.started.replace(false);
        if let Some(hover) = self.terminal_hover {
            hover.set(None);
        }
        self.chapters.set(None);
        self.heat_data.replace(None);
        self.heat_duration_ms.replace(0);
        self.heat.set(None);
        self.board.replace(None);
        self.gesture.replace(ActiveGesture::Idle {
            suppress_click: false,
        });
        self.pinch_by_touch.replace(false);
        self.scrub_chapter.replace(None);
        self.drop_sheet();
    }

    pub(super) fn sync_heat(self, duration_ms: u64) {
        if duration_ms == 0 {
            return;
        }
        if self.heat_duration_ms.get() == duration_ms && self.heat.with_untracked(Option::is_some) {
            return;
        }
        let markup = self
            .heat_data
            .with(|heat| heat.as_ref().and_then(|heat| graph(heat, duration_ms)));
        if let Some(markup) = markup {
            self.heat_duration_ms.replace(duration_ms);
            self.heat.set(Some(ImageSrc::svg_markup(&markup)));
        }
    }

    fn drop_sheet(self) {
        self.sheet_cache.set(SheetCache::Empty);
        self.cell.set(None);
    }

    pub(super) fn can_hold(self) -> bool {
        matches!(self.gesture.get(), ActiveGesture::Pending { .. })
    }

    pub(super) fn suppress_click(self) -> bool {
        match self.gesture.get() {
            ActiveGesture::Idle {
                suppress_click: true,
            } => {
                self.gesture.replace(ActiveGesture::Idle {
                    suppress_click: false,
                });
                true
            }
            ActiveGesture::Pinch(_) | ActiveGesture::PinchCooldown => true,
            ActiveGesture::Idle {
                suppress_click: false,
            }
            | ActiveGesture::Bar { .. }
            | ActiveGesture::Pending { .. }
            | ActiveGesture::Relative { .. }
            | ActiveGesture::Vertical { .. } => false,
        }
    }

    fn chapter_index(self, seconds: f64) -> Option<usize> {
        self.chapters.with_untracked(|value| {
            let chapters = value.as_ref()?.as_ref().ok()?;
            let at = chapters.partition_point(|chapter| chapter.start <= seconds);
            let index = at.checked_sub(1)?;
            (chapters.get(index)?.end > seconds).then_some(index)
        })
    }

    pub(super) fn has_tile(self) -> bool {
        self.cell.with(Option::is_some) && self.sheet_cache.with(SheetCache::is_ready)
    }

    pub(super) fn terminal_tile_ratio(self) -> Option<f32> {
        let grid = self
            .board
            .with(|board| board.as_ref().map(Storyboard::grid))?;
        (grid.width > 0 && grid.height > 0).then(|| grid.width as f32 / grid.height as f32)
    }

    pub(super) fn terminal_tile(self) -> Option<(ImageSrc, f32)> {
        let (column, row) = self.cell.get()?;
        let grid = self
            .board
            .with(|board| board.as_ref().map(Storyboard::grid))?;
        self.sheet_cache.with(|cache| {
            let SheetCache::Terminal { sheet, .. } = cache else {
                return None;
            };
            let w = sheet.width / grid.columns;
            let h = sheet.height / grid.rows;
            let stride = sheet.width as usize * 4;
            let bytes = w as usize * 4;
            let mut tile = Vec::with_capacity(h as usize * bytes);
            for y in row * h..(row + 1) * h {
                let start = y as usize * stride + column as usize * bytes;
                tile.extend_from_slice(sheet.rgba.get(start..start + bytes)?);
            }
            Some((
                ImageSrc::rgba(w, h, tile),
                grid.width as f32 / grid.height as f32,
            ))
        })
    }

    pub(super) fn current_chapter(self, seconds: f64) -> Option<String> {
        self.chapters.with(|value| {
            let chapters = value.as_ref()?.as_ref().ok()?;
            let at = chapters.partition_point(|chapter| chapter.start <= seconds);
            let chapter = chapters.get(at.checked_sub(1)?)?;
            (chapter.end > seconds).then(|| chapter.title.clone())
        })
    }
}

impl Player {
    // Schedule behind subtitles and the first overlay window. A quality
    // change retains the board; opening a different part cancels all four jobs.
    pub(super) fn prepare_guide(self) {
        let guide = self.guide;
        if guide.started.replace(true) {
            return;
        }
        let detail = self.detail.get();
        if self.access.get_untracked().is_limited() || detail.series().is_some() {
            guide.chapters.set(Some(Ok(Arc::from([]))));
            return;
        }
        let Ok(index) = Timeline::new(&detail, self.active_clip()) else {
            guide.chapters.set(Some(Err(())));
            return;
        };
        self.read_chapters(index.clone());
        if detail.local().is_some() {
            return;
        }
        let heat = index.clone();
        self.shell.load(
            guide.load_heat,
            Priority::Background,
            move |app| heat.heat(app),
            move |result| {
                guide.heat_data.replace(result.ok().flatten());
                guide.heat_duration_ms.replace(0);
                self.sync_heat(self.duration_ms_untracked());
            },
        );
        self.shell.load(
            guide.load_board,
            Priority::Background,
            move |app| index.storyboard(app),
            move |result| {
                let board = result.ok().flatten();
                if cfg!(debug_assertions) {
                    log::info!("storyboard available={}", board.is_some());
                }
                guide.board.replace(board);
                self.update_tile();
            },
        );
    }

    fn read_chapters(self, index: Timeline) {
        self.guide.chapters.set(None);
        self.shell.load(
            self.guide.load_chapters,
            Priority::Background,
            move |app| index.chapters(app),
            move |result| {
                self.guide
                    .chapters
                    .set(Some(result.map(Arc::from).map_err(|_| ())))
            },
        );
    }

    pub(in crate::features) fn retry_chapters(self) {
        if self
            .guide
            .chapters
            .with_untracked(|state| matches!(state, Some(Err(_))))
            && let Ok(index) = Timeline::new(&self.detail.get(), self.active_clip())
        {
            self.read_chapters(index);
        }
    }

    pub(in crate::features) fn chapter_count(self) -> usize {
        self.guide.chapters.with(|state| match state {
            Some(Ok(values)) => values.len(),
            _ => 0,
        })
    }

    pub(in crate::features) fn chapter_status(self) -> Option<&'static str> {
        self.guide.chapters.with(|state| match state {
            Some(Ok(chapters)) if !chapters.is_empty() => None,
            Some(Ok(_)) if self.access.get().is_limited() => Some("片源不完整，无法查看章节"),
            Some(Ok(_)) => Some("这段视频没有章节"),
            Some(Err(_)) => Some("暂时无法加载，点按章节重试"),
            None => Some("正在准备章节…"),
        })
    }

    pub(in crate::features) fn chapter_label(self, index: usize) -> String {
        self.guide.chapters.with(|value| {
            index
                .checked_sub(1)
                .and_then(|i| value.as_ref()?.as_ref().ok()?.get(i))
                .map_or_else(
                    || "00:00    从头播放".into(),
                    |chapter| format!("{}    {}", clock(chapter.start as u64), chapter.title),
                )
        })
    }

    pub(in crate::features) fn jump_to_chapter(self, index: usize) {
        let seconds = self.guide.chapters.with_untracked(|value| {
            let i = index.checked_sub(1)?;
            Some(value.as_ref()?.as_ref().ok()?.get(i)?.start)
        });
        if index == 0 || seconds.is_some() {
            self.seek_to(seconds.unwrap_or(0.));
        }
    }

    pub(super) fn terminal_sample(self) -> Option<u64> {
        let hover = self.guide.terminal_hover?;
        self.scrub
            .get()
            .filter(|_| matches!(self.guide.gesture.get(), ActiveGesture::Bar { .. }))
            .or_else(|| {
                hover.get().map(|point| match point {
                    PreviewPoint::Pointer(ms) | PreviewPoint::Keyboard(ms) => ms,
                })
            })
    }

    pub(super) fn scan_start(self) -> Option<u64> {
        if !matches!(self.guide.gesture.get(), ActiveGesture::Idle { .. }) {
            return None;
        }
        let Some(target) = self.scrub.get_untracked() else {
            return Some(self.position());
        };
        self.guide.clear.cancel();
        self.end_sample();
        Some(target)
    }

    pub(super) fn scan_position(self) -> Option<u64> {
        match self.guide.terminal_hover?.get()? {
            PreviewPoint::Keyboard(ms) => Some(ms),
            PreviewPoint::Pointer(_) => None,
        }
    }

    pub(super) fn terminal_hover(self, next: Option<u64>) {
        if untracked(|| self.scan_position()).is_none() {
            self.terminal_point(next.map(PreviewPoint::Pointer));
        }
    }

    pub(super) fn terminal_point(self, next: Option<PreviewPoint>) {
        let Some(hover) = self.guide.terminal_hover else {
            return;
        };
        let old = hover.get_untracked();
        if old == next {
            return;
        }
        hover.set(next);
        if next.is_some() {
            if old.is_none() {
                self.guide.discard.cancel();
                if self.is_fullscreen_untracked() {
                    self.chrome.pin();
                }
            }
            self.update_tile();
        } else if self.scrub.get_untracked().is_none() {
            self.discard_preview();
            if self.is_fullscreen_untracked() {
                self.reveal();
            }
        }
    }

    fn tile_position(self) -> Option<u64> {
        if self.guide.terminal_hover.is_some() {
            if !untracked(|| self.terminal_has_picture()) {
                return None;
            }
            return untracked(|| self.terminal_sample());
        }
        self.scrub.get_untracked()
    }

    fn update_tile(self) {
        let guide = self.guide;
        let Some(position) = self.tile_position() else {
            return;
        };
        let action = guide.board.with(|board| {
            let board = board.as_ref()?;
            let frame = board.frame_at(position as f64 / 1000.)?;
            let (cell, load) = guide.sheet_cache.with_untracked(|cache| {
                let resident = cache.matches_url(frame.sheet.as_str());
                let cell = (resident && cache.is_ready()).then_some((frame.column, frame.row));
                let load = (!resident && !cache.is_fetching())
                    .then(|| (frame.sheet.clone(), board.grid()));
                (cell, load)
            });
            Some((cell, load))
        });
        let (cell, load) = action.unwrap_or_default();
        guide.cell.set(cell);
        let Some((url, grid)) = load else { return };
        let key = url.as_str().to_owned();
        guide
            .sheet_cache
            .set(SheetCache::Fetching { url: key.clone() });
        let client = self.shell.client.get();
        guide.load_sheet.start(async move {
            timer(Duration::from_millis(65)).await;
            // Skip sheets crossed during the debounce. Only the current
            // destination can schedule the next request.
            if self.tile_position().is_some_and(|position| {
                guide.board.with(|board| {
                    board
                        .as_ref()
                        .and_then(|b| b.frame_at(position as f64 / 1000.))
                        .is_some_and(|f| *f.sheet == url)
                })
            }) {
                let result = client
                    .read(Priority::Background, move |app| {
                        decode_sheet(app, &url, grid)
                    })
                    .await;
                // Remember failures as well, so moving inside a failed sheet
                // cannot keep resending it for each pointer event.
                if cfg!(debug_assertions) && result.is_err() {
                    log::info!("storyboard sheet unavailable");
                }
                match result {
                    Ok(s) => {
                        if cfg!(debug_assertions) {
                            log::info!("storyboard sheet={}x{}", s.width, s.height);
                        }
                        guide.sheet_cache.set(if guide.terminal_hover.is_some() {
                            SheetCache::Terminal {
                                url: key,
                                sheet: Arc::new(s),
                            }
                        } else {
                            SheetCache::Ready {
                                url: key,
                                image: ImageSrc::rgba(s.width, s.height, s.rgba),
                            }
                        });
                    }
                    Err(_) => {
                        guide.sheet_cache.set(SheetCache::Failed { url: key });
                    }
                }
            } else if guide.sheet_cache.with_untracked(SheetCache::is_fetching) {
                guide.sheet_cache.set(SheetCache::Empty);
            }
            self.update_tile();
        });
    }

    pub(super) fn show_sample(self, target: u64, momentary: bool) {
        let starting = self.scrub.get_untracked().is_none();
        if starting {
            self.clear_hint.cancel();
            self.hint.set(None);
            self.guide.discard.cancel();
            self.guide
                .scrub_chapter
                .replace(self.guide.chapter_index(target as f64 / 1000.));
            self.reveal();
        } else if !momentary {
            let next = self.guide.chapter_index(target as f64 / 1000.);
            let prev = self.guide.scrub_chapter.replace(next);
            if prev.is_some() && next.is_some() && prev != next {
                crate::kit::trigger_haptic(self.shell.policy_untracked(), Haptic::Selection);
            }
        }
        self.scrub.set(Some(target));
        self.update_tile();
        if momentary {
            self.guide.clear.start(async move {
                timer(Duration::from_millis(1250)).await;
                self.end_sample();
            });
        }
    }

    pub(super) fn end_sample(self) {
        let suppress_click = match self.guide.gesture.get() {
            ActiveGesture::Idle { suppress_click } => suppress_click,
            ActiveGesture::Bar { .. }
            | ActiveGesture::Pending { .. }
            | ActiveGesture::Relative { .. }
            | ActiveGesture::Vertical { .. }
            | ActiveGesture::Pinch(_)
            | ActiveGesture::PinchCooldown => false,
        };
        if let ActiveGesture::Vertical { vertical, .. } = self
            .guide
            .gesture
            .replace(ActiveGesture::Idle { suppress_click })
        {
            match vertical {
                Some(Vertical::Level(level)) => level.cancel(self),
                Some(Vertical::Caption(_)) => self.caption_preview.set(None),
                Some(Vertical::Details(_)) => self.finish_details(true),
                Some(Vertical::Fullscreen(_)) | None => {}
            }
        }
        if self.scrub.get_untracked().is_none() {
            return;
        }
        self.scrub.set(None);
        self.guide.scrub_chapter.replace(None);
        if self
            .guide
            .terminal_hover
            .is_some_and(|hover| hover.get_untracked().is_some())
        {
            self.update_tile();
        } else {
            self.discard_preview();
        }
        self.reveal();
    }

    fn discard_preview(self) {
        self.guide.cell.set(None);
        self.guide.discard.start(async move {
            timer(Duration::from_secs(12)).await;
            self.guide.load_sheet.cancel();
            self.guide.drop_sheet();
        });
    }

    pub(super) fn pinch_end_fallback(self, scale: f32) {
        if self.guide.pinch_by_touch.replace(false) {
            return;
        }
        if let Some(action) = output::pinch_action_from_scale(scale) {
            self.handle_pinch(action);
        }
    }

    pub(super) fn scrub_input(self, event: &TouchEvent, bar: Option<f32>, height: f32) {
        let guide = self.guide;
        if self.hold.touching() {
            if event.phase != TouchPhase::Move || event.points.len() != 1 {
                self.release_touch();
                if bar.is_some() || event.points.len() < 2 {
                    return;
                }
            } else {
                return;
            }
        }
        if bar.is_none() && event.points.len() >= 2 {
            guide.pinch_by_touch.replace(true);
            if event.phase == TouchPhase::Cancel {
                self.end_sample();
                guide.gesture.replace(ActiveGesture::Idle {
                    suppress_click: true,
                });
                return;
            }
            if event.phase == TouchPhase::End {
                let remaining = event.points.iter().filter(|p| !p.changed).count();
                if remaining == 0 {
                    self.end_sample();
                    guide.gesture.replace(ActiveGesture::Idle {
                        suppress_click: true,
                    });
                } else if remaining == 1 {
                    self.end_sample();
                    guide.gesture.replace(ActiveGesture::PinchCooldown);
                }
                return;
            }
            if !self.can_stage_touch() {
                self.end_sample();
                guide.gesture.replace(ActiveGesture::PinchCooldown);
                return;
            }
            match guide.gesture.get() {
                ActiveGesture::Pinch(mut pinch) => {
                    if event.phase == TouchPhase::Move {
                        let action = pinch.update(&event.points);
                        guide.gesture.replace(ActiveGesture::Pinch(pinch));
                        if let Some(action) = action {
                            self.handle_pinch(action);
                            guide.gesture.replace(ActiveGesture::PinchCooldown);
                        }
                    }
                }
                ActiveGesture::PinchCooldown => {}
                _ => {
                    self.cancel_hold();
                    self.end_sample();
                    self.levels.clear();
                    let pinch = PinchGesture::start(&event.points[0], &event.points[1]);
                    guide.gesture.replace(ActiveGesture::Pinch(pinch));
                }
            }
            return;
        }
        let [point] = event.points.as_slice() else {
            self.end_sample();
            guide.gesture.replace(ActiveGesture::Idle {
                suppress_click: true,
            });
            return;
        };
        if matches!(
            guide.gesture.get(),
            ActiveGesture::Pinch(_) | ActiveGesture::PinchCooldown
        ) && event.phase != TouchPhase::Start
        {
            if matches!(event.phase, TouchPhase::End | TouchPhase::Cancel) {
                guide.gesture.replace(ActiveGesture::Idle {
                    suppress_click: true,
                });
            }
            return;
        }
        if event.phase == TouchPhase::Cancel {
            self.end_sample();
            guide.gesture.replace(ActiveGesture::Idle {
                suppress_click: true,
            });
            return;
        }
        if event.phase == TouchPhase::Start {
            self.cancel_hold();
            guide.pinch_by_touch.replace(false);
            let duration = self.duration_ms_untracked();
            let edge = point.pointer_type == PointerType::Touch
                && self.shell.policy_untracked().touch_gestures_enabled()
                && in_edge_guard(
                    point.page.x.0,
                    self.shell.ui_ctx.get_untracked().viewport.width.0,
                );
            if (bar.is_some() && duration == 0) || (bar.is_none() && edge) {
                guide.gesture.replace(ActiveGesture::Idle {
                    suppress_click: false,
                });
                return;
            }
            guide.clear.cancel();
            self.end_sample();
            self.levels.clear();
            let width = bar.unwrap_or_else(|| self.width.get_untracked()).max(1.);
            let next = if bar.is_some() {
                ActiveGesture::Bar {
                    edge: edge.then_some(point.page.x.0),
                    id: point.id,
                    width,
                    duration,
                }
            } else {
                let fraction = point.location.x.0 / width;
                let vertical = self
                    .start_caption_drag(point.location, width, height)
                    .map(Vertical::Caption)
                    .or_else(|| {
                        (crate::features::output::level_zone(fraction).is_none()
                            && untracked(|| self.portrait_fullscreen())
                            && !self.selecting()
                            && !self.has_error_untracked())
                        .then(|| Vertical::Details(untracked(|| self.detail_fraction())))
                    })
                    .or_else(|| self.start_level(fraction, height).map(Vertical::Level))
                    .or_else(|| {
                        output::FullscreenSwipe::start(point, fraction)
                            .filter(|_| self.can_stage_touch() && !self.selecting())
                            .map(Vertical::Fullscreen)
                    });
                ActiveGesture::Pending {
                    id: point.id,
                    x: point.page.x.0,
                    y: point.page.y.0,
                    width,
                    position: self.position(),
                    duration,
                    vertical,
                }
            };
            guide.gesture.replace(next);
        }
        let mut gesture = guide.gesture.get();
        let Some(gesture_id) = gesture.pointer_id() else {
            return;
        };
        if gesture_id != point.id {
            self.end_sample();
            return;
        }
        if let ActiveGesture::Bar {
            edge: Some(start), ..
        } = gesture
        {
            if (point.page.x.0 - start).abs() >= 8. {
                self.end_sample();
                return;
            }
            if event.phase != TouchPhase::End {
                return;
            }
        }
        let mut local = point.location.x.0;
        if let Some(width) = bar
            && guide.terminal_hover.is_some()
        {
            local = super::terminal::track_x(local, width, crate::terminal_cell().width.0);
        }
        let target = gesture.update(point.page.x.0, point.page.y.0, local);
        let moved = !matches!(gesture, ActiveGesture::Pending { .. });
        if let ActiveGesture::Vertical { y, vertical, .. } = &mut gesture {
            let dy = point.page.y.0 - *y;
            match vertical {
                Some(Vertical::Level(level)) => level.update(self, dy),
                Some(Vertical::Caption(drag)) => drag.update(self, dy),
                Some(Vertical::Details(start)) => self.drag_details(*start, dy),
                Some(Vertical::Fullscreen(_)) | None => {}
            }
        }
        if event.phase == TouchPhase::End {
            guide.gesture.replace(ActiveGesture::Idle {
                suppress_click: moved,
            });
            if let ActiveGesture::Vertical { vertical, .. } = gesture {
                match vertical {
                    Some(Vertical::Level(level)) => level.finish(self),
                    Some(Vertical::Caption(_)) => self.finish_caption_drag(),
                    Some(Vertical::Details(_)) => self.finish_details(false),
                    Some(Vertical::Fullscreen(swipe)) => {
                        if self.can_stage_touch() && !self.selecting() {
                            swipe.finish(
                                point,
                                self.shell,
                                self.is_fullscreen_untracked(),
                                |yes| self.set_full(yes),
                            );
                        }
                    }
                    None => {}
                }
            }
            self.end_sample();
            if let Some(target) = target {
                self.command("seek", json!(target));
            }
        } else {
            guide.gesture.replace(gesture);
            if let Some(target) = target {
                self.shell.keys.set(false);
                self.tool.set(None);
                self.show_sample(target, false);
            }
        }
    }

    pub(super) fn preview_mounted(self) -> bool {
        self.scrub.with(Option::is_some) || self.guide.sheet_cache.with(SheetCache::is_ready)
    }

    pub(super) fn preview_card(self) -> View {
        let guide = self.guide;
        let time = computed(move || self.scrub.get().unwrap_or(0) / 1000);
        let caption = computed(move || {
            let seconds = time.get();
            match guide.current_chapter(seconds as f64) {
                Some(chapter) => format!("{}   {chapter}", clock(seconds)),
                None => clock(seconds),
            }
        });
        let narrow = computed(move || self.width.get() < 540.);
        view()
            .absolute()
            .inset_0()
            .justify_center()
            .items_center()
            .pb(move || px(if narrow.get() { 58. } else { 24. }))
            .pointer_events(PointerEvents::None)
            .test_id("player-preview")
            .accessibility_elements_hidden(true)
            .opacity(move || {
                if self.scrub.with(Option::is_some) {
                    1_f32
                } else {
                    0_f32
                }
            })
            .child(timeline::preview_card(
                self.shell.tv,
                dynamic(move || {
                    let src = guide.sheet_cache.with(SheetCache::image)?;
                    let grid = guide
                        .board
                        .with(|board| board.as_ref().map(Storyboard::grid))?;
                    let ratio = grid.width as f32 / grid.height as f32;
                    let w = move || {
                        let max = if narrow.get() {
                            108_f32
                        } else if self.shell.tv {
                            240.
                        } else {
                            160.
                        };
                        max.min(max * ratio * 0.62)
                    };
                    let h = move || w() / ratio;
                    let ready = signal(false);
                    Some(
                        view()
                            .w(move || px(w()))
                            .h(move || {
                                px(if ready.get() && guide.cell.get().is_some() {
                                    h()
                                } else {
                                    0.
                                })
                            })
                            .overflow_hidden()
                            .rounded(px(3.))
                            .child(
                                image(src)
                                    .on_load(move |_: &Size<DevicePixels>| {
                                        ready.set(true);
                                        if cfg!(debug_assertions) {
                                            log::info!("storyboard mounted");
                                        }
                                    })
                                    .on_error(move |_: &str| {
                                        ready.set(false);
                                        log::warn!("storyboard display failed");
                                    })
                                    .absolute()
                                    .object_fit(ResizeMode::Stretch)
                                    .fade_duration(0_f32)
                                    .w(move || px(w() * grid.columns as f32))
                                    .h(move || px(h() * grid.rows as f32))
                                    .left(move || {
                                        px(-w() * guide.cell.get().unwrap_or_default().0 as f32)
                                    })
                                    .top(move || {
                                        px(-h() * guide.cell.get().unwrap_or_default().1 as f32)
                                    }),
                            ),
                    )
                }),
                label(
                    move || caption.get(),
                    if self.shell.tv { 19. } else { 14. },
                    tokens::player::INK,
                )
                .max_w(relative(1.))
                .mx(px(4.)),
            ))
    }

    pub(super) fn sync_heat(self, duration_ms: u64) {
        self.guide.sync_heat(duration_ms);
    }

    pub(super) fn chapter_ticks(self, duration: f64) -> Option<nsh_core::element::Image> {
        let chapters = self.guide.chapters.get()?.ok()?;
        timeline::chapter_ticks(chapters.iter().map(|chapter| chapter.start), duration)
    }

    pub(super) fn prepare_watched(self, position_secs: f64) {
        let watched = self.watched;
        let detail = self.detail.get();
        let clip = self.active_clip();
        let media = if self.access.get_untracked().is_limited() {
            None
        } else {
            watched::media_for(&detail, &clip)
        };
        let same_media = watched.tracker.with(|t| t.media() == media.as_ref());
        if !same_media {
            watched.load.cancel();
            watched.tracker.with(|t| t.select(media));
            watched.ranges.set(Arc::from([]));
            self.load_watched();
        } else if watched.epoch.get() != self.shell.watched_epoch.get_untracked() {
            self.load_watched();
        }
        watched.tracker.with(|t| t.start(position_secs));
    }

    fn load_watched(self) {
        let watched = self.watched;
        let epoch = self.shell.watched_epoch.get_untracked();
        if watched.epoch.get() != epoch {
            watched.clear();
        }
        watched.epoch.replace(epoch);
        let Some(media) = watched.tracker.with(|t| t.media().cloned()) else {
            return;
        };
        let Some(history) = self
            .detail
            .get()
            .history
            .filter(|h| h.recording.is_current())
        else {
            return;
        };
        let identity = history.identity;
        self.shell.load_local(
            watched.load,
            move |app| watched::load(app, identity, media),
            move |result| {
                if self.shell.watched_epoch.get_untracked() != epoch
                    || !history.recording.is_current()
                {
                    return;
                }
                if let Ok((key, coverage)) = result {
                    let updated = watched.tracker.with(|tracker| {
                        if tracker.bind(key, coverage, crate::media_now()) {
                            Some(Arc::<[TimeRange]>::from(tracker.ranges()))
                        } else {
                            None
                        }
                    });
                    if let Some(ranges) = updated {
                        watched.ranges.set(ranges);
                    }
                }
            },
        );
    }

    pub(super) fn observe_watched(self, next: &NativeStatus, confirmed: bool) {
        if self.audio_only() || self.access.get_untracked().is_limited() {
            return;
        }
        let epoch = self.shell.watched_epoch.get_untracked();
        if self.watched.epoch.get() != epoch {
            self.watched.clear();
            self.load_watched();
        }
        let changed = self.watched.tracker.with(|tracker| {
            tracker.observe(
                next.playback_phase(),
                next.position_ms as f64 / 1000.,
                next.duration_ms as f64 / 1000.,
                next.speed,
                next.external_seek_revision,
                confirmed,
                false,
            )
        });
        if changed {
            let ranges = self
                .watched
                .tracker
                .with(|tracker| Arc::<[TimeRange]>::from(tracker.ranges()));
            self.watched.ranges.set(ranges);
        }
        let force =
            next.is_released() || next.is_ended() || matches!(next.state, NativeState::Paused);
        self.flush_watched(force);
    }

    pub(super) fn flush_watched(self, force: bool) {
        if !self.detail.get().records_progress() || self.access.get_untracked().is_limited() {
            return;
        }
        let epoch = self.shell.watched_epoch.get_untracked();
        if self.watched.epoch.get() != epoch {
            self.watched.clear();
            return;
        }
        let Some(write) = self
            .watched
            .tracker
            .with(|tracker| tracker.take_pending(force, crate::media_now()))
        else {
            return;
        };
        let write = Arc::new(write);
        let pending = Arc::clone(&write);
        let client = self.shell.client.get();
        let shell = self.shell;
        let player = self.watched.load.owner;
        let done = client.enqueue_write(move |app| {
            watched::merge(app, &pending.key, pending.revision, &pending.intervals)
        });
        spawn_in(shell.owner, async move {
            let result = done.await;
            if let Err(ref error) = result {
                client.diagnostics().warn(
                    "player::flush_watched",
                    &format!("watched save failed ({})", error.diagnostic()),
                );
            }
            if !player.is_live() {
                return;
            }
            if self
                .watched
                .finish_write(shell.watched_epoch, epoch, &write, &result)
            {
                self.load_watched();
            }
        });
    }

    pub(super) fn has_watched_ranges(self) -> bool {
        self.watched.ranges.with_untracked(|r| !r.is_empty())
    }

    pub(super) fn clear_watched(self) {
        let client = self.shell.client.get();
        let shell = self.shell;
        self.watched.clear();
        let player = self.watched.load.owner;
        let done = client.enqueue_write(watched::clear_all);
        spawn_in(shell.owner, async move {
            let result = done.await;
            if result.is_ok() {
                shell
                    .watched_epoch
                    .update(|epoch| *epoch = epoch.wrapping_add(1));
            }
            if !player.is_live() {
                return;
            }
            self.load_watched();
            match result {
                Ok(()) => self.message("已清除已看区间"),
                Err(_) => self.message("清除已看区间失败，请重试"),
            }
        });
    }

    pub(super) fn watched_strip(self, width: Signal<f32>) -> impl IntoElement {
        let duration = computed(move || self.duration_ms() as f64 / 1000.);
        let spans = computed(move || {
            watched_spans(
                &self.watched.ranges.get(),
                duration.get(),
                width.get() * pixel_ratio(),
            )
        });
        let has_ranges = computed(move || spans.with(|ranges| !ranges.is_empty()));
        dynamic(move || {
            let picture = self.guide.heat.get();
            if picture.is_none() && !has_ranges.get() {
                return None;
            }
            let height = heat_strip_height(self.shell.policy().experience);
            Some(timeline::watched_strip(picture, height, spans))
        })
    }
}

fn watched_spans(ranges: &[TimeRange], duration: f64, pixels: f32) -> Vec<timeline::Span> {
    let mut spans: Vec<timeline::Span> = Vec::new();
    let pixels = pixels.round();
    if duration <= 0. || pixels < 1. {
        return spans;
    }
    let snap = |time| (timeline::fraction(time, duration) * pixels).round();
    for range in ranges.iter().take_while(|range| range.start() < duration) {
        let left = snap(range.start());
        let right = snap(range.end());
        if right <= left {
            continue;
        }
        if let Some(last) = spans.last_mut()
            && left <= last.left + last.width
        {
            last.width = right - last.left;
        } else {
            spans.push(timeline::Span {
                left,
                width: right - left,
            });
        }
    }
    for span in &mut spans {
        span.left /= pixels;
        span.width /= pixels;
    }
    spans
}

#[derive(Clone, Copy)]
enum Vertical {
    Fullscreen(output::FullscreenSwipe),
    Details(f32),
    Level(levels::Drag),
    Caption(caption_drag::Drag),
}

#[derive(Clone, Copy)]
enum ActiveGesture {
    Idle {
        suppress_click: bool,
    },
    Bar {
        edge: Option<f32>,
        id: u32,
        width: f32,
        duration: u64,
    },
    Pending {
        id: u32,
        x: f32,
        y: f32,
        width: f32,
        position: u64,
        duration: u64,
        vertical: Option<Vertical>,
    },
    Relative {
        id: u32,
        x: f32,
        width: f32,
        position: u64,
        duration: u64,
    },
    Vertical {
        id: u32,
        y: f32,
        vertical: Option<Vertical>,
    },
    Pinch(PinchGesture),
    PinchCooldown,
}

impl ActiveGesture {
    fn pointer_id(self) -> Option<u32> {
        match self {
            Self::Idle { .. } | Self::Pinch(_) | Self::PinchCooldown => None,
            Self::Bar { id, .. }
            | Self::Pending { id, .. }
            | Self::Relative { id, .. }
            | Self::Vertical { id, .. } => Some(id),
        }
    }

    fn update(&mut self, x: f32, y: f32, local_x: f32) -> Option<u64> {
        if let Self::Pending {
            id,
            x: ox,
            y: oy,
            width,
            position,
            duration,
            vertical,
        } = *self
        {
            let dx = x - ox;
            let dy = y - oy;
            if dx.abs().max(dy.abs()) >= 14. {
                *self = if dx.abs() > dy.abs() * 1.2 {
                    if duration > 0 {
                        Self::Relative {
                            id,
                            x: ox,
                            width,
                            position,
                            duration,
                        }
                    } else {
                        Self::Vertical {
                            id,
                            y: oy,
                            vertical: None,
                        }
                    }
                } else {
                    Self::Vertical {
                        id,
                        y: oy,
                        vertical,
                    }
                };
            }
        }
        match *self {
            Self::Bar {
                width, duration, ..
            } => Some(timeline::scrub(local_x, width, duration)),
            Self::Relative {
                x: ox,
                width,
                position,
                duration,
                ..
            } => {
                let dx = x - ox;
                let span = duration.min(120_000);
                let delta = (dx / width * span as f32) as i64;
                Some(position.saturating_add_signed(delta).min(duration))
            }
            Self::Idle { .. }
            | Self::Pending { .. }
            | Self::Vertical { .. }
            | Self::Pinch(_)
            | Self::PinchCooldown => None,
        }
    }
}

fn heat_strip_height(experience: Experience) -> f32 {
    match experience {
        Experience::Phone => 14.,
        Experience::Tablet => 18.,
        Experience::Tv => 22.,
    }
}

fn graph(heat: &Heatmap, duration_ms: u64) -> Option<String> {
    timeline::heat_graph(heat.points(), heat.interval(), duration_ms as f64 / 1000.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(duration: u64) -> ActiveGesture {
        ActiveGesture::Pending {
            id: 1,
            x: 500.,
            y: 500.,
            width: 1000.,
            position: 50_000,
            duration,
            vertical: None,
        }
    }

    #[test]
    fn gesture_locks_first_direction_and_uses_a_stable_origin() {
        let mut drag = pending(200_000);
        assert_eq!(drag.update(510., 504., 12.), None);
        assert_eq!(drag.update(750., 504., 12.), Some(80_000));
        assert_eq!(drag.update(750., 0., 900.), Some(80_000));
        assert_eq!(drag.update(250., 0., 999.), Some(20_000));
        assert_eq!(drag.update(0., 0., 300.), Some(0));
        let mut vertical = pending(200_000);
        assert_eq!(vertical.update(509., 525., 650.), None);
        assert_eq!(vertical.update(900., 512., 650.), None);
    }

    #[test]
    fn bar_clamps_to_media_and_short_clip_fits_a_swipe() {
        let mut bar = ActiveGesture::Bar {
            edge: None,
            id: 1,
            width: 1000.,
            duration: 200_000,
        };
        assert_eq!(bar.update(20., 0., -50.), Some(0));
        assert_eq!(bar.update(20., 0., 500.), Some(100_000));
        assert_eq!(bar.update(20., 0., 1003.), Some(200_000));
        let mut drag = pending(60_000);
        assert_eq!(drag.update(250., 500., 100.), Some(35_000));
        assert_eq!(drag.update(890., 500., 100.), Some(60_000));
    }

    #[test]
    fn watched_spans_keep_seek_gaps_and_merge_only_at_display_resolution() {
        use timeline::Span;
        let ranges = [(0., 24.9), (25.1, 50.), (75., 110.), (120., 130.)]
            .map(|(start, end)| TimeRange::new(start, end).unwrap());
        assert!(watched_spans(&ranges, 0., 400.).is_empty());
        assert!(watched_spans(&ranges, 100., 0.).is_empty());
        assert_eq!(
            watched_spans(&ranges, 100., 400.),
            [
                Span {
                    left: 0.,
                    width: 0.5
                },
                Span {
                    left: 0.75,
                    width: 0.25
                }
            ]
        );
        assert_eq!(watched_spans(&ranges, 100., 1000.).len(), 3);
    }

    #[test]
    fn timeline_preview_uses_chapter_bounds_even_without_a_storyboard() -> Result<(), String> {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn ChapterFixture() -> impl IntoElement {
            let guide = Guide::new();
            guide.chapters.set(Some(Ok(std::sync::Arc::from([Chapter {
                start: 30.5,
                end: 32.,
                title: "山路".into(),
            }]))));
            text(move || {
                [30.499, 30.5, 31.999, 32.]
                    .map(|second| guide.current_chapter(second).unwrap_or_default())
                    .join("/")
            })
        }

        let config = EngineConfig::new(windowed_root::<ChapterFixture>());
        let mut ui = Headless::start(config).map_err(|e| e.to_string())?;
        ui.first_render()?;
        ui.wait_for("text:/山路/山路/")?;
        Ok(())
    }

    #[test]
    fn guide_rebuilds_heat_strip_when_duration_arrives_later() -> Result<(), String> {
        use nsh_core::platform::Os;
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn HeatSyncFixture() -> impl IntoElement {
            let guide = Guide::new();
            let heat = Heatmap::normalize(1., vec![1., 4., 2.]).unwrap().unwrap();
            guide.heat_data.replace(Some(heat));
            guide.sync_heat(0);
            let spans = computed(|| {
                vec![timeline::Span {
                    left: 0.25,
                    width: 0.5,
                }]
            });
            let markers = signal(false);
            let watched = dynamic(move || {
                timeline::watched_strip(
                    guide.heat.get(),
                    heat_strip_height(Experience::Phone),
                    spans,
                )
            });
            let marks = dynamic(move || {
                let segment = markers.get().then(|| {
                    timeline::Span {
                        left: 0.25,
                        width: 0.25,
                    }
                    .view(rgb(0xd25669))
                    .test_id("segment")
                });
                let ticks = markers
                    .get()
                    .then(|| timeline::chapter_ticks([1.], 3.))
                    .flatten();
                timeline::marker_strip(segment, ticks)
            });
            view()
                .size_full()
                .child(
                    view()
                        .size(px(44.))
                        .test_id("set-duration")
                        .on_press(move || guide.sync_heat(3000)),
                )
                .child(
                    view()
                        .size(px(44.))
                        .test_id("add-markers")
                        .on_press(move || markers.set(true)),
                )
                .child(
                    timeline::Rail::playback(3.)
                        .view(|| 0.5, || 0.75)
                        .test_id("rail")
                        .child(timeline::annotations(watched, marks)),
                )
        }

        let mut config = EngineConfig::new(windowed_root::<HeatSyncFixture>());
        config.environment.os = Os::Android;
        let mut ui = Headless::start(config).map_err(|e| e.to_string())?;
        ui.first_render()?;
        assert!(ui.screen().id("id:player-heat-strip").is_err());
        let bounds = |ui: &Headless, id: &str| -> Result<_, String> {
            let item = ui.screen().layout(id)?.ok_or_else(|| id.to_string())?;
            assert!(!item.hidden && !item.clipped, "{id}");
            Ok(item.bounds)
        };
        let rail = bounds(&ui, "id:rail")?;
        let flat = bounds(&ui, "id:player-watched-ranges")?;
        assert!(flat.origin.y + flat.size.height < rail.origin.y);
        assert!(ui.screen().id("id:player-marker-strip").is_err());
        ui.press("id:add-markers")?;
        ui.wait_for("id:player-marker-strip")?;
        let flat = bounds(&ui, "id:player-watched-ranges")?;
        let marks = bounds(&ui, "id:player-marker-strip")?;
        assert!(flat.origin.y + flat.size.height < marks.origin.y);
        assert!(marks.origin.y + marks.size.height < rail.origin.y);
        ui.press("id:set-duration")?;
        ui.wait_for("id:player-heat-strip")?;
        assert!(ui.screen().id("id:player-watched-ranges").is_err());
        for (width, height) in [(360., 720.), (720., 360.)] {
            ui.set_viewport(Size {
                width: px(width),
                height: px(height),
            })?;
            let rail = bounds(&ui, "id:rail")?;
            let wave = bounds(&ui, "id:player-heat-strip")?;
            let marks = bounds(&ui, "id:player-marker-strip")?;
            let segment = bounds(&ui, "id:segment")?;
            let played = bounds(&ui, "id:player-progress-played")?;
            assert_eq!(wave.size.width, rail.size.width);
            assert_eq!(marks.size.width, rail.size.width);
            assert!(wave.origin.y + wave.size.height < marks.origin.y);
            assert!(segment.origin.y + segment.size.height < rail.origin.y);
            assert_eq!(played.origin, rail.origin);
            assert_eq!(played.size.width, rail.size.width * 0.5);
        }
        Ok(())
    }

    #[test]
    fn edge_guard_excludes_left_and_right_back_gesture_strips() {
        assert!(in_edge_guard(10., 421.));
        assert!(in_edge_guard(30., 421.));
        assert!(!in_edge_guard(31., 421.));
        assert!(!in_edge_guard(390., 421.));
        assert!(in_edge_guard(391., 421.));
        assert!(in_edge_guard(418., 421.));
        assert!(!in_edge_guard(10., 100.));
    }

    #[test]
    fn watched_finish_write_restores_errors_handles_cleared_and_respects_epoch()
    -> Result<(), String> {
        use std::num::NonZeroU64;

        use app_core::{
            accounts::Identity,
            history::{WatchedCoverage, WatchedKey, WatchedMedia, WatchedRevision, WatchedSave},
            links::Bvid,
            timeline::WatchedIntervals,
        };
        use media_core::playback::Phase;
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn WatchedWriteFixture() -> impl IntoElement {
            let watched_epoch = signal(0u64);
            let watched = Watched::new(0);
            let media = WatchedMedia::Part {
                bvid: Bvid::parse("BV1mK4y1C7Bz").unwrap(),
                cid: NonZeroU64::new(10).unwrap(),
            };
            let key = WatchedKey {
                identity: Identity::Guest,
                media: media.clone(),
            };
            let range = |start: f64, end: f64| TimeRange::new(start, end).unwrap();
            let bind_rev = |rev: u64| {
                watched.tracker.with(|tracker| {
                    tracker.select(Some(media.clone()));
                    let mut intervals = WatchedIntervals::default();
                    intervals.insert(range(0., 2.));
                    assert!(tracker.bind(
                        key.clone(),
                        WatchedCoverage {
                            revision: WatchedRevision(rev),
                            intervals,
                        },
                        crate::media_now(),
                    ));
                    assert!(!tracker.observe(Phase::Playing, 5., 60., 1., 0, true, false));
                    assert!(tracker.observe(Phase::Playing, 5.5, 60., 1., 0, true, false));
                    assert!(tracker.observe(Phase::Playing, 6., 60., 1., 0, true, false));
                });
                watched.ranges.set(
                    watched
                        .tracker
                        .with(|tracker| Arc::<[TimeRange]>::from(tracker.ranges())),
                );
            };

            bind_rev(0);
            let first = watched
                .tracker
                .with(|tracker| tracker.take_pending(true, crate::media_now()))
                .unwrap();
            let reload_on_err = watched.finish_write(
                watched_epoch,
                0,
                &first,
                &Err(RequestError::Retryable("disk".into())),
            );
            assert!(!reload_on_err);
            assert_eq!(watched_epoch.get_untracked(), 0);
            assert_eq!(watched.ranges.get_untracked().len(), 2);
            let retried = watched
                .tracker
                .with(|tracker| tracker.take_pending(true, crate::media_now()))
                .unwrap();
            assert_eq!(retried.intervals.as_slice(), &[range(5., 6.)]);

            let reload_on_cleared =
                watched.finish_write(watched_epoch, 0, &retried, &Ok(WatchedSave::Cleared));
            assert!(reload_on_cleared);
            assert_eq!(watched_epoch.get_untracked(), 1);
            assert!(watched.ranges.get_untracked().is_empty());
            assert!(
                watched
                    .tracker
                    .with(|tracker| tracker.take_pending(true, crate::media_now()))
                    .is_none()
            );

            watched.epoch.replace(1);
            bind_rev(1);
            let second = watched
                .tracker
                .with(|tracker| tracker.take_pending(true, crate::media_now()))
                .unwrap();
            watched_epoch.set(2);
            let stale_err_reload = watched.finish_write(
                watched_epoch,
                1,
                &second,
                &Err(RequestError::Retryable("stale".into())),
            );
            assert!(stale_err_reload);
            assert_eq!(watched_epoch.get_untracked(), 2);
            assert!(watched.ranges.get_untracked().is_empty());
            assert!(
                watched
                    .tracker
                    .with(|tracker| tracker.take_pending(true, crate::media_now()))
                    .is_none()
            );

            watched.epoch.replace(2);
            bind_rev(2);
            let already_synced =
                watched.finish_write(watched_epoch, 1, &second, &Ok(WatchedSave::Cleared));
            assert!(!already_synced);
            assert_eq!(watched_epoch.get_untracked(), 2);
            assert_eq!(watched.ranges.get_untracked().len(), 2);

            text("watched-ok")
        }

        let config = EngineConfig::new(windowed_root::<WatchedWriteFixture>());
        let mut ui = Headless::start(config).map_err(|e| e.to_string())?;
        ui.first_render()?;
        ui.wait_for("text:watched-ok")?;
        Ok(())
    }

    #[test]
    fn client_enqueue_write_preserves_fifo_order_and_surfaces_ok_err_and_dropped_sender() {
        use std::{
            collections::VecDeque,
            pin::pin,
            sync::{Arc, Mutex},
            task::{Context, Poll, Waker},
        };

        use nsh_client::{Client, Executor, Job, Queue, preferences::Preferences};

        struct QueuedExecutor {
            queues: Mutex<Vec<Queue>>,
            jobs: Mutex<VecDeque<Job>>,
            reject: bool,
        }

        impl Executor for QueuedExecutor {
            fn submit(&self, queue: Queue, job: Job) -> Result<(), RequestError> {
                self.queues
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(queue);
                if self.reject {
                    Err(RequestError::Retryable("closed".into()))
                } else {
                    self.jobs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push_back(job);
                    Ok(())
                }
            }
        }

        let app = mobile_client::in_memory_replay_application();
        let exec = Arc::new(QueuedExecutor {
            queues: Mutex::new(Vec::new()),
            jobs: Mutex::new(VecDeque::new()),
            reject: false,
        });
        let client =
            Client::in_memory(app.clone(), Preferences::default()).with_executor(exec.clone());

        let order = Arc::new(Mutex::new(Vec::new()));
        let order_first = Arc::clone(&order);
        let order_second = Arc::clone(&order);
        let mut first = pin!(client.enqueue_write(move |_| {
            order_first
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push("first");
            Ok(42u32)
        }));
        let mut second = pin!(client.enqueue_write(move |_| {
            order_second
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push("second");
            Err::<u32, _>(RequestError::Unavailable("failed".into()))
        }));
        let mut dropped = pin!(client.enqueue_write(|_| Ok(99u32)));

        assert_eq!(
            *exec.queues.lock().unwrap_or_else(|e| e.into_inner()),
            vec![Queue::Write, Queue::Write, Queue::Write]
        );
        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(second.as_mut().poll(&mut cx), Poll::Pending));
        assert!(matches!(first.as_mut().poll(&mut cx), Poll::Pending));
        assert!(matches!(dropped.as_mut().poll(&mut cx), Poll::Pending));

        let job1 = exec
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap();
        let job2 = exec
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap();
        let job3 = exec
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap();
        job1(&app);
        job2(&app);
        drop(job3);

        assert_eq!(
            *order.lock().unwrap_or_else(|e| e.into_inner()),
            vec!["first", "second"]
        );
        assert!(matches!(
            second.as_mut().poll(&mut cx),
            Poll::Ready(Err(RequestError::Unavailable(_)))
        ));
        assert!(matches!(first.as_mut().poll(&mut cx), Poll::Ready(Ok(42))));
        assert!(matches!(
            dropped.as_mut().poll(&mut cx),
            Poll::Ready(Err(RequestError::Retryable(_)))
        ));

        let rejecting = Arc::new(QueuedExecutor {
            queues: Mutex::new(Vec::new()),
            jobs: Mutex::new(VecDeque::new()),
            reject: true,
        });
        let rejected_client = client.with_executor(rejecting);
        let mut rejected = pin!(rejected_client.enqueue_write(|_| Ok(())));
        assert!(matches!(
            rejected.as_mut().poll(&mut cx),
            Poll::Ready(Err(RequestError::Retryable(_)))
        ));
    }

    #[test]
    fn player_watched_epoch_invariants_cover_load_flush_prepare_and_clear_windows()
    -> Result<(), String> {
        use std::{
            collections::VecDeque,
            num::{NonZeroU32, NonZeroU64},
            sync::{Arc, Mutex},
            time::Duration,
        };

        use app_core::{
            VideoDetail, VideoPart,
            accounts::Identity,
            history::{WatchedCoverage, WatchedKey, WatchedMedia, WatchedRevision},
            links::Bvid,
            timeline::WatchedIntervals,
        };
        use media_core::playback::Phase;
        use nsh_client::{Executor, Job, Queue, catalog::Detail};
        use nsh_core::platform::Os;
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};
        use serde_json::json;

        struct ControlledExecutor {
            writes: Mutex<VecDeque<Job>>,
            locals: Mutex<VecDeque<Job>>,
        }

        impl ControlledExecutor {
            fn new() -> Self {
                Self {
                    writes: Mutex::new(VecDeque::new()),
                    locals: Mutex::new(VecDeque::new()),
                }
            }

            fn write_len(&self) -> usize {
                self.writes.lock().unwrap_or_else(|e| e.into_inner()).len()
            }

            fn local_len(&self) -> usize {
                self.locals.lock().unwrap_or_else(|e| e.into_inner()).len()
            }

            fn pop_write(&self) -> Option<Job> {
                self.writes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pop_front()
            }

            fn clear_locals(&self) {
                self.locals
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
            }
        }

        impl Executor for ControlledExecutor {
            fn submit(&self, queue: Queue, job: Job) -> Result<(), RequestError> {
                match queue {
                    Queue::Write => self
                        .writes
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push_back(job),
                    Queue::Local => self
                        .locals
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push_back(job),
                    _ => {}
                }
                Ok(())
            }
        }

        #[component]
        fn WatchedPlayerFixture() -> impl IntoElement {
            crate::with_shell(|shell| {
                let exec = Arc::new(ControlledExecutor::new());
                let app = shell.client.get().app().clone();
                shell
                    .client
                    .replace(shell.client.get().with_executor(exec.clone()));

                let bvid = Bvid::parse("BV1mK4y1C7Bz").unwrap();
                let cid = NonZeroU64::new(7001).unwrap();
                let video = VideoDetail {
                    bvid: bvid.clone(),
                    aid: NonZeroU64::new(1001),
                    title: "已看区间测试".into(),
                    owner: "测试UP主".into(),
                    owner_id: Some(NonZeroU64::MIN),
                    owner_avatar: None,
                    published_at: None,
                    stats: None,
                    staff: vec![],
                    supporter: Default::default(),
                    warning: None,
                    description: String::new(),
                    cover: None,
                    collection: None,
                    interactive: false,
                    redirected_episode: None,
                    parts: vec![VideoPart {
                        number: NonZeroU32::MIN,
                        cid,
                        title: "第一话".into(),
                        duration: Some(Duration::from_secs(120)),
                        display_aspect: None,
                    }],
                    playback: Ok(()),
                };
                let recording = nsh_client::history::recording(true).unwrap();
                let mut detail = Detail::upload_fixture(video);
                detail.recording = Some(recording);
                detail.history = Some(nsh_client::history::Session {
                    identity: Identity::Guest,
                    recording,
                });
                let data = stored(Arc::new(detail));
                let playlist = Playlist::new();
                let player = Player::new(
                    shell,
                    data,
                    crate::features::player::Launch {
                        playlist,
                        cover: None,
                        start_audio: false,
                        transfer: None,
                        opened_from_drawer: false,
                        returning: None,
                        drawer: None,
                    },
                    computed(|| false),
                    |_, _| {},
                    signal_with(Vec::new(), SignalEquals::Never),
                );

                let media = WatchedMedia::Part { bvid, cid };
                let key = WatchedKey {
                    identity: Identity::Guest,
                    media: media.clone(),
                };
                let range = |start: f64, end: f64| TimeRange::new(start, end).unwrap();
                let bind_and_dirty = move |rev: u64, base: (f64, f64), dirty: (f64, f64)| {
                    player.watched.tracker.with(|tracker| {
                        tracker.select(Some(media.clone()));
                        let mut intervals = WatchedIntervals::default();
                        intervals.insert(range(base.0, base.1));
                        assert!(tracker.bind(
                            key.clone(),
                            WatchedCoverage {
                                revision: WatchedRevision(rev),
                                intervals,
                            },
                            crate::media_now(),
                        ));
                        assert!(!tracker.observe(
                            Phase::Playing,
                            dirty.0,
                            120.,
                            1.,
                            rev,
                            true,
                            false,
                        ));
                        assert!(tracker.observe(
                            Phase::Playing,
                            (dirty.0 + dirty.1) * 0.5,
                            120.,
                            1.,
                            rev,
                            true,
                            false,
                        ));
                        assert!(tracker.observe(
                            Phase::Playing,
                            dirty.1,
                            120.,
                            1.,
                            rev,
                            true,
                            false,
                        ));
                    });
                    player.watched.ranges.set(
                        player
                            .watched
                            .tracker
                            .with(|tracker| Arc::<[TimeRange]>::from(tracker.ranges())),
                    );
                };

                let stage = signal("init");
                on_host_event("test.watched", move |step| match step.as_str().unwrap() {
                    "flush_stale" => {
                        player.prepare_watched(0.);
                        exec.clear_locals();
                        bind_and_dirty(0, (0., 2.), (5., 6.));
                        assert_eq!(exec.write_len(), 0);
                        shell.watched_epoch.set(1);
                        player.flush_watched(true);
                        assert_eq!(exec.write_len(), 0);
                        assert_eq!(exec.local_len(), 0);
                        assert_eq!(player.watched.epoch.get(), 0);
                        assert!(player.watched.ranges.get_untracked().is_empty());
                        assert!(
                            player
                                .watched
                                .tracker
                                .with(|t| t.take_pending(true, crate::media_now()))
                                .is_none()
                        );
                        stage.set("flush_stale_ok");
                    }
                    "prepare_same_part" => {
                        exec.clear_locals();
                        player.prepare_watched(12.);
                        assert_eq!(player.watched.epoch.get(), 1);
                        let status = NativeStatus {
                            id: 1,
                            state: NativeState::Playing,
                            foreground: true,
                            requested: true,
                            system_light: None,
                            first_frame: true,
                            audio_ready: true,
                            background_audio: false,
                            first_frame_ms: 0,
                            playing: true,
                            position_ms: 12_500,
                            external_seek_revision: 0,
                            buffered_ms: 20_000,
                            duration_ms: 120_000,
                            speed: 1.,
                            width: 1280,
                            height: 720,
                            pixel_ratio: 1.,
                            decoder: String::new(),
                            rendered_frames: 1,
                            dropped_frames: 0,
                            candidate: 0,
                        };
                        player.observe_watched(&status, true);
                        assert_eq!(
                            player.watched.ranges.get_untracked().as_ref(),
                            &[range(12., 12.5)]
                        );
                        stage.set("prepare_same_part_ok");
                    }
                    "prepare_same_part_verify" => {
                        assert_eq!(exec.local_len(), 1);
                        stage.set("prepare_same_part_verified");
                    }
                    "clear_ok_start" => {
                        exec.clear_locals();
                        bind_and_dirty(1, (0., 2.), (20., 21.));
                        player.clear_watched();
                        assert_eq!(exec.write_len(), 1);
                        bind_and_dirty(1, (0., 3.), (22., 23.));
                        assert!(!player.watched.ranges.get_untracked().is_empty());
                        let job = exec.pop_write().unwrap();
                        job(&app);
                        stage.set("clear_ok_sent");
                    }
                    "clear_ok_verify" => {
                        assert_eq!(shell.watched_epoch.get_untracked(), 2);
                        assert_eq!(player.watched.epoch.get(), 2);
                        assert!(player.watched.ranges.get_untracked().is_empty());
                        assert!(
                            player
                                .watched
                                .tracker
                                .with(|t| t.take_pending(true, crate::media_now()))
                                .is_none()
                        );
                        stage.set("clear_ok_verified");
                    }
                    "clear_ok_local_verify" => {
                        assert_eq!(exec.local_len(), 1);
                        stage.set("clear_ok_local_verified");
                    }
                    "clear_err_cross_epoch_start" => {
                        exec.clear_locals();
                        bind_and_dirty(2, (0., 2.), (30., 31.));
                        player.clear_watched();
                        assert_eq!(exec.write_len(), 1);
                        shell.watched_epoch.set(3);
                        bind_and_dirty(2, (1., 4.), (32., 33.));
                        assert!(!player.watched.ranges.get_untracked().is_empty());
                        drop(exec.pop_write().unwrap());
                        stage.set("clear_err_cross_sent");
                    }
                    "clear_err_cross_epoch_verify" => {
                        assert_eq!(shell.watched_epoch.get_untracked(), 3);
                        assert_eq!(player.watched.epoch.get(), 3);
                        assert!(player.watched.ranges.get_untracked().is_empty());
                        assert!(
                            player
                                .watched
                                .tracker
                                .with(|t| t.take_pending(true, crate::media_now()))
                                .is_none()
                        );
                        stage.set("clear_err_cross_verified");
                    }
                    "clear_err_cross_local_verify" => {
                        assert_eq!(exec.local_len(), 1);
                        stage.set("clear_err_cross_local_verified");
                    }
                    "clear_err_same_epoch_start" => {
                        exec.clear_locals();
                        player.clear_watched();
                        assert_eq!(exec.write_len(), 1);
                        drop(exec.pop_write().unwrap());
                        stage.set("clear_err_same_sent");
                    }
                    "clear_err_same_epoch_verify" => {
                        assert_eq!(shell.watched_epoch.get_untracked(), 3);
                        assert_eq!(player.watched.epoch.get(), 3);
                        stage.set("clear_err_same_verified");
                    }
                    "clear_err_same_local_verify" => {
                        assert_eq!(exec.local_len(), 1);
                        stage.set("clear_err_same_local_verified");
                    }
                    other => panic!("unexpected step: {other}"),
                });

                view().child(text(move || stage.get()))
            })
        }

        let private = crate::fixture_root();
        let root = windowed_root::<WatchedPlayerFixture>()
            .app_id("io.github.giligili.watched-epoch")
            .capabilities_json(
                r#"{"host":["giligili.environment","giligili.getEnvironment","giligili.codecs","test.watched"]}"#,
            );
        let mut cfg = EngineConfig::new(root);
        cfg.environment.os = Os::Android;
        cfg.viewport = Size {
            width: px(360.),
            height: px(740.),
        };
        cfg.support_dir = Some(private.runtime());
        cfg.data_dir = Some(private.state());
        cfg.host
            .send(
                "giligili.environment",
                json!({
                    "tv": false,
                    "smallest_width_dp": 360,
                    "secure_storage": true,
                    "offline_replay": true,
                    "files": private.files(),
                    "cache": private.cache()
                }),
            )
            .map_err(|e| e.to_string())?;
        cfg.host
            .handle("giligili.codecs", |call| call.resolve(json!(["video/avc"])));
        let mut ui = Headless::start(cfg).map_err(|e| e.to_string())?;
        ui.first_render()?;

        for (step, expected) in [
            ("flush_stale", "text:flush_stale_ok"),
            ("prepare_same_part", "text:prepare_same_part_ok"),
            (
                "prepare_same_part_verify",
                "text:prepare_same_part_verified",
            ),
            ("clear_ok_start", "text:clear_ok_sent"),
            ("clear_ok_verify", "text:clear_ok_verified"),
            ("clear_ok_local_verify", "text:clear_ok_local_verified"),
            ("clear_err_cross_epoch_start", "text:clear_err_cross_sent"),
            (
                "clear_err_cross_epoch_verify",
                "text:clear_err_cross_verified",
            ),
            (
                "clear_err_cross_local_verify",
                "text:clear_err_cross_local_verified",
            ),
            ("clear_err_same_epoch_start", "text:clear_err_same_sent"),
            (
                "clear_err_same_epoch_verify",
                "text:clear_err_same_verified",
            ),
            (
                "clear_err_same_local_verify",
                "text:clear_err_same_local_verified",
            ),
        ] {
            ui.send_host_event("test.watched", json!(step))?;
            ui.wait_for(expected)?;
        }
        Ok(())
    }
}
