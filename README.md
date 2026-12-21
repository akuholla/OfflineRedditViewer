# reddit-extract

CLI that turns a Reddit post page into one JSON file: post (title, author, time, score, flair, body as plain text, links, images, videos) and every comment on the page as a flat list (`parent_id` and `depth` rebuild the tree). Images are downloaded next to the JSON.

## Build

```bash
cargo build --release
```

## Use

```bash
./target/release/reddit-extract "https://www.reddit.com/r/<sub>/comments/<id>/<slug>/"
```

## One-click capture (Brave / Chrome)

Reddit no longer grants new API access, so the everyday workflow is: open a post in your browser, click one button, and let the CLI turn the saved capture into the template JSON with images.

**Install the extension (once):**
1. In Brave open `brave://extensions` (Chrome: `chrome://extensions`).
2. Turn on **Developer mode** (top right).
3. Click **Load unpacked** and pick the `browser-extension` folder of this project.
4. Pin it: puzzle-piece icon in the toolbar > pin "Reddit Capture for reddit-extract".

**Capture:** on any post (`/r/<sub>/comments/<id>/...`) click the button. A desktop notification says whether it worked (the badge also shows `✓`, `!` = saved with problems, or `✗` = failed). It fetches the "load more comments" and "continue this thread" parts too, pausing 1 s between requests, up to 150 requests per post. Files go to `Downloads/reddit-captures/`. If Brave asks where to save each file, turn off Settings > Downloads > "Ask where to save each file".

**Process captures in the background (once):**

```bash
scripts/install-watcher.sh
```

This starts `reddit-extract --watch` as a macOS launch agent that also starts at every login. Each new capture becomes `output/<processing date YYYY-MM-DD>/<subreddit>_<post id>_<post date YYYYMMDD>.json` plus its `_images` folder, and the capture file is deleted. A capture that cannot be processed moves to `Downloads/reddit-captures/failed/`. Log: `~/Library/Logs/reddit-extract.log`. Pass another output folder as the script's argument if you like. If the log shows "Operation not permitted", allow the program to read Downloads: System Settings > Privacy & Security > Full Disk Access > + > `target/release/reddit-extract`.

### Managing the background watcher

Once installed, the watcher runs on its own and starts at every login; there is nothing to start by hand.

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

To process one capture by hand: `./target/release/reddit-extract --json <file>`.

## Browse your library

```bash
./target/release/reddit-extract --serve
```

Then open http://127.0.0.1:7878. A Mac-style three-column app (following Apple's Human Interface Guidelines) to browse everything in `output/`:

- **Sidebar:** All Posts, posts by processing date, posts by subreddit.
- **List:** search as you type (⌘F), sort by date processed, date posted, comments or score; ↑/↓ to move between posts.
- **Post:** title, stats, body, images (click for a full-size viewer; ←/→ and Esc), links, and threaded comments you can collapse, re-sort (Thread / Top / Newest) and search.
- New captures appear within 10 seconds while it is open. Follows your Mac's light or dark mode.

It listens on your machine only. Options: `--port N` (default 7878), `--output-dir DIR` (default `output`). Stop it with Ctrl-C.

## Other sources

| Mode | How | Notes |
|---|---|---|
| **API** (default when credentials exist) | `--api` | Every comment, plus `upvote_ratio`. Needs an approved Reddit API app. |
| Saved JSON | `--json FILE` | An extension capture, or the post URL with `.json` added, saved from the browser. |
| Saved web page | `--html FILE` | File > Save Page As..., "Webpage, HTML only". Only the comments on the page. |
| Web page download | `--web` | Reddit usually answers programs with a bot check; the CLI then stops and says so. |

### API credentials (one-time setup)

1. Signed in to Reddit, open https://www.reddit.com/prefs/apps and click "create another app".
2. Choose type **script**, give it any name, and use `http://localhost:8080` as the redirect URI.
3. Copy `reddit_credentials.example.json` to `reddit_credentials.json` and fill in the client id (the string under the app name), the secret and your username. That file is git-ignored. Environment variables `REDDIT_CLIENT_ID`, `REDDIT_CLIENT_SECRET`, `REDDIT_USERNAME` work too, and so does `~/.config/reddit-extract/credentials.json` or `--credentials FILE`.

Your Reddit password is never needed: the CLI uses application-only OAuth. Reddit may require approval before new API apps work, and limits free use to roughly 100 requests a minute; the CLI waits when the limit runs low. `--no-expand` skips the extra requests for "load more comments".

Options: `-o FILE` output path, `--output-dir DIR` (default `output`), `--no-images`, `--print-template`.

Default output: `output/<processing date YYYY-MM-DD>/<subreddit>_<post id>_<post date YYYYMMDD>.json` and images in `<same name>_images/` beside it.

## Template

[template/output.schema.json](template/output.schema.json) is the output template (JSON Schema). Every run is validated against it before the file is written, so every file has the same keys in the same order; missing values are `null` or `[]`. Change the template and `src/model.rs` together, and bump `schema_version`.

## Limits

- HTML and saved-JSON modes capture only the comments present in the file; "load more comments" threads are counted in `stats.unexpanded_comment_threads`. API mode fetches them.
- `upvote_ratio` comes only from the API; it is null for HTML pages.
