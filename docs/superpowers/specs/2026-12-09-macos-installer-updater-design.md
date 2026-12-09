# macOS disk image with the CLI, and an in-app updater

Date: 09/12/2026

## Why

cheatu has one user today (its author), but the people who come across it,
on macOS at least, will mostly use the app, not the terminal. Two gaps:

- The macOS download is a zip holding `cheatu.app` only. The `cheatu` CLI is
  not shipped on macOS at all.
- Nothing tells you a new release is out, and updating means downloading
  and replacing the app by hand.

## Goals

- One familiar macOS download, a `.dmg`: open it, drag cheatu to
  Applications. The CLI travels inside the app.
- A menu action in the app puts the CLI on the `PATH`, for the few who want
  it.
- cheatu tells you when a newer release exists. On macOS one click
  downloads, checks and installs it.

## Non-goals

- Apple Developer ID signing or notarization (needs a paid account). The
  first launch after a download stays blocked by Gatekeeper, as today.
- Homebrew tap, `.pkg` installer, delta updates, Windows.
- Updating Linux installs: apt, dnf, the AUR, Flatpak and Snap own those
  files. Linux only gets the notice.
- Update checks from the CLI.
- Update checks in the Flatpak build: its sandbox has no network access and
  stays that way (decided by the user, to keep a memory-editing tool's
  sandbox closed and leave the way to Flathub open). The Flatpak build
  leaves the check out and hides its setting, detected at run time by
  `/.flatpak-info`; Flatpak delivers its own updates. The Snap uses classic
  confinement and gets the notice like the other Linux packages.

## Anti-goals (failure even if it works)

- Installing anything without the user clicking **Update**.
- Startup waiting on the network, or an error shown because the check
  failed (offline, rate-limited, GitHub down).
- Interrupting a scan, or restarting while a scan runs or cheats are frozen.
- Leaving a half-replaced or root-owned `cheatu.app` behind.
- Touching files a Linux package manager owns.

## Approaches considered

- **A. `.dmg` with the CLI inside the app, plus an in-app "Install
  command-line tool" (picked).** Standard Mac install. Updating replaces one
  thing, `cheatu.app`; the CLI link points inside it, so it follows. The CLI
  is opt-in, matching an audience that mostly won't use it.
- **B. `.pkg` installer** placing the app in /Applications and the CLI in
  `/usr/local/bin`. Every update re-runs an installer with admin rights,
  macOS has no uninstaller for it, and it installs the CLI for everyone.
- **C. Homebrew tap.** Updates for free via `brew upgrade`, but only for
  people at home in a terminal, the opposite of the expected audience.

The user picked A.

## Design

### 1. App bundle and release assets

- `cheatu.app/Contents/MacOS/` holds `cheatu-gui` (the bundle executable,
  as now) and `cheatu` (the CLI), both universal (arm64 + x86_64, joined
  with `lipo`).
