use std::{env, io, path::PathBuf, ptr};

use windows_sys::Win32::{
    Foundation::{
        APPMODEL_ERROR_NO_APPLICATION, APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER,
        ERROR_SUCCESS,
    },
    Storage::Packaging::Appx::{GetCurrentApplicationUserModelId, GetCurrentPackageFullName},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

pub fn is_packaged() -> io::Result<bool> {
    let mut length = 0;
    match unsafe { GetCurrentPackageFullName(&mut length, ptr::null_mut()) } {
        ERROR_INSUFFICIENT_BUFFER => Ok(true),
        APPMODEL_ERROR_NO_PACKAGE => Ok(false),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

fn query_appmodel_string(
    missing_error: u32,
    query: impl Fn(*mut u32, *mut u16) -> u32,
) -> io::Result<Option<windows::core::HSTRING>> {
    let mut length = 0;
    match query(&mut length, ptr::null_mut()) {
        ERROR_INSUFFICIENT_BUFFER => {}
        status if status == missing_error => return Ok(None),
        status => return Err(io::Error::from_raw_os_error(status as i32)),
    }
    let mut buffer = vec![0; length as usize];
    let status = query(&mut length, buffer.as_mut_ptr());
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    buffer.truncate(length.saturating_sub(1) as usize);
    Ok(Some(windows::core::HSTRING::from_wide(&buffer)))
}

pub(crate) fn full_name() -> io::Result<Option<windows::core::HSTRING>> {
    query_appmodel_string(APPMODEL_ERROR_NO_PACKAGE, |len, buf| unsafe {
        GetCurrentPackageFullName(len, buf)
    })
}

pub(crate) fn application_user_model_id() -> io::Result<Option<windows::core::HSTRING>> {
    query_appmodel_string(APPMODEL_ERROR_NO_APPLICATION, |len, buf| unsafe {
        GetCurrentApplicationUserModelId(len, buf)
    })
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

pub(crate) fn require_unpacked() -> io::Result<()> {
    if is_packaged()? {
        Err(io::Error::new(io::ErrorKind::Unsupported, "此操作由 Windows 应用包管理。"))
    } else {
        Ok(())
    }
}
