use std::{fs, io};

use app_core::backup::WebDavPrefs;

use crate::{credentials::Credential, paths::config_dir};

const FILE: &str = "webdav.enc";

pub fn load() -> io::Result<WebDavPrefs> {
    let bytes = match fs::read(config_dir()?.join(FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(WebDavPrefs::default()),
        Err(error) => return Err(error),
    };
    let sealed: String = serde_json::from_slice(&bytes)?;
    let data = Credential::WebDav.decrypt(&sealed).map_err(io::Error::other)?;
    Ok(serde_json::from_str(&data)?)
}

pub fn save(server: &WebDavPrefs) -> io::Result<()> {
    if server == &WebDavPrefs::default() {
        return match fs::remove_file(config_dir()?.join(FILE)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    let data = serde_json::to_string(server)?;
    let sealed = Credential::WebDav.encrypt(&data).map_err(io::Error::other)?;
    super::save_file(FILE, &sealed)
}
