//! YouTube Data API v3 models and data structures.
//!
//! Contains structures for representing videos, channels, and API responses.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Represents a YouTube video.
///
/// Contains all relevant information about a video for display and playback.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Video {
    /// YouTube video ID
    pub id: String,
    /// Video title
    pub title: String,
    /// Channel name
    pub channel: String,
    /// Channel ID
    pub channel_id: String,
    /// Video description (truncated)
    pub description: String,
    /// Video duration in seconds
    pub duration: u64,
    /// Video published date
    pub published_at: DateTime<Utc>,
    /// Video thumbnail URL
    pub thumbnail_url: String,
    /// View count
    pub view_count: u64,
    /// YouTube video URL
    pub url: String,
    /// Whether this is a live stream or premiere (YouTube reports "P0D" duration)
    #[serde(default)]
    pub is_live: bool,
}

impl Video {
    /// Create a new Video instance.
    ///
    /// # Arguments
    /// * `id` - YouTube video ID
    /// * `title` - Video title
    /// * `channel` - Channel name
    /// * `channel_id` - Channel ID
    /// * `description` - Video description
    /// * `duration` - Duration in seconds
    /// * `published_at` - Published date
    /// * `thumbnail_url` - Thumbnail URL
    /// * `view_count` - View count
    ///
    /// # Returns
    /// * `Video` - New video instance
    ///
    /// # Details
    /// Automatically generates the YouTube URL from the video ID.
    #[allow(clippy::too_many_arguments)] // Constructor requires all video fields
    pub fn new(
        id: String,
        title: String,
        channel: String,
        channel_id: String,
        description: String,
        duration: u64,
        published_at: DateTime<Utc>,
        thumbnail_url: String,
        view_count: u64,
    ) -> Self {
        let url = format!("https://www.youtube.com/watch?v={}", id);
        Self {
            id,
            title,
            channel,
            channel_id,
            description,
            duration,
            published_at,
            thumbnail_url,
            view_count,
            url,
            is_live: false,
        }
    }

    /// Format duration as HH:MM:SS or MM:SS.
    ///
    /// # Returns
    /// * `String` - Formatted duration string
    ///
    /// # Details
    /// Live streams and premieres (YouTube reports "P0D") show "LIVE"; a
    /// missing or unparsable duration shows "–" instead of "00:00".
    pub fn format_duration(&self) -> String {
        if self.is_live {
            return "LIVE".to_string();
        }
        if self.duration == 0 {
            return "–".to_string();
        }
        let hours = self.duration / 3600;
        let minutes = (self.duration % 3600) / 60;
        let seconds = self.duration % 60;

        if hours > 0 {
            format!("{:02}:{:02}:{:02}", hours, minutes, seconds)
        } else {
            format!("{:02}:{:02}", minutes, seconds)
        }
    }

    /// Format view count with K/M suffixes.
    ///
    /// # Returns
    /// * `String` - Formatted view count ("–" when the count is missing/zero)
    pub fn format_views(&self) -> String {
        if self.view_count == 0 {
            "–".to_string()
        } else if self.view_count >= 1_000_000 {
            format!("{:.1}M", self.view_count as f64 / 1_000_000.0)
        } else if self.view_count >= 1_000 {
            format!("{:.1}K", self.view_count as f64 / 1_000.0)
        } else {
            self.view_count.to_string()
        }
    }

    /// Format published date as a readable string.
    ///
    /// # Returns
    /// * `String` - Formatted date string (e.g., "Mo. 15.01.2024")
    pub fn format_date(&self) -> String {
        self.published_at.format("%a. %d.%m.%Y").to_string()
    }
}

/// YouTube API search/list response wrapper.
#[derive(Debug, Deserialize)]
pub struct ApiResponse<T> {
    /// Response items
    pub items: Vec<T>,
    /// Next page token for pagination
    #[serde(rename = "nextPageToken")]
    pub next_page_token: Option<String>,
}

