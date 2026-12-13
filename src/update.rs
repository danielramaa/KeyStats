//! Updates from GitHub Releases.
//!
//! KeyStats asks the GitHub API for the latest release. If it is newer than this build, the
//! person is asked; on yes the new `keystats.exe` is downloaded next to the current one, checked
//! against its SHA-256 and swapped in. A running `.exe` cannot be overwritten, but it can be
//! renamed, so the current one becomes `keystats.old.exe`. The app then quits (with the final
//! flush) and starts the new one, which waits for the old process to exit and deletes the old
//! file.
//!
//! Only the latest version is requested: no statistics ever leave the PC.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use crate::json::{self, Value};
use crate::win::wide;

/// Where the releases are published (`owner/name`). The repository must be public.
pub const REPO: &str = "danielramaa/KeyStats";
/// Version of this build, from `Cargo.toml`.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Release asset with the executable, and the optional file with its SHA-256.
const ASSET: &str = "keystats.exe";
const CHECKSUM_ASSET: &str = "keystats.exe.sha256";
/// Nothing KeyStats downloads is anywhere near this big.
const MAX_DOWNLOAD: usize = 64 * 1024 * 1024;

/// The latest release, when it is newer than this build.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// Without the "v" of the tag, e.g. "0.3.0".
    pub version: String,
    exe_url: String,
    /// From the asset's `digest` field, which GitHub fills in for new uploads.
    sha256: Option<String>,
    /// `keystats.exe.sha256` uploaded next to the `.exe`, for releases without a digest.
    sha256_url: Option<String>,
}

/// Asks GitHub for the latest release. `Ok(None)` if there is none or it is not newer.
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let (status, body) = get(&url, "application/vnd.github+json")?;
    match status {
        200 => {}
        // No release published yet.
        404 => return Ok(None),
        s => return Err(format!("GitHub answered with HTTP {s}")),
    }
    let release = parse_release(&String::from_utf8_lossy(&body))?;
    Ok(is_newer(&release.version, CURRENT).then_some(release))
}

fn parse_release(body: &str) -> Result<Release, String> {
    let v = json::parse(body)?;
    let tag = v.get("tag_name").and_then(Value::as_str).ok_or("the release has no tag")?;
    let assets = v.get("assets").and_then(Value::as_array).unwrap_or(&[]);
    let find = |name: &str| {
        assets
            .iter()
            .find(|a| a.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name)))
    };
    let url = |asset: &Value| asset.get("browser_download_url").and_then(Value::as_str).map(String::from);

    let exe = find(ASSET).ok_or(format!("release {tag} has no {ASSET}"))?;
    Ok(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        exe_url: url(exe).ok_or(format!("{ASSET} has no download address"))?,
        sha256: exe
            .get("digest")
            .and_then(Value::as_str)
            .and_then(|d| d.strip_prefix("sha256:"))
            .map(str::to_ascii_lowercase),
        sha256_url: find(CHECKSUM_ASSET).and_then(url),
    })
}

/// "v1.2.3", "1.2" or "1.2.3-beta" → [1, 2, 3], [1, 2, 0], [1, 2, 3]. A pre-release suffix is
/// ignored (the API's "latest" never returns pre-releases).
fn parse_version(s: &str) -> Option<[u32; 3]> {
    let core = s.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let mut version = [0; 3];
    for (i, slot) in version.iter_mut().enumerate() {
        match parts.next() {
            Some(p) => *slot = p.parse().ok()?,
            None if i > 0 => break,
            None => return None,
        }
    }
    parts.next().is_none().then_some(version)
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse_version(latest), parse_version(current)), (Some(l), Some(c)) if l > c)
}

