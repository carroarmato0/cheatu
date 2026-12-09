# macOS disk image with the CLI, and an in-app updater: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship cheatu on macOS as a `.dmg` whose app carries the `cheatu` CLI (installable onto the PATH from Settings), and add a once-a-day GitHub release check that shows a notice on macOS and Linux and, on macOS, installs the update in one click.

**Architecture:** Packaging (`build-app.sh`, release job) adds the CLI to the bundle and produces dmg + zip + `.sha256`. The GUI gains three focused modules: `app_bundle` (where the running app lives, the CLI link), `update` (release feed, versions, when to check and what to show) and `update_install` (download, verify, extract, swap). `cheatu-core::privilege` gets one "run this shell command as admin" function shared by elevation and the CLI link. `main.rs` only wires these into the header bar, Settings and the quit path.

**Tech Stack:** Rust (workspace, egui/eframe 0.29), `ureq` 2 with `rustls` (HTTP), `sha2` (checksums), macOS `hdiutil`/`ditto`/`lipo`/`osascript`/`open`, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-09-macos-installer-updater-design.md`

## Global Constraints

- Release assets: `cheatu-<ver>-macos-universal.dmg`, `cheatu-<ver>-macos-universal.zip`, and `<asset>.sha256` for both, in `shasum -a 256` format.
- Bundle: `cheatu.app/Contents/MacOS/cheatu-gui` (bundle executable) and `cheatu.app/Contents/MacOS/cheatu`, both universal (arm64 + x86_64). `cheatu-inject` is not bundled.
- CLI link: `/usr/local/bin/cheatu` → `<app>/Contents/MacOS/cheatu`, made with `mkdir -p /usr/local/bin && ln -sfn …`, through the admin prompt. Never overwrite a `/usr/local/bin/cheatu` that is not a link into this bundle.
- Feed: `https://api.github.com/repos/carroarmato0/cheatu/releases/latest`; `CHEATU_UPDATE_FEED` (URL, or a local file path) overrides it. Only header that identifies the client: `User-Agent: cheatu/<CARGO_PKG_VERSION>`. Timeout 10 s.
- Compare the release tag `vX.Y.Z` with `CARGO_PKG_VERSION`, numerically by `major.minor.patch`.
- Check at most every 24 h, in a background thread, only when `check_updates` (default `true`) is on. Every failure is silent.
- No check, and no setting, in the Flatpak build (detected by `/.flatpak-info` existing). No update checks from the CLI.
- On macOS a release counts only once both its zip and the zip's `.sha256` are attached; otherwise the check counts as not done (no `last_update_check` stored).
- "Later" hides the bar until restart and stores nothing; at start the bar shows whenever `latest_known` is newer than the running version.
- Install only after the user clicks **Update**; only when running from an app bundle whose folder this user can write; otherwise open the release page.
- Restart is disabled while a scan runs or a cheat is frozen, and goes through the normal quit path (unsaved cheats still ask).
- New dependencies must be open source and pure Rust where possible (no OpenSSL).

## Review Focus

1. **Update while running elevated (root):** the new bundle must end up owned by the old bundle's owner, and restart must relaunch as that user, not root. Test pinned in Task 5 (`swap_keeps_owner_when_given`).
2. **A failure midway through the swap:** the old `cheatu.app` must be back in place and the staging folder removed. Test pinned in Task 5 (`swap_rolls_back_when_second_rename_fails`).
3. **A `.sha256` file in an unexpected shape** (uppercase hex, two spaces, `*name`, trailing newline, empty, wrong length): only a well-formed 64-hex digest is accepted. Test pinned in Task 5 (`parse_sha256_variants`).
4. **Odd tags** (`v1.4`, `1.4.0`, `v1.4.0-rc1`, `nightly`): never a false "newer"; unparsable tags are ignored. Test pinned in Task 3 (`version_parsing_edge_cases`).
5. **An old `config.json`** (no update fields), or one with a corrupt `latest_known`: loads with defaults and cheatu starts. Test pinned in Task 4 (`old_config_gets_update_defaults`, `corrupt_latest_known_is_dropped`).

---

### Task 1: CLI in the bundle, disk image and checksums

