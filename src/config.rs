//! Configuration management for YouTube TUI application.
//!
//! Handles loading and saving configuration from JSONC files.
//! Manages API keys, OAuth credentials, and user preferences.

use anyhow::{Context, Result};
use dirs::config_dir;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Application configuration structure.
///
/// Contains API credentials and user preferences.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// YouTube Data API v3 key
    pub api_key: String,
    /// OAuth2 client ID for personalized recommendations
    pub oauth_client_id: Option<String>,
    /// OAuth2 client secret
    pub oauth_client_secret: Option<String>,
    /// OAuth2 access token (stored after authentication)
    pub oauth_access_token: Option<String>,
    /// OAuth2 refresh token
    pub oauth_refresh_token: Option<String>,
    /// Default filter settings
    pub default_filters: FilterSettings,
    /// Whether to hide watched videos by default
    pub hide_watched: bool,
    /// History file path (relative to config dir or absolute)
    pub history_path: String,
    /// Maximum video height (in pixels) requested from yt-dlp when playing
    pub max_video_height: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_access_token: None,
            oauth_refresh_token: None,
            default_filters: FilterSettings::default(),
            hide_watched: false,
            history_path: "history.json".to_string(),
            max_video_height: 1080,
        }
    }
}

/// Filter settings for video filtering.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSettings {
    /// Filter by channel name (partial match)
    pub channel: Option<String>,
    /// Filter by minimum duration in seconds
    pub min_duration: Option<u64>,
    /// Filter by maximum duration in seconds
    pub max_duration: Option<u64>,
    /// Filter by date (videos after this date)
    pub after_date: Option<String>,
}

