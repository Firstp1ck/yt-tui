//! YouTube TUI - Terminal User Interface for browsing YouTube recommendations.
//!
//! Main entry point and event loop for the application.

mod app;
mod config;
mod history;
mod player;
mod ui;
mod youtube;

use app::{App, Tab, UiMode};
use config::Config;
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use history::History;
use player::open_in_mpv;
use ratatui::{Terminal, backend::CrosstermBackend, layout::Rect};
use std::io;
use std::time::Duration;
use youtube::YouTubeClient;

/// Maximum number of history entries fetched for the History tab.
///
/// Caps API quota usage as the watch history grows; only the most recently
/// watched videos are shown.
const HISTORY_FETCH_LIMIT: usize = 100;

/// Keybinding hints shown in the status bar when no status message is active.
const KEY_HINTS: &str = "q quit | / filter | f filters | h hide watched | s sort | r refresh | 1/2/3 or Tab tabs | Enter play | g/G top/bottom";

/// Restore the terminal to its normal state (cooked mode, main screen, no mouse capture).
fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        crossterm::cursor::Show
    );
}

/// RAII guard that restores the terminal when dropped (normal exit or unwind).
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Install a panic hook that restores the terminal before printing the panic.
///
/// Without this, a panic leaves the terminal in raw mode with mouse capture
/// enabled: broken prompt, invisible input, and escape codes on every click.
fn install_panic_hook() {
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        original_hook(info);
    }));
}

/// Main application entry point.
///
/// # Returns
/// * `Result<()>` - Success or error
///
/// # Details
/// Loads configuration, starts the initial fetch in the background,
/// initializes the terminal, and runs the event loop.
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Load configuration
    let config = Config::load(None)?;

    if config.api_key.is_empty() {
        eprintln!("Error: YouTube API key is required.");
        eprintln!(
            "Please create a config file at: {}",
            Config::default_config_path()?.display()
        );
        eprintln!("See config.jsonc.example for template.");
        eprintln!("Alternatively, set the YT_API_KEY environment variable.");
        return Err(anyhow::anyhow!("API key not configured"));
    }

    // Load history (tolerates corrupt files by backing them up)
    let history_path = config.history_file_path()?;
    let history = History::load(&history_path)?;

    // Create the single YouTube client shared by all fetches
    let youtube_client = YouTubeClient::new(&config)?;

    // Create application state
    let mut app = App::new(history, &config);

    // Start the initial fetch in the background so the UI appears immediately
    spawn_recommend_fetch(&mut app, &youtube_client);

    // Setup terminal with panic-safe restore. The guard is created before any
    // later fallible setup call so a failure there still restores raw mode
    // (restoring modes that were never entered is harmless).
    install_panic_hook();
    enable_raw_mode()?;
    let _guard = TerminalGuard;
    execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    // Run event loop; the guard restores the terminal on any exit path
    run_app(&mut terminal, &mut app, &config, &youtube_client).await
}

/// Computed layout areas for one frame.
struct AppLayout {
    /// Search/filter input bar
    search: Rect,
    /// Filters summary pane (auto-sized)
    filters: Rect,
    /// Tab bar
    tabs: Rect,
    /// Video list
    list: Rect,
    /// Status bar (single borderless row)
    status: Rect,
    /// Terminal is too small to render the UI
    too_small: bool,
}

/// Compute the frame layout.
///
/// Single source of truth for both rendering and mouse hit-testing.
///
/// # Arguments
/// * `area` - Full frame area
/// * `app` - Application state (filters pane auto-sizes to its content)
///
/// # Returns
/// * `AppLayout` - Named layout areas
fn compute_layout(area: Rect, app: &App) -> AppLayout {
    let filters_height = ui::filters::filter_line_count(app) + 2; // content + borders
    // Chrome (search 3 + filters + tabs 3 + status 1) plus one full video entry
    let min_height = 3 + filters_height + 3 + 1 + ui::list::LINES_PER_VIDEO + 2;
    let too_small = area.width < 40 || area.height < min_height;

    let chunks = ratatui::layout::Layout::default()
        .direction(ratatui::layout::Direction::Vertical)
        .constraints([
            ratatui::layout::Constraint::Length(3), // Search bar
            ratatui::layout::Constraint::Length(filters_height), // Filters
            ratatui::layout::Constraint::Length(3), // Tabs
            ratatui::layout::Constraint::Min(0),    // Video list
            ratatui::layout::Constraint::Length(1), // Status bar
        ])
        .split(area);

    AppLayout {
        search: chunks[0],
        filters: chunks[1],
        tabs: chunks[2],
        list: chunks[3],
        status: chunks[4],
        too_small,
    }
}