**Files:**
- Modify: `packaging/macos/build-app.sh`
- Modify: `.github/workflows/release.yml` (the `macos` job)
- Modify: `Makefile` (`macos-release`)

**Interfaces:**
- Produces: `dist/cheatu.app` containing `Contents/MacOS/cheatu`; with `ZIP=1` the zip, with `DMG=1` the dmg, each followed by `<file>.sha256`.

- [ ] **Step 1: Build both binaries.** In the universal branch, build `-p cheatu-gui -p cheatu-cli` per target and `lipo` each of `cheatu-gui` and `cheatu` into `Contents/MacOS/`. In the single-arch branch, `cargo build --release --locked -p cheatu-gui -p cheatu-cli` and `install` both. Sign the bundle after both are in place (existing `codesign --force --sign -` already covers nested binaries in `Contents/MacOS`).
- [ ] **Step 2: Checksums.** After making the zip, write `"$ZIPFILE.sha256"` with `(cd dist && shasum -a 256 "$(basename "$ZIPFILE")") > "$ZIPFILE.sha256"`.
- [ ] **Step 3: Disk image.** With `DMG=1`: stage a temp folder holding a copy of `cheatu.app` (`ditto`) and `ln -s /Applications`, then `hdiutil create -volname cheatu -srcfolder <stage> -format UDZO -ov dist/cheatu-$VERSION-macos-universal.dmg` (`-macos-$(uname -m)` when not universal), plus its `.sha256` as in step 2.
- [ ] **Step 4: Verify locally.**
  Run: `UNIVERSAL=1 ZIP=1 DMG=1 packaging/macos/build-app.sh 1.3.0 && lipo -archs dist/cheatu.app/Contents/MacOS/cheatu && codesign --verify --deep --strict dist/cheatu.app && (cd dist && shasum -a 256 -c *.sha256) && hdiutil verify dist/*.dmg`
  Expected: `x86_64 arm64`, no codesign output, two `OK` lines, `checksum … is VALID`. Then `dist/cheatu.app/Contents/MacOS/cheatu --help` prints the CLI usage.
- [ ] **Step 5: Release job and Makefile.** `macos` job runs with `DMG=1` too and attaches `dist/*-macos-universal.dmg`, `dist/*-macos-universal.zip` and `dist/*-macos-universal.*.sha256`; upload-artifact path `dist/*.dmg` + `dist/*.zip` + `dist/*.sha256`. `make macos-release` passes `DMG=1`. Validate YAML: `ruby -ryaml -e 'YAML.load_file(".github/workflows/release.yml")'`.
- [ ] **Step 6: Commit** — `feat(macos): bundle the CLI, build a disk image and checksums`.

### Task 2: Run a shell command as admin (core, macOS)

**Files:**
- Modify: `crates/cheatu-core/src/sys/macos.rs` (around `relaunch_elevated`, `sh_quote`, `applescript_quote`)
- Modify: `crates/cheatu-core/src/sys/linux.rs`, `crates/cheatu-core/src/sys/mod.rs` (doc list), `crates/cheatu-core/src/privilege.rs`

**Interfaces:**
- Produces: `cheatu_core::privilege::run_as_admin(shell_cmd: &str) -> std::io::Result<()>` — macOS: shows the admin prompt and runs `shell_cmd` with `sh`; `Err(PermissionDenied)` with osascript's message on cancel/failure. Linux: returns `Err(io::ErrorKind::Unsupported)`.
- Produces: `cheatu_core::privilege::sh_quote(s: &str) -> String` (made public; used by Task 3 to build the link command).
- Produces (macOS, crate-private): `fn admin_script(shell_cmd: &str) -> String` returning `do shell script <applescript-quoted cmd> with administrator privileges`.

