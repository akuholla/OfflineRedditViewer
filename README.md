# reddit-extract

Turn Reddit posts into clean, consistent JSON files you can process further: the post (title, author, time, score, flair, plain-text body, links, images, videos) and every comment with its author, time and score. Images are downloaded alongside. Every file follows the same template, so downstream code can rely on its shape.

It comes with a one-click browser extension for capturing posts, a background watcher that processes them automatically, and a local web app for browsing what you have collected.

## How it fits together

```
 Brave / Chrome                    Downloads/reddit-captures/            output/2026-12-21/
┌────────────────────┐  click   ┌──────────────────────────┐  watcher  ┌───────────────────────────────┐
│ Reddit post page   │ ───────▶ │ <sub>_<id>_<time>.json   │ ────────▶ │ <sub>_<id>_<postdate>.json    │
│ + Reddit Capture   │          │ (raw capture)            │ (deleted  │ <sub>_<id>_<postdate>_images/ │
│   extension        │          └──────────────────────────┘  after)   └───────────────┬───────────────┘
└────────────────────┘                                                                 │
                                                          reddit-extract --serve ◀─────┘
                                                          http://127.0.0.1:7878
```

1. **Capture:** on a Reddit post, click the extension's button. It saves the post and all its comments (including "load more" threads) to `Downloads/reddit-captures/`.
2. **Process:** the watcher, running in the background, turns each capture into the template JSON, downloads the images, files the result under the date it was processed, and deletes the capture.
3. **Browse:** `reddit-extract --serve` opens a Mac-style app to read everything in `output/`.

## Requirements

