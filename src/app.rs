//! Application state management.
//!
//! Manages video list, selection, search, filters, and UI mode.

use crate::config::{Config, FilterSettings};
use crate::history::History;
use crate::youtube::{RecommendedFeed, Video};
use std::cmp;
use std::time::{Duration, Instant};

/// How long a status message stays visible before the keybinding hints return.
pub const STATUS_TTL: Duration = Duration::from_secs(6);

/// Application state and UI mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiMode {
    /// Normal list view
    List,
    /// Search mode
    Search,
    /// Filters mode
    Filters,
}

/// Sort mode for video list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    /// Sort by upload date (newest first)
    Date,
    /// Sort by view count (highest first)
    Views,
    /// Sort by upload date (oldest first)
    UploadDate,
    /// Sort by creator/channel name (alphabetical)
    Creator,
}

/// Tab mode for different video views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Current view - shows recommendations/trending videos
    CurrentView,
    /// Search tab - search YouTube platform
    Search,
    /// History tab - show watched videos
    History,
}

/// Main application state.
///
/// Manages all application data including videos, selection, search, and filters.
#[derive(Debug)]
pub struct App {
    /// All videos fetched from YouTube
    pub all_videos: Vec<Video>,
    /// Filtered videos (based on search and filters)
    pub filtered_videos: Vec<Video>,
    /// Currently selected video index (in filtered_videos)
    pub selected_index: usize,
    /// Search query string
    pub search_query: String,
    /// Current filter settings
    pub filters: FilterSettings,
    /// Current UI mode
    pub mode: UiMode,
    /// Whether to hide watched videos
    pub hide_watched: bool,
    /// History tracker
    pub history: History,
    /// Status message to display
    pub status_message: Option<String>,
    /// Current sort mode
    pub sort_mode: SortMode,
    /// Active tab
    pub active_tab: Tab,
    /// Videos from platform search
    pub search_results: Vec<Video>,
    /// Videos from watch history
    pub history_videos: Vec<Video>,
    /// Search query for platform search (separate from filter search)
    pub search_query_global: String,
    /// Query used for the most recently started platform search
    pub last_search_query: Option<String>,
    /// Query that produced the current `search_results` (None until a search completes)
    pub search_results_query: Option<String>,
    /// Pending search task handle (for non-blocking search)
    pub search_task: Option<tokio::task::JoinHandle<anyhow::Result<Vec<Video>>>>,
    /// Pending history fetch task handle (for non-blocking history loading)
    pub history_task: Option<tokio::task::JoinHandle<anyhow::Result<Vec<Video>>>>,
    /// Pending recommendations fetch task handle (for non-blocking startup/refresh)
    pub recommend_task: Option<tokio::task::JoinHandle<anyhow::Result<RecommendedFeed>>>,
    /// Whether the History tab needs a refetch (new videos watched this session)
    pub history_dirty: bool,
    /// Bumped every time the watch history changes; used to detect stale fetches
    pub history_generation: u64,
    /// `history_generation` snapshot taken when the current history fetch started
    pub history_fetch_generation: u64,
    /// When the current status message was set (for auto-expiry)
    status_set_at: Option<Instant>,
}

impl App {
    /// Create a new application state.
    ///
    /// # Arguments
    /// * `history` - History tracker instance
    /// * `config` - Application configuration (default filters, hide-watched)
    ///
    /// # Returns
    /// * `App` - New application state
    pub fn new(history: History, config: &Config) -> Self {
        Self {
            all_videos: Vec::new(),
            filtered_videos: Vec::new(),
            selected_index: 0,
            search_query: String::new(),
            filters: config.default_filters.clone(),
            mode: UiMode::List,
            hide_watched: config.hide_watched,
            history,
            status_message: None,
            sort_mode: SortMode::Date,
            active_tab: Tab::CurrentView,
            search_results: Vec::new(),
            history_videos: Vec::new(),
            search_query_global: String::new(),
            last_search_query: None,
            search_results_query: None,
            search_task: None,
            history_task: None,
            recommend_task: None,
            history_dirty: false,
            history_generation: 0,
            history_fetch_generation: 0,
            status_set_at: None,
        }
    }

    /// Set the list of videos and apply current filters.
    ///
    /// # Arguments
    /// * `videos` - List of videos to set
    ///
    /// # Details
    /// Replaces all videos and immediately applies current search and filters.
    pub fn set_videos(&mut self, videos: Vec<Video>) {
        self.all_videos = videos;
        self.apply_filters();
    }

