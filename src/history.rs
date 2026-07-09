//! History tracking for watched YouTube videos.
//!
//! Persists watched video IDs to a JSON file and provides query functionality.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// Parse an RFC 3339 timestamp, falling back to the Unix epoch on failure.
///
/// # Arguments
/// * `timestamp` - RFC 3339 timestamp string
///
/// # Returns
/// * `DateTime<Utc>` - Parsed timestamp or Unix epoch
pub fn parse_timestamp_or_epoch(timestamp: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(timestamp)
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
}

/// Sort videos by watch timestamp (newest first) using a video-ID → timestamp map.
///
/// # Arguments
/// * `videos` - Videos to sort in place
/// * `timestamps` - Map of video ID to RFC 3339 watch timestamp
pub fn sort_videos_by_watch_time(
    videos: &mut [crate::youtube::Video],
    timestamps: &std::collections::HashMap<String, String>,
) {
    videos.sort_by_key(|v| {
        std::cmp::Reverse(
            timestamps
                .get(&v.id)
                .map(|t| parse_timestamp_or_epoch(t))
                .unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
        )
    });
}

/// History of watched videos.
///
/// Maintains a set of watched video IDs with timestamps.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct History {
    /// Set of watched video IDs
    #[serde(default)]
    watched_videos: HashSet<String>,
    /// Map of video ID to watch timestamp (for future use)
    #[serde(default)]
    watch_timestamps: std::collections::HashMap<String, String>,
}

impl History {
    /// Load history from file.
    ///
    /// # Arguments
    /// * `path` - Path to history JSON file
    ///
    /// # Returns
    /// * `Result<History>` - Loaded history or error
    ///
    /// # Details
    /// If the file doesn't exist, returns an empty history.
    /// If the file is corrupt, it is backed up (`.corrupt` suffix) and an empty
    /// history is returned instead of refusing to start.
    /// Legacy entries present in `watched_videos` but missing a timestamp are
    /// migrated with an epoch timestamp so they appear in the History tab.
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(path)
            .with_context(|| format!("Failed to read history file: {}", path.display()))?;

        let mut history: History = match serde_json::from_str(&content) {
            Ok(history) => history,
            Err(e) => {
                let backup = path.with_extension("json.corrupt");
                let _ = fs::rename(path, &backup);
                eprintln!(
                    "Warning: history file is corrupt ({}). Backed it up to {} and starting with empty history.",
                    e,
                    backup.display()
                );
                return Ok(Self::default());
            }
        };

