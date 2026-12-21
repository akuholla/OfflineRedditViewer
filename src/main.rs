mod api;
mod fetch;
mod model;
mod parse;
mod serve;
mod summary;
mod text;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::Parser;

use model::{Image, Output, Parsed, Source, Stats, SCHEMA_VERSION};

/// The output template. Every result is checked against it before it is written.
const SCHEMA: &str = include_str!("../template/output.schema.json");

/// Extract a Reddit post (title, body, author, time, comments, images) into a JSON file.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// Reddit post URL, e.g. https://www.reddit.com/r/rust/comments/abc123/title/
    /// (optional with --json: the file names its post)
    #[arg(required_unless_present_any = ["print_template", "json", "watch", "serve", "summarize", "summary_prompt", "summary_models"])]
    url: Option<String>,

    /// Use Reddit's API (needs credentials; see README). This is the default when credentials are found
    #[arg(long, conflicts_with_all = ["web", "html", "json", "watch"])]
    api: bool,

    /// Download the web page instead of using the API
    #[arg(long, conflicts_with_all = ["html", "json", "watch"])]
    web: bool,

    /// Parse this saved HTML page instead of downloading anything
    #[arg(long, value_name = "FILE", conflicts_with_all = ["json", "watch"])]
    html: Option<PathBuf>,

    /// Parse a saved JSON file: a browser-extension capture, or <post url>.json saved from the browser
    #[arg(long, value_name = "FILE", conflicts_with = "watch")]
    json: Option<PathBuf>,

    /// Keep running and process every capture saved into DIR (default ~/Downloads/reddit-captures).
    /// Processed captures are deleted; ones that fail move to DIR/failed
    #[arg(long, value_name = "DIR", num_args = 0..=1, default_missing_value = "~/Downloads/reddit-captures")]
    watch: Option<String>,

    /// Open a local web app for browsing the output folder
    #[arg(long, conflicts_with_all = ["api", "web", "html", "json", "watch"])]
    serve: bool,

    /// Port for --serve
    #[arg(long, default_value_t = 7878)]
    port: u16,

    /// API credentials file (default: ./reddit_credentials.json, then ~/.config/reddit-extract/credentials.json)
    #[arg(long, value_name = "FILE")]
    credentials: Option<PathBuf>,

    /// API mode: do not fetch "load more comments" / "continue this thread" stubs
    #[arg(long)]
    no_expand: bool,

    /// Output JSON path (default: <output-dir>/<processing date YYYY-MM-DD>/<subreddit>_<post id>_<post date YYYYMMDD>.json)
    #[arg(short, long, value_name = "FILE", conflicts_with = "watch")]
    output: Option<PathBuf>,

    /// Folder for the default output path
    #[arg(long, default_value = "output", value_name = "DIR")]
    output_dir: PathBuf,

    /// Record image URLs but do not download the images
    #[arg(long)]
    no_images: bool,

    /// Print the output template (JSON Schema) and exit
    #[arg(long)]
    print_template: bool,

    /// Write AI summaries with the configured LLM provider (see summary_config.example.json).
    /// TARGET is a post JSON file, `queued` (posts queued in the library app) or `missing` (every post without one)
    #[arg(long, value_name = "TARGET", conflicts_with_all = ["api", "web", "html", "json", "watch", "serve"])]
    summarize: Option<String>,

    /// Print the summary prompt for a post JSON file, to paste into any Claude chat
    #[arg(long, value_name = "FILE", conflicts_with_all = ["api", "web", "html", "json", "watch", "serve", "summarize"])]
    summary_prompt: Option<PathBuf>,

    /// List the models an OpenAI-compatible provider (such as nvidia) offers to your key, and exit
    #[arg(long)]
    summary_models: bool,

    /// LLM provider settings for summaries (default: ./summary_config.json, then ~/.config/reddit-extract/summary.json)
    #[arg(long, value_name = "FILE")]
    summary_config: Option<PathBuf>,
}

