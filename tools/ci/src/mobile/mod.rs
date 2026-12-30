mod mpv;
mod stage;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{env, io, path::Path};

fn proxy_options(proxy: &str) -> Option<String> {
    let uri = proxy.parse::<http::Uri>().ok()?;
    let authority = uri.authority()?;
    if uri.scheme().is_none() || authority.as_str().contains('@') {
        return None;
    }
    let host = authority.host().trim_matches(['[', ']']).to_ascii_lowercase();
    let port = authority.port_u16()?;
    if port == 0 || host.is_empty() {
        return None;
    }
    Some(format!(
        "-Dhttp.proxyHost={host} -Dhttp.proxyPort={port} -Dhttps.proxyHost={host} -Dhttps.proxyPort={port}"
    ))
}

fn runtime<'a>(list: &'a Value, name: &str) -> Result<&'a str> {
    list["runtimes"]
        .as_array()
        .context("Missing simulator runtimes")?
        .iter()
        .rev()
        .filter(|r| r["isAvailable"] == true)
        .filter_map(|r| r["identifier"].as_str())
        .find(|id| id.contains(name))
        .with_context(|| format!("No available {name} simulator runtime"))
}

pub fn run(args: &[&str]) -> Result<()> {
    match args {
        ["java-proxy"] => {
            if let Some(options) = env::var("https_proxy").ok().as_deref().and_then(proxy_options) {
                println!("{options}");
            }
        }
        ["stage", work] => stage::replace(Path::new("."), Path::new(work))?,
        ["mpv-apple", root, arch] => mpv::libraries(Path::new(root), arch)?,
        ["runtime", name] => {
            let list = serde_json::from_reader(io::stdin().lock())?;
            println!("{}", runtime(&list, name)?);
        }
        _ => bail!(
            "Usage: scripts/ci mobile java-proxy | stage WORK | mpv-apple ROOT ARCH | runtime NAME"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn java_proxy_requires_an_explicit_port_and_omits_credentials() {
        assert_eq!(
            proxy_options("http://Proxy.LOCAL:8118/").as_deref(),
            Some(
                "-Dhttp.proxyHost=proxy.local -Dhttp.proxyPort=8118 -Dhttps.proxyHost=proxy.local -Dhttps.proxyPort=8118"
            )
        );
        for url in ["https://user:secret@host:8080", "http://host", "http://host:0"] {
            assert_eq!(proxy_options(url), None);
        }
    }

    #[test]
    fn last_available_runtime_for_platform() -> Result<()> {
        let list = json!({"runtimes":[
            {"isAvailable":true, "identifier":"tvOS-25"},
            {"isAvailable":true, "identifier":"tvOS-26"},
            {"isAvailable":false, "identifier":"tvOS-27"},
            {"isAvailable":true, "identifier":"iOS-27"}
        ]});
        assert_eq!(runtime(&list, "tvOS")?, "tvOS-26");
        assert_eq!(runtime(&list, "iOS")?, "iOS-27");
        assert!(runtime(&list, "visionOS").is_err());
        Ok(())
    }
}
