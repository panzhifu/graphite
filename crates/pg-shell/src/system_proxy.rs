//! Windows system (WinINET) proxy inheritance.
//!
//! GUI apps launched from Explorer inherit no `HTTP(S)_PROXY` variables even
//! when the user has a system proxy enabled, so `git`/`gh` fail to reach
//! github.com while browsers work. [`inherit_system_proxy`] copies the enabled
//! Windows proxy into the process environment once at startup; sandboxed and
//! plain child processes inherit those variables.

#[cfg(any(windows, test))]
use std::ffi::OsString;

#[derive(Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
struct ProxySettings {
    enabled: bool,
    server: String,
    overrides: String,
}

/// Apply the Windows system proxy to this process environment when one is
/// enabled and the environment does not already configure a proxy. Returns the
/// variables that were set.
pub fn inherit_system_proxy() -> Vec<(&'static str, String)> {
    #[cfg(not(windows))]
    {
        Vec::new()
    }
    #[cfg(windows)]
    {
        let Some(settings) = read_settings() else {
            return Vec::new();
        };
        let applied = proxy_env(&settings, |key| std::env::var_os(key));
        for (key, value) in &applied {
            // SAFETY: callers invoke this at the start of `main`, before any
            // worker threads read the environment.
            unsafe { std::env::set_var(key, value) };
        }
        applied
    }
}

#[cfg(any(windows, test))]
fn proxy_env(
    settings: &ProxySettings,
    existing: impl Fn(&str) -> Option<OsString>,
) -> Vec<(&'static str, String)> {
    if !settings.enabled || settings.server.trim().is_empty() {
        return Vec::new();
    }
    if ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"]
        .iter()
        .any(|key| existing(key).is_some_and(|value| !value.is_empty()))
    {
        return Vec::new();
    }
    let (http, https) = parse_server(&settings.server);
    let mut applied = Vec::new();
    if let Some(http) = http {
        applied.push(("HTTP_PROXY", http));
    }
    if let Some(https) = https {
        applied.push(("HTTPS_PROXY", https));
    }
    if applied.is_empty() {
        return Vec::new();
    }
    if existing("NO_PROXY")
        .or_else(|| existing("no_proxy"))
        .is_none_or(|value| value.is_empty())
    {
        applied.push(("NO_PROXY", no_proxy(&settings.overrides)));
    }
    applied
}

/// Parses `host:port` (shared by both schemes) or per-scheme
/// `http=host:port;https=host:port`.
#[cfg(any(windows, test))]
fn parse_server(server: &str) -> (Option<String>, Option<String>) {
    let mut http = None;
    let mut https = None;
    for part in server.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.split_once('=') {
            Some((scheme, address)) => {
                let address = normalize_address(address);
                match scheme.trim().to_ascii_lowercase().as_str() {
                    "http" => http = Some(address),
                    "https" => https = Some(address),
                    _ => {}
                }
            }
            None => {
                let address = normalize_address(part);
                http.get_or_insert_with(|| address.clone());
                https.get_or_insert(address);
            }
        }
    }
    (http, https)
}

#[cfg(any(windows, test))]
fn normalize_address(address: &str) -> String {
    let address = address.trim();
    if address.contains("://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    }
}

#[cfg(any(windows, test))]
fn no_proxy(overrides: &str) -> String {
    let mut entries = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
    ];
    for entry in overrides
        .split(';')
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        if entry == "<local>" {
            continue;
        }
        let entry = entry.trim_start_matches('*').trim_start_matches('.');
        if !entry.is_empty() {
            entries.push(format!(".{entry}"));
        }
    }
    entries.dedup();
    entries.join(",")
}

#[cfg(windows)]
fn read_settings() -> Option<ProxySettings> {
    const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
    let enabled = read_dword(KEY, "ProxyEnable").unwrap_or(0) != 0;
    let server = read_string(KEY, "ProxyServer").unwrap_or_default();
    let overrides = read_string(KEY, "ProxyOverride").unwrap_or_default();
    Some(ProxySettings {
        enabled,
        server,
        overrides,
    })
}

#[cfg(windows)]
fn read_string(subkey: &str, value: &str) -> Option<String> {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};

    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let subkey = wide(subkey);
    let value = wide(value);
    let mut size: u32 = 0;
    // SAFETY: valid UTF-16 keys/values; a null data pointer query is allowed.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status != 0 || size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: buffer is sized from the registry-reported byte count.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast::<c_void>(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let len = buffer
        .iter()
        .position(|&ch| ch == 0)
        .unwrap_or(buffer.len());
    String::from_utf16(&buffer[..len]).ok()
}

#[cfg(windows)]
fn read_dword(subkey: &str, value: &str) -> Option<u32> {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};

    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let subkey = wide(subkey);
    let value = wide(value);
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `data` is a u32 matching the advertised size for REG_DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast::<c_void>(),
            &mut size,
        )
    };
    (status == 0).then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(server: &str, overrides: &str) -> ProxySettings {
        ProxySettings {
            enabled: true,
            server: server.into(),
            overrides: overrides.into(),
        }
    }

    fn none(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn disabled_or_empty_proxy_applies_nothing() {
        assert!(proxy_env(&ProxySettings::default(), none).is_empty());
        assert!(proxy_env(&settings("  ", ""), none).is_empty());
    }

    #[test]
    fn shared_address_sets_http_and_https_with_local_bypass() {
        let applied = proxy_env(&settings("127.0.0.1:7897", "<local>;*.corp.example"), none);
        assert_eq!(
            applied,
            vec![
                ("HTTP_PROXY", "http://127.0.0.1:7897".to_owned()),
                ("HTTPS_PROXY", "http://127.0.0.1:7897".to_owned()),
                (
                    "NO_PROXY",
                    "localhost,127.0.0.1,::1,.corp.example".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn per_scheme_server_is_split() {
        let applied = proxy_env(
            &settings("http=10.0.0.1:8080;https=10.0.0.2:8443", ""),
            none,
        );
        assert_eq!(
            applied[..2],
            [
                ("HTTP_PROXY", "http://10.0.0.1:8080".to_owned()),
                ("HTTPS_PROXY", "http://10.0.0.2:8443".to_owned()),
            ]
        );
    }

    #[test]
    fn existing_proxy_environment_is_respected() {
        let applied = proxy_env(&settings("127.0.0.1:7897", ""), |key| {
            (key == "HTTPS_PROXY").then(|| OsString::from("http://custom:1"))
        });
        assert!(applied.is_empty());
    }
}