- [ ] **Step 1: Failing test** in `sys/macos.rs` tests:
```rust
#[test]
fn admin_script_quotes_the_command() {
    assert_eq!(
        admin_script(r#"ln -sfn '/A b/c' "/usr/local/bin/cheatu""#),
        r#"do shell script "ln -sfn '/A b/c' \"/usr/local/bin/cheatu\"" with administrator privileges"#
    );
}
```
- [ ] **Step 2: Run** `cargo test -p cheatu-core admin_script` → FAIL (not defined).
- [ ] **Step 3: Implement** `admin_script` and `sys::run_as_admin` (osascript `-e admin_script(cmd)`, map non-zero exit to `PermissionDenied` with stderr), and rewrite `relaunch_elevated` to build its script with `admin_script` (behaviour unchanged). Add the Linux stub and the `privilege::run_as_admin` / `privilege::sh_quote` wrappers.
- [ ] **Step 4: Run** `cargo test -p cheatu-core && cargo clippy -p cheatu-core --all-targets -- -D warnings` → all pass.
- [ ] **Step 5: Commit** — `refactor(core): one admin-prompt helper for elevation and other commands`.

### Task 3: Where the app lives, and the CLI link (GUI)

**Files:**
- Create: `crates/cheatu-gui/src/app_bundle.rs` (+ `mod app_bundle;` in `main.rs`)
- Modify: `crates/cheatu-gui/src/main.rs` (Settings window, ~line 3552)

**Interfaces:**
- Consumes: `privilege::run_as_admin`, `privilege::sh_quote` (Task 2).
- Produces:
  - `pub fn bundle_of(exe: &Path) -> Option<PathBuf>` — the `X.app` directory when `exe` is `X.app/Contents/MacOS/<file>`, else `None`.
  - `pub fn running_bundle() -> Option<PathBuf>` — `bundle_of(current_exe())`, macOS only (always `None` on Linux).
  - `pub const CLI_LINK: &str = "/usr/local/bin/cheatu";`
  - `#[derive(Debug, PartialEq, Eq)] pub enum CliLink { Missing, Ours, Foreign }`
  - `pub fn cli_link_state(link: &Path, bundle: &Path) -> CliLink` — `Ours` iff `link` is a symlink whose target equals `bundle/Contents/MacOS/cheatu`.
  - `pub fn install_cli(bundle: &Path) -> io::Result<()>` / `pub fn remove_cli() -> io::Result<()>` — the admin commands from the spec; `remove_cli` only when the state is `Ours`.

- [ ] **Step 1: Failing tests** in `app_bundle.rs`:
```rust
#[test]
fn bundle_of_finds_the_app() {
    assert_eq!(bundle_of(Path::new("/Applications/cheatu.app/Contents/MacOS/cheatu-gui")),
               Some(PathBuf::from("/Applications/cheatu.app")));
    assert_eq!(bundle_of(Path::new("/x/target/release/cheatu-gui")), None);
    assert_eq!(bundle_of(Path::new("/x/cheatu.app/Contents/Resources/cheatu-gui")), None);
}
#[test]
fn cli_link_states() {
    // temp dir: fake bundle, then link missing / pointing into bundle /
    // pointing elsewhere / a regular file
    // → Missing, Ours, Foreign, Foreign
}
```
- [ ] **Step 2: Run** `cargo test -p cheatu-gui app_bundle` → FAIL.
- [ ] **Step 3: Implement** the functions above.
- [ ] **Step 4: Settings row** (only when `running_bundle()` is `Some`): "Command-line tool:" with **Install…** (Missing), "installed at /usr/local/bin/cheatu" + **Remove…** (Ours), or "/usr/local/bin/cheatu belongs to another install" (Foreign). Results to `self.status`: "Installed the cheatu command.", "Removed the cheatu command.", "Not installed: <error>." Re-read the state after each action (cheap: one `symlink_metadata`).
- [ ] **Step 5: Run** `cargo test -p cheatu-gui && cargo clippy --workspace --all-targets -- -D warnings` → pass. By hand from `dist/cheatu.app` (Task 1 build): Install, `cheatu --help` in a new terminal, Remove.
- [ ] **Step 6: Commit** — `feat(gui): install the command-line tool from Settings on macOS`.

### Task 4: Settings for the update check

**Files:**
- Modify: `crates/cheatu-gui/src/settings.rs`, `crates/cheatu-gui/src/main.rs` (`fn settings(&self)`, app fields, Settings window)