- `cheatu-inject` is not bundled: the GUI links it as a library, and its
  standalone use is Linux RPG Maker tooling. *(Claude's call.)*
- `packaging/macos/build-app.sh` builds both binaries. With `DMG=1` it
  also makes `dist/cheatu-<ver>-macos-universal.dmg` with `hdiutil`
  (ships with macOS): a volume named "cheatu" holding `cheatu.app` and a
  link to `/Applications`. No background art or window layout.
- The release attaches, from the macOS job:
  - `cheatu-<ver>-macos-universal.dmg`: what people download;
  - `cheatu-<ver>-macos-universal.zip`: what the updater downloads
    (extracting a zip with `ditto` is simpler and sturdier than mounting a
    disk image from inside the app) *(Claude's call)*;
  - `<asset>.sha256` for both, in `shasum -a 256` format.
- `make macos-release` builds the lot locally.

### 2. Install command-line tool (macOS)

- In **Settings**, a "Command-line tool" row, shown only when cheatu runs
  from inside an app bundle (`current_exe()` under `*.app/Contents/MacOS/`):
  - not installed: **Install…**. Through the admin prompt cheatu already
    uses for elevation, it runs `mkdir -p /usr/local/bin && ln -sfn
    '<app>/Contents/MacOS/cheatu' /usr/local/bin/cheatu`;
  - installed (`/usr/local/bin/cheatu` is a link into this bundle): says so,
    with **Remove…** (admin prompt, `rm` of that link only);
  - something else is at `/usr/local/bin/cheatu` (another install): says
    so and offers nothing, so it is never overwritten.
- The admin-prompt plumbing (`osascript ... with administrator
  privileges`, with the existing `sh_quote`/`applescript_quote`) moves
  behind a small core function that runs one shell command as admin, used
  by both elevation and this.
- The result (done, cancelled, failed with reason) shows in the status bar.

### 3. Checking for updates (macOS and Linux except Flatpak, GUI only)

- On start, in a background thread, if **Check for updates** is on and the
  last check is more than 24 h old: `GET
  https://api.github.com/repos/carroarmato0/cheatu/releases/latest`.
- HTTP client: `ureq` with `rustls` (pure Rust, open source, no OpenSSL to
  depend on across the Linux packages). The request sends only a generic
  `User-Agent: cheatu/<version>`. *(Claude's call.)*
- The latest release's tag (`vX.Y.Z`) is compared with the crate version
  (`CARGO_PKG_VERSION`) as numbers, `major.minor.patch`. A build that is not
  on a tag still carries its crate version, so a `main` build after v1.3.0
  does not nag about v1.3.0.
- Drafts and prereleases are ignored (the `latest` endpoint already skips
  them).
- Release jobs attach their files independently, so `latest` can show a new
  tag before the macOS zip and its `.sha256` are up (or never, if that job
  failed). On macOS a release counts only once both are attached; until
  then the check is treated as not done, so the next start checks again.
  Linux shows the notice as soon as the release exists. *(Claude's call:
  handled in the updater, no release-workflow change.)*
- Any failure (no network, timeout of 10 s, rate limit, bad JSON) is
  silent, apart from a debug line when profiling is on.
- Settings saved in `config.json` (fields defaulted, so older files still
  load):
  - `check_updates: bool`, default `true`; a checkbox in Settings;
  - `last_update_check`: Unix seconds of the last successful check;
  - `latest_known`: the newest version that check found, with the URLs of
    its zip, the zip's `.sha256` and its release page.
- **Later brings the bar back at the next start:** at start the bar shows
  whenever `latest_known` is newer than the running version, even when no
  new check is due that day. **Later** hides it until the app restarts and
  stores nothing.

### 4. The notice

A bar at the top of the main window, under the header, only on the main
screens (never over a dialog, never as a popup):

```
 ⬆ cheatu v1.4.0 is available (you have v1.3.0)   [What's new]  [Update]  [Later]
```

- **What's new** opens the release page in the browser.
- **Update**: see below. On Linux, and on macOS when not running from an
  app bundle, it opens the release page instead.
- While an update downloads, the bar shows progress and a **Cancel**.

### 5. Installing an update (macOS app bundle only)

1. Download the zip and its `.sha256` into a new temporary folder next to
   the app (for `/Applications/cheatu.app`, e.g.
   `/Applications/.cheatu-update-<random>/`), so the final step is a rename
   on one volume.
2. Check the zip's SHA-256 against the `.sha256`. On mismatch: stop, delete
   the folder, report it.
3. Extract with `ditto -x -k`; check the result is a `cheatu.app` whose
   `Info.plist` version equals the advertised one.
4. If cheatu runs as root (elevated), `chown -R` the new bundle to the
   owner of the current one, so a normal launch can update next time.
5. Swap: rename the current `cheatu.app` into the temp folder, rename the
   new one into place. If the second rename fails, rename the old one back.
   Then delete the temp folder.
6. The bar changes to "Updated to v1.4.0. **Restart now**". Restart goes
   through the normal quit path (so unsaved cheats still ask) and relaunches
   with `open -n <app>`. It is disabled, with a tooltip, while a scan runs
   or a cheat is frozen. An elevated instance restarts unelevated; the user
   elevates again as usual.

- If the app's folder is not writable by this user (non-admin account),
  **Update** opens the release page instead, with a status-bar line saying
  why. *(Claude's call: simpler than a second admin-prompt path.)*
- Files written by cheatu itself carry no quarantine flag, so the updated
  app opens without the Gatekeeper prompt.
- Replacing the bundle while it runs is fine on macOS: the running process
  keeps its mapped binary.

### 6. Security

- HTTPS to GitHub, and the SHA-256 check, catch corrupt and tampered
  downloads in transit.
- They do not prove the release came from the author: someone with control
  of the GitHub account could publish a malicious release and matching
  checksums. Acceptable for now (single user, no paid signing); the docs say
  so.
- The updater never runs code from the download before the user restarts.

### 7. Docs

- `README.md`: macOS row and section point at the `.dmg`; mention the
  update check and how to turn it off.
- `docs/macos.md`: installing from the `.dmg`, the first-launch Gatekeeper
  step, **Install command-line tool**, updates (what is downloaded, the
  checksum, the limit above, how to turn the check off).
- `docs/usage.md`: the update notice and setting (both platforms), and
  that the Flatpak build has no update check.
- `docs/packaging.md`: the new release assets and `make macos-release`.

## Testing

- Unit tests: version comparison (including non-numeric and missing
  parts), parsing a saved GitHub `releases/latest` response, picking the
  right assets from it, the SHA-256 check, "show the bar?" from settings and
  running version, deciding the bundle path from an executable path, the
  CLI-link states (missing, ours, foreign), and loading an old
  `config.json` without the new fields.
- The swap (steps 3–5) works on paths given to it, so it is tested on a
  fake `cheatu.app` in a temp folder, including the roll-back.
- `CHEATU_UPDATE_FEED=<url or file>` overrides the GitHub URL, so the full
  flow can be tried by hand against a local fake release before a real one
  exists. *(Claude's call.)*
- By hand on macOS: dmg install, first launch, Install/Remove CLI tool,
  update from a fake feed, update while elevated, restart blocked during a
  scan. On Linux: the notice from a fake feed, and no check or setting in
  the Flatpak build.

## Left to the builder

- Exact wording and layout of the bar and the Settings rows.
- Thread/channel plumbing, following the existing background patterns
  (`maps_pending`, `aob_pending`).
- Whether the download shows a percentage or a spinner.
- How a restart from the elevated (root) instance relaunches the app as the
  user (e.g. `launchctl asuser`, with the owner of HOME, as
  `give_config_to_home_owner` already finds them).
