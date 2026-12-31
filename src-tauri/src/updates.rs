//! User-triggered version metadata only. No remote URLs are forwarded to a
//! shell, and no application code is downloaded, verified or run by this module.
use crate::model::DyResult;
#[cfg(any(test, windows))]
use semver::Version;
use serde::Serialize;
#[cfg(any(test, windows))]
use serde_json::Value;

#[derive(Debug, Serialize)]
pub struct Release {
    pub version: String,
    pub newer: bool,
    pub preview: bool,
}

#[cfg(any(test, windows))]
fn select(body: &[u8], local: &str) -> DyResult<Release> {
    if body.len() > 2 * 1024 * 1024 {
        return Err("updateUnavailable".into());
    }
    let current = Version::parse(local).map_err(|_| "updateUnavailable")?;
    let json: Value = serde_json::from_slice(body).map_err(|_| "updateUnavailable")?;
    let version = json
        .as_array()
        .ok_or("updateUnavailable")?
        .iter()
        .filter_map(|r| {
            if r["draft"].as_bool() != Some(false) {
                return None;
            }
            let name = r["tag_name"].as_str()?.strip_prefix('v')?;
            if name.len() > 64 {
                return None;
            }
            let v = Version::parse(name).ok()?;
            if !v.build.is_empty()
                || (current.pre.is_empty() && (!v.pre.is_empty() || r["prerelease"] == true))
            {
                return None;
            }
            let expected = format!("DeskYield_{v}_x64-setup.exe");
            let url = format!(
                "https://github.com/a2328275243/DeskYield/releases/download/v{v}/{expected}"
            );
            let ready = r["assets"].as_array()?.iter().any(|a| {
                a["state"] == "uploaded"
                    && a["name"] == expected
                    && a["browser_download_url"] == url
            });
            ready.then_some(v)
        })
        .max()
        .ok_or("updateUnavailable")?;
    Ok(Release {
        newer: version > current,
        preview: !version.pre.is_empty(),
        version: version.to_string(),
    })
}
#[cfg(windows)]
pub fn latest() -> DyResult<Release> {
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
    };
    use windows_sys::{Win32::Networking::WinHttp::*, core::w};
    struct Internet(*mut c_void);
    impl Drop for Internet {
        fn drop(&mut self) {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
    fn handle(h: *mut c_void) -> DyResult<Internet> {
        if h.is_null() {
            Err("updateUnavailable".into())
        } else {
            Ok(Internet(h))
        }
    }
    fn success(code: i32) -> DyResult<()> {
        if code == 0 {
            Err("updateUnavailable".into())
        } else {
            Ok(())
        }
    }
    // SAFETY: synchronous calls on owned handles, HTTPS and the normal system
    // certificate policy. Never follow redirect targets. Bound the response.
    unsafe {
        let client = handle(WinHttpOpen(
            w!("DeskYield-Version"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        success(WinHttpSetTimeouts(client.0, 5000, 7000, 7000, 9000))?;
        let host = handle(WinHttpConnect(client.0, w!("api.github.com"), 443, 0))?;
        let req = handle(WinHttpOpenRequest(
            host.0,
            w!("GET"),
            w!("/repos/a2328275243/DeskYield/releases?per_page=12"),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let redirect = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        success(WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&redirect as *const u32).cast(),
            4,
        ))?;
        success(WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0))?;
        success(WinHttpReceiveResponse(req.0, null_mut()))?;
        let (mut status, mut size) = (0u32, 4u32);
        success(WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut size,
            null_mut(),
        ))?;
        if status != 200 {
            return Err("updateUnavailable".into());
        }
        let mut body = Vec::new();
        let mut buf = [0u8; 16384];
        loop {
            let mut n = 0;
            success(WinHttpReadData(
                req.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut n,
            ))?;
            if n == 0 {
                break;
            }
            if body.len() + n as usize > 2 * 1024 * 1024 {
                return Err("updateUnavailable".into());
            }
            body.extend_from_slice(&buf[..n as usize]);
        }
        select(&body, env!("CARGO_PKG_VERSION"))
    }
}
#[cfg(not(windows))]
pub fn latest() -> DyResult<Release> {
    Err("unsupported".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn release(v: &str) -> Value {
        let name = format!("DeskYield_{v}_x64-setup.exe");
        json!({"draft":false,"tag_name":format!("v{v}"),"prerelease":v.contains('-'),"assets":[{"state":"uploaded","name":name,"browser_download_url":format!("https://github.com/a2328275243/DeskYield/releases/download/v{v}/{name}")}]})
    }
    #[test]
    fn numeric_release_order_and_explicit_channels() {
        let mut draft = release("7.0.0");
        draft["draft"] = json!(true);
        let mut swapped = release("6.0.0");
        swapped["assets"][0]["browser_download_url"] = json!("https://example.invalid/moved");
        let body = serde_json::to_vec(&vec![
            release("1.0.0-rc.9"),
            release("1.0.0-rc.10"),
            release("0.9.0"),
            swapped,
            draft,
        ])
        .unwrap();
        let check = select(&body, "1.0.0-rc.8").unwrap();
        assert_eq!(check.version, "1.0.0-rc.10");
        assert!(check.preview && check.newer);
        assert_eq!(select(&body, "0.9.1").unwrap().version, "0.9.0");
        assert!(select(b"{}", "1.0.0").is_err());
        assert!(select(&vec![0; 2 * 1024 * 1024 + 1], "1.0.0").is_err());
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "manual public release metadata check"]
    fn online_metadata() {
        let v = latest().unwrap();
        println!("Public update metadata {} preview {}", v.version, v.preview);
    }
}
