# macOS

cheatu runs on macOS with the same CLI and GUI as on Linux. It is developed
and tested on Apple Silicon; the Intel build starts, but scanning on an Intel
Mac is untested.

## Installing

Each release has a universal app bundle that runs natively on Apple Silicon
and Intel Macs: `cheatu-<version>-macos-universal.dmg` on the
[releases page](https://github.com/carroarmato0/cheatu/releases/latest).
Open it and drag **cheatu.app** to the Applications shortcut in the window.
(A `.zip` of the same app is attached too.)

The app is ad-hoc signed but not notarized by Apple, so the first launch
after downloading is blocked ("cannot be opened because Apple cannot check it
for malicious software"). Allow it once, either way:

- right-click **cheatu.app**, choose **Open**, then **Open** again (on macOS
  15 and later: try to open it, then **System Settings → Privacy & Security
  → Open Anyway**);
- or remove the download's quarantine flag:
  `xattr -dr com.apple.quarantine /Applications/cheatu.app`.

### Command-line tool

The app also carries the `cheatu` CLI
(`cheatu.app/Contents/MacOS/cheatu`). To use it from a terminal, open
**⚙ Settings → Command-line tool → Install…**. After the administrator
prompt, `/usr/local/bin/cheatu` links to the app's CLI, so `sudo cheatu`
works. **Remove…** deletes that link again. cheatu never overwrites a
`/usr/local/bin/cheatu` that isn't its own link (say, one from another
install); the row then reads "belongs to another install". The link follows
the app, so updates need no reinstall.

## Updates

When the GUI starts, if a day has passed since the last check, cheatu asks
GitHub for the latest release
(`api.github.com/repos/carroarmato0/cheatu/releases/latest`). It also checks
right after you turn the setting back on, if a check is due. The only thing
sent is the request itself with a `cheatu/<version>` User-Agent; there is no
identifier or telemetry. The request times out after 10 seconds, and
failures are silent. If a newer version exists, a bar appears at the top:
*cheatu vX is available* with **What's new**, **Update** and **Later**
(**Later** hides it until the next start).

**Update** downloads the new `.zip` over https, checks it against the
release's `.sha256` file, unpacks it next to the app and swaps it in. The bar
then says *Updated to vX* and **Restart now** reopens cheatu. Restart waits
while a search is running or a cheat is frozen (hover the button for the
reason), and asks about unsaved cheats. Quitting is blocked while the
download or swap is running. If cheatu runs elevated, the new app is opened
as your user, never as root.

The update only works when your account can write to the app and its folder
(normally `/Applications` for an admin user). Otherwise **Update** opens the
download page instead.

The checksum catches a corrupt or tampered download in transit. It does not
prove who built the release: the app is not signed with a paid developer
identity, and the checksum comes from the same release. An update installed
this way normally opens without the Gatekeeper prompt, since cheatu downloaded it
itself.

To turn the check off, untick **⚙ Settings → Check for updates**
(`check_updates` in `config.json`). That also hides the bar, unless an update
is already downloading or installed.

## Building

```sh
brew install rustup
rustup default stable
export PATH="$(brew --prefix rustup)/bin:$PATH"   # Homebrew's rustup is keg-only

cargo build --release
# binaries: target/release/{cheatu, cheatu-gui, cheatu-inject}
```

For the GUI, build an app bundle instead of running the bare binary:

```sh
make macos-app        # → dist/cheatu.app (ad-hoc signed)
open dist/cheatu.app  # or drag it to /Applications
```

`make macos-release` builds the universal bundle the releases ship (Apple
Silicon and Intel, joined with `lipo`) plus its `.zip` and `.dmg`.

The bundle carries the cheatu icon, so the Dock shows it for the elevated
instance too; a bare `cheatu-gui` running as root gets the generic "exec" icon.

## Privileges

macOS only hands out another process's memory (its Mach *task port*) to
**root**. cheatu can always inspect itself, but to scan a game:

- **GUI:** when an attach is refused, the main area says *This game needs
  admin rights.* Press **Ask for them**. macOS shows its administrator
  password prompt, and an elevated cheatu replaces the current window and
  re-attaches to the target.
- **CLI:** start it as `sudo cheatu`. Typing `sudo` in the REPL explains this
  instead of relaunching, because the elevated copy would be detached from
  your terminal.

The GUI keeps its settings in `~/Library/Application Support/cheatu/`.

Opening and saving cheat tables (and pointer-scan results) uses the native
macOS open and save panels. macOS privacy protection keeps an elevated
cheatu out of Downloads, Documents and Desktop ("Operation not permitted"),
but a file you pick in the native panel is allowed, so you can save and open
anywhere in your home folder, with or without admin rights.

## Hardened runtime and SIP

Even root is refused for processes protected by the **hardened runtime** or
**System Integrity Protection**. Most notarized apps (including many Steam and
App Store games) enable the hardened runtime. When that happens cheatu says
so instead of reporting a plain permission error. Your options:

- Re-sign your copy of the game ad-hoc, without the hardened runtime:
  `codesign --force --deep --sign - /path/to/Game.app`. This only affects
  your local copy; the game's launcher may restore or re-verify it on update.
- Disable SIP (Recovery → `csrutil disable`). This weakens the whole system's
  security; only do it on a machine you're comfortable with that trade-off.

Games running through **Wine, CrossOver or Whisky** are ordinary unsigned
processes and can usually be scanned directly. cheatu marks them `[proton]` in
the process list, just like Proton games on Linux.

## Differences from Linux

| | Linux | macOS |
|---|---|---|
| Memory access | `/proc/<pid>/mem` | `task_for_pid` + Mach VM calls |
| Who may scan | root or `CAP_SYS_PTRACE` | root, and the target must not be hardened |
| Elevation | `pkexec` (polkit) | administrator prompt (GUI) / `sudo` (CLI) |
| `[heap]` / `[stack]` labels | from `/proc/<pid>/maps` | derived from malloc / stack VM tags |
| Settings | `~/.config/cheatu/` | `~/Library/Application Support/cheatu/` |
| Open / save tables | cheatu's own file dialog | the native macOS panels |