/// Downloads the release, checks it and puts it in place of the running `.exe` (which becomes
/// `<name>.old.exe`). Returns the path to start.
pub fn install(release: &Release) -> Result<PathBuf, String> {
    let expected = match (&release.sha256, &release.sha256_url) {
        (Some(hash), _) => hash.clone(),
        (None, Some(url)) => {
            let body = download(url)?;
            // "<hash>  keystats.exe", as written by sha256sum and by release.ps1.
            String::from_utf8_lossy(&body).split_whitespace().next().unwrap_or_default().to_ascii_lowercase()
        }
        (None, None) => return Err("the release has no SHA-256 checksum, so it cannot be verified".into()),
    };
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the release's SHA-256 checksum is not valid".into());
    }

    let bytes = download(&release.exe_url)?;
    if sha256_hex(&bytes)? != expected {
        return Err("the downloaded file does not match its SHA-256 checksum".into());
    }
    if !bytes.starts_with(b"MZ") {
        return Err("the downloaded file is not a Windows executable".into());
    }

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (new, old) = (sibling(&exe, "new"), sibling(&exe, "old"));
    std::fs::write(&new, &bytes).map_err(|e| format!("could not write {}: {e}", new.display()))?;
    remove_file(&old).map_err(|e| format!("could not delete {}: {e}", old.display()))?;
    if let Err(e) = std::fs::rename(&exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(format!("could not rename {}: {e}", exe.display()));
    }
    if let Err(e) = std::fs::rename(&new, &exe) {
        // Put the current version back where it was.
        let _ = std::fs::rename(&old, &exe);
        let _ = std::fs::remove_file(&new);
        return Err(format!("could not put the new version in place: {e}"));
    }
    Ok(exe)
}

