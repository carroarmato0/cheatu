//! The release feed: what the newest release is and when to announce it.

use std::path::Path;
use std::time::Duration;

use crate::settings::KnownRelease;

const DEFAULT_FEED: &str = "https://api.github.com/repos/carroarmato0/cheatu/releases/latest";

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

/// `X.Y.Z` with an optional leading `v`; anything else is `None`.
pub fn parse_version(s: &str) -> Option<Version> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut parts = s.split('.');
    let mut next = || {
        let p = parts.next()?;
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse::<u32>().ok()
    };
    let v = Version(next()?, next()?, next()?);
    parts.next().is_none().then_some(v)
}

pub fn running_version() -> Version {
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or(Version(0, 0, 0))
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Platform {
    MacBundle,
    Other,
}

/// The release described by a GitHub `releases/latest` response. `None` for
/// drafts, prereleases, unparsable tags, and (on the macOS bundle) a release
/// that lacks its zip or checksum.
pub fn parse_release(json: &str, platform: Platform) -> Option<KnownRelease> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let flag = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    if flag("draft") || flag("prerelease") {
        return None;
    }
    let tag = v.get("tag_name")?.as_str()?;
    let version = parse_version(tag)?;
    let page_url = v.get("html_url")?.as_str()?.to_string();
    let asset = |name: &str| {
        v.get("assets")?.as_array()?.iter().find_map(|a| {
            (a.get("name")?.as_str()? == name)
                .then(|| a.get("browser_download_url")?.as_str().map(str::to_string))
                .flatten()
        })
    };
    let zip_name = format!(
        "cheatu-{}.{}.{}-macos-universal.zip",
        version.0, version.1, version.2
    );
    let zip_url = asset(&zip_name);
    let sha_url = asset(&format!("{zip_name}.sha256"));
    if platform == Platform::MacBundle && (zip_url.is_none() || sha_url.is_none()) {
        return None;
    }
    Some(KnownRelease {
        version: format!("{}.{}.{}", version.0, version.1, version.2),
        page_url,
        zip_url,
        sha_url,
    })
}

pub fn check_due(enabled: bool, last: Option<u64>, now: u64) -> bool {
    enabled && last.is_none_or(|t| t > now || now - t >= 86_400)
}

/// The newer version to announce, if any.
pub fn notice(running: Version, known: Option<&KnownRelease>) -> Option<Version> {
    let v = parse_version(&known?.version)?;
    (v > running).then_some(v)
}

pub fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

pub fn feed_url() -> String {
    std::env::var("CHEATU_UPDATE_FEED").unwrap_or_else(|_| DEFAULT_FEED.to_string())
}

pub fn fetch_latest(platform: Platform) -> Option<KnownRelease> {
    fetch_from(&feed_url(), platform)
}

/// Reads the feed from a local path (no `://`) or over HTTP. Every error is `None`.
fn fetch_from(source: &str, platform: Platform) -> Option<KnownRelease> {
    let body = if source.contains("://") {
        http_get(source)?
    } else {
        std::fs::read_to_string(source)
            .map_err(|e| tracing::debug!("update feed unreadable: {e}"))
            .ok()?
    };
    parse_release(&body, platform)
}

fn http_get(url: &str) -> Option<String> {
    let resp = ureq::get(url)
        .timeout(Duration::from_secs(10))
        .set("User-Agent", concat!("cheatu/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| tracing::debug!("update check failed: {e}"))
        .ok()?;
    resp.into_string()
        .map_err(|e| tracing::debug!("update check failed: {e}"))
        .ok()
}

/// Opens `url` in the browser. Never as root: elevated, the browser starts
/// as the desktop user, and when that isn't possible the returned message
/// asks the user to open the link. `Some` is a status line to show.
pub fn open_url(ctx: &eframe::egui::Context, url: &str) -> Option<String> {
    if !cheatu_core::privilege::is_root() {
        ctx.open_url(eframe::egui::OpenUrl::new_tab(url));
        return None;
    }
    let manual = || Some(format!("Open {url} in your browser."));
    let Ok(Some(uid)) = crate::desktop_user_uid() else {
        return manual();
    };
    let name = user_name(uid);
    let Some(argv) = open_as_user_argv(url, cfg!(target_os = "macos"), uid, name.as_deref(), |k| {
        std::env::var(k).ok().filter(|v| !v.is_empty())
    }) else {
        return manual();
    };
    let Some((program, args)) = argv.split_first() else {
        return manual();
    };
    // Not waited on: the child is reaped when cheatu exits.
    match std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => None,
        Err(e) => {
            tracing::debug!("opening {url} as uid {uid} failed: {e}");
            manual()
        }
    }
}

/// What the Linux browser launch needs from the desktop session.
const LINUX_SESSION_VARS: [&str; 5] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
];

