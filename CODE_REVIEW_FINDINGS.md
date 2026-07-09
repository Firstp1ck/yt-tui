# Code Review Findings — yt-tui

Review date: 2026-07-09. Scope: full codebase (~3,000 lines), focused on robustness, reliability, and user experience.
Current health: `cargo test` passes (19/19), `cargo clippy` shows 6 minor style warnings.

Findings are ordered by severity. File/line references point to the current `main` branch.

---

## Critical — bugs users will hit immediately

### C1. Typing in the Search tab triggers list keybindings (app quits mid-typing)
`src/main.rs:213–386` — When the Search tab is active, `KeyCode::Char(c)` appends the character to `search_query_global` (line 273–275) but does **not** `continue`, so execution falls through into the normal list-navigation `match`. Consequences while typing a search query:

- Typing `q` or `Q` **quits the app** (line 281–282).
- Typing `j`/`k` moves the selection; `h` toggles hide-watched; `s` cycles sort; `1`/`2`/`3` **switches tabs away from the search you're typing**; `/` enters filter-search mode.
- `Ctrl+C` appends a literal `c` to the query before quitting (the char arm ignores modifiers).

Try typing "quick sort tutorial" — the app exits on the first keystroke.

**Fix:** after handling `Backspace`/`Char(c)` in the Search-tab block, `continue` (as the `Enter` arm already does). Better: give the Search tab its own input mode instead of overloading `UiMode::List`.

### C2. Mouse click plays the wrong video once the list is scrolled
`src/main.rs:581–591` vs `src/ui/list.rs:56–75` — The renderer computes a `scroll_offset` to keep the selection centered, but the mouse handler computes `video_index = click_y / lines_per_video` from the top of the widget and never adds that offset. As soon as the selection has scrolled (selection beyond the first half-screen), every click selects — and **immediately plays** — a different video than the one under the cursor.

**Fix:** compute the scroll offset in one place (store it on `App` during render, or compute both from a shared function) and add it to the clicked index. The duplicated layout math between `render_ui` and `run_app` (`src/main.rs:112–121` vs `171–180`) is the same class of drift risk — compute the layout once.

### C3. The status bar is invisible — errors and feedback never reach the user
`src/main.rs:118, 140–142` — The status bar gets a `Length(1)` area but is rendered as a `Paragraph` with `Borders::ALL`. The borders consume the single row, leaving an inner height of 0, so the status text (API errors, "Searching…", "Opened: …", "Failed to save history", the keybinding hints) is **never rendered**. This silently hides every error message in the app and explains why failures would look like "nothing happened."

**Fix:** either give the status row `Length(3)` or (better for space) drop the borders and render the raw line at height 1.

### C4. Terminal left in raw mode / alternate screen on panic
`src/main.rs:82–100` — Raw mode and the alternate screen are only restored on the normal exit path. Any panic (or `?` failure between `enable_raw_mode()` and cleanup) leaves the user's terminal in raw mode with mouse capture on — broken prompt, invisible input, mouse spewing escape codes. For a TUI this is the single most important robustness measure.