impl Config {
    /// Load configuration from file.
    ///
    /// # Arguments
    /// * `path` - Optional path to config file. If None, uses default location.
    ///
    /// # Returns
    /// * `Result<Config>` - Loaded configuration or error
    ///
    /// # Details
    /// Searches for config file in:
    /// 1. Provided path (if given)
    /// 2. `$XDG_CONFIG_HOME/yt-tui/config.jsonc`
    /// 3. `~/.config/yt-tui/config.jsonc`
    ///
    /// If no config file exists, returns default configuration.
    /// The `YT_API_KEY` environment variable, when set, overrides the configured API key.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        Self::load_with_api_key_override(path, std::env::var("YT_API_KEY").ok())
    }

    /// Load configuration with an explicit API-key override.
    ///
    /// # Arguments
    /// * `path` - Optional path to config file. If None, uses default location.
    /// * `api_key_override` - Overrides the file's `api_key` when non-empty
    ///   (production passes `YT_API_KEY`; tests pass a known value or None so
    ///   they don't depend on the ambient environment)
    ///
    /// # Returns
    /// * `Result<Config>` - Loaded configuration or error
    fn load_with_api_key_override(
        path: Option<&Path>,
        api_key_override: Option<String>,
    ) -> Result<Self> {
        let config_path = if let Some(p) = path {
            p.to_path_buf()
        } else {
            Self::default_config_path()?
        };

        let mut config = if config_path.exists() {
            let content = fs::read_to_string(&config_path).with_context(|| {
                format!("Failed to read config file: {}", config_path.display())
            })?;

            // JSON5 is a superset of JSONC: handles // and /* */ comments,
            // trailing commas, and reports line/column on parse errors.
            json5::from_str::<Config>(&content).with_context(|| {
                format!("Failed to parse config file: {}", config_path.display())
            })?
        } else {
            Self::default()
        };

        if let Some(key) = api_key_override
            && !key.is_empty()
        {
            config.api_key = key;
        }

        Ok(config)
    }

    /// Save configuration to file.
    ///
    /// # Arguments
    /// * `path` - Optional path to config file. If None, uses default location.
    ///
    /// # Returns
    /// * `Result<()>` - Success or error
    ///
    /// # Details
    /// Creates config directory if it doesn't exist.
    /// Writes to a temporary file and renames it into place so a crash
    /// mid-write cannot corrupt the existing config.
    #[allow(dead_code)] // Useful for saving config changes from within the app
    pub fn save(&self, path: Option<&Path>) -> Result<()> {
        let config_path = if let Some(p) = path {
            p.to_path_buf()
        } else {
            Self::default_config_path()?
        };

        // Create parent directory if it doesn't exist
        if let Some(parent) = config_path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create config directory: {}", parent.display())
            })?;
        }

        let json = serde_json::to_string_pretty(self).context("Failed to serialize config")?;

        let tmp_path = config_path.with_extension("jsonc.tmp");
        fs::write(&tmp_path, json)
            .with_context(|| format!("Failed to write config file: {}", tmp_path.display()))?;
        fs::rename(&tmp_path, &config_path)
            .with_context(|| format!("Failed to replace config file: {}", config_path.display()))?;

        Ok(())
    }

    /// Get default configuration file path.
    ///
    /// # Returns
    /// * `Result<PathBuf>` - Path to config file or error
    ///
    /// # Details
    /// Returns `$XDG_CONFIG_HOME/yt-tui/config.jsonc` or `~/.config/yt-tui/config.jsonc`.
    pub fn default_config_path() -> Result<PathBuf> {
        let config_dir =
            config_dir().ok_or_else(|| anyhow::anyhow!("Failed to determine config directory"))?;
        Ok(config_dir.join("yt-tui").join("config.jsonc"))
    }

    /// Get history file path.
    ///
    /// # Returns
    /// * `Result<PathBuf>` - Path to history file or error
    ///
    /// # Details
    /// If history_path is absolute, returns it as-is.
    /// Otherwise, returns path relative to config directory.
    pub fn history_file_path(&self) -> Result<PathBuf> {
        let history_path = Path::new(&self.history_path);
        if history_path.is_absolute() {
            Ok(history_path.to_path_buf())
        } else {
            let config_dir = config_dir()
                .ok_or_else(|| anyhow::anyhow!("Failed to determine config directory"))?;
            Ok(config_dir.join("yt-tui").join(&self.history_path))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_config_default() {
        let config = Config::default();
        assert!(config.api_key.is_empty());
        assert!(config.oauth_client_id.is_none());
        assert!(!config.hide_watched);
    }

    #[test]
    fn test_config_save_and_load() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("config.jsonc");

        let config = Config {
            api_key: "test_key".to_string(),
            hide_watched: true,
            ..Config::default()
        };

        config.save(Some(&config_path)).unwrap();
        assert!(config_path.exists());

        // Bypass the ambient environment so the test is deterministic even
        // when YT_API_KEY is set in the shell/CI
        let loaded = Config::load_with_api_key_override(Some(&config_path), None).unwrap();
        assert_eq!(loaded.api_key, "test_key");
        assert!(loaded.hide_watched);
    }

    #[test]
    fn test_config_env_override_wins() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("config.jsonc");

        let config = Config {
            api_key: "file_key".to_string(),
            ..Config::default()
        };
        config.save(Some(&config_path)).unwrap();

        let loaded =
            Config::load_with_api_key_override(Some(&config_path), Some("env_key".to_string()))
                .unwrap();
        assert_eq!(loaded.api_key, "env_key");

        // An empty override is ignored
        let loaded =
            Config::load_with_api_key_override(Some(&config_path), Some(String::new())).unwrap();
        assert_eq!(loaded.api_key, "file_key");
    }

    #[test]
    fn test_config_jsonc_with_comments() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("config.jsonc");

        let jsonc_content = r#"{
            // API key for YouTube Data API v3
            "api_key": "test_key", // trailing comment with "quotes"
            /* block comments are supported too */
            "hide_watched": true,
        }"#;

        fs::write(&config_path, jsonc_content).unwrap();

        let loaded = Config::load_with_api_key_override(Some(&config_path), None).unwrap();
        assert_eq!(loaded.api_key, "test_key");
        assert!(loaded.hide_watched);
    }
}