/// The command (program first) that opens `url` as `uid`, from root. macOS:
/// `open` in that user's login session. Linux: `xdg-open` via `runuser`,
/// with the session variables from `env`. `None` when it can't be done
/// reliably: not an http(s) link (it could read as an option), no user name
/// on Linux, or no display to open on.
fn open_as_user_argv(
    url: &str,
    macos: bool,
    uid: u32,
    user: Option<&str>,
    env: impl Fn(&str) -> Option<String>,
) -> Option<Vec<String>> {
    if uid == 0 || !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    if macos {
        return Some(vec![
            "/bin/launchctl".into(),
            "asuser".into(),
            uid.to_string(),
            "/usr/bin/sudo".into(),
            "-u".into(),
            format!("#{uid}"),
            "/usr/bin/open".into(),
            url.into(),
        ]);
    }
    let user = user.filter(|u| !u.is_empty() && !u.starts_with('-'))?;
    if env("DISPLAY").is_none() && env("WAYLAND_DISPLAY").is_none() {
        return None;
    }
    let mut argv: Vec<String> = vec![
        "runuser".into(),
        "-u".into(),
        user.into(),
        "--".into(),
        "env".into(),
    ];
    for key in LINUX_SESSION_VARS {
        if let Some(v) = env(key) {
            argv.push(format!("{key}={v}"));
        }
    }
    argv.push("xdg-open".into());
    argv.push(url.into());
    Some(argv)
}

