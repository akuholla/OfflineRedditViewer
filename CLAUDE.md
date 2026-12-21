# CLAUDE.md — reddit-extract

Context for Claude sessions working on this project. User-facing docs are in [README.md](README.md); this file records what a new session needs that the README does not: current state, decisions already made, conventions and traps.

## What this is

A Rust CLI (`reddit-extract`) that turns Reddit posts into JSON files following a fixed template, plus:

- `browser-extension/`: a Manifest V3 Brave/Chrome extension ("Reddit Capture for reddit-extract", v0.2.0) that captures the open post with one click;
- `--watch`: processes captures as they land, run in the background by a macOS launch agent;
- `--serve`: a local web app (`web/index.html`) for browsing the output, styled after Apple's HIG;
- AI summaries of each post, written on request (see below).

The workflow the user relies on day to day: **click the extension → watcher processes `~/Downloads/reddit-captures/` → result in `output/<processing date>/` → browse with `--serve`.**

## Current state (2026-12-21)

- Two commits on `master`; no remote and nothing pushed.
- The launch agent `local.reddit-extract.watcher` is installed and running. It runs `target/release/reddit-extract --watch ~/Downloads/reddit-captures --output-dir <project>/output` and logs to `~/Library/Logs/reddit-extract.log`.
- The extension is loaded unpacked in the user's Brave from `browser-extension/`.
- `output/` holds the user's real captures (git-ignored). Never delete or rewrite them.
- Template `schema_version` is **1.1** (1.1 added `post.upvote_ratio`).
- There are no Reddit API credentials. Reddit refused to create an app for the user ("max clients reached") and is restricting new API access. API mode is built but has **never run against the live API**.
- Not yet done (offered, not requested): starting `--serve` at login as a second launch agent.
- AI summaries added 2026-12-21. The user has **no LLM API key**; the Claude desktop app route is the main one. The user's Mac has Rust 1.89, so the default build leaves the Claude API client out (`--features anthropic-api` needs 1.94.1+). The Claude API provider has been compiled and reached the API (401 with a fake key) but never run with a real key.

## Decisions already made (do not reopen without the user)

- **Rust**, with a flat comment list (`parent_id` + `depth`), plain text only (no markdown or styling), images downloaded, and the JSON Schema in `template/` as the template, not a config file.
- **No bot-check circumvention.** Reddit answers programs with a JS proof-of-work page on www.reddit.com and a login wall on old.reddit.com. Do not write code that solves the challenge, use headless or automated browsers to fetch Reddit, spoof browser fingerprints, or scrape from scripts. `--web` detects the block and stops with instructions. Data comes from the user's own browser session (the extension, only when they click) or the official API.
- **The extension acts only on a user click**, in the tab they are viewing. Requests run in the page context with a 1 s pause between them and a cap of 150 per post. Do not make it capture automatically or in bulk.
- **The watcher deletes a capture once its output is written**; failures move to `reddit-captures/failed/`. Output is grouped by **processing date** (local time): `output/YYYY-MM-DD/<sub>_<id>_<post date YYYYMMDD>.json` plus a `_images/` folder.
- **`--serve` binds to 127.0.0.1 only** and only serves files inside the output folder (`safe_join`). Keep it that way.
- **Devvit was ruled out:** it runs inside Reddit and can't write local files.
- **AI summaries are on demand only**, never automatic. Main route without a key: the app writes a self-contained request file to `output/_summary_requests/`, the person asks the Claude desktop app (folder connected) to process it, and Claude writes `<post>.summary.json` beside the post. Copy prompt / paste reply is the fallback. A direct LLM call is pluggable (`Provider` trait): `anthropic` (official Rust SDK, behind the `anthropic-api` feature) `nvidia` / `gemini` / `openai-compatible` (plain reqwest to /chat/completions; strips `<think>` blocks), and `command` (any CLI on stdin/stdout, e.g. `claude -p`). OpenAI-style providers can switch models at runtime (Model menu on the summary card; POST /api/summary/model rewrites "model" in the config file). The user has an NVIDIA build.nvidia.com key (added 2026-12-21); keys go in env vars (NVIDIA_API_KEY, GEMINI_API_KEY), never in chat. Gemini support added 2026-12-21 via its OpenAI-compatible endpoint (sends reasoning_effort low, max_tokens 16384); tested only against a fake server.

## Architecture

```
src/main.rs         CLI (clap), source selection, write_output() (template fill, image download,
                    schema validation, file write), watch loop
src/api.rs          Reddit API client (application-only OAuth, rate-limit aware, "more" expansion);
                    from_listing() for /comments/<id> JSON; from_saved() for plain .json OR
                    extension capture bundles ("format": "reddit-extract-capture/1")
src/parse/          HTML parsers: shreddit.rs (www.reddit.com <shreddit-post>/<shreddit-comment>),
                    old.rs (old.reddit.com div.thing); mod.rs picks one and holds helpers
src/text.rs         HTML fragment -> plain text + links + image URLs
src/fetch.rs        URL validation, page fetch with block detection, image download
src/serve.rs        tiny_http server: /, /api/posts, /files/<path>, /api/summary* (GET state/prompt;
                    POST request/cancel/paste/generate). Checks Host on every request; POSTs must be
                    JSON and same-origin. Generation runs on a thread; jobs tracked in memory
src/summary.rs      summary prompt (material: post + highest-scored comments within ~100k chars, shown
                    in thread order), request-file text, lenient reply parser, save + validate
src/summary/provider.rs  Provider trait; config from summary_config.json / ~/.config/reddit-extract/summary.json
src/model.rs        output structs; field order mirrors the schema
web/index.html      library app; embedded with include_str!, so rebuild after editing it
template/output.schema.json   the output template; embedded with include_str!
template/summary.schema.json  the summary file template (format "reddit-extract-summary/1"); embedded
```

