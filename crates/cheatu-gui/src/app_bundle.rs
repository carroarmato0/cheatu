//! Where the running app lives, and the `cheatu` command-line link that the
//! macOS app can install into `/usr/local/bin`.

// Off macOS there is no bundle, so only the tests use most of this.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::io;
use std::path::{Path, PathBuf};

use cheatu_core::privilege::{run_as_admin, sh_quote};

pub const CLI_LINK: &str = "/usr/local/bin/cheatu";

/// What `/usr/local/bin/cheatu` is, relative to a given app bundle.
#[derive(Debug, PartialEq, Eq)]
pub enum CliLink {
    Missing,
    Ours,
    Foreign,
}

/// The `X.app` directory when `exe` is `X.app/Contents/MacOS/<file>`.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    if macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension()? == "app"
    {
        Some(app.to_path_buf())
    } else {
        None
    }
}

/// The bundle of the running executable (macOS only).
pub fn running_bundle() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        bundle_of(&std::env::current_exe().ok()?)
    } else {
        None
    }
}

fn cli_target(bundle: &Path) -> PathBuf {
    bundle.join("Contents/MacOS/cheatu")
}

/// `Ours` iff `link` is a symlink to this bundle's CLI binary.
pub fn cli_link_state(link: &Path, bundle: &Path) -> CliLink {
    match std::fs::symlink_metadata(link) {
        Err(_) => CliLink::Missing,
        Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(link) {
            Ok(t) if t == cli_target(bundle) => CliLink::Ours,
            _ => CliLink::Foreign,
        },
        Ok(_) => CliLink::Foreign,
    }
}

/// Link `/usr/local/bin/cheatu` to the bundle's CLI, via the admin prompt.
pub fn install_cli(bundle: &Path) -> io::Result<()> {
    let target = cli_target(bundle);
    run_as_admin(&format!(
        "mkdir -p /usr/local/bin && ln -sfn {} {}",
        sh_quote(&target.to_string_lossy()),
        sh_quote(CLI_LINK)
    ))
}

/// Remove the link, only when it is ours.
pub fn remove_cli(bundle: &Path) -> io::Result<()> {
    if cli_link_state(Path::new(CLI_LINK), bundle) != CliLink::Ours {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the link does not belong to this install",
        ));
    }
    run_as_admin(&format!("rm {}", sh_quote(CLI_LINK)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_of_finds_the_app() {
        assert_eq!(
            bundle_of(Path::new(
                "/Applications/cheatu.app/Contents/MacOS/cheatu-gui"
            )),
            Some(PathBuf::from("/Applications/cheatu.app"))
        );
        assert_eq!(bundle_of(Path::new("/x/target/release/cheatu-gui")), None);
        assert_eq!(
            bundle_of(Path::new("/x/cheatu.app/Contents/Resources/cheatu-gui")),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn cli_link_states() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("cheatu-applink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bundle = dir.join("cheatu.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        let link = dir.join("link");

        assert_eq!(cli_link_state(&link, &bundle), CliLink::Missing);
        symlink(bundle.join("Contents/MacOS/cheatu"), &link).unwrap();
        assert_eq!(cli_link_state(&link, &bundle), CliLink::Ours);
        std::fs::remove_file(&link).unwrap();
        symlink("/somewhere/else/cheatu", &link).unwrap();
        assert_eq!(cli_link_state(&link, &bundle), CliLink::Foreign);
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, b"x").unwrap();
        assert_eq!(cli_link_state(&link, &bundle), CliLink::Foreign);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
