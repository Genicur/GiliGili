mod android;
#[cfg(target_os = "macos")]
mod danmaku;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "macos")]
mod playback;

use anyhow::{Result, ensure};
use clap::{Args, Subcommand};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Load {
    Daily,
    FourK,
}

impl Load {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Daily => "1080p",
            Self::FourK => "4K",
        }
    }

    pub(super) fn matches(self, width: u32, height: u32) -> bool {
        let (long, short) = (width.max(height), width.min(height));
        match self {
            Self::Daily => short == 1080 && long <= 1920,
            Self::FourK => short == 2160 && long <= 4096,
        }
    }

    pub(super) fn validate(self, width: u32, height: u32) -> Result<()> {
        ensure!(
            self.matches(width, height),
            "要求 {}，实际解码 {width}×{height}",
            self.label()
        );
        Ok(())
    }
}

#[derive(Args)]
pub struct Options {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    #[cfg(target_os = "macos")]
    #[command(flatten)]
    Desktop(macos::Scenario),
    #[cfg(target_os = "linux")]
    #[command(flatten)]
    Desktop(linux::Scenario),
    #[command(about = "Android 端 GiliGili、哔哩哔哩官方与 PiliPlus 对比测试")]
    Android {
        #[command(subcommand)]
        scenario: android::Scenario,
    },
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn settle(warmup: u64, seconds: u64) -> Result<()> {
    eprintln!("等待 {warmup} 秒后采样 {seconds} 秒…");
    crate::platform::wait_until(std::time::Instant::now() + std::time::Duration::from_secs(warmup))
}

pub fn run(options: Options) -> Result<()> {
    match options.command {
        #[cfg(target_os = "macos")]
        Command::Desktop(scenario) => macos::run(scenario),
        #[cfg(target_os = "linux")]
        Command::Desktop(scenario) => linux::run(scenario),
        Command::Android { scenario } => android::run(scenario),
    }
}
