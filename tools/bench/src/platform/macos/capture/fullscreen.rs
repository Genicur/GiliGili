use super::{
    App, Request,
    ax::{point, wait},
    piliplus, visible_windows,
};
use crate::{
    core::TargetName,
    platform::{
        check_interrupted,
        macos::{
            geometry::{Display, WindowBounds},
            windows::primary_display,
        },
        wait_until,
    },
};
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::CGRect;
use objc2_core_graphics::CGMainDisplayID;
use std::time::{Duration, Instant};

pub(super) fn enter(app: &App, target: TargetName) -> Result<()> {
    app.focus();
    let window = app.window().context("无法定位播放窗口")?;
    ensure!(!window.enabled("AXFullScreen"), "请从窗口模式开始 4K 测试");
    if target == TargetName::Piliplus {
        return piliplus::enter_fullscreen(app);
    }
    let rect = window.bounds().context("无法定位播放器")?;
    app.hover(point(rect, 0.35, 0.42), false);
    let button = wait(|| {
        window.walk().find(|n| {
            n.role("AXButton")
                && ["全屏", "进入全屏", "Fullscreen", "Enter Full Screen"]
                    .iter()
                    .any(|s| n.named(s))
                && n.bounds().is_some_and(|r| !r.is_empty())
                && n.text("AXSubrole").as_deref() != Some("AXFullScreenButton")
        })
    })
    .with_context(|| format!("找不到 {target} 播放器全屏按钮"))?;
    ensure!(app.click(&button), "无法点击 {target} 播放器全屏按钮");
    Ok(())
}

pub(super) fn controls_hidden(app: &App, target: TargetName) -> Result<bool> {
    let window = app.window().context("播放器窗口已关闭")?;
    ensure!(window.enabled("AXFullScreen"), "播放器未进入系统全屏");
    Ok(if target == TargetName::Piliplus {
        piliplus::controls_hidden(app)
    } else {
        !window.walk().any(|n| n.named("播放进度") || n.named("退出全屏"))
    })
}

pub fn enter_native(pid: i32, target: TargetName) -> Result<()> {
    Request::EnterFullscreen(target).call(pid)
}

pub fn hidden(pid: i32, target: TargetName) -> Result<bool> {
    Request::ControlsHidden(target).call(pid)
}

fn matches(rect: CGRect, bounds: WindowBounds, fullscreen: bool) -> bool {
    fullscreen
        && (rect.origin.x - bounds.x_pt).abs() < 0.5
        && (rect.origin.y - bounds.y_pt).abs() <= 1.
        && (rect.size.width - bounds.width_pt).abs() < 0.5
        && (rect.max().y - bounds.y_pt - bounds.height_pt).abs() < 0.5
}

#[derive(Clone, Copy, PartialEq)]
pub struct Viewport {
    pub window: u32,
    pub pixels: [u32; 2],
}

fn viewport(pid: i32, display: &Display) -> Result<Option<Viewport>> {
    let windows = visible_windows(|owner| owner == pid)?;
    let app = App::new(pid)?;
    let Some(main) = app.window() else { return Ok(None) };
    let Some(bounds) = main.bounds() else {
        return Ok(None);
    };
    let fullscreen = main.enabled("AXFullScreen");
    Ok(windows.into_iter().find_map(|(_, window, rect)| {
        (super::near(rect, bounds)
            && (matches(rect, display.bounds_pt, fullscreen)
                || display
                    .fullscreen_safe_area_pt
                    .is_some_and(|area| matches(rect, area, fullscreen))))
        .then(|| Viewport {
            window,
            pixels: [
                (rect.size.width * display.scale).round() as u32,
                (rect.size.height * display.scale).round() as u32,
            ],
        })
    }))
}

pub fn wait_for_window(pid: i32, display: &Display) -> Result<Viewport> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut previous = None;
    let mut since = Instant::now();
    loop {
        check_interrupted()?;
        let current = viewport(pid, display)?;
        if current != previous {
            previous = current;
            since = Instant::now();
        } else if let Some(view) = current
            && since.elapsed() >= Duration::from_millis(850)
        {
            return Ok(view);
        }
        ensure!(Instant::now() < deadline, "播放器未在主屏稳定全屏");
        wait_until(Instant::now() + Duration::from_millis(80))?;
    }
}

impl Viewport {
    pub fn check(self, pid: i32, display: &Display) -> Result<()> {
        let screen = primary_display(None).context("无法读取主屏")?;
        ensure!(
            CGMainDisplayID() == display.id
                && screen.width_px == display.backing_px.width as usize
                && screen.height_px == display.backing_px.height as usize
                && screen.refresh_hz.is_none_or(|rate| Some(rate) == display.refresh_hz)
                && screen.scale == display.scale,
            "4K 播放期间主屏、分辨率、缩放或刷新率变化"
        );
        ensure!(viewport(pid, display)? == Some(self), "4K 播放期间播放器退出全屏或窗口变化");
        Ok(())
    }
}

pub fn leave(pid: i32, display: &Display) -> Result<()> {
    if viewport(pid, display)?.is_none() {
        return Ok(());
    }
    Request::LeaveFullscreen.call::<()>(pid)?;
    let start = Instant::now();
    let mut fallback = false;
    let mut since = start;
    wait(|| {
        if !fallback && start.elapsed() >= Duration::from_secs(2) {
            fallback = true;
            if let Some(window) = App::new(pid).ok()?.window()
                && window.enabled("AXFullScreen")
            {
                window.set("AXFullScreen", objc2_core_foundation::CFBoolean::new(false));
            }
        }
        if viewport(pid, display).ok()?.is_some()
            || visible_windows(|owner| owner == pid).ok()?.is_empty()
        {
            since = Instant::now();
        }
        (since.elapsed() >= Duration::from_millis(400)).then_some(())
    })
    .context("退出播放器全屏超时")
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGSize};

    #[test]
    fn rejects_maximized_and_offscreen_windows_on_notched_displays() {
        let safe = WindowBounds {
            x_pt: 0.,
            y_pt: 38.,
            width_pt: 1710.,
            height_pt: 1074.,
        };
        let frame = |x, y| CGRect::new(CGPoint::new(x, y), CGSize::new(1710., 1112. - y));
        assert!(matches(frame(0., 38.), safe, true));
        assert!(matches(frame(0., 39.), safe, true));
        assert!(!matches(frame(0., 39.), safe, false));
        assert!(!matches(frame(0., 40.), safe, true));
        assert!(!matches(frame(1710., 38.), safe, true));
    }
}