        history.migrate();
        Ok(history)
    }

    /// Reconcile `watched_videos` and `watch_timestamps` after loading.
    ///
    /// # Details
    /// IDs missing a timestamp get an epoch timestamp; IDs with a timestamp
    /// are added to the watched set. Keeps both views consistent for older or
    /// hand-edited history files.
    fn migrate(&mut self) {
        let epoch = DateTime::<Utc>::UNIX_EPOCH.to_rfc3339();
        for id in &self.watched_videos {
            self.watch_timestamps
                .entry(id.clone())
                .or_insert_with(|| epoch.clone());
        }
        for id in self.watch_timestamps.keys() {
            self.watched_videos.insert(id.clone());
        }
    }

    /// Save history to file.
    ///
    /// # Arguments
    /// * `path` - Path to history JSON file
    ///
    /// # Returns
    /// * `Result<()>` - Success or error
    ///
    /// # Details
    /// Creates parent directory if it doesn't exist.
    /// Writes to a temporary file and renames it into place so a crash
    /// mid-write cannot corrupt the existing history.
    pub fn save(&self, path: &Path) -> Result<()> {
        // Create parent directory if it doesn't exist
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create history directory: {}", parent.display())
            })?;
        }

        let json = serde_json::to_string_pretty(self).context("Failed to serialize history")?;

        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json)
            .with_context(|| format!("Failed to write history file: {}", tmp_path.display()))?;
        fs::rename(&tmp_path, path)
            .with_context(|| format!("Failed to replace history file: {}", path.display()))?;

        Ok(())
    }

    /// Mark a video as watched.
    ///
    /// # Arguments
    /// * `video_id` - YouTube video ID
    ///
    /// # Details
    /// Adds the video ID to the watched set and records the current timestamp.
    pub fn mark_watched(&mut self, video_id: &str) {
        self.watched_videos.insert(video_id.to_string());
        self.watch_timestamps
            .insert(video_id.to_string(), chrono::Utc::now().to_rfc3339());
    }

    /// Check if a video is watched.
    ///
    /// # Arguments
    /// * `video_id` - YouTube video ID
    ///
    /// # Returns
    /// * `bool` - True if video is watched
    pub fn is_watched(&self, video_id: &str) -> bool {
        self.watched_videos.contains(video_id)
    }

    /// Get count of watched videos.
    ///
    /// # Returns
    /// * `usize` - Number of watched videos
    #[allow(dead_code)] // Useful for displaying statistics in UI
    pub fn watched_count(&self) -> usize {
        self.watched_videos.len()
    }

    /// Clear all history.
    ///
    /// # Details
    /// Removes all watched video entries.
    #[allow(dead_code)] // Useful for future "clear history" feature
    pub fn clear(&mut self) {
        self.watched_videos.clear();
        self.watch_timestamps.clear();
    }

    /// Remove a video from history.
    ///
    /// # Arguments
    /// * `video_id` - YouTube video ID to remove
    #[allow(dead_code)] // Useful for "unwatch" feature
    pub fn remove(&mut self, video_id: &str) {
        self.watched_videos.remove(video_id);
        self.watch_timestamps.remove(video_id);
    }

    /// Get watched videos sorted by timestamp (newest first).
    ///
    /// # Returns
    /// * `Vec<(String, String)>` - Vector of (video_id, timestamp) tuples sorted by timestamp
    ///
    /// # Details
    /// Returns all watched video IDs with their timestamps, sorted by watch time (newest first).
    pub fn get_watched_videos_sorted(&self) -> Vec<(String, String)> {
        let mut videos: Vec<(String, String)> = self
            .watch_timestamps
            .iter()
            .map(|(id, timestamp)| (id.clone(), timestamp.clone()))
            .collect();

        // Sort by timestamp (newest first)
        videos.sort_by_key(|(_, timestamp)| std::cmp::Reverse(parse_timestamp_or_epoch(timestamp)));

        videos
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_history_new() {
        let history = History::default();
        assert_eq!(history.watched_count(), 0);
        assert!(!history.is_watched("test_id"));
    }

    #[test]
    fn test_history_mark_watched() {
        let mut history = History::default();
        history.mark_watched("test_id");
        assert!(history.is_watched("test_id"));
        assert_eq!(history.watched_count(), 1);
    }

    #[test]
    fn test_history_save_and_load() {
        let temp_dir = TempDir::new().unwrap();
        let history_path = temp_dir.path().join("history.json");

        let mut history = History::default();
        history.mark_watched("video1");
        history.mark_watched("video2");

        history.save(&history_path).unwrap();
        assert!(history_path.exists());

        let loaded = History::load(&history_path).unwrap();
        assert_eq!(loaded.watched_count(), 2);
        assert!(loaded.is_watched("video1"));
        assert!(loaded.is_watched("video2"));
    }

    #[test]
    fn test_history_corrupt_file_backed_up() {
        let temp_dir = TempDir::new().unwrap();
        let history_path = temp_dir.path().join("history.json");
        fs::write(&history_path, "{ not valid json").unwrap();

        let loaded = History::load(&history_path).unwrap();
        assert_eq!(loaded.watched_count(), 0);
        assert!(temp_dir.path().join("history.json.corrupt").exists());
        assert!(!history_path.exists());
    }

    #[test]
    fn test_history_migrates_legacy_entries() {
        let temp_dir = TempDir::new().unwrap();
        let history_path = temp_dir.path().join("history.json");
        // Legacy file: watched ID without a timestamp
        fs::write(
            &history_path,
            r#"{"watched_videos": ["legacy_id"], "watch_timestamps": {}}"#,
        )
        .unwrap();

        let loaded = History::load(&history_path).unwrap();
        assert!(loaded.is_watched("legacy_id"));
        let sorted = loaded.get_watched_videos_sorted();
        assert_eq!(sorted.len(), 1);
        assert_eq!(sorted[0].0, "legacy_id");
    }

    #[test]
    fn test_history_clear() {
        let mut history = History::default();
        history.mark_watched("video1");
        history.mark_watched("video2");
        assert_eq!(history.watched_count(), 2);

        history.clear();
        assert_eq!(history.watched_count(), 0);
        assert!(!history.is_watched("video1"));
    }

    #[test]
    fn test_history_remove() {
        let mut history = History::default();
        history.mark_watched("video1");
        history.mark_watched("video2");
        assert_eq!(history.watched_count(), 2);

        history.remove("video1");
        assert_eq!(history.watched_count(), 1);
        assert!(!history.is_watched("video1"));
        assert!(history.is_watched("video2"));
    }
}