    /// Apply current search query and filters to video list.
    ///
    /// # Details
    /// Filters videos based on:
    /// - Search query (title, channel, description)
    /// - Channel filter
    /// - Duration filters
    /// - Date filter
    /// - Hide watched option
    ///
    /// Only applies when on CurrentView tab.
    pub fn apply_filters(&mut self) {
        // Only apply filters when on CurrentView tab
        if self.active_tab != Tab::CurrentView {
            return;
        }
        let mut filtered: Vec<Video> = self.all_videos.clone();

        // Apply search query
        if !self.search_query.is_empty() {
            let query_lower = self.search_query.to_lowercase();
            filtered.retain(|video| {
                video.title.to_lowercase().contains(&query_lower)
                    || video.channel.to_lowercase().contains(&query_lower)
                    || video.description.to_lowercase().contains(&query_lower)
            });
        }

        // Apply channel filter
        if let Some(ref channel) = self.filters.channel {
            let channel_lower = channel.to_lowercase();
            filtered.retain(|video| video.channel.to_lowercase().contains(&channel_lower));
        }

        // Apply duration filters
        if let Some(min_duration) = self.filters.min_duration {
            filtered.retain(|video| video.duration >= min_duration);
        }
        if let Some(max_duration) = self.filters.max_duration {
            filtered.retain(|video| video.duration <= max_duration);
        }

        // Apply date filter
        if let Some(ref after_date) = self.filters.after_date
            && let Ok(filter_date) = chrono::DateTime::parse_from_rfc3339(after_date)
        {
            let filter_date_utc = filter_date.with_timezone(&chrono::Utc);
            filtered.retain(|video| video.published_at >= filter_date_utc);
        }

        // Apply hide watched filter
        if self.hide_watched {
            filtered.retain(|video| !self.history.is_watched(&video.id));
        }

        // Apply sorting
        self.apply_sorting(&mut filtered);

        self.filtered_videos = filtered;
        self.selected_index = cmp::min(
            self.selected_index,
            self.filtered_videos.len().saturating_sub(1),
        );
    }

    /// Apply current sort mode to video list.
    ///
    /// # Arguments
    /// * `videos` - Mutable reference to video list to sort
    ///
    /// # Details
    /// Sorts videos in-place based on current sort_mode.
    fn apply_sorting(&self, videos: &mut [Video]) {
        match self.sort_mode {
            SortMode::Date => {
                // Sort by upload date (newest first)
                videos.sort_by_key(|v| cmp::Reverse(v.published_at));
            }
            SortMode::Views => {
                // Sort by view count (highest first)
                videos.sort_by_key(|v| cmp::Reverse(v.view_count));
            }
            SortMode::UploadDate => {
                // Sort by upload date (oldest first)
                videos.sort_by_key(|v| v.published_at);
            }
            SortMode::Creator => {
                // Sort by creator/channel name (alphabetical)
                videos.sort_by(|a, b| a.channel.cmp(&b.channel));
            }
        }
    }

    /// Cycle to next sort mode.
    ///
    /// # Details
    /// Cycles through sort modes: Date -> Views -> UploadDate -> Creator -> Date
    /// Reapplies filters after changing sort mode.
    pub fn cycle_sort_mode(&mut self) {
        self.sort_mode = match self.sort_mode {
            SortMode::Date => SortMode::Views,
            SortMode::Views => SortMode::UploadDate,
            SortMode::UploadDate => SortMode::Creator,
            SortMode::Creator => SortMode::Date,
        };
        self.apply_filters();
    }

    /// Get current sort mode as a string.
    ///
    /// # Returns
    /// * `&str` - Sort mode name
    pub fn sort_mode_name(&self) -> &str {
        match self.sort_mode {
            SortMode::Date => "Date (newest)",
            SortMode::Views => "Views (highest)",
            SortMode::UploadDate => "Upload Date (oldest)",
            SortMode::Creator => "Creator (A-Z)",
        }
    }

    /// Move selection up.
    ///
    /// # Details
    /// Decrements selected index, wrapping to bottom if at top.
    /// Works with the current tab's video list.
    pub fn move_up(&mut self) {
        let list = self.get_current_video_list();
        if list.is_empty() {
            return;
        }
        if self.selected_index == 0 {
            self.selected_index = list.len() - 1;
        } else {
            self.selected_index -= 1;
        }
    }

    /// Move selection down.
    ///
    /// # Details
    /// Increments selected index, wrapping to top if at bottom.
    /// Works with the current tab's video list.
    pub fn move_down(&mut self) {
        let list = self.get_current_video_list();
        if list.is_empty() {
            return;
        }
        self.selected_index = (self.selected_index + 1) % list.len();
    }

