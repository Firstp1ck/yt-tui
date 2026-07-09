//! YouTube Data API v3 client implementation.
//!
//! Handles authentication and fetching of recommended videos.

use crate::config::Config;
use crate::youtube::models::{ApiActivityItem, ApiResponse, ApiVideoItem, Video};
use anyhow::{Context, Result};
use reqwest::{Client, StatusCode};
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// OAuth2 credentials needed to refresh an expired access token.
#[derive(Debug, Clone)]
struct OAuthRefresh {
    /// OAuth2 client ID
    client_id: String,
    /// OAuth2 client secret
    client_secret: String,
    /// OAuth2 refresh token
    refresh_token: String,
}

/// Result of fetching the recommended feed.
#[derive(Debug)]
pub struct RecommendedFeed {
    /// Fetched videos (personalized if OAuth worked, trending otherwise)
    pub videos: Vec<Video>,
    /// Warning describing why the personalized fetch fell back to trending
    pub oauth_warning: Option<String>,
}

/// YouTube Data API v3 client.
///
/// Handles API requests for fetching recommended videos.
#[derive(Debug, Clone)]
pub struct YouTubeClient {
    /// HTTP client for API requests
    client: Client,
    /// API key for authentication
    api_key: String,
    /// OAuth2 access token (if available), refreshed in place when expired
    access_token: Arc<RwLock<Option<String>>>,
    /// Credentials for refreshing the access token (if configured)
    oauth_refresh: Option<OAuthRefresh>,
    /// Base URL for YouTube Data API
    base_url: String,
}

impl YouTubeClient {
    /// Create a new YouTube client from configuration.
    ///
    /// # Arguments
    /// * `config` - Application configuration
    ///
    /// # Returns
    /// * `Result<YouTubeClient>` - New client or error
    ///
    /// # Details
    /// Requires at least an API key. OAuth2 tokens are optional but needed
    /// for personalized recommendations.
    pub fn new(config: &Config) -> Result<Self> {
        if config.api_key.is_empty() {
            return Err(anyhow::anyhow!(
                "YouTube API key is required. Please set it in config.jsonc"
            ));
        }

        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("Failed to create HTTP client")?;

        let oauth_refresh = match (
            &config.oauth_client_id,
            &config.oauth_client_secret,
            &config.oauth_refresh_token,
        ) {
            (Some(client_id), Some(client_secret), Some(refresh_token)) => Some(OAuthRefresh {
                client_id: client_id.clone(),
                client_secret: client_secret.clone(),
                refresh_token: refresh_token.clone(),
            }),
            _ => None,
        };

        Ok(Self {
            client,
            api_key: config.api_key.clone(),
            access_token: Arc::new(RwLock::new(config.oauth_access_token.clone())),
            oauth_refresh,
            base_url: "https://www.googleapis.com/youtube/v3".to_string(),
        })
    }

    /// Whether OAuth credentials are available for personalized requests.
    fn has_oauth(&self) -> bool {
        self.access_token
            .read()
            .map(|t| t.is_some())
            .unwrap_or(false)
            || self.oauth_refresh.is_some()
    }

