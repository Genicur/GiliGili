use super::*;
use crate::{CommentSource, Page};
use gpui_kit::point;
use media_core::playback::{HardwareDecoder, Phase};
use ui::player::danmaku::probe;

fn check_window(window: &Window) -> io::Result<()> {
    if !window.is_visible() || window.viewport_size() != size(px(1120.), px(821.)) {
        return Err(io::Error::other(format!(
            "专项测试需要可见的 1120 × 821 窗口，当前为 {:?}",
            window.viewport_size()
        )));
    }
    Ok(())
}

fn end_sample() {
    println!("probe-sample-end");
    let _ = io::Write::flush(&mut io::stdout());
}

pub(super) async fn mixed(main: WeakEntity<MainView>, cx: &mut AsyncWindowContext) -> Result<()> {
    wait_for_home(cx).await?;
    cx.background_executor().timer(Duration::from_secs(1)).await;
    probe::begin();
    open_video(&main, NonZeroU64::MIN, cx)?;
    let mut started = false;
    let mut ended = false;
    let mut rates = Vec::new();
    let mut last = 0.;
    while !probe::finished() {
        cx.background_executor().timer(Duration::from_millis(500)).await;
        if probe::finished() {
            break;
        }
        with_detail(&main, cx, |detail, window, cx| -> io::Result<()> {
            check_window(window)?;
            let Some(status) = detail.sample_status() else {
                return Ok(());
            };
            if status.position < 5. && !started {
                return Ok(());
            }
            let (enabled, count, fps, _) = detail.sample_danmaku(&(0.0..200.0), cx);
            let valid = status
                .info
                .as_ref()
                .and_then(|i| i.video.as_ref())
                .is_some_and(|video| {
                    let hardware = matches!(
                        &video.hardware_decoder,
                        Some(HardwareDecoder::Hardware(name)) if name == "videotoolbox"
                    );
                    hardware
                        && video.resolution == Some([1920, 1080])
                        && video.codec.as_deref() == Some("h264")
                        && video.source_fps.is_some_and(|f| (f - 60.).abs() < 0.1)
                });
            if !enabled
                || count != 10_000
                || !valid
                || status.phase != Phase::Playing
                || (status.duration - 200.).abs() > 0.03
                || status.position < last
            {
                return Err(io::Error::other(format!(
                    "弹幕或视频不符合测试条件，进度 {}，弹幕 {count}",
                    status.position
                )));
            }
            last = status.position;
            if !started {
                emit_probe_sample_start();
                started = true;
            }
            if last < 185. {
                if let Some(rate) = fps {
                    rates.push(rate)
                }
            } else if !ended {
                end_sample();
                ended = true;
            }
            Ok(())
        })??;
    }
    cx.background_executor().timer(Duration::from_millis(300)).await;
    let paints = probe::take().ok_or_else(|| io::Error::other("缺少弹幕采样"))?;
    let counts = paints.counts();
    if !ended || rates.len() < 220 || counts.contains(&0) || paints.intervals_us.len() < 2000 {
        return Err(io::Error::other("弹幕绘制数据不完整").into());
    }
    println!("probe-intervals {:?}", paints.intervals_us);
    rates.sort_by(f64::total_cmp);
    let mid = rates.len() / 2;
    emit_probe_metrics(&[
        ("Overlay FPS", (rates[(rates.len() - 1) / 2] + rates[mid]) / 2.),
        ("Drawn cues", counts.iter().sum::<usize>() as f64),
        ("Scrolling cues", counts[0] as f64),
        ("Top cues", counts[1] as f64),
        ("Bottom cues", counts[2] as f64),
        ("Advanced cues", counts[3] as f64),
    ])
}

pub(super) async fn scroll(
    main: WeakEntity<MainView>,
    scenario: ProbeScenario,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    wait_for_home(cx).await?;
    if scenario == ProbeScenario::Comments {
        let url = url::Url::parse("https://www.bilibili.com/read/cv1")?;
        main.update_in(cx, |m, w, c| {
            m.open_comments(CommentSource::Article(NonZeroU64::MIN), url, w, c)
        })?;
        loop {
            let ready = main.update_in(cx, |m, _, c| match m.history.current() {
                Route::Comments { view, .. } => view.read(c).probe_scroll().is_some(),
                _ => false,
            })?;
            if ready {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(40)).await;
        }
    }
    drawn(cx).await?;
    cx.background_executor().timer(Duration::from_millis(1800)).await;
    cx.update(|_, cx| ui::take_painted_covers(cx))?;
    cx.background_executor().timer(Duration::from_millis(500)).await;
    let (tx, rx) = async_channel::bounded(1);
    cx.update(|w, _| {
        w.on_next_frame(move |w, c| {
            Scroll { main, done: tx, intervals: Vec::with_capacity(360) }.step(w, c)
        })
    })?;
    let (intervals, covers) = rx.recv().await??;
    println!("probe-intervals {intervals:?}");
    if scenario == ProbeScenario::HomeScroll {
        if covers == 0 {
            return Err(io::Error::other("首页未绘制封面").into());
        }
        emit_probe_metrics(&[("Painted covers", covers as f64)])
    } else {
        emit_probe_metrics(&[("Loaded comments", 10_000.)])
    }
}

struct Scroll {
    main: WeakEntity<MainView>,
    done: async_channel::Sender<io::Result<(Vec<u64>, usize)>>,
    intervals: Vec<u64>,
}

impl Scroll {
    fn step(mut self, w: &mut Window, c: &mut App) {
        let now = Instant::now();
        let step = self.intervals.len();
        let offset = |i: usize| -px(96. * i.min(360 - i) as f32);
        let updated = self
            .main
            .update(c, |m, c| -> io::Result<()> {
                check_window(w)?;
                let (scroll, view) = match m.history.current() {
                    Route::Comments { view, .. } => (view.read(c).probe_scroll(), Some(view.clone())),
                    Route::List(Page::Home(_), page) => (Some(page.scroll.clone()), None),
                    _ => (None, None),
                };
                let scroll = scroll.ok_or_else(|| io::Error::other("滚动内容丢失"))?;
                if scroll.offset().y != offset(step) || scroll.max_offset().y < px(17280.) {
                    return Err(io::Error::other(format!("第 {step} 步偏离滚动轨迹")));
                }
                if step < 360 {
                    scroll.set_offset(point(px(0.), offset(step + 1)));
                    if let Some(v) = view {
                        v.update(c, |_, c| c.notify());
                    } else {
                        c.notify();
                    }
                }
                Ok(())
            })
            .map_err(io::Error::other)
            .and_then(|v| v);
        if let Err(err) = updated {
            let _ = self.done.try_send(Err(err));
            return;
        }
        if step == 0 {
            emit_probe_sample_start();
        }
        if step == 360 {
            end_sample();
            let _ = self
                .done
                .try_send(Ok((self.intervals, ui::take_painted_covers(c).len())));
            return;
        }
        w.on_next_frame(move |w, c| {
            self.intervals.push(now.elapsed().as_micros() as u64);
            self.step(w, c)
        });
    }
}
