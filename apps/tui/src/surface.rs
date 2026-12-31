mod playback;

use std::{
    cell::{Cell, RefCell},
    hash::{DefaultHasher, Hash, Hasher},
    io,
    rc::Rc,
    sync::{Arc, Once},
    time::Instant,
};

use media_core::playback::{Command, FITS, Phase, Picture, Volume};
use nsh_platform_tui::{AppView, HostChannel, NativeComponent};
use ratatui_core::{buffer::Buffer, layout::Rect};
use serde_json::{Value, json};

use crate::{
    graphics::{Graphics, cell_pixels},
    output::{Batch, Wake},
    overlay::{CaptionLayout, blocks::BlocksCache},
};
use playback::Playback;

#[derive(Clone)]
struct Events {
    host: HostChannel,
    surface: u64,
}

impl Events {
    fn emit(&self, name: &str, data: Value) {
        let _ = self.host.send(
            "giligili.videoEvent",
            json!({"surface": self.surface, "name": name, "data": data}),
        );
    }
}

#[derive(Clone, Copy, Default)]
struct Settings {
    volume: Volume,
    delay: i32,
    danmaku: bool,
    subtitles: bool,
    caption: CaptionLayout,
    subjects: u64,
    picture: Picture,
}

impl Settings {
    fn transform(&mut self, value: &Value) {
        let Ok(matrix) = <[i8; 4] as serde::Deserialize>::deserialize(value) else {
            return;
        };
        let mut picture = self.picture;
        for rotation in Picture::ROTATIONS {
            picture.rotate_to(rotation);
            for mirror in [false, true] {
                picture.set_mirrored(mirror);
                if picture.matrix() == matrix {
                    self.picture = picture;
                    return;
                }
            }
        }
    }
}

struct Surface {
    events: Events,
    graphics: Graphics,
    kitty: bool,
    wake: Wake,
    cell_pixels: Rc<Cell<Option<(u32, u32)>>>,
    settings: Settings,
    playing: Option<Playback>,
    preview: bool,
    resumed_from_suspend: bool,
    area: Rect,
    size: [u32; 2],
    serial: u64,
    overlay_sig: Option<(i64, usize, u64)>,
    blocks_cache: BlocksCache,
}

struct Mounted(Rc<RefCell<Surface>>);

impl Drop for Mounted {
    fn drop(&mut self) {
        if let Ok(mut surface) = self.0.try_borrow_mut() {
            surface.playing = None;
        }
    }
}

impl NativeComponent for Mounted {
    fn render(&mut self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let mut surface = self.0.borrow_mut();
        surface.area = area;
        let (w, h) = surface.cell_pixels();
        let size = [w * u32::from(area.width), h * u32::from(area.height)];
        if surface.size != size {
            surface.size = size;
            if let Some(playback) = &surface.playing {
                playback.player.resize(size);
            }
        }
        let Surface { graphics, playing, serial, blocks_cache, .. } = &mut *surface;
        if let Some(frame) = playing.as_ref().and_then(|p| p.frame.as_ref()) {
            graphics.draw_cached(area, buffer, *serial, frame.width, frame.height, &frame.rgb);
            if let Some(text) = &frame.blocks {
                let content = frame.content.cell_rect(area, [frame.width, frame.height]);
                text.draw_cached(buffer, content, blocks_cache);
            }
        }
    }

    fn set_props(&mut self, props: &[(Arc<str>, Option<Value>)]) {
        self.0.borrow_mut().properties(props);
    }

    fn command(&mut self, command: &nsh_core::Command) -> bool {
        let nsh_core::Command::Native { name, args } = command else {
            return false;
        };
        self.0.borrow_mut().command(name, args)
    }
}

impl Surface {
    fn cell_pixels(&self) -> (u32, u32) {
        if let Some(size) = self.cell_pixels.get() {
            return size;
        }
        let size = cell_pixels();
        self.cell_pixels.set(Some(size));
        size
    }