    /// Move selection up by `steps` items (no wrapping).
    pub fn move_up_by(&mut self, steps: usize) {
        self.selected_index = self.selected_index.saturating_sub(steps.max(1));
    }

    /// Move selection down by `steps` items (no wrapping).
    pub fn move_down_by(&mut self, steps: usize) {
        let len = self.get_current_video_list().len();
        if len == 0 {
            return;
        }
        self.selected_index = cmp::min(self.selected_index + steps.max(1), len - 1);
    }

    /// Move selection to the first item.
    pub fn move_to_top(&mut self) {
        self.selected_index = 0;
    }

    /// Move selection to the last item.
    pub fn move_to_bottom(&mut self) {
        self.selected_index = self.get_current_video_list().len().saturating_sub(1);
    }

    /// Add a character to the search query.
    ///
    /// # Arguments
    /// * `ch` - Character to add
    ///
    /// # Details
    /// Only works in Search mode. Applies filters after adding character.
    pub fn add_search_char(&mut self, ch: char) {
        if self.mode == UiMode::Search {
            self.search_query.push(ch);
            self.apply_filters();
        }
    }

    /// Remove last character from search query.
    ///
    /// # Details
    /// Only works in Search mode. Applies filters after removing character.
    pub fn remove_search_char(&mut self) {
        if self.mode == UiMode::Search {
            self.search_query.pop();
            self.apply_filters();
        }
    }

    /// Clear search query.
    ///
    /// # Details
    /// Clears search and applies filters.
    pub fn clear_search(&mut self) {
        self.search_query.clear();
        self.apply_filters();
    }

    /// Toggle hide watched filter.
    ///
    /// # Details
    /// Toggles the hide_watched flag and reapplies filters.
    pub fn toggle_hide_watched(&mut self) {
        self.hide_watched = !self.hide_watched;
        self.apply_filters();
    }

    /// Set status message.
    ///
    /// # Arguments
    /// * `message` - Status message to display
    pub fn set_status(&mut self, message: String) {
        self.status_message = Some(message);
        self.status_set_at = Some(Instant::now());
    }

    /// Clear status message.
    pub fn clear_status(&mut self) {
        self.status_message = None;
        self.status_set_at = None;
    }

    /// Clear the status message once it has been shown for `STATUS_TTL`.
    ///
    /// # Details
    /// Called from the event loop each tick so the keybinding hints reappear
    /// after transient messages instead of the first status sticking forever.
    pub fn expire_status(&mut self) {
        if let Some(set_at) = self.status_set_at
            && set_at.elapsed() >= STATUS_TTL
        {
            self.clear_status();
        }
    }

    /// Mark selected video as watched.
    ///
    /// # Details
    /// Marks the currently selected video as watched in history.
    /// Works with videos from any tab (CurrentView, Search, History).
    /// If hide_watched is enabled, the video will be removed from the list.
    pub fn mark_selected_watched(&mut self) {
        if let Some(video) = self.selected_video_from_tab() {
            let video_id = video.id.clone();
            self.history.mark_watched(&video_id);
            // The History tab needs a refetch to include this video; the
            // generation bump invalidates any fetch already in flight
            self.history_dirty = true;
            self.history_generation += 1;
            if self.hide_watched && self.active_tab == Tab::CurrentView {
                self.apply_filters();
            }
        }
    }