**Interfaces:**
- Produces:
  - `#[derive(Clone, Debug, PartialEq, Eq)] pub struct KnownRelease { pub version: String, pub page_url: String, pub zip_url: Option<String>, pub sha_url: Option<String> }` (in `settings.rs`; `version` without the `v`).
  - `Settings` gains `pub check_updates: bool` (default `true`), `pub last_update_check: Option<u64>` (Unix seconds), `pub latest_known: Option<KnownRelease>`; drops `Copy`, keeps `Clone`; `Default` sets `check_updates: true`.
  - JSON keys: `check_updates`, `last_update_check`, `latest_known` (object with `version`, `page_url`, `zip_url`, `sha_url`).
- `CheatuApp` keeps these three values in fields of the same names; `fn settings(&self)` copies them in.

- [ ] **Step 1: Failing tests** in `settings.rs`:
```rust
#[test] fn old_config_gets_update_defaults() {
    // with_file(..., r#"{"theme":"dark","advanced":true}"#)
    // → check_updates == true, last_update_check == None, latest_known == None
}
#[test] fn update_settings_round_trip() { /* save_to then load_from equal, incl. latest_known */ }
#[test] fn corrupt_latest_known_is_dropped() {
    // r#"{"latest_known":{"version":7}}"# → latest_known == None, rest default
}
```
- [ ] **Step 2: Run** `cargo test -p cheatu-gui settings` → FAIL.
- [ ] **Step 3: Implement** load/save of the new keys (a `latest_known` without string `version` and `page_url` is dropped); fix callers for the lost `Copy`.
- [ ] **Step 4: Settings window:** checkbox "Check for updates" bound to `self.check_updates`, saved on change like the theme. (Task 6 hides it in the Flatpak build.)
- [ ] **Step 5: Run** `cargo test -p cheatu-gui && cargo clippy -p cheatu-gui --all-targets -- -D warnings` → pass.
- [ ] **Step 6: Commit** — `feat(gui): settings for the update check`.

### Task 5: Release feed, versions and when to show the notice

**Files:**
- Create: `crates/cheatu-gui/src/update.rs` (+ `mod update;`), `crates/cheatu-gui/tests/data/release-latest.json` (a trimmed real `releases/latest` response for v1.3.0 with the dmg, zip and both `.sha256` assets)
- Modify: `crates/cheatu-gui/Cargo.toml` (`ureq = { version = "2", default-features = false, features = ["tls"] }`, which uses rustls)

**Interfaces:**
- Consumes: `settings::KnownRelease` (Task 4).
- Produces:
  - `#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)] pub struct Version(pub u32, pub u32, pub u32);`
  - `pub fn parse_version(s: &str) -> Option<Version>` — accepts `X.Y.Z` with optional leading `v`; anything else (`1.4`, `1.4.0-rc1`, `nightly`) is `None`.
  - `pub fn running_version() -> Version` (from `CARGO_PKG_VERSION`).
  - `#[derive(Copy, Clone, PartialEq, Eq, Debug)] pub enum Platform { MacBundle, Other }`
  - `pub fn parse_release(json: &str, platform: Platform) -> Option<KnownRelease>` — `None` for drafts, prereleases, unparsable tags, and on `MacBundle` when the `-macos-universal.zip` or its `.sha256` asset is missing. Asset URLs from `browser_download_url`, page from `html_url`.
  - `pub fn check_due(enabled: bool, last: Option<u64>, now: u64) -> bool` — `enabled && last.is_none_or(|t| now.saturating_sub(t) >= 86_400)`.
  - `pub fn notice(running: Version, known: Option<&KnownRelease>) -> Option<Version>` — the newer version to announce, if any.
  - `pub fn in_flatpak() -> bool` — `Path::new("/.flatpak-info").exists()`.
  - `pub fn feed_url() -> String` — `CHEATU_UPDATE_FEED` or the GitHub URL.
  - `pub fn fetch_latest(platform: Platform) -> Option<KnownRelease>` — reads `feed_url()` (a local path is read from disk), 10 s timeout, `User-Agent: cheatu/<ver>`; every error → `None`.
  - `pub fn open_url(ctx: &egui::Context, url: &str)` — `ctx.open_url(egui::OpenUrl::new_tab(url))`.