- macOS. The background watcher uses a macOS launch agent; the CLI is plain Rust but has only been tested on macOS.
- [Rust](https://rustup.rs) to build (`cargo`)
- Brave or Chrome for the capture extension

## Quick start

From the project folder:

1. **Build**

   ```bash
   cargo build --release
   ```

2. **Install the extension** (once)
   1. Open `brave://extensions` (Chrome: `chrome://extensions`).
   2. Turn on **Developer mode** (top right).
   3. Click **Load unpacked** and choose this project's `browser-extension` folder.
   4. Pin it: puzzle-piece icon in the toolbar, then the pin next to "Reddit Capture for reddit-extract".
   5. If the browser asks where to save each download, turn that off in Settings > Downloads.

3. **Start the background watcher** (once; it then starts at every login)

   ```bash
   scripts/install-watcher.sh
   ```

4. **Capture a post:** open any Reddit post and click the extension's button. A notification confirms it; a few seconds later the result is in `output/<today>/`.

5. **Browse your library**

   ```bash
   ./target/release/reddit-extract --serve
   ```

   Then open http://127.0.0.1:7878.

## Capturing posts

Click the button on any post (`reddit.com/r/<sub>/comments/<id>/...`, including old.reddit.com). The extension:

- fetches the post and its comments from Reddit in your own browser session, then also loads the "load more comments" and "continue this thread" parts, pausing 1 second between requests, up to 150 requests per post;
- saves the result to `Downloads/reddit-captures/<subreddit>_<post id>_<time>.json`;
- reports the result in a desktop notification and on its toolbar badge:

| Badge | Meaning |
|---|---|
| `…` | Working (big threads take a while) |
| `✓` | Saved |
| `!` | Saved, but some "load more" parts failed (the reasons are in the file and in the output's `warnings`) |
| `✗` | Nothing saved; the notification, or hovering over the button, gives the reason |
| `?` | The current tab is not a Reddit post |

It only acts when you click it, on the tab you are viewing. After changing anything in `browser-extension/`, click the reload arrow on its card in `brave://extensions`.

## The background watcher

`scripts/install-watcher.sh` runs `reddit-extract --watch` as a macOS launch agent: it starts now and at every login, with no terminal needed. For each new file in `Downloads/reddit-captures/` it:

- writes `output/<processing date YYYY-MM-DD>/<subreddit>_<post id>_<post date YYYYMMDD>.json` and downloads the images into the `_images` folder beside it;
- deletes the capture once its output is written;
- moves a capture it cannot process to `Downloads/reddit-captures/failed/` and logs why.

To write somewhere other than this project's `output/` folder, pass the folder to the script: `scripts/install-watcher.sh ~/Documents/reddit`.

| Task | Command |
|---|---|
| Check it is running | `launchctl print gui/$(id -u)/local.reddit-extract.watcher \| grep state` |
| Follow its log live (Ctrl-C to stop following) | `tail -f ~/Library/Logs/reddit-extract.log` |
| Restart it (e.g. after rebuilding) | `launchctl kickstart -k gui/$(id -u)/local.reddit-extract.watcher` |
| Stop it and remove it from login | `scripts/uninstall-watcher.sh` |
| Install it again | `scripts/install-watcher.sh` |

Run the `scripts/` commands from the project folder.

To run the watcher in a terminal instead, uninstall the background one first so two watchers do not compete for the same files, then:

```bash
./target/release/reddit-extract --watch --output-dir output
```

## Browsing your library

```bash
./target/release/reddit-extract --serve
```

Open http://127.0.0.1:7878. It is a three-column app laid out like Mail, following Apple's Human Interface Guidelines:

- **Sidebar:** All Posts, posts by processing date, posts by subreddit.
- **List:** search as you type (⌘F), sort by date processed, date posted, comments or score; ↑/↓ moves between posts.
- **AI Summary:** an overview, key points and what commenters say, written on request by Claude (see [AI summaries](#ai-summaries)).
- **Post:** title, stats, body, links, and images (click one for a full-size viewer; ←/→ to move, Esc to close). Buttons open the post on Reddit or show its JSON.
- **Comments:** threaded, with OP and moderator badges. Collapse a thread with its triangle, re-sort with Thread / Top / Newest, and search inside them with Find.

New captures appear within 10 seconds while it is open. It follows your Mac's light or dark mode and adapts to narrow windows.

It only accepts connections from your own Mac and only serves files inside the output folder. The only files it writes are AI summaries and summary requests, and only when you click for one. Options: `--port N` (default 7878) and `--output-dir DIR` (default `output`). Stop it with Ctrl-C.

## Output

```
output/
└── 2026-12-21/                                  ← date the capture was processed
    ├── stockstobuytoday_1ypy18o_20261221.json   ← <subreddit>_<post id>_<post date>
    └── stockstobuytoday_1ypy18o_20261221_images/
        └── 001_post_media.jpg
```

Each JSON file has this shape (abridged):

```json
{
  "schema_version": "1.1",
  "source":   { "url": "...", "fetched_at": "2026-12-21T17:31:05Z", "fetch_method": "local_file", "page_format": "reddit_api" },
  "post": {
    "id": "t3_1ypy18o", "title": "...", "author": "...", "subreddit": "stockstobuytoday",
    "created_utc": "2026-12-21T04:39:03Z", "score": 144, "upvote_ratio": 0.77, "num_comments": 383,
    "flair": "Discussion", "body_text": "plain text, no formatting", "links": ["https://..."],
    "images": [{ "url": "https://i.redd.it/...", "origin": "post_media",
                 "local_path": "stockstobuytoday_1ypy18o_20261221_images/001_post_media.jpg",
                 "download_status": "downloaded", "error": null }],
    "videos": []
  },
  "comments": [
    { "id": "t1_abc", "parent_id": "t3_1ypy18o", "depth": 0, "author": "...", "is_submitter": false,
      "created_utc": "...", "score": 12, "body_text": "...", "links": [], "images": [] }
  ],
  "stats":    { "comments_extracted": 365, "comments_reported": 383, "unexpanded_comment_threads": 0,
                "images_found": 1, "images_downloaded": 1 },
  "warnings": []
}
```

- **Comments** are one flat list in thread order. `parent_id` (a `t3_…` post id or a `t1_…` comment id) and `depth` rebuild the tree.
- **Text** is plain: no markdown, HTML or styling. Links found in the text are listed separately in `links`.
- **Times** are ISO 8601 in UTC.
- **Images:** `local_path` is relative to the JSON file's folder; `download_status` is `downloaded`, `failed` (with `error`) or `skipped`.
- **Comment counts:** `comments_reported` is Reddit's own figure. It includes deleted comments and can lag behind, so it rarely matches `comments_extracted` exactly.

### The template

[template/output.schema.json](template/output.schema.json) is the output template, as a JSON Schema. Every run is checked against it before anything is written, so every file has the same keys in the same order; a value the source does not carry is `null` or `[]`. Print it with `reddit-extract --print-template`. To change it, edit the schema and `src/model.rs` together and bump `schema_version`.

## AI summaries

Every post in the library has an **AI Summary** card under its stats: a short overview, the key points, and what the commenters say. Summaries are written only when you ask, and are saved beside the post as `<post>.summary.json` (format: [template/summary.schema.json](template/summary.schema.json)), so they work offline once written. A ✦ Summary tag in the post list shows which posts have one.

There are three ways to get one. The first two need no API key.

### 1. Ask the Claude desktop app (no key needed)

1. In the library, open a post and click **Ask Claude Desktop** (or, on a queued post, **Queue All Without Summary** to queue every post that has none). The app writes a request file into `output/_summary_requests/`. Each file holds the post, its comments and the exact instructions.
2. In the Claude desktop app, start a session with this project folder connected and say what the card shows, for example:

   > Summarize the queued Reddit posts: follow the instructions in each .md file in output/_summary_requests/ and write the summary files they ask for.

3. Claude writes `<post>.summary.json` beside each post. The open library picks it up within a few seconds and removes the request file.

### 2. Copy and paste with any Claude chat (no key, no folder access)

Click **Copy Prompt**, paste it into any Claude chat (desktop, web or mobile), copy Claude's answer, click **Paste Reply…** and save. The prompt asks for a small JSON reply; plain text is accepted too and becomes the overview. From a terminal, `reddit-extract --summary-prompt <post.json> | pbcopy` copies the same prompt.

### 3. Call an LLM directly (when you have a key)

With a provider set up, the card gets a **Summarize Now** button, and `reddit-extract --summarize` works from the terminal. Copy `summary_config.example.json` to `summary_config.json` (git-ignored) and set `provider` to one of these:

| Provider | Config | Notes |
|---|---|---|
| Claude API | `{ "provider": "anthropic", "model": "claude-opus-5-5", "effort": "medium" }` | Uses `ANTHROPIC_API_KEY` from the environment, or a sign-in made with `ant auth login`. Set `"api_key_env"` to read another variable. Needs a build with the API compiled in (below). |
| NVIDIA (build.nvidia.com) | `{ "provider": "nvidia", "model": "nvidia/nemotron-3-ultra-550b-a55b" }` | Uses `NVIDIA_API_KEY` from the environment. `model` is the ID shown on the model's page at build.nvidia.com (its "View Code" example); `reddit-extract --summary-models` lists the ones your key can use. Built in; no extra build step. Switch models any time from the **Model** menu on the summary card; the choice is saved to `summary_config.json`. |
| Google Gemini | `{ "provider": "gemini", "model": "gemini-3.8-flash" }` | Uses `GEMINI_API_KEY` from the environment (get a key at aistudio.google.com). Talks to Gemini's OpenAI-compatible endpoint; built in, no extra build step. The **Model** menu lists the Gemini models your key can use. Thinking is set to `"reasoning_effort": "low"` and `max_tokens` to 16384 by default; change either in the config. |
| Other OpenAI-style APIs | `{ "provider": "openai-compatible", "base_url": "https://openrouter.ai/api/v1", "model": "...", "api_key_env": "OPENROUTER_API_KEY" }` | Any service with `/v1/chat/completions`: OpenRouter, Groq, a local Ollama (`http://localhost:11434/v1`, no key needed) and others. Key from `OPENAI_API_KEY` unless `api_key_env` names another variable. |
| Any command | `{ "provider": "command", "command": ["claude", "-p"], "label": "Claude Code" }` | Runs the program, writes the prompt to its stdin and reads the reply from stdout. Works with the Claude Code CLI (`claude -p`), or a script for another LLM. `"timeout_secs"` defaults to 600. |
| Off | `{ "provider": "none" }` | Only the Claude desktop and copy-paste routes. |

Keep keys out of the config file where you can: put them in your shell profile, for example `echo 'export NVIDIA_API_KEY=nvapi-...' >> ~/.zshrc` (or `GEMINI_API_KEY` for Gemini), open a new terminal, and start `--serve` from it. If you'd rather keep the key in `summary_config.json` (git-ignored), add `"api_key": "nvapi-..."` to it.

With no config file, `ANTHROPIC_API_KEY` alone turns on the Claude API provider. The file can also live at `~/.config/reddit-extract/summary.json`, or be named with `--summary-config FILE`.

The Claude API client is left out of the default build because it needs Rust 1.94.1 or later. To include it:

```bash
rustup update
cargo build --release --features anthropic-api
```

Then start `--serve` from a terminal where the key is set (`export ANTHROPIC_API_KEY=...`), or sign in once with `ant auth login`. The request uses Claude Opus 5.5 at medium effort, with Anthropic's server-side fallback so a request that a safety filter declines is retried on another model.

From the terminal:

```bash
./target/release/reddit-extract --summarize output/2026-12-21/<post>.json   # one post
./target/release/reddit-extract --summarize queued                          # posts queued in the library
./target/release/reddit-extract --summarize missing                         # every post without a summary
```

A new provider is one Rust type: implement `Provider` in `src/summary/provider.rs` and add its name in `load()`.

## Other ways to get a post

The extension is the everyday route. The CLI also accepts:

| Source | Command | Notes |
|---|---|---|
| Extension capture, one file | `reddit-extract --json <file>` | Same result as the watcher, without deleting the file. |
| Saved post JSON | `reddit-extract --json <file>` | Open the post URL with `.json?limit=500&raw_json=1` added, and save it. No "load more" threads. |
| Saved web page | `reddit-extract <url> --html <file>` | File > Save Page As..., "Webpage, HTML only". Only the comments shown on the page; no `upvote_ratio`. |
| Reddit API | `reddit-extract <url> --api` | Fetches everything, including "load more" threads. Needs an approved API app (below). |
| Direct download | `reddit-extract <url> --web` | Reddit usually answers programs with a bot check; the CLI then stops and says so. |

With no source option, the CLI uses the API if credentials are set up, otherwise a direct download.

### API credentials (optional)

Reddit currently restricts new API apps, so this may not be available to you. If it is:

1. Signed in to Reddit, open https://www.reddit.com/prefs/apps and click "create another app".
2. Choose type **script**, give it any name, and use `http://localhost:8080` as the redirect URI.
3. Copy `reddit_credentials.example.json` to `reddit_credentials.json` and fill in the client id (the string under the app name), the secret and your username. That file is git-ignored.

The environment variables `REDDIT_CLIENT_ID`, `REDDIT_CLIENT_SECRET` and `REDDIT_USERNAME` work too, as do `~/.config/reddit-extract/credentials.json` and `--credentials FILE`. Your Reddit password is never needed: the CLI uses application-only OAuth. Free use is limited to roughly 100 requests a minute, and the CLI waits when the limit runs low. `--no-expand` skips the extra requests for "load more comments".

## Command reference

```
reddit-extract [OPTIONS] [URL]
```

| Option | What it does |
|---|---|
| `URL` | The post's URL. Optional with `--json`, `--watch` and `--serve`. |
| `--json FILE` | Read an extension capture or a saved post `.json`. |
| `--html FILE` | Read a saved web page (new or old Reddit). |
| `--api` | Use the Reddit API (needs credentials). |
| `--web` | Download the web page directly. |
| `--watch [DIR]` | Keep running and process every capture saved into DIR (default `~/Downloads/reddit-captures`). |
| `--serve` | Start the library web app. |
| `--port N` | Port for `--serve` (default 7878). |
| `-o, --output FILE` | Write to this exact path instead of the default. |
| `--output-dir DIR` | Root folder for output (default `output`). |
| `--no-images` | Record image URLs without downloading them. |
| `--no-expand` | API mode: skip "load more comments" requests. |
| `--credentials FILE` | API credentials file. |
| `--print-template` | Print the output template and exit. |
| `--summarize TARGET` | Write AI summaries with the configured LLM: a post `.json`, `queued` or `missing`. |
| `--summary-prompt FILE` | Print the summary prompt for a post, to paste into a Claude chat. |
| `--summary-models` | List the models an OpenAI-style provider (such as `nvidia` or `gemini`) offers to your key. |
| `--summary-config FILE` | LLM settings for summaries (default `summary_config.json`, then `~/.config/reddit-extract/summary.json`). |

## Troubleshooting

| Problem | What to do |
|---|---|
| Clicked the button, but nothing appears in `output/` | Check the notification or the badge. If the capture saved, check the watcher is running and read `~/Library/Logs/reddit-extract.log`. |
| A capture landed in `reddit-captures/failed/` | The log says why. Fix the cause, move the file back into `reddit-captures/`, and the watcher retries it. |
| The log says "Operation not permitted" | macOS is blocking access to Downloads. System Settings > Privacy & Security > Full Disk Access > + > `target/release/reddit-extract`, then restart the watcher. |
| The badge shows `✗` | The reason is in the notification. Reloading the Reddit page and clicking again often helps. |
| Captures save somewhere else | The browser is asking where to save, or uses a different downloads folder. Point it at `~/Downloads` and turn off "Ask where to save each file". |
| `--serve` says the port is in use | Another copy is already running; open http://127.0.0.1:7878, or pick another port with `--port`. |
| A summary never appears after "Ask Claude Desktop" | Claude needs this project folder connected and must write the file named in the request. The card shows the error if the file it wrote doesn't match the template; ask Claude to fix it, or use Copy Prompt and Paste Reply. |
| NVIDIA answers 404 or 410 | That model isn't available to your key or was retired. Pick another in the summary card's **Model** menu. |
| "Summarize Now" is missing | No LLM provider is set up; `--serve` prints which one it found (or why none) when it starts. |
| Changes to the code have no effect | Rebuild with `cargo build --release`, restart the watcher, and reload the extension in `brave://extensions`. |

## Project layout

```
src/
  main.rs           command line, output writing, watch mode
  api.rs            Reddit API client and the reader for captures / saved .json
  parse/            HTML parsers: shreddit.rs (www.reddit.com), old.rs (old.reddit.com)
  text.rs           HTML → plain text, links and images
  fetch.rs          page and image downloads
  serve.rs          local server for the library app
  summary.rs        AI summaries: prompt, request files, reading replies, saving
  summary/provider.rs  LLM providers (Claude API, NVIDIA, Gemini and other OpenAI-style APIs, any command)
  model.rs          output types (mirror the template)
web/index.html      the library app (built into the binary)
browser-extension/  the Reddit Capture extension
template/           output.schema.json (the output template), summary.schema.json
scripts/            install / uninstall the background watcher
tests/fixtures/     sample pages and captures used by the tests
```

## Development

```bash
cargo test
```

The tests cover HTML-to-text conversion, timestamp parsing, URL handling, API and capture parsing (thread order, depth, merging "load more" parts) the library server's path safety, and AI summaries (prompt building, reading replies, the summary template). The HTML page parsers have no automated tests yet; check them by hand with the sample pages:

```bash
./target/release/reddit-extract "https://www.reddit.com/r/testsub/comments/abc123/x/" --html tests/fixtures/shreddit_sample.html --no-images -o /tmp/sample.json
``` After changing `web/index.html` or anything in `src/`, rebuild and restart the watcher.

## Limits

- Captures and saved files hold what Reddit returned at that moment. Deleted and removed comments appear as `[deleted]` / `[removed]` when Reddit still lists them.
- The extension stops after 150 requests per post. Threads still unloaded after that are counted in `stats.unexpanded_comment_threads`.
- Saved web pages (`--html`) only hold the comments shown on the page and carry no `upvote_ratio`.
- Videos are recorded as URLs, not downloaded.