/// YouTube API video item (from activities.list or search.list).
#[derive(Debug, Deserialize)]
pub struct ApiVideoItem {
    /// Video ID
    pub id: String,
    /// Snippet containing video details
    pub snippet: ApiSnippet,
    /// Content details (duration, etc.)
    #[serde(rename = "contentDetails")]
    pub content_details: Option<ApiContentDetails>,
    /// Statistics (view count, etc.)
    pub statistics: Option<ApiStatistics>,
}

/// Video snippet from API response.
#[derive(Debug, Deserialize)]
pub struct ApiSnippet {
    /// Video title
    pub title: String,
    /// Channel title
    #[serde(rename = "channelTitle")]
    pub channel_title: String,
    /// Channel ID
    #[serde(rename = "channelId")]
    pub channel_id: String,
    /// Video description
    pub description: String,
    /// Published date
    #[serde(rename = "publishedAt")]
    pub published_at: String,
    /// Thumbnails
    pub thumbnails: ApiThumbnails,
}

/// Thumbnail information.
#[derive(Debug, Deserialize)]
pub struct ApiThumbnails {
    /// Default thumbnail
    #[serde(default)]
    pub default: Option<ApiThumbnail>,
    /// Medium thumbnail
    #[serde(default)]
    pub medium: Option<ApiThumbnail>,
    /// High thumbnail
    #[serde(default)]
    pub high: Option<ApiThumbnail>,
}

/// Single thumbnail.
#[derive(Debug, Deserialize)]
pub struct ApiThumbnail {
    /// Thumbnail URL
    pub url: String,
}

/// Content details (duration, etc.).
#[derive(Debug, Deserialize)]
pub struct ApiContentDetails {
    /// Video duration in ISO 8601 format (PT4M13S)
    pub duration: Option<String>,
}

/// Video statistics.
#[derive(Debug, Deserialize)]
pub struct ApiStatistics {
    /// View count
    #[serde(rename = "viewCount")]
    pub view_count: Option<String>,
}

/// Activity item from activities.list (for recommendations).
///
/// Note: in the Activity resource, `contentDetails` is a top-level sibling of
/// `snippet`, not nested inside it.
#[derive(Debug, Deserialize)]
pub struct ApiActivityItem {
    /// Activity ID
    #[allow(dead_code)] // Part of API response structure, may be used for debugging
    pub id: String,
    /// Snippet
    #[allow(dead_code)] // Part of API response structure, may be used for filtering/sorting
    pub snippet: ApiActivitySnippet,
    /// Content details carrying the referenced video, keyed by activity type
    #[serde(rename = "contentDetails")]
    pub content_details: Option<ApiActivityContentDetails>,
}

impl ApiActivityItem {
    /// Extract the video ID referenced by this activity, regardless of activity type.
    ///
    /// # Returns
    /// * `Option<String>` - Video ID if the activity references a video
    pub fn video_id(&self) -> Option<String> {
        let details = self.content_details.as_ref()?;
        if let Some(rec) = &details.recommendation {
            return rec.resource_id.video_id.clone();
        }
        if let Some(upload) = &details.upload {
            return Some(upload.video_id.clone());
        }
        if let Some(item) = &details.playlist_item {
            return item.resource_id.video_id.clone();
        }
        if let Some(like) = &details.like {
            return like.resource_id.video_id.clone();
        }
        if let Some(favorite) = &details.favorite {
            return favorite.resource_id.video_id.clone();
        }
        if let Some(comment) = &details.comment {
            return comment.resource_id.video_id.clone();
        }
        if let Some(social) = &details.social {
            return social.resource_id.video_id.clone();
        }
        None
    }
}