- [ ] **Step 1: Failing tests** in `update.rs`:
```rust
#[test] fn version_parsing_edge_cases() {
    assert_eq!(parse_version("v1.4.0"), Some(Version(1, 4, 0)));
    assert_eq!(parse_version("1.10.2"), Some(Version(1, 10, 2)));
    for bad in ["v1.4", "1.4.0-rc1", "nightly", "", "v1.4.0.1", "v-1.0.0"] {
        assert_eq!(parse_version(bad), None, "{bad}");
    }
    assert!(Version(1, 10, 0) > Version(1, 9, 9));
}
#[test] fn parses_the_saved_release() {
    let json = include_str!("../tests/data/release-latest.json");
    let r = parse_release(json, Platform::MacBundle).unwrap();
    assert_eq!(r.version, "1.3.0");
    assert!(r.zip_url.unwrap().ends_with("cheatu-1.3.0-macos-universal.zip"));
    assert!(r.sha_url.unwrap().ends_with("cheatu-1.3.0-macos-universal.zip.sha256"));
}
#[test] fn mac_ignores_a_release_without_its_zip() {
    // same JSON with the zip asset removed: MacBundle → None; Other → Some
}
#[test] fn drafts_and_prereleases_are_ignored() { /* "draft": true / "prerelease": true → None */ }
#[test] fn check_is_due_once_a_day() {
    assert!(check_due(true, None, 1_000));
    assert!(!check_due(true, Some(1_000), 1_000 + 86_399));
    assert!(check_due(true, Some(1_000), 1_000 + 86_400));
    assert!(!check_due(false, None, 1_000));
}
#[test] fn notice_only_for_newer() {
    // known 1.4.0 vs running 1.3.0 → Some(1.4.0); 1.3.0 vs 1.3.0 → None;
    // 1.2.0 → None; known version "garbage" → None; None → None
}
#[test] fn local_feed_file_is_read() {
    // write the fixture to a temp file, set CHEATU_UPDATE_FEED to its path
    // in this test only, fetch_latest(Platform::Other) → Some(1.3.0)
}
```
- [ ] **Step 2: Run** `cargo test -p cheatu-gui update::` → FAIL.
- [ ] **Step 3: Implement** the functions above (serde_json `Value` parsing, like `settings.rs`).
- [ ] **Step 4: Run** `cargo test -p cheatu-gui && cargo clippy -p cheatu-gui --all-targets -- -D warnings` → pass.
- [ ] **Step 5: Commit** — `feat(gui): read the latest release and decide when to announce it`.

### Task 6: The notice bar and the background check

**Files:**
- Modify: `crates/cheatu-gui/src/main.rs` (app fields, startup, `update()` near the header panel at ~line 2689, repaint condition ~line 3900)

**Interfaces:**
- Consumes: Task 4 settings fields; Task 5 `check_due`, `fetch_latest`, `notice`, `in_flatpak`, `open_url`, `running_version`; Task 3 `running_bundle` (for `Platform`).
- Produces (app fields): `update_check: Option<Receiver<Option<KnownRelease>>>`, `update_later: bool`.

- [ ] **Step 1: Failing tests** in `main.rs` tests:
```rust
#[test] fn found_release_is_saved_and_announced() {
    // app with check_updates on; send Some(KnownRelease{version:"99.0.0",..})
    // through update_check; poll_update_check(now) → latest_known set,
    // last_update_check == Some(now), notice(...) == Some(Version(99,0,0))
}
#[test] fn failed_check_changes_nothing() {
    // send None → last_update_check stays None, latest_known unchanged
}
#[test] fn later_hides_until_restart() {
    // latest_known newer; update_later = true → bar not shown (show_update_bar() == false);
    // settings() still carries latest_known (a fresh app would show it again)
}
```
- [ ] **Step 2: Run** them → FAIL.
- [ ] **Step 3: Implement** `fn start_update_check(&mut self, now: u64)` (skip when `in_flatpak()` or not `check_due`; thread calls `fetch_latest`), `fn poll_update_check(&mut self, now: u64)` (on `Some`: store `latest_known` + `last_update_check`, save settings; on `None`: nothing), `fn show_update_bar(&self) -> bool`. Start the check on the first frame. The bar is a `TopBottomPanel::top("update")` shown after the header; copy: `⬆ cheatu v{new} is available (you have v{running})`, buttons **What's new** (open page), **Update** (Task 8; until then open page), **Later** (`update_later = true`). Not shown in Flatpak, where the Settings checkbox from Task 4 is hidden too.
- [ ] **Step 4: Run** `cargo test -p cheatu-gui && cargo clippy -p cheatu-gui --all-targets -- -D warnings` → pass. By hand: `CHEATU_UPDATE_FEED=<fixture edited to v99.0.0> cargo run -p cheatu-gui` → bar shows; Later hides it; restart shows it again without a new check (delete `last_update_check` handling verified by the file).
- [ ] **Step 5: Commit** — `feat(gui): announce a new release`.

