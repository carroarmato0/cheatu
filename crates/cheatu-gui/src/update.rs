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

pub fn open_url(ctx: &eframe::egui::Context, url: &str) {
    ctx.open_url(eframe::egui::OpenUrl::new_tab(url));
}

#[cfg(test)]
mod tests {
    use super::*;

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