/// Render the complete UI.
///
/// # Arguments
/// * `f` - Frame to render to
/// * `app` - Application state
/// * `layout` - Precomputed layout areas
///
/// # Details
/// Lays out and renders all UI components including list, search, filters, and status.
fn render_ui(f: &mut ratatui::Frame, app: &App, layout: &AppLayout) {
    if layout.too_small {
        let message =
            ratatui::widgets::Paragraph::new("Terminal too small\nPlease enlarge the window")
                .alignment(ratatui::layout::Alignment::Center);
        f.render_widget(message, f.area());
        return;
    }

    // Render search
    ui::render_search(app, layout.search, f.buffer_mut());

    // Render filters
    ui::render_filters(app, layout.filters, f.buffer_mut());

    // Render tabs
    ui::render_tabs(app, layout.tabs, f.buffer_mut());

    // Render video list
    ui::render_list(app, layout.list, f.buffer_mut());

    // Render status bar (borderless: the row is only 1 high, borders would eat it)
    let status_text = app.status_message.as_deref().unwrap_or(KEY_HINTS);
    let status = ratatui::widgets::Paragraph::new(ratatui::text::Line::from(status_text));
    f.render_widget(status, layout.status);
}

/// Play the currently selected video in mpv and record it as watched.
///
/// # Arguments
/// * `app` - Application state
/// * `config` - Configuration
/// * `player_errors` - Channel on which mpv exit failures are reported back
///
/// # Returns
/// * `Result<()>` - Success or error
///
/// # Details
/// mpv is spawned asynchronously, so success here only means it launched; if
/// it later exits with an error, the message arrives on `player_errors` and is
/// shown in the status bar by the event loop.
fn play_selected(
    app: &mut App,
    config: &Config,
    player_errors: &std::sync::mpsc::Sender<String>,
) -> anyhow::Result<()> {
    let Some(video) = app.selected_video_from_tab() else {
        return Ok(());
    };
    let video_url = video.url.clone();
    let video_title = video.title.clone();

    match open_in_mpv(&video_url, config.max_video_height, player_errors.clone()) {
        Ok(()) => {
            app.mark_selected_watched();
            let history_path = config.history_file_path()?;
            if let Err(e) = app.history.save(&history_path) {
                app.set_status(format!("Failed to save history: {}", e));
            } else {
                app.set_status(format!("Playing: {}", video_title));
            }
        }
        Err(e) => {
            app.set_status(format!("Failed to open video: {}", e));
        }
    }
    Ok(())
}

/// Start the recommendations fetch in the background (startup and refresh).
fn spawn_recommend_fetch(app: &mut App, youtube_client: &YouTubeClient) {
    if app.recommend_task.is_some() {
        return;
    }
    app.set_status("Fetching recommended videos...".to_string());
    let client = youtube_client.clone();
    app.recommend_task = Some(tokio::spawn(async move {
        client.fetch_recommended_videos(50).await
    }));
}

/// Start a YouTube platform search in the background.
fn spawn_search(app: &mut App, youtube_client: &YouTubeClient) {
    if app.search_query_global.is_empty() {
        return;
    }
    if app.search_task.is_some() {
        app.set_status("A search is already running...".to_string());
        return;
    }
    app.set_status("Searching YouTube...".to_string());
    let query = app.search_query_global.clone();
    app.last_search_query = Some(query.clone());
    let client = youtube_client.clone();
    app.search_task = Some(tokio::spawn(async move {
        client.search_videos(&query, 50).await
    }));
}