### Task 7: Download, verify and swap (macOS)

**Files:**
- Create: `crates/cheatu-gui/src/update_install.rs` (+ `mod update_install;`)
- Modify: `crates/cheatu-gui/Cargo.toml` (`sha2 = "0.10"`)

**Interfaces:**
- Consumes: `settings::KnownRelease`.
- Produces:
  - `pub fn parse_sha256_file(text: &str) -> Option<String>` — first whitespace-separated token, lowercased, must be 64 hex chars.
  - `pub fn sha256_hex(path: &Path) -> io::Result<String>`.
  - `pub fn staging_dir(bundle: &Path) -> io::Result<PathBuf>` — creates `<bundle parent>/.cheatu-update-<pid>-<nanos>`.
  - `pub fn can_update(bundle: &Path) -> bool` — the bundle's parent is writable by this user (`libc::access(W_OK)`).
  - `pub fn bundle_version(app: &Path) -> io::Result<String>` — `CFBundleShortVersionString` via `plutil -extract CFBundleShortVersionString raw <app>/Contents/Info.plist`.
  - `pub fn swap_in(current: &Path, new: &Path, staging: &Path, owner: Option<(u32, u32)>) -> io::Result<()>` — chown -R `new` to `owner` when `Some`; rename `current` → `staging/old.app`; rename `new` → `current`; on failure of the second rename, rename the old one back and return the error.
  - `pub struct Progress { pub done: AtomicU64, pub total: AtomicU64, pub cancel: AtomicBool }`
  - `pub fn install(release: &KnownRelease, bundle: &Path, progress: &Progress) -> Result<(), String>` — the spec's steps 1–5 (download zip and sha into `staging_dir`, verify, `ditto -x -k`, check `bundle_version == release.version`, `swap_in` with the current bundle's owner when running as root, remove staging). Errors are user-facing sentences; staging is always removed.

- [ ] **Step 1: Failing tests** in `update_install.rs`:
```rust
#[test] fn parse_sha256_variants() {
    let h = "a".repeat(64);
    assert_eq!(parse_sha256_file(&format!("{h}  cheatu.zip\n")), Some(h.clone()));
    assert_eq!(parse_sha256_file(&format!("{} *cheatu.zip", h.to_uppercase())), Some(h.clone()));
    for bad in ["", "abc  x.zip", &format!("{}  x", "g".repeat(64)), &"a".repeat(63)] {
        assert_eq!(parse_sha256_file(bad), None);
    }
}
#[test] fn sha256_of_a_file() { /* "abc" → ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad */ }
#[test] fn swap_replaces_the_bundle() {
    // temp dir with current cheatu.app (marker file "old") and new.app ("new");
    // swap_in → current has "new"; staging/old.app has "old"
}
#[test] fn swap_rolls_back_when_second_rename_fails() {
    // make `new` a path that does not exist → Err, current still has "old"
}
#[test] fn swap_keeps_owner_when_given() {
    // owner = Some((own uid, own gid)) succeeds unprivileged and leaves files owned by us
}
#[test] fn install_cleans_up_on_checksum_mismatch() {
    // local zip + wrong .sha256 served as file:// paths (install accepts local
    // paths for zip_url/sha_url, like the feed) → Err mentioning the checksum,
    // no .cheatu-update-* left, bundle untouched
}
```
- [ ] **Step 2: Run** `cargo test -p cheatu-gui update_install` → FAIL.
- [ ] **Step 3: Implement.** Downloads use `ureq` (10 s connect timeout, no overall timeout), streaming to file while updating `progress` and honouring `cancel`; a URL without `://` is a local path (for tests and `CHEATU_UPDATE_FEED` trials).
- [ ] **Step 4: Run** `cargo test -p cheatu-gui && cargo clippy -p cheatu-gui --all-targets -- -D warnings` → pass.
- [ ] **Step 5: Commit** — `feat(gui): download, verify and swap in an update on macOS`.