**Fix:** install a panic hook that restores the terminal before printing the panic (see ratatui's recommended pattern), and/or wrap terminal state in an RAII guard whose `Drop` restores it.

### C5. mpv's stdout/stderr corrupt the TUI, and the vo/ao fallback logic doesn't work
`src/player.rs:21–105` —

1. `Command::spawn()` succeeds whenever the `mpv` binary exists — it says nothing about whether the chosen `--vo`/`--ao` combination works. So the 3×3 fallback matrix is dead logic: the first combo (`gpu`+`pipewire`) always "succeeds" and the rest never run. If that combo actually fails, mpv exits and the user gets nothing, with a status message that claims success.
2. Child stdout/stderr are inherited, so mpv and yt-dlp write log lines directly into the alternate screen, corrupting the TUI.
3. Spawned children are never `wait()`ed — every played video leaves a zombie process until the app exits.
4. Forcing `--vo`/`--ao` overrides the user's own `mpv.conf`, which usually makes playback *less* reliable, not more. mpv's auto-detection is better than this hardcoded matrix.

**Fix:** spawn mpv once with no `--vo`/`--ao` overrides, redirect stdout/stderr to `Stdio::null()`, and reap the child (e.g. spawn a thread/task that `wait()`s, which also lets you report "mpv exited with an error" to the status bar). Make the `--ytdl-format` height cap (currently hardcoded 1080, line 34) configurable.

---

## High — reliability and correctness

### H1. Live streams and some videos are silently dropped, with terminal corruption
`src/youtube/models.rs:314–340` and `src/youtube/client.rs:225, 285` — YouTube returns `"P0D"` as the duration for live streams and premieres, and durations can contain a day component (`P1DT2H`). `parse_duration` errors on `D`, so `Video::try_from` fails and the video is dropped. Two problems:

- Live/upcoming videos silently vanish from search and trending results.
- The failure path is `eprintln!`, which writes to the terminal **while the TUI is active** (search runs mid-session), corrupting the display.

**Fix:** handle `D` (days) in the parser and treat an unparsable/absent duration as `0` rather than dropping the whole video (optionally tagging it "LIVE"). Replace `eprintln!` in library code with a status message or a log file.

### H2. History tab fetch blocks the entire UI
`src/main.rs:465–509` — Switching to the History tab awaits `fetch_history_videos` inline in the event loop. With a slow network this freezes the app for up to the 30 s HTTP timeout — no redraws, no input, and the "Loading watch history..." status set just before is never shown (it's only drawn on the *next* frame, which happens after the await completes; and see C3). Search already uses a spawned task; history should too.

Also: the fetch re-requests details for **every video ever watched, on every cold visit** — unbounded API quota growth as history accumulates. Consider capping (e.g. most recent 100) or caching video metadata in the history file.

### H3. Filter/sort changes made outside the CurrentView tab are silently lost
`src/app.rs:134–137` — `apply_filters` early-returns unless the active tab is CurrentView, and `switch_tab` never re-applies filters. So pressing `h` (hide watched) or `s` (sort) while on Search/History updates the flags, shows a confirmation status, but changes nothing — and when the user returns to CurrentView, the list still reflects the *old* settings. The displayed list and the filter state are permanently desynced until some other action calls `apply_filters`.

**Fix:** call `apply_filters()` in `switch_tab` when entering CurrentView; consider applying sort to Search/History lists too (users will expect `s` to work everywhere).

### H4. History tab never refreshes within a session
`src/main.rs:467` — History is only fetched when `history_videos.is_empty()`. Videos watched during the session never appear in the History tab until restart. There's also no manual refresh key anywhere in the app (recommendations are fetched once at startup and can never be reloaded).

**Fix:** invalidate `history_videos` when a video is marked watched, and add an `r` = refresh keybinding for the current tab.

### H5. OAuth tokens are never refreshed; personalized→trending fallback is silent
`src/youtube/client.rs:70–80` and `src/config.rs:24–27` — The access token is read once from the config and used as-is. Google access tokens expire after ~1 hour, and the stored `oauth_refresh_token` is never used. On any personalized-fetch failure the `if let Ok(...)` swallows the error and silently serves trending videos — the user configured OAuth and has no idea it stopped working. (Note also that `activities.list?home=true` was deprecated by YouTube years ago and no longer returns recommendations, so the personalized path likely never works at all — worth verifying and either implementing a working approach, e.g. subscriptions feed, or removing the OAuth plumbing.)

**Fix:** implement token refresh with the refresh token, and surface the fallback in the status bar ("OAuth failed (…) — showing trending").

### H6. `Esc` quits the app from the list view
`src/main.rs:283` — `Esc` exits search mode (`src/main.rs:389`), so the muscle memory of pressing Esc twice — or one extra Esc after closing search/filters — kills the app with no confirmation. Losing the session costs a fresh API fetch (quota + wait). Recommend `Esc` clear state (close overlay / clear search) and only `q`/`Ctrl+C` quit; or ask for confirmation.

### H7. History file: non-atomic writes and fatal load on corruption
`src/history.rs:59–73, 35–47` —

- `fs::write` truncates then writes; a crash/power loss mid-write leaves a corrupt file.
- On the next start, `History::load` fails on corrupt JSON and its error **propagates out of `main`** (`src/main.rs:53`) — the app refuses to start until the user manually deletes the file.

**Fix:** write to a temp file and `rename` over the original (atomic on the same filesystem); on parse failure, back up the corrupt file and start with an empty history plus a warning, instead of dying.

---

## Medium — UX and behavior

### M1. Documented keybinding `f` doesn't work
`src/main.rs:321–325` requires **Ctrl+F** to open Filters, but the README (`README.md:126`), the status-bar hint (`src/main.rs:139`), and the filters widget title (`src/ui/filters.rs:105`) all say plain `f`. Meanwhile *exiting* filters uses plain `f` (`src/main.rs:401`). Pick one (plain `f` is free in List mode) and align code + docs + hints.

### M2. Single left-click immediately plays a video
`src/main.rs:588–611` — There's no way to select with the mouse without launching mpv; a stray click starts playback and marks the video watched (which, with `hide_watched`, also removes it from the list). Convention: first click selects, second click (or double-click) plays. Combined with C2 (wrong-index bug) this is how misclicks play random videos.

### M3. Tab click regions don't match the rendered tabs
`src/main.rs:560–570` splits the tab bar into equal thirds, but `src/ui/tabs.rs:67–69` renders the labels centered in the row. Clicks near label boundaries activate the wrong tab. Either render tabs with fixed thirds, or compute the real label spans for hit-testing. Also, clicking the already-active tab resets the selection to 0 (`switch_tab`, `src/app.rs:378–381`) — early-return if the tab is unchanged.

### M4. Search tab ergonomics
- **Alt+Enter to play is undiscoverable** (`src/main.rs:219–254`): nothing in the UI or README mentions it, and many terminals/WMs swallow Alt+Enter. After a search completes, plain Enter re-runs the same search instead of playing the selection. Consider: Enter plays when the query is unchanged since the last search; or a dedicated "results" focus state.
- No cursor editing: no left/right arrows, no Ctrl+W/Ctrl+U, no way to clear the query at once.
- Starting a search while one is in flight is silently ignored (`src/main.rs:257–258`) — flash a "search already running" status.
- `set_search_results` resets `selected_index` (`src/app.rs:416–419`) even if the user has since moved to another tab, yanking their selection there.
- Pressing `/` on the Search tab first appends a literal `/` to the query (C1 fall-through) and then opens the *filter* search — two different "searches" fighting each other. Consider renaming the filter box ("Filter" vs "Search") to disambiguate the concepts.

### M5. Status messages never expire, hiding the keybinding help
`src/main.rs:136–139` — The keybinding hint is only shown while `status_message` is `None`, and the first status set (e.g. "Loaded 50 videos" at startup) sticks forever, so users effectively never see the hints again. `clear_status` exists but is dead code. Add a timestamp to statuses and auto-clear after a few seconds, and/or add a `?` help overlay listing all keys.

### M6. No loading feedback at startup
`src/main.rs:62–79` — The initial fetch happens **before** the terminal is set up, so for up to 30 s the user stares at a blank/unchanged shell with no spinner ("Fetching recommended videos..." is set on `app` but nothing renders it). Enter the TUI first, then fetch in a spawned task (the pattern already exists for search).

### M7. Fixed layout wastes space and breaks on small terminals
`src/main.rs:114–120` — Search (3) + Filters (6) + Tabs (3) + status (1) = 13 rows of chrome before a single video shows; the Filters pane occupies 6 rows even when it displays only 2 lines. On an 80×24 terminal only ~1.5 video entries are visible. Make the filters pane auto-size (or show it only in Filters mode / as an overlay), and handle very small terminals gracefully (minimum-size message instead of clipped garbage).

### M8. Navigation is limited to single-step moves
`src/main.rs:284–285` — Only Up/Down/j/k (and wheel). With 50 six-line entries, getting to the bottom is 49 keypresses. Add PageUp/PageDown, Home/End (`g`/`G`), and half-page jumps (Ctrl+D/Ctrl+U).

### M9. Long titles/descriptions can overflow list rows
`src/ui/list.rs:104` — Titles render on a single line with no truncation/ellipsis; ratatui `List` doesn't wrap, but the click-target math and separator assume exactly 6 lines per entry. Also multi-line descriptions from the API aren't shown at all — consider a details pane or `i` info popup showing description + URL.

---

## Low — polish and code health

- **L1. Layout duplicated** between `render_ui` and the event loop (`src/main.rs:112` vs `171`) — extract a `layout(area)` helper returning named rects (root cause enabler of C2).
- **L2. Enter-to-play logic duplicated three times** (Search-tab Alt+Enter, list Enter, mouse click — `src/main.rs:222–250, 288–316, 594–611`). Extract a `play_selected(app, config)` helper; fixes will otherwise land in one copy and not the others.
- **L3. `update_scroll_offset` is a documented no-op** (`src/app.rs:292–295`) — misleading; delete it or actually store the offset (which C2 needs anyway).
- **L4. Timestamp-sorting code duplicated** between `src/history.rs:135–155` and `src/main.rs:477–495`; and `parse_from_rfc3339("1970-…").unwrap()` is used as a sentinel in four places — use `DateTime::<Utc>::UNIX_EPOCH` / `Default`.
- **L5. `YouTubeClient` constructed twice** (`src/main.rs:56` and `167`) — pass one instance in.
- **L6. JSONC comment stripping is hand-rolled** (`src/config.rs:97–117`) — doesn't handle escaped quotes (acknowledged in a comment) or `/* */` blocks. Use the `json5` or `jsonc-parser` crate. Also, a config parse error currently aborts startup with a bare "Failed to deserialize config" — include the serde error's line/column in the message.
- **L7. Config `default_filters` are loaded but never applied** — `App::new` uses `FilterSettings::default()` (`src/app.rs:97`), not `config.default_filters`. The documented config options `channel`/`min_duration`/`max_duration`/`after_date` do nothing.
- **L8. Filters mode is read-only** — the UI advertises channel/duration/date filters but there is no way to edit them in-app (`src/main.rs:411` "Filter editing would go here"). Either implement editing or stop advertising it.
- **L9. `thiserror` is a dependency but unused** — drop it (or adopt typed errors).
- **L10. Clippy warnings (6)** — all mechanical (`collapsible_match` etc.); `cargo clippy --fix` clears most. README claims `-D warnings` linting; CI would currently fail.
- **L11. No CI** — with tests already green, a GitHub Actions workflow running `fmt --check`, `clippy -D warnings`, and `test` is cheap insurance.
- **L12. `KeyCode::Char('q')`/`'Q'` etc. don't check modifiers** — Ctrl/Alt-modified chars trigger plain bindings throughout the List match.
- **L13. View-count/duration of `0` displays as `00:00` / `0`** — for live streams (see H1) show "LIVE"; for missing stats show "–".
- **L14. `Video (X/Y)` counter** on Search/History always shows `X/X` (`src/ui/list.rs:33–37`) — only meaningful on CurrentView; consider showing "filtered X of Y" there and a plain count elsewhere.
- **L15. API key handling** — key is stored in plaintext config (conventional for this API, but consider supporting an env var like `YT_API_KEY` for users who prefer secrets out of dotfiles) and is passed as a URL query param, which can end up in shell history via error messages; error bodies are surfaced verbatim to the status bar.

---

## Suggested priority order

1. **C1** (Search-tab key fall-through) — one-line fix, currently makes the Search tab nearly unusable.
2. **C3** (invisible status bar) — one-line fix, unlocks all error visibility.
3. **C4** (panic hook / terminal restore) — small, standard pattern, big robustness win.
4. **C2 + M2** (mouse index + click-to-select) — fix together while touching the click path.
5. **C5** (mpv spawn: null stdio, reap child, drop vo/ao matrix).
6. **H1–H7** — reliability tier.
7. **M1, M5, M6, M7** — biggest day-to-day UX wins.
8. Low tier opportunistically (L1/L2 first, since they de-risk the fixes above).

---

## Verification addendum — 2026-07-09 second pass

I re-checked the findings above against the current working tree. The direct code-level claims are confirmed. Verification commands:

- `cargo test` — passes, 19/19 tests.
- `cargo fmt --check` — passes.
- `cargo clippy --all-targets --all-features -- -D warnings` — fails with the same 6 warnings noted in L10 (`unnecessary_sort_by`, `unnecessary_min_or_max`, `collapsible_match`).

Nuance on H5: current official YouTube Data API docs still list `activities.list?home=true`, but mark `home` as deprecated and document `homeParameterDeprecated` / `homeChannelNotFound` errors. So the code path is still worth treating as unreliable/deprecated rather than assumed fully removed.

## Additional findings from second pass

### H8. OAuth personalized recommendations parse the Activity API response shape incorrectly, so a successful OAuth call can return an empty list and skip the trending fallback
`src/youtube/models.rs:200–223` vs `src/youtube/client.rs:136–156` — `ApiActivityItem` only has `id` and `snippet`, and `content_details` is incorrectly modeled inside `ApiActivitySnippet`. The official Activity resource represents `contentDetails` as a top-level sibling of `snippet`. As written, Serde ignores the top-level `contentDetails`, `activity.snippet.content_details` is always `None`, `video_ids` becomes empty, and `fetch_personalized_recommendations` returns `Ok(Vec::new())`.

Because `fetch_recommended_videos` returns any `Ok(videos)` from the OAuth path (`src/youtube/client.rs:70–75`), this successful-but-empty result prevents the trending fallback. Users with OAuth configured can therefore see "No videos found" instead of trending results, even when the API call itself succeeded.

**Fix:** move `content_details` to `ApiActivityItem` with `#[serde(rename = "contentDetails")]`, extract from that field, and treat an empty personalized result as a fallback-worthy condition unless the user explicitly requested OAuth-only results.

### H9. Legacy or partially migrated history entries can be hidden but never shown in the History tab
`src/history.rs:14–21, 35–46, 135–140` — `History` stores both `watched_videos` and `watch_timestamps`, but `get_watched_videos_sorted` only iterates `watch_timestamps`. If a user has an older/corrupt/manual history file with IDs in `watched_videos` but missing timestamps, `is_watched` still hides those videos from CurrentView, while the History tab reports no entries for them.

This is especially likely after format changes because both fields are `#[serde(default)]`, so missing timestamp data loads silently.

**Fix:** on load, migrate any `watched_videos` IDs missing from `watch_timestamps` to an epoch/unknown timestamp; or make `watch_timestamps` the single source of truth and derive `is_watched` from its keys.

### M10. `Ctrl+C` is only handled in List mode, so it does not reliably quit from overlays/modes
`src/main.rs:380–383, 388–411` — `Ctrl+C` exits only inside the List-mode keybinding match. In filter-search mode (`UiMode::Search`), `KeyCode::Char('c')` is handled as normal text input and appends `c` to `search_query`. In Filters mode, `Ctrl+C` is ignored. In the Search tab, C1 makes it append `c` before falling through to quit.

**Fix:** handle `Ctrl+C` as a global key immediately after the `KeyEventKind::Press` check, before mode-specific character handling.

### M11. The OAuth Activity parser only supports `recommendation` activities and ignores other video-bearing activity types
`src/youtube/models.rs:226–242` and `src/youtube/client.rs:136–151` — even after fixing H8's field placement, the model only includes `recommendation`. The Activity resource can also carry videos through `upload`, `like`, `favorite`, `playlistItem`, `comment`, and `social` resource IDs. If the app pivots from deprecated `home=true` to `mine=true` or channel activity feeds, this parser will silently drop most valid video activities.

**Fix:** model the top-level Activity `contentDetails` variants needed by the chosen feed (`upload`, `playlistItem`, etc.) and centralize video-ID extraction by activity type.

### L16. `Config::save` has the same non-atomic write pattern as history
`src/config.rs:136–159` — this function is currently unused, but if in-app config editing is implemented later it will truncate and rewrite the config directly with `fs::write`, just like H7's history issue. A crash during save could corrupt the user's API key/config file.

**Fix:** if `Config::save` becomes user-facing, write to a temporary file in the same directory and `rename` atomically, matching the proposed history fix.