/// Activity snippet.
#[derive(Debug, Deserialize)]
pub struct ApiActivitySnippet {
    /// Published date
    #[serde(rename = "publishedAt")]
    #[allow(dead_code)] // Part of API response structure, may be used for filtering/sorting
    pub published_at: String,
    /// Activity type
    #[serde(rename = "type")]
    #[allow(dead_code)]
    // Part of API response structure, may be used for filtering activity types
    pub activity_type: String,
}

/// Activity content details, keyed by activity type.
#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct ApiActivityContentDetails {
    /// Recommendation details
    pub recommendation: Option<ApiRecommendationDetails>,
    /// Upload details
    pub upload: Option<ApiUploadDetails>,
    /// Playlist item details
    #[serde(rename = "playlistItem")]
    pub playlist_item: Option<ApiResourceIdWrapper>,
    /// Like details
    pub like: Option<ApiResourceIdWrapper>,
    /// Favorite details
    pub favorite: Option<ApiResourceIdWrapper>,
    /// Comment details
    pub comment: Option<ApiResourceIdWrapper>,
    /// Social post details
    pub social: Option<ApiResourceIdWrapper>,
}

/// Recommendation details.
#[derive(Debug, Deserialize)]
pub struct ApiRecommendationDetails {
    /// Resource ID of recommended video
    #[serde(rename = "resourceId")]
    pub resource_id: ApiResourceId,
    /// Reason for recommendation
    #[allow(dead_code)]
    // Part of API response structure, may be used for displaying recommendation reasons
    pub reason: Option<String>,
}

/// Upload activity details.
#[derive(Debug, Deserialize)]
pub struct ApiUploadDetails {
    /// Video ID of the uploaded video
    #[serde(rename = "videoId")]
    pub video_id: String,
}

/// Wrapper for activity types that carry a `resourceId` (playlistItem, like, etc.).
#[derive(Debug, Deserialize)]
pub struct ApiResourceIdWrapper {
    /// Resource ID of the referenced video
    #[serde(rename = "resourceId")]
    pub resource_id: ApiResourceId,
}

/// Resource ID (video ID).
#[derive(Debug, Deserialize)]
pub struct ApiResourceId {
    /// Video ID (absent when the resource is not a video)
    #[serde(rename = "videoId")]
    pub video_id: Option<String>,
}

impl From<ApiVideoItem> for Video {
    /// Convert API video item to Video.
    ///
    /// # Arguments
    /// * `item` - API video item
    ///
    /// # Returns
    /// * `Video` - Converted video
    ///
    /// # Details
    /// Parses duration from ISO 8601 format (PT4M13S) to seconds.
    /// Unparsable or absent durations (e.g. "P0D" for live streams) become 0
    /// and unparsable dates become the Unix epoch, so a malformed field never
    /// drops the whole video from the results.
    fn from(item: ApiVideoItem) -> Self {
        let raw_duration = item.content_details.and_then(|cd| cd.duration);
        // YouTube reports "P0D" specifically for live streams and premieres;
        // a missing/unparsable duration is unknown, not live
        let is_live = raw_duration.as_deref() == Some("P0D");
        let duration = raw_duration
            .and_then(|d| parse_duration(d).ok())
            .unwrap_or(0);

        let view_count = item
            .statistics
            .and_then(|s| s.view_count)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);

        let published_at = DateTime::parse_from_rfc3339(&item.snippet.published_at)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or(DateTime::<Utc>::UNIX_EPOCH);

        let thumbnail_url = item
            .snippet
            .thumbnails
            .high
            .or(item.snippet.thumbnails.medium)
            .or(item.snippet.thumbnails.default)
            .map(|t| t.url)
            .unwrap_or_default();

        let mut video = Video::new(
            item.id,
            item.snippet.title,
            item.snippet.channel_title,
            item.snippet.channel_id,
            item.snippet.description,
            duration,
            published_at,
            thumbnail_url,
            view_count,
        );
        video.is_live = is_live;
        video
    }
}

