mod playback;

use std::{
    cell::RefCell,
    io::{self, Write},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use media_core::playback::{Command, FITS, Phase, Picture, Volume};
use nsh_platform_tui::{AppView, HostChannel, NativeComponent};
use ratatui_core::{buffer::Buffer, layout::Rect};
use serde_json::{Value, json};

use crate::{
    graphics::{Graphics, cell_pixels},
    output::Wake,
    overlay::CaptionLayout,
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
    settings: Settings,
    playing: Option<Playback>,
    preview: bool,
    resumed_from_suspend: bool,
    area: Rect,
    size: [u32; 2],
    serial: u64,
}

struct Mounted(Rc<RefCell<Surface>>);

impl NativeComponent for Mounted {
    fn render(&mut self, area: Rect, buffer: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let mut surface = self.0.borrow_mut();
        surface.area = area;
        let (w, h) = cell_pixels();
        let size = [w * u32::from(area.width), h * u32::from(area.height)];
        if surface.size != size {
            surface.size = size;
            if let Some(playback) = &surface.playing {
                playback.player.resize(size);
            }
        }
        if let Some(frame) = surface.playing.as_ref().and_then(|p| p.frame.as_ref()) {
            surface
                .graphics
                .draw(area, buffer, frame.width, frame.height, &frame.rgba);
            if let Some(text) = &frame.blocks {
                let content = frame.content.cell_rect(area, [frame.width, frame.height]);
                text.draw(buffer, content);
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
            } else if self.playing.as_ref().is_none_or(|p| Some(p.id) != id) {
                self.playing = None;
                let mut value = source.clone();
                if let Some(map) = value.as_object_mut() {
                    map.insert("volume".into(), json!(settings.volume.fraction()));
                    map.insert("audioDelayMs".into(), json!(settings.delay));
                }
                let id = id.unwrap_or_default();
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
            p.player.set_overlay(p.id, text.to_owned());
        }
    }

    fn command(&mut self, name: &str, args: &Value) -> bool {
        if name == "stop" {
            self.playing = None;
            return true;
        }
        self.playing
            .as_mut()
            .is_some_and(|p| p.command(&self.events, name, args))
    }

    fn present(&mut self, writer: &mut impl Write) -> io::Result<()> {
        if let Some(p) = &self.playing {
            p.player.set_visible(!self.area.is_empty());
            if let Some(frame) = &p.frame {
                return self.graphics.present(
                    writer,
                    self.area,
                    self.serial,
                    frame.width,
                    frame.height,
                    &frame.rgba,
                );
            }
        }
        self.graphics.clear(writer)
    }
}

#[derive(Default)]
pub struct Surfaces {
    entries: Rc<RefCell<Vec<Rc<RefCell<Surface>>>>>,
    kitty: bool,
}

impl Surfaces {
    pub fn install(view: &mut AppView, kitty: bool, wake: Wake) -> io::Result<Self> {
        let host = view.host();
        let surfaces = Self { kitty, ..Self::default() };
        let entries = surfaces.entries.clone();
        view.register_component(
            "giligili.video",
            Box::new(move || {
                let surface = Rc::new(RefCell::new(Surface {
                    events: Events { host: host.clone(), surface: 0 },
                    graphics: Graphics::new(kitty),
                    kitty,
                    wake: wake.clone(),
                    settings: Settings::default(),
                    playing: None,
                    preview: false,
                    resumed_from_suspend: false,
                    area: Rect::default(),
                    size: [640, 360],
                    serial: 0,
                }));
                entries.borrow_mut().push(surface.clone());
                Box::new(Mounted(surface))
            }),
        )
        .map_err(io::Error::other)?;
        Ok(surfaces)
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

    pub fn video_areas(&self) -> Vec<Rect> {
        self.entries
            .borrow()
            .iter()
            .filter_map(|entry| {
                let surface = entry.borrow();
                (!surface.area.is_empty() && surface.playing.as_ref()?.frame.is_some())
                    .then_some(surface.area)
            })
            .collect()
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
            if surface
                .playing
                .as_ref()
                .is_some_and(|p| matches!(p.state().0, Phase::Loading | Phase::Buffering))
            {
                let next = Instant::now() + Duration::from_millis(500);
                due = Some(due.map_or(next, |d| d.min(next)));
            }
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

    pub fn present(&self, writer: &mut impl Write) -> io::Result<()> {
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
    pub fn suspend(&self, writer: &mut impl Write) -> io::Result<()> {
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

    pub fn clear(&self, writer: &mut impl Write) -> io::Result<()> {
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
