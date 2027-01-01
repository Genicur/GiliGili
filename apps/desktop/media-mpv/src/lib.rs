mod playback;

pub use playback::{MpvBackend, bundled_library};

#[cfg(windows)]
static INTERPOLATION_DIRECTORY: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

#[cfg(windows)]
pub fn set_interpolation_directory(path: std::path::PathBuf) -> std::io::Result<()> {
    INTERPOLATION_DIRECTORY
        .set(path)
        .map_err(|_| std::io::Error::other("插帧组件目录已初始化"))
}
