//! Video player integration for MPV.
//!
//! Handles opening YouTube videos in the MPV video player.

use anyhow::{Context, Result};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

/// Open a YouTube video in MPV player.
///
/// # Arguments
/// * `video_url` - YouTube video URL (e.g., https://www.youtube.com/watch?v=VIDEO_ID)
/// * `max_height` - Maximum video height (pixels) requested from yt-dlp
/// * `error_notify` - Channel that receives a message if mpv exits with an error
///
/// # Returns
/// * `Result<()>` - Success or error
///
/// # Details
/// Uses MPV directly with the YouTube URL. MPV has built-in support for YouTube URLs
/// when yt-dlp is installed, and handles the yt-dlp integration automatically.
/// Video/audio outputs are left to mpv's auto-detection (and the user's mpv.conf),
/// which is more reliable than forcing specific --vo/--ao combinations.
/// stdout/stderr are redirected to null so mpv/yt-dlp log lines cannot corrupt
/// the TUI, and the child is reaped in a background thread to avoid zombies.
/// `Ok(())` only means mpv launched; a later failure (yt-dlp/network/format
/// error) is reported asynchronously via `error_notify`.
pub fn open_in_mpv(video_url: &str, max_height: u32, error_notify: Sender<String>) -> Result<()> {
    // Format preference: prefer merged streams (best), then try merging best video+audio
    let format_preference = format!(
        "best[height<=?{h}]/bestvideo[height<=?{h}]+bestaudio/best",
        h = max_height
    );

    let mut child = Command::new("mpv")
        .arg("--player-operation-mode=pseudo-gui")
        .arg(format!("--ytdl-format={}", format_preference))
        .arg("--")
        .arg(video_url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| {
            format!(
                "Failed to open video with mpv. Make sure mpv and yt-dlp are installed. URL: {}",
                video_url
            )
        })?;

    // Reap the child in the background so finished players don't linger as
    // zombies, and report abnormal exits back to the UI.
    let url = video_url.to_string();
    std::thread::spawn(move || {
        if let Ok(status) = child.wait()
            && !status.success()
        {
            let _ = error_notify.send(format!("mpv exited with an error ({}): {}", status, url));
        }
    });

    Ok(())
}

/// Check if MPV is available in the system PATH.
///
/// # Returns
/// * `bool` - True if MPV command is available
///
/// # Details
/// Checks if `mpv --version` succeeds.
#[allow(dead_code)] // Useful for startup validation and error messages
pub fn is_mpv_available() -> bool {
    Command::new("mpv").arg("--version").output().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_mpv_available() {
        // This test just checks that the function doesn't panic
        // Actual result depends on system configuration
        let _ = is_mpv_available();
    }
}