/// Where the data came from, ready to be written.
struct Got {
    parsed: Parsed,
    url: String,
    final_url: Option<String>,
    method: &'static str,
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    if cli.print_template {
        print!("{SCHEMA}");
        return Ok(());
    }
    if cli.serve {
        // A broken config should not stop the library from opening.
        let (provider, provider_error) = match summary::provider::load(cli.summary_config.as_deref()) {
            Ok(p) => (p, None),
            Err(e) => {
                eprintln!("warning: AI summaries via API are off: {e:#}");
                (None, Some(format!("{e:#}")))
            }
        };
        return serve::serve(&cli.output_dir, cli.port, provider, provider_error, cli.summary_config.clone());
    }
    if cli.summary_models {
        for m in summary::provider::list_models(cli.summary_config.as_deref())? {
            println!("{m}");
        }
        return Ok(());
    }
    if let Some(file) = &cli.summary_prompt {
        print!("{}", summary::chat_prompt(&summary::load_post(file)?));
        return Ok(());
    }
    if let Some(target) = &cli.summarize {
        return summarize(target, &cli);
    }
    if let Some(dir) = &cli.watch {
        return watch(&expand_home(dir), &cli);
    }
    let got = if let Some(path) = &cli.json {
        load_json(path, cli.url.as_deref())?
    } else {
        obtain(&cli)?
    };
    write_output(got, &cli, cli.output.clone())?;
    Ok(())
}

/// Download (API or web page) or read --html.
fn obtain(cli: &Cli) -> Result<Got> {
    let raw_url = cli.url.clone().expect("clap requires url here");
    let url = fetch::validate_url(&raw_url)?;
    if let Some(path) = &cli.html {
        let html = std::fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
        return Ok(Got { parsed: parse::parse(&html)?, url: raw_url, final_url: None, method: "local_file" });
    }
    let creds = if cli.web { None } else { api::Credentials::load(cli.credentials.as_deref())? };
    match creds {
        Some((creds, from)) => {
            let id = match fetch::post_id_from_url(&url) {
                Some(id) => id,
                None => api::resolve_post_id(&url)?,
            };
            eprintln!("Using the Reddit API (credentials from {from})");
            let mut client = api::Api::login(&creds)?;
            let parsed = api::fetch(&mut client, &id, &api::Options { expand: !cli.no_expand })?;
            eprintln!("{} API requests", client.requests);
            Ok(Got { parsed, url: raw_url, final_url: Some(format!("https://oauth.reddit.com/comments/{id}")), method: "api" })
        }
        None if cli.api => bail!(
            "--api needs credentials: set REDDIT_CLIENT_ID, REDDIT_CLIENT_SECRET and REDDIT_USERNAME, \
             or create reddit_credentials.json (see reddit_credentials.example.json)"
        ),
        None => {
            eprintln!("No API credentials found; downloading the web page instead");
            let page = fetch::fetch_page(&fetch::client()?, &url)?;
            Ok(Got { parsed: parse::parse(&page.html)?, url: raw_url, final_url: Some(page.final_url), method: "http" })
        }
    }
}

/// Read a saved JSON file (extension capture or plain <post>.json).
fn load_json(path: &Path, url_override: Option<&str>) -> Result<Got> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let doc: serde_json::Value = serde_json::from_str(&raw).with_context(|| format!("{} is not JSON", path.display()))?;
    let (parsed, file_url) = api::from_saved(&doc)?;
    let url = url_override
        .map(str::to_string)
        .or(file_url)
        .context("the file does not say which post it is; pass the post URL too")?;
    Ok(Got { parsed, url, final_url: None, method: "local_file" })
}

