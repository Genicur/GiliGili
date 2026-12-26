use std::{sync::Arc, time::Duration};

use gpui_kit::{
    App, Context, Entity, IntoElement, Pixels, RenderImage, RenderOnce, Size, Task, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px, rgb,
};
use ui_core::services::CurrentSettings;

use super::{RenderedFrame, VideoFrame};

const GRID: usize = 24;
const INTERVAL: Duration = Duration::from_millis(1000);
const STEPS: u32 = 10;

type Color = [u8; 3];

fn tint(bytes: &[u8], width: usize, height: usize) -> Color {
    let mut sum = [0u32; 3];
    let mut weight = 0;
    for y in 0..height.min(GRID) {
        let row = y * height / height.min(GRID);
        for x in 0..width.min(GRID) {
            let column = x * width / width.min(GRID);
            let start = (row * width + column) * 4;
            let [b, g, r, _] = bytes[start..start + 4] else {
                unreachable!()
            };
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            let w = 1 + u32::from(chroma) / 32;
            for (total, channel) in sum.iter_mut().zip([r, g, b]) {
                *total += u32::from(channel) * w;
            }
            weight += w;
        }
    }
    let mean = sum.map(|value| value / weight.max(1));
    if mean.into_iter().max().unwrap_or_default() < 24 {
        [0; 3]
    } else {
        mean.map(|value| ((value + 5) / 10) as u8)
    }
}

fn sample(frame: RenderedFrame, poster: Option<Arc<RenderImage>>) -> Color {
    #[cfg(target_os = "macos")]
    if let Some(media_output::SharedFrame::CoreVideo(buffer)) = frame.shared {
        let Ok(image) = buffer.capture_within([GRID as u32; 2]) else {
            return [0; 3];
        };
        let image = image.into_bgra();
        return tint(image.as_raw(), image.width() as usize, image.height() as usize);
    }
    let image = if frame.image.as_bytes(0).is_some() {
        frame.image
    } else if let Some(poster) = poster {
        poster
    } else {
        return [0; 3];
    };
    let size = image.size(0);
    let width: u32 = size.width.into();
    let height: u32 = size.height.into();
    image
        .as_bytes(0)
        .map_or([0; 3], |bytes| tint(bytes, width as usize, height as usize))
}

fn blend(from: Color, to: Color, step: u32) -> Color {
    std::array::from_fn(|i| {
        let sum = u32::from(from[i]) * (STEPS - step) + u32::from(to[i]) * step;
        ((sum + STEPS / 2) / STEPS) as u8
    })
}

#[derive(IntoElement)]
struct Ambient {
    frame: Entity<VideoFrame>,
    poster: Option<Arc<RenderImage>>,
    horizontal: bool,
}

struct Glow {
    color: Color,
    horizontal: bool,
    _task: Task<()>,
}

impl RenderOnce for Ambient {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = (if self.horizontal { "side-glow" } else { "top-glow" }, self.frame.entity_id());
        let state = window.use_keyed_state(key, cx, |_, cx| cx.new(|cx| Glow::new(self, cx)));
        div().absolute().inset_0().child(state.read(cx).clone())
    }
}

impl Glow {
    fn new(ambient: Ambient, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |glow, cx| {
            let mut last = None;
            let mut color = [0; 3];
            loop {
                let frame = ambient.frame.read_with(cx, |video, _| {
                    video
                        .current
                        .as_ref()
                        .filter(|frame| video.visible() && last != Some(frame.image.id))
                        .cloned()
                });
                let Some(frame) = frame else {
                    cx.background_executor().timer(INTERVAL).await;
                    continue;
                };
                last = Some(frame.image.id);
                let poster = ambient.poster.clone();
                let target = cx
                    .background_executor()
                    .spawn(async move { sample(frame, poster) })
                    .await;
                if target == color {
                    cx.background_executor().timer(INTERVAL).await;
                    continue;
                }
                let start = color;
                for step in 1..=STEPS {
                    cx.background_executor().timer(INTERVAL / STEPS).await;
                    let next = blend(start, target, step);
                    if color == next {
                        continue;
                    }
                    color = next;
                    if glow
                        .update(cx, |glow, cx| {
                            glow.color = color;
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
        });
        Self {
            color: [0; 3],
            horizontal: ambient.horizontal,
            _task: task,
        }
    }
}

impl Render for Glow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let [r, g, b] = self.color;
        let color = rgb(u32::from_be_bytes([0, r, g, b]));
        let angle = if self.horizontal { 90. } else { 180. };
        div()
            .size_full()
            .flex()
            .when(!self.horizontal, |row| row.flex_col())
            .children([angle, angle + 180.].map(|direction| {
                div().flex_1().bg(linear_gradient(
                    direction,
                    linear_color_stop(color.opacity(0.70), 0.),
                    linear_color_stop(color, 0.35),
                ))
            }))
    }
}

pub fn ambient_light(
    frame: &Entity<VideoFrame>,
    available: [f32; 2],
    picture: Size<Pixels>,
    cover: Option<&String>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let horizontal = picture.width + px(1.) < px(available[0]);
    if (!horizontal && picture.height + px(1.) >= px(available[1]))
        || !cx.global::<CurrentSettings>().0.media.ambient_light
    {
        return None;
    }
    let poster = if cfg!(target_os = "macos") {
        None
    } else {
        cover.and_then(|url| crate::ui::decoded_poster(url, cx))
    };
    Some(Ambient { frame: frame.clone(), horizontal, poster })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_frames_return_to_black_and_bgra_stays_near_ten_percent() {
        assert_eq!(tint(&[16, 16, 16, 255], 1, 1), [0; 3]);
        assert_eq!(tint(&[30, 100, 240, 255], 1, 1), [24, 10, 3]);
        let bytes = [255, 0, 0, 255].repeat(1920 * 1080);
        assert_eq!(tint(&bytes, 1920, 1080), [0, 0, 26]);
    }

    #[test]
    fn changing_hues_fade_in_bounded_steps_without_overshoot() {
        let from = [26, 2, 0];
        let to = [0, 2, 26];
        let mut previous = from;
        for step in 1..=STEPS {
            let next = blend(from, to, step);
            assert!(next.into_iter().zip(previous).all(|(a, b)| a.abs_diff(b) <= 3));
            assert!(next[0] <= previous[0] && next[2] >= previous[2]);
            previous = next;
        }
        assert_eq!(previous, to);
    }
}