    /// Refresh the OAuth2 access token using the stored refresh token.
    ///
    /// # Returns
    /// * `Result<String>` - New access token or error
    ///
    /// # Details
    /// Google access tokens expire after ~1 hour; this exchanges the refresh
    /// token for a new access token and stores it for subsequent requests.
    async fn refresh_access_token(&self) -> Result<String> {
        let oauth = self
            .oauth_refresh
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No OAuth refresh credentials configured"))?;

        let params = [
            ("client_id", oauth.client_id.as_str()),
            ("client_secret", oauth.client_secret.as_str()),
            ("refresh_token", oauth.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ];

        let response = self
            .client
            .post("https://oauth2.googleapis.com/token")
            .form(&params)
            .send()
            .await
            .context("Failed to request OAuth token refresh")?;

        let status = response.status();
        if !status.is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "OAuth token refresh failed ({}): {}",
                status,
                error_text
            ));
        }

        #[derive(serde::Deserialize)]
        struct TokenResponse {
            access_token: String,
        }

        let token: TokenResponse = response
            .json()
            .await
            .context("Failed to parse OAuth token response")?;

        if let Ok(mut guard) = self.access_token.write() {
            *guard = Some(token.access_token.clone());
        }

        Ok(token.access_token)
    }

    /// Fetch recommended videos from YouTube.
    ///
    /// # Arguments
    /// * `max_results` - Maximum number of videos to fetch (default: 50)
    ///
    /// # Returns
    /// * `Result<RecommendedFeed>` - Videos plus an optional OAuth fallback warning
    ///
    /// # Details
    /// If OAuth2 is available, tries authenticated requests for personalized
    /// recommendations first. On failure — or when the personalized feed comes
    /// back empty — falls back to trending videos and reports why via
    /// `oauth_warning` instead of failing silently.
    pub async fn fetch_recommended_videos(&self, max_results: u32) -> Result<RecommendedFeed> {
        let mut oauth_warning = None;

        if self.has_oauth() {
            match self.fetch_personalized_recommendations(max_results).await {
                Ok(videos) if !videos.is_empty() => {
                    return Ok(RecommendedFeed {
                        videos,
                        oauth_warning: None,
                    });
                }
                Ok(_) => {
                    oauth_warning =
                        Some("OAuth feed returned no videos — showing trending".to_string());
                }
                Err(e) => {
                    oauth_warning = Some(format!("OAuth fetch failed ({}) — showing trending", e));
                }
            }
        }

        let videos = self.fetch_trending_videos(max_results).await?;
        Ok(RecommendedFeed {
            videos,
            oauth_warning,
        })
    }

    /// Fetch personalized recommendations using activities.list.
    ///
    /// # Arguments
    /// * `max_results` - Maximum number of videos to fetch
    ///
    /// # Returns
    /// * `Result<Vec<Video>>` - List of recommended videos or error
    ///
    /// # Details
    /// Requires OAuth2 authentication. Fetches activities from "home" channel.
    /// Refreshes the access token once on a 401 response.
    /// Note: the `home=true` parameter is deprecated by YouTube and may stop
    /// returning results; callers must treat an empty result as fallback-worthy.
    async fn fetch_personalized_recommendations(&self, max_results: u32) -> Result<Vec<Video>> {
        let mut access_token = {
            let guard = self
                .access_token
                .read()
                .map_err(|_| anyhow::anyhow!("Access token lock poisoned"))?;
            guard.clone()
        };

        if access_token.is_none() {
            access_token = Some(self.refresh_access_token().await?);
        }
        let mut access_token = access_token.expect("access token set above");

        let url = format!("{}/activities", self.base_url);
        let mut videos = Vec::new();
        let mut page_token: Option<String> = None;
        let mut refreshed = false;

        loop {
            let mut params = vec![
                ("part", "snippet,contentDetails"),
                ("home", "true"),
                ("maxResults", "50"),
            ];

            if let Some(token) = &page_token {
                params.push(("pageToken", token));
            }

            let response = self
                .client
                .get(&url)
                .bearer_auth(&access_token)
                .query(&params)
                .send()
                .await
                .context("Failed to fetch activities from YouTube API")?;

            let status = response.status();

            // Access token expired: refresh once and retry this page
            if status == StatusCode::UNAUTHORIZED && !refreshed && self.oauth_refresh.is_some() {
                access_token = self.refresh_access_token().await?;
                refreshed = true;
                continue;
            }

            if !status.is_success() {
                let error_text = response.text().await.unwrap_or_default();
                return Err(anyhow::anyhow!(
                    "YouTube API error ({}): {}",
                    status,
                    error_text
                ));
            }

            let api_response: ApiResponse<ApiActivityItem> = response
                .json()
                .await
                .context("Failed to parse activities response")?;

            // Extract video IDs from all video-bearing activity types
            let video_ids: Vec<String> = api_response
                .items
                .iter()
                .filter_map(|activity| activity.video_id())
                .collect();

            if video_ids.is_empty() {
                break;
            }

            // Fetch video details
            let video_details = self.fetch_video_details(&video_ids).await?;
            videos.extend(video_details);

            if videos.len() >= max_results as usize {
                videos.truncate(max_results as usize);
                break;
            }

            page_token = api_response.next_page_token;
            if page_token.is_none() {
                break;
            }
        }

        Ok(videos)
    }

    /// Fetch trending videos using videos.list with chart parameter.
    ///
    /// # Arguments
    /// * `max_results` - Maximum number of videos to fetch
    ///
    /// # Returns
    /// * `Result<Vec<Video>>` - List of trending videos or error
    ///
    /// # Details
    /// Uses public API key. Fetches trending videos from YouTube using the videos.list
    /// endpoint with chart=mostPopular. This directly returns video details, so no
    /// separate fetch_video_details call is needed.
    async fn fetch_trending_videos(&self, max_results: u32) -> Result<Vec<Video>> {
        let url = format!("{}/videos", self.base_url);
        let params = [
            ("part", "snippet,contentDetails,statistics"),
            ("chart", "mostPopular"),
            ("maxResults", &max_results.to_string()),
            ("key", &self.api_key),
        ];

        let response = self
            .client
            .get(&url)
            .query(&params)
            .send()
            .await
            .context("Failed to fetch trending videos from YouTube API")?;

        let status = response.status();
        if !status.is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "YouTube API error ({}): {}",
                status,
                error_text
            ));
        }

        let api_response: ApiResponse<ApiVideoItem> = response
            .json()
            .await
            .context("Failed to parse trending videos response")?;

        Ok(api_response.items.into_iter().map(Video::from).collect())
    }

    /// Fetch detailed information for a list of video IDs.
    ///
    /// # Arguments
    /// * `video_ids` - List of YouTube video IDs
    ///
    /// # Returns
    /// * `Result<Vec<Video>>` - List of video details or error
    ///
    /// # Details
    /// Uses videos.list endpoint to get full video details including duration and statistics.
    async fn fetch_video_details(&self, video_ids: &[String]) -> Result<Vec<Video>> {
        // YouTube API limits to 50 IDs per request
        let chunk_size = 50;
        let mut all_videos = Vec::new();

        for chunk in video_ids.chunks(chunk_size) {
            let ids = chunk.join(",");
            let url = format!("{}/videos", self.base_url);
            let params = [
                ("part", "snippet,contentDetails,statistics"),
                ("id", &ids),
                ("key", &self.api_key),
            ];

            let response = self
                .client
                .get(&url)
                .query(&params)
                .send()
                .await
                .context("Failed to fetch video details from YouTube API")?;

            let status = response.status();
            if !status.is_success() {
                let error_text = response.text().await.unwrap_or_default();
                return Err(anyhow::anyhow!(
                    "YouTube API error ({}): {}",
                    status,
                    error_text
                ));
            }

            let api_response: ApiResponse<ApiVideoItem> = response
                .json()
                .await
                .context("Failed to parse video details response")?;

            all_videos.extend(api_response.items.into_iter().map(Video::from));
        }

        Ok(all_videos)
    }

    /// Search for videos on YouTube platform.
    ///
    /// # Arguments
    /// * `query` - Search query string
    /// * `max_results` - Maximum number of videos to return
    ///
    /// # Returns
    /// * `Result<Vec<Video>>` - List of videos matching the search query
    ///
    /// # Details
    /// Uses the search.list endpoint to search YouTube for videos.
    /// Fetches full video details including duration and statistics.
    pub async fn search_videos(&self, query: &str, max_results: u32) -> Result<Vec<Video>> {
        let url = format!("{}/search", self.base_url);
        let params = [
            ("part", "snippet"),
            ("type", "video"),
            ("q", query),
            ("maxResults", &max_results.to_string()),
            ("key", &self.api_key),
        ];

        let response = self
            .client
            .get(&url)
            .query(&params)
            .send()
            .await
            .context("Failed to search videos from YouTube API")?;

        let status = response.status();
        if !status.is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(anyhow::anyhow!(
                "YouTube API error ({}): {}",
                status,
                error_text
            ));
        }

        #[derive(Debug, serde::Deserialize)]
        struct ApiSearchItem {
            id: ApiSearchItemId,
            #[allow(dead_code)] // Snippet is part of API response but we only need the video ID
            snippet: crate::youtube::models::ApiSnippet,
        }

        #[derive(Debug, serde::Deserialize)]
        struct ApiSearchItemId {
            #[serde(rename = "videoId")]
            video_id: String,
        }

        let api_response: ApiResponse<ApiSearchItem> = response
            .json()
            .await
            .context("Failed to parse search response")?;

        // Extract video IDs
        let video_ids: Vec<String> = api_response
            .items
            .iter()
            .map(|item| item.id.video_id.clone())
            .collect();

        if video_ids.is_empty() {
            return Ok(Vec::new());
        }

        // Fetch full video details
        self.fetch_video_details(&video_ids).await
    }

    /// Fetch video details for history videos.
    ///
    /// # Arguments
    /// * `video_ids` - List of video IDs from history
    ///
    /// # Returns
    /// * `Result<Vec<Video>>` - List of video details
    ///
    /// # Details
    /// Reuses fetch_video_details to get full video information.
    pub async fn fetch_history_videos(&self, video_ids: &[String]) -> Result<Vec<Video>> {
        if video_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.fetch_video_details(video_ids).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn test_client_new_requires_api_key() {
        let config = Config::default();
        assert!(YouTubeClient::new(&config).is_err());
    }

    #[test]
    fn test_client_new_with_api_key() {
        let config = Config {
            api_key: "test_key".to_string(),
            ..Config::default()
        };
        assert!(YouTubeClient::new(&config).is_ok());
    }

    #[test]
    fn test_activity_content_details_is_top_level() {
        // The Activity resource has contentDetails as a sibling of snippet
        let json = r#"{
            "id": "act1",
            "snippet": {"publishedAt": "2024-01-01T00:00:00Z", "type": "recommendation"},
            "contentDetails": {
                "recommendation": {"resourceId": {"kind": "youtube#video", "videoId": "abc123"}}
            }
        }"#;
        let item: ApiActivityItem = serde_json::from_str(json).unwrap();
        assert_eq!(item.video_id(), Some("abc123".to_string()));
    }

    #[test]
    fn test_activity_upload_video_id() {
        let json = r#"{
            "id": "act2",
            "snippet": {"publishedAt": "2024-01-01T00:00:00Z", "type": "upload"},
            "contentDetails": {"upload": {"videoId": "up456"}}
        }"#;
        let item: ApiActivityItem = serde_json::from_str(json).unwrap();
        assert_eq!(item.video_id(), Some("up456".to_string()));
    }

    #[test]
    fn test_activity_favorite_video_id() {
        let json = r#"{
            "id": "act3",
            "snippet": {"publishedAt": "2024-01-01T00:00:00Z", "type": "favorite"},
            "contentDetails": {
                "favorite": {"resourceId": {"kind": "youtube#video", "videoId": "fav789"}}
            }
        }"#;
        let item: ApiActivityItem = serde_json::from_str(json).unwrap();
        assert_eq!(item.video_id(), Some("fav789".to_string()));
    }

    #[test]
    fn test_activity_social_and_comment_video_id() {
        let json = r#"{
            "id": "act4",
            "snippet": {"publishedAt": "2024-01-01T00:00:00Z", "type": "social"},
            "contentDetails": {
                "social": {"resourceId": {"kind": "youtube#video", "videoId": "soc012"}}
            }
        }"#;
        let item: ApiActivityItem = serde_json::from_str(json).unwrap();
        assert_eq!(item.video_id(), Some("soc012".to_string()));

        let json = r#"{
            "id": "act5",
            "snippet": {"publishedAt": "2024-01-01T00:00:00Z", "type": "comment"},
            "contentDetails": {
                "comment": {"resourceId": {"kind": "youtube#video", "videoId": "com345"}}
            }
        }"#;
        let item: ApiActivityItem = serde_json::from_str(json).unwrap();
        assert_eq!(item.video_id(), Some("com345".to_string()));

        // Non-video social posts have no videoId in their resourceId
        let json = r#"{
            "id": "act6",
            "snippet": {"publishedAt": "2024-01-01T00:00:00Z", "type": "social"},
            "contentDetails": {
                "social": {"resourceId": {"kind": "youtube#channel", "channelId": "chan1"}}
            }
        }"#;
        let item: ApiActivityItem = serde_json::from_str(json).unwrap();
        assert_eq!(item.video_id(), None);
    }
}