/// Fill the template, download images, validate and write. Returns the JSON path.
fn write_output(got: Got, cli: &Cli, output: Option<PathBuf>) -> Result<PathBuf> {
    let Got { parsed, url: raw_url, final_url, method } = got;
    let url = fetch::validate_url(&raw_url)?;
    let url_id = fetch::post_id_from_url(&url);
    let mut warnings = parsed.warnings;

    // The data must be the post the URL names.
    let page_id = parsed.post.id.trim_start_matches("t3_").to_string();
    if let Some(want) = &url_id {
        if !page_id.is_empty() && *want != page_id {
            bail!("the data is post {page_id}, but the URL names post {want}");
        }
    }

    let mut out = Output {
        schema_version: SCHEMA_VERSION,
        source: Source {
            url: raw_url.clone(),
            final_url,
            fetched_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            fetch_method: method,
            page_format: parsed.page_format,
        },
        post: parsed.post,
        comments: parsed.comments,
        stats: Stats::default(),
        warnings: Vec::new(),
    };

    // Output paths
    let json_path = output.unwrap_or_else(|| {
        let sub = out.post.subreddit.clone().unwrap_or_else(|| "reddit".into());
        let id = if page_id.is_empty() { url_id.clone().unwrap_or_else(|| "post".into()) } else { page_id.clone() };
        let date = out
            .post
            .created_utc
            .as_deref()
            .and_then(|t| t.get(0..10))
            .map(|d| d.replace('-', ""))
            .unwrap_or_else(|| chrono::Utc::now().format("%Y%m%d").to_string());
        let processed = chrono::Local::now().format("%Y-%m-%d").to_string();
        cli.output_dir.join(processed).join(format!("{}_{}_{}.json", safe(&sub), safe(&id), date))
    });
    let out_dir = json_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&out_dir).with_context(|| format!("could not create {}", out_dir.display()))?;
    let stem = json_path.file_stem().and_then(|s| s.to_str()).unwrap_or("post").to_string();
    let images_dir_name = format!("{stem}_images");

    // Images
    let total_images = out.post.images.len() + out.comments.iter().map(|c| c.images.len()).sum::<usize>();
    let mut downloaded = 0;
    if total_images > 0 && !cli.no_images {
        let client = fetch::client()?;
        let images_dir = out_dir.join(&images_dir_name);
        std::fs::create_dir_all(&images_dir)?;
        eprintln!("Downloading {total_images} image(s) to {}", images_dir.display());
        let mut n = 0;
        let mut get = |img: &mut Image, label: &str| {
            n += 1;
            let file_stem = format!("{n:03}_{label}");
            match fetch::download_image(&client, &img.url, &images_dir, &file_stem) {
                Ok(name) => {
                    img.local_path = Some(format!("{images_dir_name}/{name}"));
                    img.download_status = "downloaded";
                    downloaded += 1;
                }
                Err(e) => {
                    img.download_status = "failed";
                    img.error = Some(format!("{e:#}"));
                }
            }
        };
        for img in &mut out.post.images {
            let label = img.origin;
            get(img, label);
        }
        for c in &mut out.comments {
            let label = format!("comment_{}", safe(c.id.trim_start_matches("t1_")));
            for img in &mut c.images {
                get(img, &label);
            }
        }
        if downloaded == 0 {
            let _ = std::fs::remove_dir(&images_dir); // only removes it if empty
        }
        if downloaded < total_images {
            warnings.push(format!("{} of {total_images} image(s) could not be downloaded; see each image's error", total_images - downloaded));
        }
    }

    out.stats = Stats {
        comments_extracted: out.comments.len() as i64,
        comments_reported: out.post.num_comments,
        unexpanded_comment_threads: parsed.unexpanded_comment_threads,
        images_found: total_images as i64,
        images_downloaded: downloaded as i64,
    };
    if let Some(reported) = out.post.num_comments {
        if (out.comments.len() as i64) < reported {
            warnings.push(format!(
                "got {} of the {reported} comments Reddit reports (deleted ones and unexpanded threads are not counted the same way)",
                out.comments.len()
            ));
        }
    }
    out.warnings = warnings;

    // Validate against the template, then write.
    let value = serde_json::to_value(&out)?;
    validate(&value)?;
    let pretty = serde_json::to_string_pretty(&value)?;
    std::fs::write(&json_path, pretty + "\n").with_context(|| format!("could not write {}", json_path.display()))?;

    eprintln!(
        "Wrote {} ({} comments, {} of {} images downloaded)",
        json_path.display(),
        out.stats.comments_extracted,
        out.stats.images_downloaded,
        out.stats.images_found
    );
    for w in &out.warnings {
        eprintln!("warning: {w}");
    }
    Ok(json_path)
}

