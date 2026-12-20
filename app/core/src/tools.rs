//! yt-dlp and ffmpeg: downloaded by the yt-dlp crate on first use into the
//! app's data folder, so friends don't install anything.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context as _;
use yt_dlp::client::deps::{Libraries, LibraryInstaller};
use yt_dlp::utils::find_executable;

use crate::jobs::Emitter;

/// yt-dlp follows YouTube's changes: refresh it when it is older than this.
const MAX_YT_DLP_AGE: Duration = Duration::from_secs(14 * 24 * 3600);

/// `$MUSICDL_TOOLS`, or `<app folder>/bin`.
pub fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MUSICDL_TOOLS") {
        return dir.into();
    }
    crate::library::app_dir().join("bin")
}

pub fn ffmpeg_path() -> PathBuf {
    dir().join(find_executable("ffmpeg"))
}

/// Whether yt-dlp and ffmpeg are both installed (else the next download installs them).
pub fn installed() -> bool {
    ["yt-dlp", "ffmpeg"]
        .iter()
        .all(|name| dir().join(find_executable(name)).is_file())
}

/// Install whichever of yt-dlp and ffmpeg is missing; returns both paths.
pub async fn ensure(out: &Emitter) -> anyhow::Result<Libraries> {
    let dir = dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("création de {}", dir.display()))?;
    let installer = LibraryInstaller::new(dir.clone());

    let yt_dlp = dir.join(find_executable("yt-dlp"));
    if !yt_dlp.exists() {
        out.info("Première utilisation : installation de yt-dlp…");
        installer
            .install_youtube(None)
            .await
            .context("installation de yt-dlp impossible")?;
    } else if is_older_than(&yt_dlp, MAX_YT_DLP_AGE) {
        out.info("Mise à jour de yt-dlp…");
        // a failed update leaves the old binary, which usually still works
        if installer.install_youtube(None).await.is_err() {
            out.info("Mise à jour de yt-dlp impossible, on continue avec l'ancienne version");
        }
    }

    let ffmpeg = ffmpeg_path();
    if !ffmpeg.exists() {
        out.info("Première utilisation : installation de ffmpeg (≈ 80 Mo)…");
        installer
            .install_ffmpeg(None)
            .await
            .context("installation de ffmpeg impossible")?;
    }
    Ok(Libraries::new(yt_dlp, ffmpeg))
}

/// [`ensure`] from a plain thread.
pub fn ensure_blocking(out: &Emitter) -> anyhow::Result<Libraries> {
    runtime()?.block_on(ensure(out))
}

pub fn runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn is_older_than(path: &Path, age: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|d| d > age)
}

/// A command that doesn't flash a console window on Windows.
pub fn command(program: &Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