/// Start the watch-history fetch in the background.
///
/// Fetches details for the most recent `HISTORY_FETCH_LIMIT` watched videos
/// and sorts them by watch time (newest first).
fn spawn_history_fetch(app: &mut App, youtube_client: &YouTubeClient) {
    if app.history_task.is_some() {
        return;
    }
    let watched_videos = app.history.get_watched_videos_sorted();
    if watched_videos.is_empty() {
        app.set_status("No watch history".to_string());
        return;
    }
    app.set_status("Loading watch history...".to_string());
    // Snapshot the generation so a fetch that races with new watches can be
    // detected as stale when it completes
    app.history_fetch_generation = app.history_generation;
    let recent: Vec<(String, String)> = watched_videos
        .into_iter()
        .take(HISTORY_FETCH_LIMIT)
        .collect();
    let video_ids: Vec<String> = recent.iter().map(|(id, _)| id.clone()).collect();
    let client = youtube_client.clone();
    app.history_task = Some(tokio::spawn(async move {
        let mut videos = client.fetch_history_videos(&video_ids).await?;
        let timestamps: std::collections::HashMap<String, String> = recent.into_iter().collect();
        history::sort_videos_by_watch_time(&mut videos, &timestamps);
        Ok(videos)
    }));
}

/// Collect results from any finished background fetch tasks.
///
/// # Arguments
/// * `app` - Application state
/// * `youtube_client` - YouTube API client (to restart a stale history fetch)
///
/// # Details
/// Non-blocking: only awaits handles whose tasks have already finished.
async fn poll_tasks(app: &mut App, youtube_client: &YouTubeClient) {
    // Platform search results
    if let Some(task) = &app.search_task
        && task.is_finished()
        && let Some(handle) = app.search_task.take()
    {
        match handle.await {
            Ok(Ok(videos)) => {
                // Only one search runs at a time, so these results belong to
                // the query recorded when the task was spawned
                let query = app.last_search_query.clone();
                app.set_search_results(videos, query);
                app.set_status(format!("Found {} videos", app.search_results.len()));
            }
            Ok(Err(e)) => {
                app.set_status(format!("Search failed: {}", e));
            }
            Err(e) => {
                app.set_status(format!("Search task error: {}", e));
            }
        }
    }

    // Watch history videos
    if let Some(task) = &app.history_task
        && task.is_finished()
        && let Some(handle) = app.history_task.take()
    {
        match handle.await {
            Ok(Ok(videos)) => {
                let count = videos.len();
                app.set_history_videos(videos);
                app.set_status(format!("Loaded {} watched videos", count));
                if app.history_fetch_generation == app.history_generation {
                    app.history_dirty = false;
                } else if app.active_tab() == Tab::History {
                    // History changed while this fetch was in flight: the
                    // result is already stale, fetch again for the fresh list
                    spawn_history_fetch(app, youtube_client);
                }
            }
            Ok(Err(e)) => {
                app.set_status(format!("Failed to load history: {}", e));
            }
            Err(e) => {
                app.set_status(format!("History task error: {}", e));
            }
        }
    }

    // Recommended/trending feed
    if let Some(task) = &app.recommend_task
        && task.is_finished()
        && let Some(handle) = app.recommend_task.take()
    {
        match handle.await {
            Ok(Ok(feed)) => {
                if feed.videos.is_empty() {
                    app.set_status(
                        "Warning: No videos found. Check your API key permissions.".to_string(),
                    );
                } else {
                    let count = feed.videos.len();
                    app.set_videos(feed.videos);
                    match feed.oauth_warning {
                        Some(warning) => app.set_status(warning),
                        None => app.set_status(format!("Loaded {} videos", count)),
                    }
                }
            }
            Ok(Err(e)) => {
                app.set_status(format!("Error fetching videos: {}", e));
            }
            Err(e) => {
                app.set_status(format!("Fetch task error: {}", e));
            }
        }
    }
}

/// Remove the last whitespace-delimited word from a string (Ctrl+W).
fn delete_last_word(text: &mut String) {
    while text.ends_with(' ') {
        text.pop();
    }
    while let Some(c) = text.chars().last() {
        if c == ' ' {
            break;
        }
        text.pop();
    }
}

