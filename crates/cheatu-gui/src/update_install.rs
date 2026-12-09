//! Installing an update on macOS: download the release zip and its checksum
//! next to the app, verify, unpack, and swap the new bundle into place.

use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::settings::KnownRelease;

/// Where a running [`install`] is, shared with the UI thread.
#[derive(Default, Debug)]
pub struct Progress {
    /// Bytes of the zip downloaded so far.
    pub done: AtomicU64,
    /// Size of the zip, or 0 while unknown.
    pub total: AtomicU64,
    /// Set by the UI to stop the update before the app is replaced.
    pub cancel: AtomicBool,
}

/// The hash in a `.sha256` file: the first token, lowercased, if it is 64 hex digits.
pub fn parse_sha256_file(text: &str) -> Option<String> {
    let token = text.split_whitespace().next()?;
    (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| token.to_ascii_lowercase())
}

pub fn sha256_hex(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn parent_of(bundle: &Path) -> &Path {
    match bundle.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// A new, empty folder next to `bundle`, so the final swap is a rename on one volume.
pub fn staging_dir(bundle: &Path) -> io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = parent_of(bundle).join(format!(".cheatu-update-{}-{nanos}", std::process::id()));
    fs::create_dir(&dir)?;
    Ok(dir)
}

fn writable(path: &Path) -> bool {
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// Whether this user may replace `bundle`: its folder is writable, and so is
/// the bundle itself (macOS needs that to move a directory to another folder).
pub fn can_update(bundle: &Path) -> bool {
    writable(parent_of(bundle)) && writable(bundle)
}

/// The bundle's `CFBundleShortVersionString`.
pub fn bundle_version(app: &Path) -> io::Result<String> {
    let out = Command::new("plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw"])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "plutil failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `chown -R` without following symlinks.
fn chown_tree(path: &Path, uid: u32, gid: u32) -> io::Result<()> {
    std::os::unix::fs::lchown(path, Some(uid), Some(gid))?;
    if fs::symlink_metadata(path)?.is_dir() {
        for entry in fs::read_dir(path)? {
            chown_tree(&entry?.path(), uid, gid)?;
        }
    }
    Ok(())
}

/// Replaces `current` with `new`, moving the old bundle to `staging/old.app`.
/// With `owner`, `new` is first handed to that uid/gid. If `new` cannot be
/// moved into place, the old bundle is put back.
pub fn swap_in(
    current: &Path,
    new: &Path,
    staging: &Path,
    owner: Option<(u32, u32)>,
) -> io::Result<()> {
    if let Some((uid, gid)) = owner {
        chown_tree(new, uid, gid)?;
    }
    let old = staging.join("old.app");
    fs::rename(current, &old)?;
    if let Err(e) = fs::rename(new, current) {
        return match fs::rename(&old, current) {
            Ok(()) => Err(e),
            Err(back) => Err(io::Error::new(
                e.kind(),
                format!(
                    "{e}; putting the old app back also failed ({back}), it is at {}",
                    old.display()
                ),
            )),
        };
    }
    Ok(())
}

/// The error `install` returns when `Progress::cancel` stopped it.
pub const CANCELLED: &str = "Update cancelled.";

fn cancelled(progress: &Progress) -> bool {
    progress.cancel.load(Ordering::Relaxed)
}

/// Copies `src` to `dest`, counting bytes into `progress` when `count` is set.
fn copy_stream(
    mut src: impl Read,
    dest: &Path,
    progress: &Progress,
    count: bool,
) -> Result<(), String> {
    let fail = |e: io::Error| format!("The download failed ({e}); nothing was changed.");
    let mut out = File::create(dest).map_err(fail)?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if cancelled(progress) {
            return Err(CANCELLED.into());
        }
        let n = match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(fail(e)),
        };
        out.write_all(&buf[..n]).map_err(fail)?;
        if count {
            progress.done.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
    out.sync_all().map_err(fail)
}

/// Fetches `source` (a URL, or a local path when it has no `://`) into `dest`.
fn download(source: &str, dest: &Path, progress: &Progress, count: bool) -> Result<(), String> {
    let fail = |e: String| format!("The download failed ({e}); nothing was changed.");
    if !source.contains("://") {
        let file = File::open(source).map_err(|e| fail(e.to_string()))?;
        if count {
            let len = file.metadata().map(|m| m.len()).unwrap_or(0);
            progress.total.store(len, Ordering::Relaxed);
        }
        return copy_stream(file, dest, progress, count);
    }
    if !source.starts_with("https://") {
        return Err("The download address is not secure (https); nothing was changed.".into());
    }
    // No overall timeout (the zip may be large on a slow line), but a stalled
    // stream must not block cancel forever.
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build();
    let resp = agent
        .get(source)
        .set("User-Agent", concat!("cheatu/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|e| fail(e.to_string()))?;
    if count {
        let len = resp
            .header("Content-Length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        progress.total.store(len, Ordering::Relaxed);
    }
    copy_stream(resp.into_reader(), dest, progress, count)
}

/// Downloads, verifies and swaps in `release` over `bundle`. Every error is a
/// sentence for the user; the staging folder is removed on every path, except
/// when it holds the only copy of the old app after a failed rollback.
pub fn install(release: &KnownRelease, bundle: &Path, progress: &Progress) -> Result<(), String> {
    let (Some(zip_url), Some(sha_url)) = (&release.zip_url, &release.sha_url) else {
        return Err("This release has no macOS download.".into());
    };
    let staging = staging_dir(bundle)
        .map_err(|e| format!("Could not prepare the update next to the app ({e})."))?;
    let result = install_in(release, zip_url, sha_url, bundle, &staging, progress);
    let old = staging.join("old.app");
    if !bundle.exists() && old.exists() {
        tracing::error!(
            "update: the app is missing; keeping the old copy at {}",
            old.display()
        );
    } else if let Err(e) = fs::remove_dir_all(&staging) {
        tracing::warn!("update: could not remove {}: {e}", staging.display());
    }
    result
}

fn install_in(
    release: &KnownRelease,
    zip_url: &str,
    sha_url: &str,
    bundle: &Path,
    staging: &Path,
    progress: &Progress,
) -> Result<(), String> {
    let unchanged = "nothing was changed.";
    progress.done.store(0, Ordering::Relaxed);
    progress.total.store(0, Ordering::Relaxed);
    // `cancel` is not reset: a Cancel clicked before this thread ran counts.

    let sha_file = staging.join("update.zip.sha256");
    download(sha_url, &sha_file, progress, false)?;
    let zip = staging.join("update.zip");
    download(zip_url, &zip, progress, true)?;

    let expected = fs::read_to_string(&sha_file)
        .ok()
        .and_then(|t| parse_sha256_file(&t))
        .ok_or_else(|| format!("The checksum file could not be read; {unchanged}"))?;
    let actual = sha256_hex(&zip)
        .map_err(|e| format!("The download could not be checked ({e}); {unchanged}"))?;
    if actual != expected {
        return Err(format!(
            "The download did not match its checksum; {unchanged}"
        ));
    }
    if cancelled(progress) {
        return Err(CANCELLED.into());
    }

    let unpacked = staging.join("new");
    let ok = Command::new("ditto")
        .args(["-x", "-k"])
        .arg(&zip)
        .arg(&unpacked)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return Err(format!("The download could not be unpacked; {unchanged}"));
    }
    let new = unpacked.join("cheatu.app");
    let is_real_dir = fs::symlink_metadata(&new).is_ok_and(|m| m.is_dir());
    let version = is_real_dir.then(|| bundle_version(&new).ok()).flatten();
    if version.as_deref() != Some(release.version.as_str()) {
        return Err(format!(
            "The download is not cheatu {}; {unchanged}",
            release.version
        ));
    }
    if cancelled(progress) {
        return Err(CANCELLED.into());
    }

    let owner = if cheatu_core::privilege::is_root() {
        let m = fs::metadata(bundle)
            .map_err(|e| format!("Could not read the current app ({e}); {unchanged}"))?;
        Some((m.uid(), m.gid()))
    } else {
        None
    };
    swap_in(bundle, &new, staging, owner).map_err(|e| format!("Could not replace the app ({e})."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;

    use crate::settings::KnownRelease;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cheatu-upd-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_with_marker(path: &Path, marker: &str) {
        fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        fs::write(path.join("Contents/MacOS/marker"), marker).unwrap();
    }

    fn marker(app: &Path) -> String {
        fs::read_to_string(app.join("Contents/MacOS/marker")).unwrap()
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".cheatu-update-"))
            .collect()
    }

    #[test]
    fn parse_sha256_variants() {
        let h = "a".repeat(64);
        assert_eq!(
            parse_sha256_file(&format!("{h}  cheatu.zip\n")),
            Some(h.clone())
        );
        assert_eq!(
            parse_sha256_file(&format!("{} *cheatu.zip", h.to_uppercase())),
            Some(h.clone())
        );
        for bad in [
            "",
            "abc  x.zip",
            &format!("{}  x", "g".repeat(64)),
            &"a".repeat(63),
        ] {
            assert_eq!(parse_sha256_file(bad), None, "{bad}");
        }
    }

    #[test]
    fn sha256_of_a_file() {
        let dir = temp("sha");
        let f = dir.join("abc");
        fs::write(&f, b"abc").unwrap();
        assert_eq!(
            sha256_hex(&f).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn staging_is_next_to_the_bundle() {
        let dir = temp("staging");
        let bundle = dir.join("cheatu.app");
        app_with_marker(&bundle, "old");
        let s = staging_dir(&bundle).unwrap();
        assert!(s.is_dir());
        assert_eq!(s.parent(), Some(dir.as_path()));
        assert_eq!(leftovers(&dir).len(), 1);
        assert!(can_update(&bundle));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn swap_replaces_the_bundle() {
        let dir = temp("swap");
        let current = dir.join("cheatu.app");
        let new = dir.join("new.app");
        let staging = dir.join("staging");
        app_with_marker(&current, "old");
        app_with_marker(&new, "new");
        fs::create_dir(&staging).unwrap();
        swap_in(&current, &new, &staging, None).unwrap();
        assert_eq!(marker(&current), "new");
        assert_eq!(marker(&staging.join("old.app")), "old");
        assert!(!new.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn swap_rolls_back_when_second_rename_fails() {
        let dir = temp("rollback");
        let current = dir.join("cheatu.app");
        let staging = dir.join("staging");
        app_with_marker(&current, "old");
        fs::create_dir(&staging).unwrap();
        assert!(swap_in(&current, &dir.join("missing.app"), &staging, None).is_err());
        assert_eq!(marker(&current), "old");
        assert!(!staging.join("old.app").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn swap_keeps_owner_when_given() {
        use std::os::unix::fs::MetadataExt;
        let dir = temp("owner");
        let current = dir.join("cheatu.app");
        let new = dir.join("new.app");
        let staging = dir.join("staging");
        app_with_marker(&current, "old");
        app_with_marker(&new, "new");
        std::os::unix::fs::symlink("/nonexistent/target", new.join("Contents/link")).unwrap();
        fs::create_dir(&staging).unwrap();
        // SAFETY: getuid/getgid are always safe to call.
        let me = unsafe { (libc::getuid(), libc::getgid()) };
        swap_in(&current, &new, &staging, Some(me)).unwrap();
        let m = fs::metadata(current.join("Contents/MacOS/marker")).unwrap();
        assert_eq!((m.uid(), m.gid()), me);
        assert_eq!(marker(&current), "new");
        fs::remove_dir_all(&dir).unwrap();
    }

    fn local_release(zip: &Path, sha: &Path) -> KnownRelease {
        KnownRelease {
            version: "9.9.9".into(),
            page_url: String::new(),
            zip_url: Some(zip.to_string_lossy().into_owned()),
            sha_url: Some(sha.to_string_lossy().into_owned()),
        }
    }

    #[test]
    fn install_cancelled_changes_nothing() {
        let dir = temp("cancel");
        let apps = dir.join("Applications");
        let bundle = apps.join("cheatu.app");
        app_with_marker(&bundle, "old");
        // The zip is a FIFO, so the test controls when the download sees
        // cancel: after the first chunk, before the rest arrives.
        let zip = dir.join("x.zip");
        let c = std::ffi::CString::new(zip.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: `c` is a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let sha = dir.join("x.zip.sha256");
        fs::write(&sha, format!("{}  x.zip\n", "a".repeat(64))).unwrap();
        let progress = std::sync::Arc::new(Progress::default());
        let writer = {
            let (zip, progress) = (zip.clone(), progress.clone());
            std::thread::spawn(move || {
                use std::io::Write;
                let mut f = fs::OpenOptions::new().write(true).open(&zip).unwrap();
                let _ = f.write_all(&[0u8; 4096]);
                let _ = f.flush();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                while progress.done.load(Ordering::Relaxed) == 0
                    && std::time::Instant::now() < deadline
                {
                    std::thread::yield_now();
                }
                progress.cancel.store(true, Ordering::Relaxed);
                let _ = f.write_all(&[0u8; 4096]);
            })
        };
        let e = install(&local_release(&zip, &sha), &bundle, &progress).unwrap_err();
        // If install never opened the FIFO, this read end lets the writer go.
        {
            use std::os::unix::fs::OpenOptionsExt;
            let _unblock = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&zip);
            writer.join().unwrap();
        }
        assert!(e.contains("cancelled"), "{e}");
        assert!(
            progress.done.load(Ordering::Relaxed) > 0,
            "download never started"
        );
        assert_eq!(marker(&bundle), "old");
        assert!(leftovers(&apps).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A Cancel set before `install` runs is honoured, not cleared.
    #[test]
    fn install_cancelled_before_start_changes_nothing() {
        let dir = temp("cancel-early");
        let apps = dir.join("Applications");
        let bundle = apps.join("cheatu.app");
        app_with_marker(&bundle, "old");
        let zip = dir.join("x.zip");
        fs::write(&zip, b"zip").unwrap();
        let sha = dir.join("x.zip.sha256");
        fs::write(&sha, format!("{}  x.zip\n", "a".repeat(64))).unwrap();
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        let e = install(&local_release(&zip, &sha), &bundle, &progress).unwrap_err();
        assert_eq!(e, CANCELLED);
        assert_eq!(marker(&bundle), "old");
        assert!(leftovers(&apps).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn install_refuses_plain_http() {
        let dir = temp("http");
        let apps = dir.join("Applications");
        let bundle = apps.join("cheatu.app");
        app_with_marker(&bundle, "old");
        let sha = dir.join("x.zip.sha256");
        fs::write(&sha, format!("{}  x.zip\n", "a".repeat(64))).unwrap();
        let mut release = local_release(&dir.join("x.zip"), &sha);
        release.zip_url = Some("http://127.0.0.1:9/x.zip".into());
        let e = install(&release, &bundle, &Progress::default()).unwrap_err();
        assert!(e.contains("https"), "{e}");
        assert_eq!(marker(&bundle), "old");
        assert!(leftovers(&apps).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cannot_update_a_bundle_we_cannot_write() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("readonly");
        let bundle = dir.join("cheatu.app");
        app_with_marker(&bundle, "old");
        assert!(can_update(&bundle));
        fs::set_permissions(&bundle, fs::Permissions::from_mode(0o555)).unwrap();
        let read_only = can_update(&bundle);
        fs::set_permissions(&bundle, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        // root may write anything, so the check only means something unprivileged.
        if !cheatu_core::privilege::is_root() {
            assert!(!read_only);
        }
    }

    #[cfg(target_os = "macos")]
    fn fake_release(dir: &Path, version: &str, good_sha: bool) -> KnownRelease {
        let src = dir.join("src/cheatu.app");
        app_with_marker(&src, "new");
        fs::write(
            src.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>
"#
            ),
        )
        .unwrap();
        let zip = dir.join("cheatu.zip");
        let ok = std::process::Command::new("ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&src)
            .arg(&zip)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let hash = if good_sha {
            sha256_hex(&zip).unwrap()
        } else {
            "0".repeat(64)
        };
        let sha = dir.join("cheatu.zip.sha256");
        fs::write(&sha, format!("{hash}  cheatu.zip\n")).unwrap();
        KnownRelease {
            version: version.into(),
            page_url: String::new(),
            zip_url: Some(zip.to_string_lossy().into_owned()),
            sha_url: Some(sha.to_string_lossy().into_owned()),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn install_cleans_up_on_checksum_mismatch() {
        let dir = temp("mismatch");
        let apps = dir.join("Applications");
        let bundle = apps.join("cheatu.app");
        app_with_marker(&bundle, "old");
        let release = fake_release(&dir, "9.9.9", false);
        let e = install(&release, &bundle, &Progress::default()).unwrap_err();
        assert!(e.contains("checksum"), "{e}");
        assert_eq!(marker(&bundle), "old");
        assert!(leftovers(&apps).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn install_refuses_a_different_version() {
        let dir = temp("wrongver");
        let apps = dir.join("Applications");
        let bundle = apps.join("cheatu.app");
        app_with_marker(&bundle, "old");
        let mut release = fake_release(&dir, "9.9.8", true);
        release.version = "9.9.9".into();
        let e = install(&release, &bundle, &Progress::default()).unwrap_err();
        assert!(e.contains("9.9.9"), "{e}");
        assert_eq!(marker(&bundle), "old");
        assert!(leftovers(&apps).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn install_swaps_in_a_verified_bundle() {
        let dir = temp("success");
        let apps = dir.join("Applications");
        let bundle = apps.join("cheatu.app");
        app_with_marker(&bundle, "old");
        let release = fake_release(&dir, "9.9.9", true);
        let progress = Progress::default();
        install(&release, &bundle, &progress).unwrap();
        assert_eq!(marker(&bundle), "new");
        assert_eq!(bundle_version(&bundle).unwrap(), "9.9.9");
        let total = progress.total.load(Ordering::Relaxed);
        assert!(total > 0);
        assert_eq!(progress.done.load(Ordering::Relaxed), total);
        assert!(leftovers(&apps).is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