### Task 8: Update and Restart in the app

**Files:**
- Modify: `crates/cheatu-gui/src/main.rs` (bar from Task 6, `go_ahead` ~line 2507), `crates/cheatu-gui/src/my_cheats.rs` (`Pending`)

**Interfaces:**
- Consumes: Task 7 `install`, `can_update`, `Progress`; Task 3 `running_bundle`.
- Produces: `Pending::Restart`; app fields `update_job: Option<(Arc<Progress>, Receiver<Result<(), String>>)>`, `updated_to: Option<String>`.

- [ ] **Step 1: Failing tests** in `main.rs` tests:
```rust
#[test] fn restart_is_blocked_while_busy() {
    // restart_blocked() == Some(reason) when scanning, or when any saved entry is frozen; None otherwise
}
#[test] fn restart_with_unsaved_cheats_asks_first() {
    // dirty table, request_restart() → confirm == Some(Confirm::Unsaved(Pending::Restart))
}
```
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement.**
  - **Update** (macOS, `running_bundle()` is `Some` and `can_update`): start `install` on a thread; the bar shows "Downloading v{new}… {MB done}/{MB total}" and **Cancel**. Otherwise open the release page and set status: "cheatu can't update itself here; opened the download page."
  - Done: bar shows "Updated to v{new}." + **Restart now** (disabled with the `restart_blocked()` reason as tooltip). Error: bar shows the error and **Try again** / **Download page**.
  - **Restart now** → `request_restart()`: same dirty check as quitting, with `Pending::Restart`. `go_ahead(Pending::Restart)`: spawn the relaunch, then close like `Pending::Quit`. Relaunch: `open -n <bundle>`; when running as root, as the owner of `$HOME` (`launchctl asuser <uid> sudo -u <user> open -n <bundle>`; builder may pick another way that runs it as that user).
- [ ] **Step 4: Run** `cargo test -p cheatu-gui && cargo clippy --workspace --all-targets -- -D warnings` → pass.
- [ ] **Step 5: By hand on macOS:** install `dist/cheatu.app` (Task 1 build of version 1.3.0) to `/Applications`; build another bundle with version `99.0.0`, zip it, write a feed JSON pointing at local paths; `CHEATU_UPDATE_FEED=<feed> /Applications/cheatu.app/Contents/MacOS/cheatu-gui`: bar → Update → Restart → About shows `99.0.0` bundle; repeat elevated (bundle still owned by you: `stat -f %Su /Applications/cheatu.app`); Restart greyed while a scan runs.
- [ ] **Step 6: Commit** — `feat(gui): install an update and restart on macOS`.

### Task 9: Documentation

**Files:**
- Modify: `README.md`, `docs/macos.md`, `docs/usage.md`, `docs/packaging.md`

- [ ] **Step 1: Write** the spec's §7: README macOS row and paragraph point at the `.dmg` (drag to Applications, first-launch step), the update check and turning it off; `docs/macos.md` Installing (dmg, Gatekeeper step), "Command-line tool" (Settings → Install…, Remove…, the link path), "Updates" (once a day, what's sent, checksum and its limit, setting); `docs/usage.md` the notice and setting, and that the Flatpak build has none; `docs/packaging.md` the new assets and `make macos-release`.
- [ ] **Step 2: Check** every command and path in the new text exists: `grep -n "macos-universal\|Install command-line tool\|Check for updates" README.md docs/*.md` and compare with Task 1/3/4 names.
- [ ] **Step 3: Commit** — `docs: macOS disk image, command-line tool and updates`.

### Task 10: Whole-branch check

- [ ] **Step 1: Run** `cargo fmt --all --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked` → all pass.
- [ ] **Step 2: Run** `UNIVERSAL=1 ZIP=1 DMG=1 packaging/macos/build-app.sh` and open the `.dmg` by hand: window shows cheatu.app and Applications.
- [ ] **Step 3: Trigger** the Release workflow by hand on the branch (`gh workflow run release.yml --ref <branch>`) and confirm the `macos` job uploads dmg, zip and both `.sha256` as artifacts. Ask the user before running it.