/// The login name of `uid`, if it has one.
fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: a zeroed passwd is a valid out-parameter for getpwuid_r.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call and `buf.len()` is its size.
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() || pwd.pw_name.is_null() {
        return None;
    }
    // SAFETY: on success pw_name points at a NUL-terminated string in `buf`.
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) };
    name.to_str().ok().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(k: &str) -> Option<String> {
        match k {
            "WAYLAND_DISPLAY" => Some("wayland-0".into()),
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".into()),
            _ => None,
        }
    }

    #[test]
    fn opens_as_the_user_on_macos() {
        assert_eq!(
            open_as_user_argv("https://example.invalid/r", true, 501, None, |_| None),
            Some(
                [
                    "/bin/launchctl",
                    "asuser",
                    "501",
                    "/usr/bin/sudo",
                    "-u",
                    "#501",
                    "/usr/bin/open",
                    "https://example.invalid/r",
                ]
                .map(String::from)
                .to_vec()
            )
        );
    }

    #[test]
    fn opens_as_the_user_on_linux() {
        assert_eq!(
            open_as_user_argv(
                "https://example.invalid/r",
                false,
                1000,
                Some("me"),
                session
            ),
            Some(
                [
                    "runuser",
                    "-u",
                    "me",
                    "--",
                    "env",
                    "WAYLAND_DISPLAY=wayland-0",
                    "XDG_RUNTIME_DIR=/run/user/1000",
                    "xdg-open",
                    "https://example.invalid/r",
                ]
                .map(String::from)
                .to_vec()
            )
        );
    }

    #[test]
    fn never_opens_as_root_or_blindly() {
        let url = "https://example.invalid/r";
        // Root itself, or no user to run as.
        assert_eq!(open_as_user_argv(url, true, 0, None, |_| None), None);
        assert_eq!(
            open_as_user_argv(url, false, 0, Some("root"), session),
            None
        );
        assert_eq!(open_as_user_argv(url, false, 1000, None, session), None);
        assert_eq!(
            open_as_user_argv(url, false, 1000, Some("-x"), session),
            None
        );
        // No display to open on.
        assert_eq!(
            open_as_user_argv(url, false, 1000, Some("me"), |_| None),
            None
        );
        // Not a web link: it could be read as an option.
        assert_eq!(
            open_as_user_argv("-a Terminal", true, 501, None, |_| None),
            None
        );
        assert_eq!(
            open_as_user_argv("file:///etc", false, 1000, Some("me"), session),
            None
        );
    }

    const FIXTURE: &str = include_str!("../tests/data/release-latest.json");

    fn without_zip() -> String {
        let mut v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        v["assets"].as_array_mut().unwrap().retain(|a| {
            !a["name"]
                .as_str()
                .unwrap()
                .ends_with("-macos-universal.zip")
        });
        v.to_string()
    }

    #[test]
    fn version_parsing_edge_cases() {
        assert_eq!(parse_version("v1.4.0"), Some(Version(1, 4, 0)));
        assert_eq!(parse_version("1.10.2"), Some(Version(1, 10, 2)));
        for bad in ["v1.4", "1.4.0-rc1", "nightly", "", "v1.4.0.1", "v-1.0.0"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
        assert!(Version(1, 10, 0) > Version(1, 9, 9));
    }

    #[test]
    fn parses_the_saved_release() {
        let r = parse_release(FIXTURE, Platform::MacBundle).unwrap();
        assert_eq!(r.version, "1.3.0");
        assert!(r.page_url.ends_with("/releases/tag/v1.3.0"));
        assert!(r
            .zip_url
            .unwrap()
            .ends_with("cheatu-1.3.0-macos-universal.zip"));
        assert!(r
            .sha_url
            .unwrap()
            .ends_with("cheatu-1.3.0-macos-universal.zip.sha256"));
    }

    #[test]
    fn mac_ignores_a_release_without_its_zip() {
        let json = without_zip();
        assert_eq!(parse_release(&json, Platform::MacBundle), None);
        assert!(parse_release(&json, Platform::Other).is_some());
    }

    #[test]
    fn drafts_and_prereleases_are_ignored() {
        for key in ["draft", "prerelease"] {
            let mut v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
            v[key] = true.into();
            assert_eq!(
                parse_release(&v.to_string(), Platform::Other),
                None,
                "{key}"
            );
        }
    }

    #[test]
    fn check_is_due_once_a_day() {
        assert!(check_due(true, None, 1_000));
        assert!(!check_due(true, Some(1_000), 1_000 + 86_399));
        assert!(check_due(true, Some(1_000), 1_000 + 86_400));
        assert!(!check_due(false, None, 1_000));
        assert!(
            check_due(true, Some(5_000), 1_000),
            "a stored time in the future is clock skew"
        );
    }

    #[test]
    fn notice_only_for_newer() {
        let known = |v: &str| KnownRelease {
            version: v.into(),
            page_url: String::new(),
            zip_url: None,
            sha_url: None,
        };
        let run = Version(1, 3, 0);
        assert_eq!(notice(run, Some(&known("1.4.0"))), Some(Version(1, 4, 0)));
        assert_eq!(notice(run, Some(&known("1.3.0"))), None);
        assert_eq!(notice(run, Some(&known("1.2.0"))), None);
        assert_eq!(notice(run, Some(&known("garbage"))), None);
        assert_eq!(notice(run, None), None);
    }

    #[test]
    fn local_feed_file_is_read() {
        let path = std::env::temp_dir().join(format!("cheatu-feed-{}.json", std::process::id()));
        std::fs::write(&path, FIXTURE).unwrap();
        let r = fetch_from(path.to_str().unwrap(), Platform::Other);
        let _ = std::fs::remove_file(&path);
        assert_eq!(r.unwrap().version, "1.3.0");
        assert_eq!(fetch_from("/nonexistent/feed.json", Platform::Other), None);
    }
}