/// Process every *.json that appears in `dir`. A capture is deleted once its
/// output is written; one that fails moves to dir/failed. Runs until stopped.
fn watch(dir: &Path, cli: &Cli) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    let failed_dir = dir.join("failed");
    log(&format!("Watching {} (Ctrl-C to stop). Results go to {}", dir.display(), cli.output_dir.display()));
    // Last seen size per file; a file is processed once its size stops changing.
    let mut sizes: HashMap<PathBuf, u64> = HashMap::new();
    loop {
        let entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
            Ok(rd) => {
                let mut v: Vec<PathBuf> = rd
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "json"))
                    .collect();
                v.sort();
                v
            }
            Err(e) => {
                // e.g. macOS has not allowed this program to read the Downloads folder yet
                log(&format!("cannot read {}: {e}", dir.display()));
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
        };
        for path in entries {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if sizes.insert(path.clone(), size) != Some(size) || size == 0 {
                continue; // new or still growing; look again next round
            }
            sizes.remove(&path);
            log(&format!("Processing {}", path.display()));
            match load_json(&path, None).and_then(|got| write_output(got, cli, None)) {
                Ok(_) => {
                    if let Err(e) = std::fs::remove_file(&path) {
                        log(&format!("could not delete {}: {e}", path.display()));
                    }
                }
                Err(e) => {
                    log(&format!("error: {e:#}; moved to {}", failed_dir.display()));
                    let _ = std::fs::create_dir_all(&failed_dir);
                    let name = path.file_name().expect("file has a name");
                    if let Err(e) = std::fs::rename(&path, failed_dir.join(name)) {
                        log(&format!("could not move {}: {e}", path.display()));
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// --summarize: one file, the queued posts, or every post without a summary.
fn summarize(target: &str, cli: &Cli) -> Result<()> {
    let provider = summary::provider::load(cli.summary_config.as_deref())?.context(
        "no LLM provider is set up. Create summary_config.json (see summary_config.example.json) or set ANTHROPIC_API_KEY; \
         without one, use the Claude desktop app from the library (README: AI summaries)",
    )?;
    let posts: Vec<PathBuf> = match target {
        "queued" | "missing" => {
            let root = cli.output_dir.canonicalize().with_context(|| format!("cannot open {}", cli.output_dir.display()))?;
            serve::post_files(&root)
                .into_iter()
                .filter(|p| {
                    let rel = serve::rel_path(&root, p);
                    if target == "queued" {
                        summary::request_path(&root, &rel).is_file()
                    } else {
                        summary::read(&summary::summary_path(p)).is_err()
                    }
                })
                .collect()
        }
        file => vec![PathBuf::from(file)],
    };
    if posts.is_empty() {
        eprintln!("Nothing to summarize.");
        return Ok(());
    }
    eprintln!("Summarizing {} post(s) with {}", posts.len(), provider.label());
    let mut failed = 0;
    for p in &posts {
        match summary::generate(p, provider.as_ref()) {
            Ok(_) => {
                eprintln!("Wrote {}", summary::summary_path(p).display());
                if let Ok(root) = cli.output_dir.canonicalize() {
                    let _ = std::fs::remove_file(summary::request_path(&root, &serve::rel_path(&root, p)));
                }
            }
            Err(e) => {
                failed += 1;
                eprintln!("error: {}: {e:#}", p.display());
            }
        }
    }
    if failed > 0 {
        bail!("{failed} of {} summaries failed", posts.len());
    }
    Ok(())
}

fn log(msg: &str) {
    eprintln!("[{}] {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
}

fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

fn validate(value: &serde_json::Value) -> Result<()> {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).context("template/output.schema.json is not valid JSON")?;
    let validator = jsonschema::validator_for(&schema).map_err(|e| anyhow::anyhow!("bad template schema: {e}"))?;
    let errors: Vec<String> = validator.iter_errors(value).map(|e| format!("{}: {}", e.instance_path(), e)).collect();
    if !errors.is_empty() {
        bail!("output does not match the template:\n  {}", errors.join("\n  "));
    }
    Ok(())
}

/// Keep file names to letters, digits, - and _.
fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}