/// Parse ISO 8601 duration (PT4M13S) to seconds.
///
/// # Arguments
/// * `duration` - ISO 8601 duration string
///
/// # Returns
/// * `Result<u64>` - Duration in seconds or error
///
/// # Details
/// Handles day components (P1DT2H) and "P0D" (live streams/premieres → 0).
fn parse_duration(duration: String) -> anyhow::Result<u64> {
    // Format: PT4M13S (Period Time, 4 Minutes, 13 Seconds), optionally with days (P1DT2H)
    let mut seconds = 0u64;
    let mut current_num = String::new();

    for ch in duration.chars() {
        match ch {
            'P' | 'T' => continue,
            'D' => {
                seconds += current_num.parse::<u64>()? * 86400;
                current_num.clear();
            }
            'H' => {
                seconds += current_num.parse::<u64>()? * 3600;
                current_num.clear();
            }
            'M' => {
                seconds += current_num.parse::<u64>()? * 60;
                current_num.clear();
            }
            'S' => {
                seconds += current_num.parse::<u64>()?;
                current_num.clear();
            }
            c if c.is_ascii_digit() => current_num.push(c),
            _ => return Err(anyhow::anyhow!("Invalid duration format: {}", duration)),
        }
    }

    Ok(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_duration() {
        assert_eq!(parse_duration("PT4M13S".to_string()).unwrap(), 253);
        assert_eq!(parse_duration("PT1H30M".to_string()).unwrap(), 5400);
        assert_eq!(parse_duration("PT30S".to_string()).unwrap(), 30);
        assert_eq!(parse_duration("PT2H15M30S".to_string()).unwrap(), 8130);
        // Live streams/premieres report "P0D"
        assert_eq!(parse_duration("P0D".to_string()).unwrap(), 0);
        // Durations can contain a day component
        assert_eq!(parse_duration("P1DT2H".to_string()).unwrap(), 93600);
        // Invalid formats still error (converted to 0 by the caller)
        assert!(parse_duration("garbage".to_string()).is_err());
    }

    #[test]
    fn test_video_format_duration() {
        let video = Video::new(
            "test".to_string(),
            "Test".to_string(),
            "Channel".to_string(),
            "channel_id".to_string(),
            "Description".to_string(),
            253,
            Utc::now(),
            "thumb".to_string(),
            1000,
        );
        assert_eq!(video.format_duration(), "04:13");

        let video_long = Video::new(
            "test".to_string(),
            "Test".to_string(),
            "Channel".to_string(),
            "channel_id".to_string(),
            "Description".to_string(),
            8130,
            Utc::now(),
            "thumb".to_string(),
            1000,
        );
        assert_eq!(video_long.format_duration(), "02:15:30");

        // Duration 0 without the live flag means unknown, not live
        let video_unknown = Video::new(
            "test".to_string(),
            "Test".to_string(),
            "Channel".to_string(),
            "channel_id".to_string(),
            "Description".to_string(),
            0,
            Utc::now(),
            "thumb".to_string(),
            1000,
        );
        assert_eq!(video_unknown.format_duration(), "–");

        let mut video_live = video_unknown.clone();
        video_live.is_live = true;
        assert_eq!(video_live.format_duration(), "LIVE");
    }

    #[test]
    fn test_video_format_views() {
        let video = Video::new(
            "test".to_string(),
            "Test".to_string(),
            "Channel".to_string(),
            "channel_id".to_string(),
            "Description".to_string(),
            100,
            Utc::now(),
            "thumb".to_string(),
            1500,
        );
        assert_eq!(video.format_views(), "1.5K");

        let video_m = Video::new(
            "test".to_string(),
            "Test".to_string(),
            "Channel".to_string(),
            "channel_id".to_string(),
            "Description".to_string(),
            100,
            Utc::now(),
            "thumb".to_string(),
            2_500_000,
        );
        assert_eq!(video_m.format_views(), "2.5M");
    }
}