    fn properties(&mut self, props: &[(Arc<str>, Option<Value>)]) {
        let mut source = None;
        let mut overlay = None;
        let settings = &mut self.settings;
        let old = *settings;
        for (key, value) in props {
            let v = value.as_ref().unwrap_or(&Value::Null);
            match &**key {
                "terminalId" => self.events.surface = v.as_u64().unwrap_or_default(),
                "auxiliary" => self.preview = v == true,
                "source" => source = Some(v),
                "overlay" => overlay = Some(v.as_str().unwrap_or_default()),
                "danmaku" => {
                    settings.danmaku = v == true;
                }
                "subtitles" => {
                    settings.subtitles = v == true;
                }
                "captionLayout" => {
                    settings.caption = serde::Deserialize::deserialize(v).unwrap_or_default();
                }
                "subjects" => {
                    settings.subjects = v.as_u64().unwrap_or_default();
                }
                "volume" => {
                    settings.volume.set_fraction(v.as_f64().unwrap_or(1.) as f32);
                }
                "audioDelayMs" => {
                    settings.delay = v.as_i64().and_then(|n| n.try_into().ok()).unwrap_or_default();
                }
                "pictureFit" => {
                    settings.picture.fit = v
                        .as_u64()
                        .and_then(|n| FITS.get(usize::try_from(n).ok()?))
                        .map(|item| item.0)
                        .unwrap_or_default();
                }
                "pictureTransform" => {
                    settings.transform(v);
                }
                _ => {}
            }
        }
        let mut opened = false;
        if let Some(source) = source {
            let id = source.get("id").and_then(Value::as_i64);
            if source.is_null() {
                self.playing = None;
                self.overlay_sig = None;
            } else if self.playing.as_ref().is_none_or(|p| Some(p.id) != id) {
                self.playing = None;
                self.overlay_sig = None;
                let mut value = source.clone();
                if let Some(map) = value.as_object_mut() {
                    map.insert("volume".into(), json!(settings.volume.fraction()));
                    map.insert("audioDelayMs".into(), json!(settings.delay));
                    if self.preview {
                        map.insert("auxiliary".into(), json!(true));
                    }
                }
                let id = id.unwrap_or_default();
                if self.kitty && !self.preview && value["audioOnly"] != true {
                    static WARMED: Once = Once::new();
                    WARMED.call_once(crate::overlay::warm_up);
                }
                match Playback::open(id, &value, self.size, self.kitty, self.wake.clone()) {
                    Ok(p) => self.playing = Some(p),
                    Err(error) => {
                        self.events.emit(
                            "status",
                            json!({
                                "id": id, "phase": "error", "foreground": true, "error": error
                            }),
                        );
                        self.events.emit("error", json!({"id": id}));
                        return;
                    }
                }
                opened = true;
            }
        }
        let Some(p) = &self.playing else { return };
        if !opened && settings.volume != old.volume {
            p.player
                .send(media_core::playback::Command::SetVolume(settings.volume.level));
        }
        if !opened && settings.delay != old.delay {
            p.player
                .send(media_core::playback::Command::SetAudioDelay(settings.delay));
        }
        if opened || settings.picture != old.picture {
            p.player.set_picture(settings.picture);
        }
        if opened || settings.danmaku != old.danmaku || settings.subtitles != old.subtitles {
            p.player.set_layers(settings.danmaku, settings.subtitles);
        }
        if opened || settings.caption != old.caption || settings.subjects != old.subjects {
            p.player.set_layout(settings.caption, settings.subjects);
        }
        if let Some(text) = overlay {
            let mut hasher = DefaultHasher::new();
            text.hash(&mut hasher);
            let sig = (p.id, text.len(), hasher.finish());
            if opened || self.overlay_sig != Some(sig) {
                self.overlay_sig = Some(sig);
                p.player.set_overlay(p.id, text.to_owned());
            }
        }
    }

    fn command(&mut self, name: &str, args: &Value) -> bool {
        if name == "stop" {
            self.playing = None;
            self.overlay_sig = None;
            return true;
        }
        self.playing
            .as_mut()
            .is_some_and(|p| p.command(&self.events, name, args))
    }

    fn present(&mut self, writer: &mut Batch) -> io::Result<()> {
        if let Some(p) = &self.playing {
            p.player.set_visible(!self.area.is_empty());
            if let Some(frame) = &p.frame {
                return self.graphics.present(
                    writer,
                    self.area,
                    self.serial,
                    frame.width,
                    frame.height,
                    &frame.rgb,
                );
            }
        }
        self.graphics.clear(writer)
    }
}

#[derive(Default)]
pub struct Surfaces {
    entries: Rc<RefCell<Vec<Rc<RefCell<Surface>>>>>,
    cell_pixels: Rc<Cell<Option<(u32, u32)>>>,
    kitty: bool,
}

impl Surfaces {
    pub fn install(view: &mut AppView, kitty: bool, wake: Wake) -> io::Result<Self> {
        let host = view.host();
        let surfaces = Self { kitty, ..Self::default() };
        let entries = surfaces.entries.clone();
        let pixels = surfaces.cell_pixels.clone();
        view.register_component(
            "giligili.video",
            Box::new(move || {
                let surface = Rc::new(RefCell::new(Surface {
                    events: Events { host: host.clone(), surface: 0 },
                    graphics: Graphics::new(kitty),
                    kitty,
                    wake: wake.clone(),
                    cell_pixels: pixels.clone(),
                    settings: Settings::default(),
                    playing: None,
                    preview: false,
                    resumed_from_suspend: false,
                    area: Rect::default(),
                    size: [640, 360],
                    serial: 0,
                    overlay_sig: None,
                    blocks_cache: BlocksCache::default(),
                }));
                entries.borrow_mut().push(surface.clone());
                Box::new(Mounted(surface))
            }),
        )
        .map_err(io::Error::other)?;
        Ok(surfaces)
    }