/// Main event loop.
///
/// # Arguments
/// * `terminal` - Terminal instance
/// * `app` - Application state
/// * `config` - Configuration
/// * `youtube_client` - YouTube API client shared by all background fetches
///
/// # Returns
/// * `Result<()>` - Success or error
///
/// # Details
/// Handles keyboard and mouse events, updates state, and renders UI.
async fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    config: &Config,
    youtube_client: &YouTubeClient,
) -> anyhow::Result<()> {
    // Layout areas from the last render, used for mouse hit-testing and paging
    let mut list_area = Rect::default();
    let mut tabs_area = Rect::default();

    // Channel on which the mpv reaper threads report playback failures
    let (player_errors_tx, player_errors_rx) = std::sync::mpsc::channel::<String>();

    loop {
        // Auto-clear stale status messages so the keybinding hints reappear
        app.expire_status();

        terminal.draw(|f| {
            let layout = compute_layout(f.area(), app);
            list_area = layout.list;
            tabs_area = layout.tabs;
            render_ui(f, app, &layout);
        })?;

        // Check for completed background tasks after rendering (non-blocking)
        poll_tasks(app, youtube_client).await;

        // Surface mpv failures that happened after launch
        while let Ok(message) = player_errors_rx.try_recv() {
            app.set_status(message);
        }

        // Use non-blocking event polling with timeout to keep UI responsive
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) => {
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }

                    // Global quit: works in every mode, before any text input handling
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                    {
                        break;
                    }

                    // True when no modifiers other than Shift are held; plain
                    // keybindings must not fire for Ctrl/Alt-modified chars
                    let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();

                    match app.mode {
                        UiMode::List => {
                            // The Search tab owns character input: printable keys
                            // edit the query and must never fall through to the
                            // list keybindings (q would quit mid-typing).
                            if app.active_tab() == Tab::Search {
                                match key.code {
                                    KeyCode::Enter => {
                                        // Alt+Enter always plays the selection
                                        if key.modifiers.contains(KeyModifiers::ALT) {
                                            play_selected(app, config, &player_errors_tx)?;
                                        } else if !app.search_query_global.is_empty()
                                            && app.last_search_query.as_ref()
                                                != Some(&app.search_query_global)
                                        {
                                            // Query changed since the last search: search
                                            spawn_search(app, youtube_client);
                                        } else if app.search_task.is_some() {
                                            // A search is in flight; the visible results
                                            // are stale, so Enter must not play them
                                            app.set_status("Searching YouTube...".to_string());
                                        } else if !app.search_results.is_empty()
                                            && app.search_results_query.as_ref()
                                                == Some(&app.search_query_global)
                                        {
                                            // The shown results belong to the current
                                            // query: Enter plays the selection
                                            play_selected(app, config, &player_errors_tx)?;
                                        } else if !app.search_query_global.is_empty() {
                                            // No matching results (failed/empty search): retry
                                            spawn_search(app, youtube_client);
                                        }
                                        continue;
                                    }
                                    KeyCode::Backspace => {
                                        app.search_query_global.pop();
                                        continue;
                                    }
                                    KeyCode::Esc => {
                                        app.search_query_global.clear();
                                        app.last_search_query = None;
                                        continue;
                                    }
                                    KeyCode::Char('u')
                                        if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                    {
                                        app.search_query_global.clear();
                                        continue;
                                    }
                                    KeyCode::Char('w')
                                        if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                    {
                                        delete_last_word(&mut app.search_query_global);
                                        continue;
                                    }
                                    KeyCode::Char(c) if plain => {
                                        app.search_query_global.push(c);
                                        continue;
                                    }
                                    _ => {} // Non-text keys fall through to navigation
                                }
                            }
                            // Handle normal list navigation
                            let page = ui::list::visible_videos(list_area);
                            match key.code {
                                KeyCode::Char('q') | KeyCode::Char('Q') if plain => break,
                                KeyCode::Esc => {
                                    // Esc clears state instead of quitting
                                    if !app.search_query.is_empty() {
                                        app.clear_search();
                                        app.set_status("Filter cleared".to_string());
                                    } else {
                                        app.clear_status();
                                    }
                                }
                                KeyCode::Up => app.move_up(),
                                KeyCode::Down => app.move_down(),
                                KeyCode::Char('k') if plain => app.move_up(),
                                KeyCode::Char('j') if plain => app.move_down(),
                                KeyCode::PageUp => app.move_up_by(page),
                                KeyCode::PageDown => app.move_down_by(page),
                                KeyCode::Char('u')
                                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                {
                                    app.move_up_by(page / 2)
                                }
                                KeyCode::Char('d')
                                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                {
                                    app.move_down_by(page / 2)
                                }
                                KeyCode::Home => app.move_to_top(),
                                KeyCode::End => app.move_to_bottom(),
                                KeyCode::Char('g') if plain => app.move_to_top(),
                                KeyCode::Char('G') if plain => app.move_to_bottom(),
                                // Search tab Enter is handled above
                                KeyCode::Enter if app.active_tab() != Tab::Search => {
                                    play_selected(app, config, &player_errors_tx)?;
                                }
                                KeyCode::Char('/') if plain => {
                                    app.mode = UiMode::Search;
                                }
                                KeyCode::Char('f') if plain => {
                                    app.mode = UiMode::Filters;
                                }
                                KeyCode::Char('h') if plain => {
                                    app.toggle_hide_watched();
                                    app.set_status(format!(
                                        "Hide watched: {}",
                                        if app.hide_watched { "on" } else { "off" }
                                    ));
                                }
                                KeyCode::Char('s') if plain => {
                                    app.cycle_sort_mode();
                                    app.set_status(format!("Sort: {}", app.sort_mode_name()));
                                }
                                KeyCode::Char('r') if plain => {
                                    refresh_current_tab(app, youtube_client);
                                }
                                KeyCode::Char('1') if plain => {
                                    handle_tab_switch(app, youtube_client, Tab::CurrentView);
                                }
                                KeyCode::Char('2') if plain => {
                                    handle_tab_switch(app, youtube_client, Tab::Search);
                                }
                                KeyCode::Char('3') if plain => {
                                    handle_tab_switch(app, youtube_client, Tab::History);
                                }
                                KeyCode::Tab => {
                                    // Cycle to next tab (forward)
                                    let next_tab = match app.active_tab() {
                                        Tab::CurrentView => Tab::Search,
                                        Tab::Search => Tab::History,
                                        Tab::History => Tab::CurrentView,
                                    };
                                    handle_tab_switch(app, youtube_client, next_tab);
                                }
                                KeyCode::BackTab => {
                                    // Cycle to previous tab (backward, Shift+Tab)
                                    let prev_tab = match app.active_tab() {
                                        Tab::CurrentView => Tab::History,
                                        Tab::Search => Tab::CurrentView,
                                        Tab::History => Tab::Search,
                                    };
                                    handle_tab_switch(app, youtube_client, prev_tab);
                                }
                                _ => {}
                            }
                        }
                        UiMode::Search => match key.code {
                            KeyCode::Enter | KeyCode::Esc => {
                                app.mode = UiMode::List;
                            }
                            KeyCode::Backspace => {
                                app.remove_search_char();
                            }
                            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                app.clear_search();
                            }
                            KeyCode::Char(c) if plain => {
                                app.add_search_char(c);
                            }
                            _ => {}
                        },
                        UiMode::Filters => match key.code {
                            KeyCode::Esc | KeyCode::Char('f') => {
                                app.mode = UiMode::List;
                            }
                            KeyCode::Char('h') if plain => {
                                app.toggle_hide_watched();
                            }
                            KeyCode::Char('s') if plain => {
                                app.cycle_sort_mode();
                                app.set_status(format!("Sort: {}", app.sort_mode_name()));
                            }
                            // Filter editing would go here in a more complete implementation
                            _ => {}
                        },
                    }
                }
                Event::Mouse(mouse) => {
                    handle_mouse_event(
                        mouse,
                        app,
                        config,
                        youtube_client,
                        list_area,
                        tabs_area,
                        &player_errors_tx,
                    )?;
                }
                _ => {}
            }
        }
        // If no event, continue loop to redraw UI (keeps it responsive)
    }

    Ok(())
}