Every source returns `model::Parsed`; `write_output()` turns it into the template, validates it against the embedded schema (`jsonschema` crate) and writes it. Comments are put into thread order with depth recomputed in `api::Building::finish()`.

### Capture bundle format (extension → CLI)

```json
{ "format": "reddit-extract-capture/1", "post_url": "...", "captured_at": "...",
  "listing": [ <post listing>, <comment listing> ],     // /comments/<id>.json as Reddit returns it
  "more":    [ <t1/more things from /api/morechildren> ],
  "threads": [ { "parent_id": "t1_...", "listing": <listing from /comments/<id>/_/<comment>.json> } ],
  "unexpanded": 0, "requests": 3, "errors": [], "comment_count": 7 }
```

If you change this shape, bump the format version and teach `api::from_saved()` both versions.

## Conventions

- **Changing the output template:** edit `template/output.schema.json` and `src/model.rs` together (same field names and order; `additionalProperties: false` everywhere), bump `SCHEMA_VERSION` in `model.rs` and the `const` in the schema, and update the README's example. HTML-only or API-only fields are nullable.
- `serde_json` uses `preserve_order`, so key order in the output follows the struct field order. Keep it.
- IDs are Reddit fullnames: `t3_…` for posts, `t1_…` for comments. A top-level comment's `parent_id` is the post's `t3_…`.
- Summaries: `<post stem>.summary.json` beside the post. `post_files()` in serve.rs skips `*.summary.json`, `_images` folders and `_`/`.`-prefixed folders; keep that so summaries and requests never show up as posts. Changing the summary shape means bumping the format and keeping the reader lenient: Claude desktop writes these files by hand.
- Times are RFC 3339 UTC with seconds (`2026-12-21T04:39:03Z`), produced by `parse::norm_time()` or chrono.
- **Web app:** build the DOM with the `h()` helper, which sets text with `textContent`. Never insert Reddit content as HTML, and only use http(s) links (`safeHref`). Follow the installed `hig-*` skills for UI changes.
- **Commits:** end messages with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Commit only when asked.

## Build, test, run

```bash
cargo build --release          # binary: target/release/reddit-extract
cargo test                     # 10 unit tests (text, times, URLs, API listing, capture merge, serve path safety, summaries, providers)
cargo build --release --features anthropic-api   # with the Claude API client (Rust 1.94.1+)
./target/release/reddit-extract --serve                         # http://127.0.0.1:7878
./target/release/reddit-extract --json tests/fixtures/capture_sample.json --no-images -o /tmp/x.json
./target/release/reddit-extract "https://www.reddit.com/r/testsub/comments/abc123/x/" \
    --html tests/fixtures/shreddit_sample.html --no-images -o /tmp/y.json
```

`.claude/launch.json` has a `reddit-library` config for previewing `--serve` in the browser pane.

**After changing code, the running pieces don't update on their own:**

- watcher: rebuild, then `launchctl kickstart -k gui/$(id -u)/local.reddit-extract.watcher`;
- extension: the user must click reload on its card in `brave://extensions` (you can't do that for them);
- `--serve`: restart it (the HTML is compiled in).

Do not run a second `--watch` on `~/Downloads/reddit-captures` while the launch agent is running; they would race for the same files. Use a scratch folder for tests (`--watch <tmpdir> --output-dir <tmpdir>`).

## Traps and known gaps

- **The HTML parsers (`parse/shreddit.rs`, `parse/old.rs`) were written from knowledge of Reddit's markup and tested only on hand-made fixtures, never a real saved page.** The shreddit attribute names (`created-timestamp`, `thingid`, `parentid`, `slot="comment"`, `faceplate-partial` …) may need fixing on real input.
- Reddit's `num_comments` includes deleted comments and lags, so `comments_extracted` is often a little lower, or sometimes higher. That is expected; the app labels it "Reddit shows N".
- macOS may block the launch agent from reading Downloads ("Operation not permitted" in the log). The fix is Full Disk Access for the binary; it wasn't needed on this Mac.
- Brave must save straight to `~/Downloads`. If "Ask where to save each file" is on, captures may land elsewhere.
- To test summaries without a key, use a `command` provider pointing at a script that prints a JSON reply, with a scratch `--output-dir`.
- One early capture arrived named `rattle.json`, not with the extension's naming. The watcher accepts any `*.json`, so this is harmless.

## Environment notes

- `gh` is not installed; use `git` directly.
- These skills are installed in `~/.claude/skills/` and relevant here: the `hig-*` set (Apple HIG, from raintree-technology/apple-hig-skills), plus `frontend-design`, `web-design-guidelines`, `impeccable-design-polish`, `animate`, `motion-design`, `ui-animation`, `gsap-*`, `data-report` and `frame-data-chart-nyt` (from nexu-io/open-design). The HIG skills suggest running `npx hig-doctor`; don't run it without asking, since it downloads and executes an npm package.