    pub fn invalidate_cell_pixels(&self) {
        self.cell_pixels.set(None);
    }

    pub fn invalidate_placement(&self) {
        for entry in self.entries.borrow().iter() {
            entry.borrow_mut().graphics.invalidate_placement();
        }
    }

    fn current(&self) -> Option<Rc<RefCell<Surface>>> {
        self.entries
            .borrow()
            .iter()
            .rev()
            .find(|entry| {
                let surface = entry.borrow();
                Rc::strong_count(entry) > 1 && !surface.preview && surface.playing.is_some()
            })
            .cloned()
    }

    pub fn fill_video_areas(&self, out: &mut Vec<Rect>) {
        out.clear();
        for entry in self.entries.borrow().iter() {
            let surface = entry.borrow();
            if !surface.area.is_empty() && surface.playing.as_ref().is_some_and(|p| p.frame.is_some()) {
                out.push(surface.area);
            }
        }
    }

    pub fn state(&self) -> (Phase, bool) {
        self.current()
            .and_then(|entry| {
                let surface = entry.borrow();
                let (phase, requested) = surface.playing.as_ref()?.state();
                Some((phase.clone(), requested))
            })
            .unwrap_or_default()
    }

    pub fn frame_info(&self) -> Option<(u64, u32, u32)> {
        let current = self.current()?;
        let surface = current.borrow();
        let frame = surface.playing.as_ref()?.frame.as_ref()?;
        Some((surface.serial, frame.width, frame.height))
    }

    pub fn has_player(&self) -> bool {
        self.current().is_some()
    }

    pub fn active(&self) -> bool {
        self.entries
            .borrow()
            .iter()
            .any(|entry| entry.borrow().playing.is_some())
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        let mut due: Option<Instant> = None;
        for entry in self.entries.borrow().iter() {
            let surface = entry.borrow();
            if let Some(retry) = surface.graphics.retry_deadline() {
                due = Some(due.map_or(retry, |d| d.min(retry)));
            }
        }
        due
    }

    pub fn poll(&self) -> bool {
        let mut repaint = false;
        for entry in self.entries.borrow().iter() {
            let mut s = entry.borrow_mut();
            let Surface { events, playing, .. } = &mut *s;
            if let Some(p) = playing {
                let initial = p.frame.is_none();
                let before = std::mem::discriminant(p.state().0);
                let frame = p.poll(events);
                repaint |= before != std::mem::discriminant(p.state().0);
                if frame {
                    s.serial = s.serial.wrapping_add(1);
                    repaint |= initial || !self.kitty;
                }
            }
        }
        repaint
    }

    pub fn begin_frame(&self) {
        for entry in self.entries.borrow().iter() {
            entry.borrow_mut().area = Rect::default();
        }
    }

    pub fn present(&self, writer: &mut Batch) -> io::Result<()> {
        let mut entries = self.entries.borrow_mut();
        for entry in entries.iter() {
            if Rc::strong_count(entry) == 1 {
                entry.borrow_mut().graphics.clear(writer)?;
            } else {
                entry.borrow_mut().present(writer)?;
            }
        }
        entries.retain(|entry| Rc::strong_count(entry) > 1);
        Ok(())
    }

    #[cfg(unix)]
    pub fn suspend(&self, writer: &mut Batch) -> io::Result<()> {
        let mut entries = self.entries.borrow_mut();
        for entry in entries.iter() {
            let mut surface = entry.borrow_mut();
            let mut paused = false;
            if let Some(playback) = &surface.playing {
                if matches!(playback.state().0, Phase::Playing) {
                    playback.player.send(Command::SetPaused(true));
                    paused = true;
                }
                playback.player.set_visible(false);
            }
            if paused {
                surface.resumed_from_suspend = true;
            }
            surface.graphics.clear(writer)?;
        }
        entries.retain(|entry| Rc::strong_count(entry) > 1);
        Ok(())
    }

    #[cfg(unix)]
    pub fn resume(&self) {
        for entry in self.entries.borrow().iter() {
            let mut surface = entry.borrow_mut();
            if std::mem::take(&mut surface.resumed_from_suspend)
                && let Some(playback) = &surface.playing
            {
                playback.player.set_visible(!surface.area.is_empty());
                playback.player.send(Command::SetPaused(false));
            }
        }
    }

    pub fn clear(&self, writer: &mut Batch) -> io::Result<()> {
        let mut entries = self.entries.borrow_mut();
        for entry in entries.iter() {
            let mut surface = entry.borrow_mut();
            if let Some(playback) = &surface.playing {
                playback.player.set_visible(false);
            }
            surface.graphics.clear(writer)?;
        }
        entries.retain(|entry| Rc::strong_count(entry) > 1);
        Ok(())
    }
}