/// Refresh the data shown on the current tab.
///
/// # Arguments
/// * `app` - Application state
/// * `youtube_client` - YouTube API client
fn refresh_current_tab(app: &mut App, youtube_client: &YouTubeClient) {
    match app.active_tab() {
        Tab::CurrentView => spawn_recommend_fetch(app, youtube_client),
        Tab::Search => {
            // Force a re-run of the current query
            app.last_search_query = None;
            spawn_search(app, youtube_client);
        }
        Tab::History => {
            app.history_dirty = true;
            spawn_history_fetch(app, youtube_client);
        }
    }
}

/// Handle tab switching with background data fetching.
///
/// # Arguments
/// * `app` - Application state
/// * `youtube_client` - YouTube API client
/// * `tab` - Tab to switch to
///
/// # Details
/// Switches to the specified tab and starts a background fetch if the tab's
/// data is missing or stale. Never blocks the event loop.
fn handle_tab_switch(app: &mut App, youtube_client: &YouTubeClient, tab: Tab) {
    app.switch_tab(tab);

    match tab {
        Tab::Search => {
            // If search results are empty and we have a query, start search in background
            if app.search_results.is_empty()
                && !app.search_query_global.is_empty()
                && app.search_task.is_none()
            {
                spawn_search(app, youtube_client);
            }
        }
        Tab::History => {
            // Fetch history videos if not loaded yet or stale (videos watched this session)
            if app.history_videos.is_empty() || app.history_dirty {
                spawn_history_fetch(app, youtube_client);
            }
        }
        Tab::CurrentView => {
            // Filters are re-applied by switch_tab
        }
    }
}