    /// Switch to a different tab.
    ///
    /// # Arguments
    /// * `tab` - Tab to switch to
    ///
    /// # Details
    /// Switches the active tab and resets selected index. Selecting the
    /// already-active tab is a no-op (keeps the current selection).
    /// Re-applies filters when entering CurrentView so filter/sort changes
    /// made on other tabs take effect.
    pub fn switch_tab(&mut self, tab: Tab) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        self.selected_index = 0;
        if tab == Tab::CurrentView {
            self.apply_filters();
        }
    }

    /// Get the currently active tab.
    ///
    /// # Returns
    /// * `Tab` - Current active tab
    pub fn active_tab(&self) -> Tab {
        self.active_tab
    }

    /// Get the current video list based on active tab.
    ///
    /// # Returns
    /// * `&Vec<Video>` - Reference to the appropriate video list
    ///
    /// # Details
    /// Returns the video list for the currently active tab:
    /// - CurrentView: filtered_videos
    /// - Search: search_results
    /// - History: history_videos
    pub fn get_current_video_list(&self) -> &Vec<Video> {
        match self.active_tab {
            Tab::CurrentView => &self.filtered_videos,
            Tab::Search => &self.search_results,
            Tab::History => &self.history_videos,
        }
    }

    /// Set search results from platform search.
    ///
    /// # Arguments
    /// * `videos` - Videos from search
    ///
    /// # Details
    /// Stores search results together with the query that produced them, so
    /// Enter can distinguish current results from stale ones. Only resets the
    /// selected index when the Search tab is active, so a completing search
    /// doesn't yank the selection on another tab.
    pub fn set_search_results(&mut self, videos: Vec<Video>, query: Option<String>) {
        self.search_results = videos;
        self.search_results_query = query;
        if self.active_tab == Tab::Search {
            self.selected_index = 0;
        }
    }

    /// Set history videos.
    ///
    /// # Arguments
    /// * `videos` - Videos from history
    ///
    /// # Details
    /// Stores history videos. The dirty flag is managed by the caller (it must
    /// only be cleared when the fetch generation is still current). Only
    /// resets the selected index when the History tab is active, so a
    /// completing fetch doesn't yank the selection on another tab.
    pub fn set_history_videos(&mut self, videos: Vec<Video>) {
        self.history_videos = videos;
        if self.active_tab == Tab::History {
            self.selected_index = 0;
        }
    }

    /// Get the currently selected video from the active tab's list.
    ///
    /// # Returns
    /// * `Option<&Video>` - Selected video or None if list is empty
    ///
    /// # Details
    /// Returns the selected video from the appropriate list based on active tab.
    pub fn selected_video_from_tab(&self) -> Option<&Video> {
        let list = self.get_current_video_list();
        list.get(self.selected_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::Video;
    use chrono::Utc;

    fn test_app(history: History, hide_watched: bool) -> App {
        let config = Config {
            hide_watched,
            ..Config::default()
        };
        App::new(history, &config)
    }

    fn create_test_video(id: &str, title: &str, channel: &str) -> Video {
        Video::new(
            id.to_string(),
            title.to_string(),
            channel.to_string(),
            "channel_id".to_string(),
            "Description".to_string(),
            100,
            Utc::now(),
            "thumb".to_string(),
            1000,
        )
    }

    #[test]
    fn test_app_new() {
        let history = History::default();
        let app = test_app(history, false);
        assert_eq!(app.all_videos.len(), 0);
        assert_eq!(app.selected_index, 0);
        assert_eq!(app.mode, UiMode::List);
    }

    #[test]
    fn test_app_set_videos() {
        let history = History::default();
        let mut app = test_app(history, false);
        let videos = vec![
            create_test_video("1", "Video 1", "Channel 1"),
            create_test_video("2", "Video 2", "Channel 2"),
        ];
        app.set_videos(videos);
        assert_eq!(app.all_videos.len(), 2);
        assert_eq!(app.filtered_videos.len(), 2);
    }

    #[test]
    fn test_app_search_filter() {
        let history = History::default();
        let mut app = test_app(history, false);
        let videos = vec![
            create_test_video("1", "Rust Tutorial", "Channel 1"),
            create_test_video("2", "Python Guide", "Channel 2"),
        ];
        app.set_videos(videos);
        app.mode = UiMode::Search;
        app.search_query = "Rust".to_string();
        app.apply_filters();
        assert_eq!(app.filtered_videos.len(), 1);
        assert_eq!(app.filtered_videos[0].title, "Rust Tutorial");
    }

    #[test]
    fn test_app_move_selection() {
        let history = History::default();
        let mut app = test_app(history, false);
        let videos = vec![
            create_test_video("1", "Video 1", "Channel 1"),
            create_test_video("2", "Video 2", "Channel 2"),
            create_test_video("3", "Video 3", "Channel 3"),
        ];
        app.set_videos(videos);
        assert_eq!(app.selected_index, 0);

        app.move_down();
        assert_eq!(app.selected_index, 1);

        app.move_up();
        assert_eq!(app.selected_index, 0);

        app.move_up(); // Should wrap to end
        assert_eq!(app.selected_index, 2);
    }

    #[test]
    fn test_app_hide_watched() {
        let mut history = History::default();
        history.mark_watched("1");
        let mut app = test_app(history, true);
        let videos = vec![
            create_test_video("1", "Video 1", "Channel 1"),
            create_test_video("2", "Video 2", "Channel 2"),
        ];
        app.set_videos(videos);
        assert_eq!(app.filtered_videos.len(), 1);
        assert_eq!(app.filtered_videos[0].id, "2");
    }
}
