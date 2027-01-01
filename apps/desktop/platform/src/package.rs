use std::{
    env, fs, io,
    path::{Path, PathBuf},
    ptr,
    sync::OnceLock,
};

use windows_sys::Win32::{
    Foundation::{
        APPMODEL_ERROR_NO_APPLICATION, APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER,
        ERROR_SUCCESS,
    },
    Storage::Packaging::Appx::{GetCurrentApplicationUserModelId, GetCurrentPackageFullName},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

static PORTABLE_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub fn portable_root() -> Option<&'static Path> {
    PORTABLE_ROOT.get().map(PathBuf::as_path)
}

pub fn initialize_portable() -> io::Result<Option<&'static Path>> {
    let exe = env::current_exe()?;
    let marker = exe.with_file_name("portable.flag");
    if !marker.try_exists()? || is_packaged()? {
        return Ok(None);
    }
    if !marker.is_file() || registered_exe().is_some() {
        return Err(io::Error::other("请将便携版解压到独立目录，保留 portable.flag 文件。"));
    }
    let root = exe.with_file_name("userdata");
    for dir in ["settings", "data", "cache"] {
        let path = root.join(dir);
        fs::create_dir_all(&path)?;
        tempfile::NamedTempFile::new_in(path)?;
    }
    tempfile::env::override_temp_dir(&root.join("cache"))
        .map_err(|_| io::Error::other("临时目录已初始化"))?;
    PORTABLE_ROOT
        .set(root)
        .map_err(|_| io::Error::other("便携目录已初始化"))?;
    Ok(portable_root())
}

pub fn report_startup_error(error: &io::Error) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let message = format!("无法初始化便携版。请完整解压到可写目录后再试。\n{error}");
    if crate::attach_parent_console() || env::var_os("GILIGILI_TERMINAL").is_some() {
        eprintln!("{message}");
        return;
    }
    let message = windows::core::HSTRING::from(message);
    let title = windows::core::HSTRING::from(crate::APP_NAME);
    unsafe {
        MessageBoxW(ptr::null_mut(), message.as_ptr(), title.as_ptr(), MB_ICONERROR | MB_OK);
    }
}

pub fn is_packaged() -> io::Result<bool> {
    let mut length = 0;
    match unsafe { GetCurrentPackageFullName(&mut length, ptr::null_mut()) } {
        ERROR_INSUFFICIENT_BUFFER => Ok(true),
        APPMODEL_ERROR_NO_PACKAGE => Ok(false),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

pub(crate) fn full_name() -> io::Result<Option<windows::core::HSTRING>> {
    let mut length = 0;
    match unsafe { GetCurrentPackageFullName(&mut length, ptr::null_mut()) } {
        ERROR_INSUFFICIENT_BUFFER => {}
        APPMODEL_ERROR_NO_PACKAGE => return Ok(None),
        error => return Err(io::Error::from_raw_os_error(error as i32)),
    }
    let mut name = vec![0; length as usize];
    let status = unsafe { GetCurrentPackageFullName(&mut length, name.as_mut_ptr()) };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    name.truncate(length.saturating_sub(1) as usize);
    Ok(Some(windows::core::HSTRING::from_wide(&name)))
}

pub(crate) fn application_user_model_id() -> io::Result<Option<windows::core::HSTRING>> {
    let mut length = 0;
    match unsafe { GetCurrentApplicationUserModelId(&mut length, ptr::null_mut()) } {
        APPMODEL_ERROR_NO_APPLICATION => return Ok(None),
        ERROR_INSUFFICIENT_BUFFER => {}
        status => return Err(io::Error::from_raw_os_error(status as i32)),
    }
    let mut id = vec![0; length as usize];
    let status = unsafe { GetCurrentApplicationUserModelId(&mut length, id.as_mut_ptr()) };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    id.truncate(length.saturating_sub(1) as usize);
    Ok(Some(windows::core::HSTRING::from_wide(&id)))
}

pub fn default_apps_settings_url() -> Result<url::Url, url::ParseError> {
    let mut url = url::Url::parse("ms-settings:defaultapps")?;
    if let Ok(Some(id)) = application_user_model_id() {
        url.query_pairs_mut()
            .append_pair("registeredAUMID", &id.to_string_lossy());
    }
    Ok(url)
}

pub(crate) fn registered_exe() -> Option<(RegKey, PathBuf)> {
    if portable_root().is_some() {
        return None;
    }
    let uninstall = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall")
        .ok()?;
    let exe = env::current_exe().ok()?.canonicalize().ok()?;
    ["GiliGili_is1", "GiliGili"].into_iter().find_map(|name| {
        let key = uninstall.open_subkey(name).ok()?;
        let path = PathBuf::from(key.get_value::<String, _>("InstallLocation").ok()?);
        (path.is_absolute() && path.join("giligili.exe").canonicalize().ok()? == exe)
            .then_some((key, path))
    })
}

pub fn require_system_integration() -> io::Result<()> {
    if portable_root().is_some() {
        Err(io::Error::new(io::ErrorKind::Unsupported, "便携版不修改系统注册信息。"))
    } else if is_packaged()? {
        Err(io::Error::new(io::ErrorKind::Unsupported, "此操作由 Windows 应用包管理。"))
    } else {
        Ok(())
    }
}