/// Handle mouse events (scroll and click).
///
/// # Arguments
/// * `mouse` - Mouse event
/// * `app` - Application state
/// * `config` - Configuration
/// * `youtube_client` - YouTube API client
/// * `list_area` - Area of the video list widget
/// * `tabs_area` - Area of the tabs widget
/// * `player_errors` - Channel on which mpv exit failures are reported back
///
/// # Returns
/// * `Result<()>` - Success or error
///
/// # Details
/// Handles mouse scroll for navigation and left clicks: the first click on a
/// video selects it, a second click on the selected video plays it (so a stray
/// click cannot start playback). Clicks on the tab bar switch tabs.
fn handle_mouse_event(
    mouse: MouseEvent,
    app: &mut App,
    config: &Config,
    youtube_client: &YouTubeClient,
    list_area: Rect,
    tabs_area: Rect,
    player_errors: &std::sync::mpsc::Sender<String>,
) -> anyhow::Result<()> {
    match mouse.kind {
        MouseEventKind::ScrollUp if app.mode == UiMode::List => {
            app.move_up();
        }
        MouseEventKind::ScrollDown if app.mode == UiMode::List => {
            app.move_down();
        }
        MouseEventKind::Down(MouseButton::Left) => {
            // Check if click is on tabs area
            if mouse.column >= tabs_area.x
                && mouse.column < tabs_area.x + tabs_area.width
                && mouse.row >= tabs_area.y
                && mouse.row < tabs_area.y + tabs_area.height
            {
                if let Some(clicked_tab) = ui::tabs::tab_at_column(mouse.column, tabs_area) {
                    handle_tab_switch(app, youtube_client, clicked_tab);
                }
            }
            // Check if click is within the video list area
            // Account for list widget borders (1 line for top border)
            else if app.mode == UiMode::List
                && mouse.column >= list_area.x
                && mouse.column < list_area.x + list_area.width
                && mouse.row > list_area.y // Skip top border
                && mouse.row < list_area.y + list_area.height.saturating_sub(1)
            {
                let list_len = app.get_current_video_list().len();
                if list_len == 0 {
                    return Ok(());
                }

                // Map the click to the video actually rendered at that row:
                // the renderer scrolls to keep the selection centered, so the
                // same scroll offset must be added to the clicked slot.
                let selected_index = app.selected_index.min(list_len - 1);
                let scroll_offset = ui::list::scroll_offset(selected_index, list_len, list_area);
                let click_y = mouse.row - list_area.y - 1; // Subtract border
                let clicked_slot = (click_y / ui::list::LINES_PER_VIDEO) as usize;
                let video_index = scroll_offset + clicked_slot;

                if video_index < list_len {
                    if video_index == app.selected_index {
                        // Second click on the selected video: play it
                        play_selected(app, config, player_errors)?;
                    } else {
                        // First click: select only
                        app.selected_index = video_index;
                    }
                }
            }
        }
        _ => {}
    }

    Ok(())
}
