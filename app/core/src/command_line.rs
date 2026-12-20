//! The `musiiic-cli` command in the terminal, on macOS: the app ships it next
//! to its own binary (`MUSIIIC.app/Contents/MacOS/musiiic-cli`), and the
//! Paramètres screen links it into `~/.local/bin`, which needs no password.
//! (The Windows installer puts the app's folder on the PATH instead.)

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NAME: &str = "musiiic-cli";

/// Where the command stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No musiiic-cli next to the app (a development build, or Windows).
    NotBundled,
    /// The app runs from the disk image or a quarantine copy: a link to it
    /// would break. Move it to Applications first.
    NotInstalledApp,
    /// No link yet, or one to another copy of the app.
    Missing,
    Installed,
    /// Something that isn't a link is already there: left alone.
    Taken,
}

/// The musiiic-cli shipped next to the running binary.
pub fn bundled() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let cli = exe
        .parent()?
        .join(NAME)
        .with_extension(std::env::consts::EXE_EXTENSION);
    cli.is_file().then_some(cli)
}

/// `~/.local/bin`, where the link goes.
pub fn bin_dir() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".local").join("bin"))
}

pub fn state() -> State {
    let (Some(cli), Some(dir)) = (bundled(), bin_dir()) else {
        return State::NotBundled;
    };
    link_state(&cli, &dir.join(NAME))
}

fn link_state(cli: &Path, link: &Path) -> State {
    let path = cli.to_string_lossy();
    if path.starts_with("/Volumes/") || path.contains("/AppTranslocation/") {
        return State::NotInstalledApp;
    }
    match std::fs::read_link(link) {
        Ok(target) if target == cli => State::Installed,
        Ok(_) => State::Missing,
        Err(_) if link.symlink_metadata().is_ok() => State::Taken,
        Err(_) => State::Missing,
    }
}

/// Link `~/.local/bin/musiiic-cli` to the app's copy; returns the link.
pub fn install() -> io::Result<PathBuf> {
    let (Some(cli), Some(dir)) = (bundled(), bin_dir()) else {
        return Err(io::Error::other(
            "musiiic-cli n'est pas fourni avec cette version",
        ));
    };
    let link = dir.join(NAME);
    install_link(&cli, &link)?;
    Ok(link)
}

fn install_link(cli: &Path, link: &Path) -> io::Result<()> {
    match link_state(cli, link) {
        State::Installed => return Ok(()),
        State::NotInstalledApp => {
            return Err(io::Error::other(
                "Déplacez d'abord MUSIIIC dans le dossier Applications, puis relancez-le",
            ));
        }
        State::Taken => {
            return Err(io::Error::other(format!(
                "{} existe déjà et n'est pas un lien : supprimez-le d'abord",
                link.display()
            )));
        }
        State::Missing | State::NotBundled => {}
    }
    if let Some(dir) = link.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // a link to another copy of the app
    if link.symlink_metadata().is_ok() {
        std::fs::remove_file(link)?;
    }
    symlink(cli, link)
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other("seulement sur macOS"))
}

/// Whether `dir` is on the PATH of the user's terminal: an app opened from
/// the Finder doesn't get that PATH, so ask their shell (an interactive login
/// shell reads both ~/.zprofile and ~/.zshrc). `None` if the shell doesn't
/// answer within a few seconds.
pub fn on_terminal_path(dir: &Path) -> Option<bool> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    let mut child = Command::new(shell)
        .args(["-ilc", "printf '\\n__PATH__%s\\n' \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let path = text.rsplit("__PATH__").next()?.lines().next()?;
    Some(path_contains(path, dir))
}

fn path_contains(path: &str, dir: &Path) -> bool {
    std::env::split_paths(path).any(|p| p == dir)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn link_is_made_replaced_or_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let cli = tmp.path().join("MUSIIIC.app/Contents/MacOS/musiiic-cli");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, "").unwrap();
        let link = tmp.path().join("bin/musiiic-cli");

        assert_eq!(link_state(&cli, &link), State::Missing);
        install_link(&cli, &link).unwrap();
        assert_eq!(link_state(&cli, &link), State::Installed);
        assert_eq!(std::fs::read_link(&link).unwrap(), cli);

        // a link to an older copy is replaced
        std::fs::remove_file(&link).unwrap();
        symlink(Path::new("/old/musiiic-cli"), &link).unwrap();
        assert_eq!(link_state(&cli, &link), State::Missing);
        install_link(&cli, &link).unwrap();
        assert_eq!(link_state(&cli, &link), State::Installed);

        // a real file is left alone
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "mine").unwrap();
        assert_eq!(link_state(&cli, &link), State::Taken);
        assert!(install_link(&cli, &link).is_err());
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "mine");
    }

    #[test]
    fn app_on_the_disk_image_is_refused() {
        let cli = Path::new("/Volumes/MUSIIIC/MUSIIIC.app/Contents/MacOS/musiiic-cli");
        let link = Path::new("/nonexistent/musiiic-cli");
        assert_eq!(link_state(cli, link), State::NotInstalledApp);
        let moved = Path::new("/private/var/folders/x/AppTranslocation/y/d/MUSIIIC.app/c");
        assert_eq!(link_state(moved, link), State::NotInstalledApp);
    }

    #[test]
    fn path_lookup() {
        let dir = Path::new("/Users/me/.local/bin");
        assert!(path_contains("/usr/bin:/Users/me/.local/bin:/bin", dir));
        assert!(!path_contains("/usr/bin:/bin", dir));
    }
}
