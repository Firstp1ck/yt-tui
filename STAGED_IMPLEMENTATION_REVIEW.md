# Staged Implementation Review — yt-tui

Review date: 2026-07-09  
Scope: staged changes currently in the index, reviewed against `CODE_REVIEW_FINDINGS.md` and the staged implementation.

## Verdict

**Needs changes before merge.** The staged implementation fixes many of the original review items and the normal local quality gates pass, but I found a few correctness/regression risks that should be addressed first.

## Verification run

Commands run from repo root:

```bash
git diff --cached --check
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo test --all-targets
```

Results:

- `git diff --cached --check` — passed.
- `cargo fmt --check` — passed.
- `cargo clippy --all-targets --all-features -- -D warnings` — passed.
- `cargo test` — passed, 23/23 tests.
- `cargo test --all-targets` — passed, 23/23 tests.

Additional targeted check:

```bash
YT_API_KEY=from_env cargo test config::tests::test_config_save_and_load -- --nocapture
YT_API_KEY=from_env cargo test config::tests::test_config_jsonc_with_comments -- --nocapture
```

Both targeted config tests fail when `YT_API_KEY` is present in the test environment.

## Confirmed improvements

- Search-tab key fall-through is largely fixed: printable query input now `continue`s instead of falling into list keybindings.
- Status bar is now borderless and visible in a one-row area.
- Terminal cleanup is much improved with a panic hook and RAII guard.
- Layout computation is centralized for rendering and hit-testing.
- Mouse list clicks use the same scroll offset as rendering and now select first / play on second click.
- mpv output is redirected and child processes are reaped.
- History loading tolerates corrupt JSON and migrates legacy timestamp-less entries.
- History fetching is asynchronous and capped.
- Default filters are loaded from config.
- `thiserror` was removed; `json5` handles JSONC-style config parsing.
- CI was added and matches the local quality gates.

## Findings

### P1. Search tab can play stale results while a new search is in flight

`src/main.rs:452–468`, `src/main.rs:250–265`, `src/main.rs:291–307`

The Search tab now uses `last_search_query` to decide whether `Enter` should search or play. However, `spawn_search` does not clear existing `search_results`, and `poll_tasks` does not associate returned results with the query that produced them.

Repro shape:

1. Search `rust`; results are shown.
2. Change the query to `go` and press `Enter`; a new search task starts and `last_search_query` becomes `go`, but old `rust` results remain visible.
3. Press `Enter` again before the task completes.
4. Because `last_search_query == search_query_global` and `search_results` is non-empty, the app plays the selected stale result.

A related stale-result case: if the user edits the query while a search is already running, the old task can complete and display results under a different query string.

**Recommended fix:** track the query associated with each result set (`search_results_query`), clear results or mark them stale when starting a new search, do not allow `Enter` to play while `search_task.is_some()`, and discard completed task results if their query no longer matches the active query.

### P1. Terminal cleanup still misses one setup error path

`src/main.rs:107–111`

The RAII guard is created after `enable_raw_mode()` and after `execute!(..., EnterAlternateScreen, EnableMouseCapture)?`. If `enable_raw_mode()` succeeds but `execute!` fails, the function returns via `?` before `_guard` exists, leaving raw mode enabled.

This is much narrower than the original bug, but it is exactly the kind of setup failure path a terminal TUI should guard.

**Recommended fix:** create the cleanup guard immediately after `enable_raw_mode()?`, before any later fallible terminal setup call. Calling `LeaveAlternateScreen` / `DisableMouseCapture` during cleanup is harmless even if entering them failed.

### P2. History dirty-state can be cleared by an older in-flight fetch

`src/main.rs:271–289`, `src/app.rs:379–391`

`spawn_history_fetch` snapshots the watched IDs before the async task starts. `set_history_videos` unconditionally sets `history_dirty = false` when that task completes.

If history changes while a history fetch is in flight, the older task can complete afterwards and clear the dirty flag even though its result does not include the newly watched video.

**Recommended fix:** use a generation counter or snapshot token for history fetches. When marking history dirty, increment the generation. A completed task should only clear `history_dirty` if its generation still matches the current one; otherwise keep dirty true and optionally schedule another fetch.

### P2. Activity parsing still does not cover all documented video-bearing activity types

`src/youtube/models.rs:231–245`, `src/youtube/models.rs:266–276`

The staged fix correctly moves `contentDetails` to the top level and supports `recommendation`, `upload`, `playlistItem`, and `like`. However, the original follow-up finding called out other video-bearing Activity variants too. `favorite`, `comment`, and `social` are still missing.

The code comment in `src/youtube/client.rs` says it extracts IDs from "all video-bearing activity types", but the model does not yet do that.

**Recommended fix:** add the missing variants that contain `resourceId.videoId` and add tests for at least `favorite` and `social`/`comment` deserialization.

### P2. Config tests are environment-sensitive because `YT_API_KEY` always overrides loaded files

`src/config.rs:85–112`, `src/config.rs:201–235`

The new env-var override works, but current unit tests assume the file value wins. They pass only when `YT_API_KEY` is unset. With `YT_API_KEY=from_env`, both config load tests fail because `Config::load(Some(path))` overwrites `api_key` with the environment value.

This can make local or CI tests fail depending on secret/environment configuration.

**Recommended fix:** either make explicit-path loads skip env override, or refactor config loading so tests can disable/inject env access deterministically. At minimum, add a dedicated env-override test and isolate/reset the environment safely.

### P3. mpv launch still reports success before playback success is known

`src/player.rs:31–50`, `src/main.rs:210–224`

The implementation now redirects output and reaps the child, which fixes the worst TUI corruption/zombie issues. But `open_in_mpv` still returns `Ok(())` immediately after `spawn()`, and the background thread discards the exit status. If mpv starts and immediately exits due to yt-dlp/network/format errors, the UI still reports `Opened: ...`.

**Recommended fix:** either change the status to `Launched: ...` or report child exit failures back to the app via a channel/background task.

### P3. `LIVE` is used for every missing or unparsable duration

`src/youtube/models.rs:79–85`, `src/youtube/models.rs:330–333`

The parser now maps absent/unparsable duration to `0`, and `format_duration()` renders `0` as `LIVE`. That fixes `P0D`, but it also labels videos with missing metadata or malformed duration fields as live.

**Recommended fix:** represent duration as an enum or add a metadata flag so `P0D`/live can be distinguished from unknown/unavailable duration.

## Suggested next steps

1. Fix P1 search-result/query ownership and terminal setup cleanup.
2. Add targeted tests for search stale-results behavior if possible by extracting state transition helpers from `run_app`.
3. Fix the env-sensitive config tests before relying on CI in secret-bearing environments.
4. Complete the Activity parser variants or downgrade the code comment/docs to match the implemented subset.
5. Re-run:

```bash
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets
YT_API_KEY=from_env cargo test config::tests::test_config_save_and_load -- --nocapture
```

## Confidence

Confidence: 89/100. The findings are based on staged source inspection and local verification commands. Confidence is lower than 95 because the TUI event-flow issues were reasoned from code paths rather than exercised in an interactive terminal session.