/// Starts the new version, telling it to wait for this process to exit.
pub fn start_new(exe: &Path) -> Result<(), String> {
    std::process::Command::new(exe)
        .arg("--after-update")
        .arg(std::process::id().to_string())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Called on start. After an update (`previous_pid`), waits for the previous version to exit,
/// so its single-instance mutex is gone; then deletes the old `.exe` if there is one.
pub fn finish(previous_pid: Option<u32>) {
    if let Some(pid) = previous_pid {
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !process.is_null() {
                WaitForSingleObject(process, 30_000);
                CloseHandle(process);
            }
        }
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let old = sibling(&exe, "old");
    if old == exe {
        return;
    }
    // Right after the previous process exits, Windows may still hold the file for a moment.
    for _ in 0..10 {
        if remove_file(&old).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// `C:\…\keystats.exe` → `C:\…\keystats.<tag>.exe`.
fn sibling(exe: &Path, tag: &str) -> PathBuf {
    let stem = exe.file_stem().map_or("keystats".into(), |s| s.to_string_lossy().into_owned());
    exe.with_file_name(format!("{stem}.{tag}.exe"))
}

/// Deletes the file; one that does not exist is not an error.
fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    let len = u32::try_from(data.len()).map_err(|_| "file too big to hash".to_string())?;
    let mut out = [0u8; 32];
    let status = unsafe {
        BCryptHash(BCRYPT_SHA256_ALG_HANDLE, ptr::null(), 0, data.as_ptr(), len, out.as_mut_ptr(), out.len() as u32)
    };
    if status != 0 {
        return Err(format!("SHA-256 failed (0x{:08X})", status as u32));
    }
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// GET that must answer 200.
fn download(url: &str) -> Result<Vec<u8>, String> {
    match get(url, "application/octet-stream")? {
        (200, body) => Ok(body),
        (status, _) => Err(format!("the download answered with HTTP {status}")),
    }
}

/// `https://host/path` → ("host", "/path").
fn split_url(url: &str) -> Result<(&str, &str), String> {
    let rest = url.strip_prefix("https://").ok_or_else(|| format!("not an HTTPS address: {url}"))?;
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    if host.is_empty() {
        return Err(format!("no host in {url}"));
    }
    Ok((host, if path.is_empty() { "/" } else { path }))
}

/// WinHTTP handle, closed on drop.
struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// HTTPS GET with the system's WinHTTP (proxy settings, certificates and TLS from Windows).
/// Redirects are followed (GitHub sends downloads to another host). Returns the status and body.
fn get(url: &str, accept: &str) -> Result<(u32, Vec<u8>), String> {
    let (host, path) = split_url(url)?;
    let failed = |what: &str| format!("{what} failed (error {})", unsafe { GetLastError() });
    unsafe {
        let agent = wide(&format!("KeyStats/{CURRENT}"));
        let session = Handle(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, ptr::null(), ptr::null(), 0));
        if session.0.is_null() {
            return Err(failed("WinHttpOpen"));
        }
        // Resolve, connect, send, receive (ms).
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 30_000);

        let host = wide(host);
        let connect = Handle(WinHttpConnect(session.0, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if connect.0.is_null() {
            return Err(failed("WinHttpConnect"));
        }
        let (verb, path) = (wide("GET"), wide(path));
        let request = Handle(WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(failed("WinHttpOpenRequest"));
        }
        let headers = wide(&format!("Accept: {accept}\r\n"));
        // u32::MAX (-1): the headers are zero-terminated.
        if WinHttpSendRequest(request.0, headers.as_ptr(), u32::MAX, ptr::null(), 0, 0, 0) == 0 {
            return Err(failed("connecting to the server"));
        }
        if WinHttpReceiveResponse(request.0, ptr::null_mut()) == 0 {
            return Err(failed("receiving the answer"));
        }

        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        let ok = WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&mut status as *mut u32).cast(),
            &mut size,
            ptr::null_mut(),
        );
        if ok == 0 {
            return Err(failed("reading the status"));
        }

        let mut body = Vec::new();
        loop {
            let mut available = 0u32;
            if WinHttpQueryDataAvailable(request.0, &mut available) == 0 {
                return Err(failed("reading the answer"));
            }
            if available == 0 {
                break;
            }
            let start = body.len();
            if start + available as usize > MAX_DOWNLOAD {
                return Err("the download is too big".into());
            }
            body.resize(start + available as usize, 0);
            let mut read = 0u32;
            if WinHttpReadData(request.0, body[start..].as_mut_ptr().cast(), available, &mut read) == 0 {
                return Err(failed("reading the answer"));
            }
            body.truncate(start + read as usize);
        }
        Ok((status, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some([1, 2, 3]));
        assert_eq!(parse_version("0.10"), Some([0, 10, 0]));
        assert_eq!(parse_version("2.0.1-beta.1"), Some([2, 0, 1]));
        for bad in ["", "v", "1.x", "1.2.3.4"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("v0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("nonsense", "0.2.0"));
    }

    #[test]
    fn release_from_github_json() {
        let body = r#"{
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/danielramaa/KeyStats/releases/tag/v0.3.0",
            "assets": [
                {"name": "keystats.exe.sha256", "browser_download_url": "https://example.com/sum"},
                {"name": "KeyStats.exe", "digest": "sha256:ABCDEF",
                 "browser_download_url": "https://example.com/keystats.exe"}
            ]
        }"#;
        let r = parse_release(body).unwrap();
        assert_eq!(r.version, "0.3.0");
        assert_eq!(r.exe_url, "https://example.com/keystats.exe");
        assert_eq!(r.sha256.as_deref(), Some("abcdef"));
        assert_eq!(r.sha256_url.as_deref(), Some("https://example.com/sum"));

        let no_exe = r#"{"tag_name": "v0.3.0", "assets": []}"#;
        assert!(parse_release(no_exe).unwrap_err().contains("keystats.exe"));
        assert!(parse_release(r#"{"assets": []}"#).is_err());
    }

    #[test]
    fn sha256_known_value() {
        assert_eq!(sha256_hex(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn urls_and_siblings() {
        assert_eq!(split_url("https://api.github.com/repos/a/b").unwrap(), ("api.github.com", "/repos/a/b"));
        assert_eq!(split_url("https://example.com").unwrap(), ("example.com", "/"));
        assert!(split_url("http://example.com/x").is_err());
        assert_eq!(sibling(Path::new(r"C:\apps\keystats.exe"), "old"), Path::new(r"C:\apps\keystats.old.exe"));
    }

    #[test]
    fn app_resources_match_the_crate_version() {
        let rc = include_str!("../res/app.rc");
        assert!(rc.contains(&format!("\"FileVersion\", \"{CURRENT}\"")), "res/app.rc FileVersion");
        assert!(rc.contains(&format!("\"ProductVersion\", \"{CURRENT}\"")), "res/app.rc ProductVersion");
        let commas = CURRENT.replace('.', ",");
        assert!(rc.contains(&format!("FILEVERSION {commas},0")), "res/app.rc FILEVERSION");
        assert!(rc.contains(&format!("PRODUCTVERSION {commas},0")), "res/app.rc PRODUCTVERSION");
        let manifest = include_str!("../res/app.manifest");
        assert!(manifest.contains(&format!("version=\"{CURRENT}.0\"")), "res/app.manifest version");
    }

    /// Asks the real GitHub API (needs internet): `cargo test github_check -- --ignored`.
    #[test]
    #[ignore]
    fn github_check() {
        println!("{:?}", check());
    }
}
