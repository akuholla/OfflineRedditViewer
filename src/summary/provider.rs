//! LLM providers for generating summaries directly (no Claude desktop app round trip).
//!
//! Configured by `summary_config.json` (git-ignored) in the working folder, or
//! `~/.config/reddit-extract/summary.json`, or `--summary-config FILE`:
//!
//! ```json
//! { "provider": "anthropic", "model": "claude-opus-5-5", "effort": "medium" }
//! { "provider": "command", "command": ["claude", "-p"], "label": "Claude Code" }
//! { "provider": "nvidia", "model": "nvidia/nemotron-3-ultra-550b-a55b" }      // key in NVIDIA_API_KEY
//! { "provider": "gemini", "model": "gemini-3.8-flash" }                       // key in GEMINI_API_KEY
//! { "provider": "openai-compatible", "base_url": "https://…/v1", "model": "…", "api_key_env": "…" }
//! { "provider": "none" }
//! ```
//!
//! With no file, the Claude API is used when `ANTHROPIC_API_KEY` is set and the
//! binary was built with `--features anthropic-api`. Otherwise there is no
//! provider and summaries come from the Claude desktop app.
//!
//! To add a provider, implement [`Provider`] and add a `"provider"` value in [`load`].

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

pub trait Provider: Send + Sync {
    /// Stored in the summary's `generated_by`, e.g. "anthropic-api".
    fn kind(&self) -> &'static str;
    /// Shown to the person, e.g. "Claude API (claude-opus-5-5)".
    fn label(&self) -> String;
    /// Stored in the summary's `model`.
    fn model(&self) -> Option<String>;
    /// Send the instructions and the material; return the reply text.
    fn complete(&self, instructions: &str, material: &str) -> Result<String>;
    /// The chat models this provider offers, if it can switch models.
    fn list_models(&self) -> Option<Result<Vec<String>>> {
        None
    }
    /// The same provider with another model, if it can switch models.
    fn with_model(&self, _model: &str) -> Option<Box<dyn Provider>> {
        None
    }
}

/// The config file in use: `explicit`, or the first default that exists.
pub fn config_file(explicit: Option<&Path>) -> Option<PathBuf> {
    match explicit {
        Some(p) => Some(p.to_path_buf()),
        None => default_paths().into_iter().find(|p| p.is_file()),
    }
}

/// Remember a model choice: set "model" in the config file, keeping everything else.
pub fn save_model(explicit: Option<&Path>, model: &str) -> Result<()> {
    let file = config_file(explicit).context("no summary_config.json to save the model in")?;
    let raw = std::fs::read_to_string(&file)?;
    let mut v: serde_json::Value = serde_json::from_str(&raw).with_context(|| format!("{} is not JSON", file.display()))?;
    v.as_object_mut().context("the config is not a JSON object")?.insert("model".into(), model.into());
    std::fs::write(&file, serde_json::to_string_pretty(&v)? + "\n").with_context(|| format!("could not write {}", file.display()))?;
    Ok(())
}

/// Leave out models that are not for chat (embeddings, rerankers, safety, vision tools…).
pub fn chat_models(ids: Vec<String>) -> Vec<String> {
    const NOT_CHAT: [&str; 22] = [
        "embed", "rerank", "parse", "guard", "safety", "clip", "retriever", "reward", "vision", "-vl", "detector", "pii", "starcoder", "cosmos",
        "imagen", "veo", "tts", "aqa", "image", "audio", "live", "lyria",
    ];
    ids.into_iter().filter(|m| !NOT_CHAT.iter().any(|x| m.to_ascii_lowercase().contains(x))).collect()
}

#[derive(Deserialize, Debug, Default)]
#[cfg_attr(not(feature = "anthropic-api"), allow(dead_code))]
#[serde(deny_unknown_fields)]
struct Config {
    provider: String,
    /// Ignored; for notes in the file
    #[serde(rename = "_comment")]
    _comment: Option<String>,
    /// anthropic: model ID (default claude-opus-5-5)
    model: Option<String>,
    /// anthropic: low | medium | high | xhigh | max
    effort: Option<String>,
    /// anthropic / openai-compatible: name of the environment variable holding the key
    /// (defaults: ANTHROPIC_API_KEY, NVIDIA_API_KEY for nvidia, GEMINI_API_KEY for gemini, OPENAI_API_KEY)
    api_key_env: Option<String>,
    /// openai-compatible: the key itself. Prefer api_key_env; this file is git-ignored but plain text
    api_key: Option<String>,
    /// openai-compatible: API root, e.g. https://integrate.api.nvidia.com/v1
    base_url: Option<String>,
    /// openai-compatible: reply length cap, thinking included on some APIs (default 4096; gemini 16384)
    max_tokens: Option<u64>,
    /// openai-compatible: sent as "reasoning_effort" (low, medium, high; gemini defaults to low)
    reasoning_effort: Option<String>,
    /// command: program and arguments; the prompt goes to its stdin, the reply comes from stdout
    command: Option<Vec<String>>,
    /// command: name shown in the app
    label: Option<String>,
    /// command: seconds before giving up (default 600)
    timeout_secs: Option<u64>,
}

fn default_paths() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("summary_config.json")];
    if let Some(home) = std::env::var_os("HOME") {
        v.push(PathBuf::from(home).join(".config/reddit-extract/summary.json"));
    }
    v
}

/// The configured provider, if any. `explicit` is `--summary-config`.
pub fn load(explicit: Option<&Path>) -> Result<Option<Box<dyn Provider>>> {
    let file = match explicit {
        Some(p) => Some(p.to_path_buf()),
        None => default_paths().into_iter().find(|p| p.is_file()),
    };
    let cfg = match &file {
        Some(p) => {
            let raw = std::fs::read_to_string(p).with_context(|| format!("could not read {}", p.display()))?;
            serde_json::from_str::<Config>(&raw).with_context(|| format!("{} is not a valid summary config", p.display()))?
        }
        None if std::env::var_os("ANTHROPIC_API_KEY").is_some() && cfg!(feature = "anthropic-api") => {
            Config { provider: "anthropic".into(), ..Default::default() }
        }
        None => return Ok(None),
    };
    let from = file.as_ref().map_or("ANTHROPIC_API_KEY".to_string(), |p| p.display().to_string());
    match cfg.provider.as_str() {
        "none" | "" => Ok(None),
        "anthropic" => anthropic(cfg).with_context(|| format!("summary provider from {from}")),
        "nvidia" | "gemini" | "openai-compatible" | "openai" => {
            Ok(Some(Box::new(OpenAiCompatible::from_config(cfg).with_context(|| format!("summary provider from {from}"))?)))
        }
        "command" => {
            let command = cfg.command.filter(|c| !c.is_empty()).context("\"command\" needs a non-empty \"command\" list")?;
            Ok(Some(Box::new(CommandProvider {
                label: cfg.label.unwrap_or_else(|| command[0].clone()),
                command,
                timeout: Duration::from_secs(cfg.timeout_secs.unwrap_or(600)),
            })))
        }
        other => bail!("unknown summary provider \"{other}\" in {from} (use anthropic, nvidia, gemini, openai-compatible, command or none)"),
    }
}

/// The models an OpenAI-compatible provider offers to this key (`--summary-models`).
pub fn list_models(explicit: Option<&Path>) -> Result<Vec<String>> {
    let file = match explicit {
        Some(p) => p.to_path_buf(),
        None => default_paths().into_iter().find(|p| p.is_file()).context("no summary_config.json found")?,
    };
    let cfg: Config = serde_json::from_str(&std::fs::read_to_string(&file)?).with_context(|| format!("{} is not a valid summary config", file.display()))?;
    OpenAiCompatible::from_config(cfg)?.models()
}

// ---------------------------------------------------------------- openai-compatible

/// Any API that speaks OpenAI's /v1/chat/completions: NVIDIA (build.nvidia.com),
/// Google Gemini (its OpenAI-compatible endpoint),
/// OpenRouter, Groq, a local Ollama or LM Studio, and so on.
#[derive(Clone)]
struct OpenAiCompatible {
    name: String,
    base_url: String,
    model: String,
    key: Option<String>,
    max_tokens: u64,
    reasoning_effort: Option<String>,
}

impl OpenAiCompatible {
    fn from_config(cfg: Config) -> Result<Self> {
        let nvidia = cfg.provider == "nvidia";
        let gemini = cfg.provider == "gemini";
        let base_url = match cfg.base_url {
            Some(u) => u,
            None if nvidia => "https://integrate.api.nvidia.com/v1".into(),
            None if gemini => "https://generativelanguage.googleapis.com/v1beta/openai".into(),
            None => bail!("\"{}\" needs \"base_url\", e.g. https://api.example.com/v1", cfg.provider),
        };
        let model = cfg.model.context("set \"model\" to the model ID shown on the provider's site (list them with --summary-models)")?;
        let env = cfg.api_key_env.unwrap_or_else(|| if nvidia {
            "NVIDIA_API_KEY"
        } else if gemini {
            "GEMINI_API_KEY"
        } else {
            "OPENAI_API_KEY"
        }
        .into());
        let key = cfg.api_key.or_else(|| std::env::var(&env).ok()).filter(|k| !k.trim().is_empty());
        // A local server needs no key; a hosted one does.
        let local = base_url.contains("://localhost") || base_url.contains("://127.0.0.1");
        if key.is_none() && !local {
            bail!("no API key: set the environment variable {env} (or \"api_key\" in the config file)");
        }
        Ok(OpenAiCompatible {
            name: if nvidia {
                "NVIDIA".into()
            } else if gemini {
                "Gemini".into()
            } else {
                base_url.split('/').nth(2).unwrap_or("API").to_string()
            },
            base_url: base_url.trim_end_matches('/').to_string(),
            model,
            key,
            // Gemini counts its thinking against max_tokens, so give it room.
            max_tokens: cfg.max_tokens.unwrap_or(if gemini { 16384 } else { 4096 }),
            reasoning_effort: cfg.reasoning_effort.or_else(|| gemini.then(|| "low".to_string())),
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> Result<reqwest::blocking::RequestBuilder> {
        let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(300)).build()?;
        let mut req = client.request(method, format!("{}{path}", self.base_url)).header("Accept", "application/json");
        if let Some(k) = &self.key {
            req = req.bearer_auth(k.trim());
        }
        Ok(req)
    }

    fn send(&self, req: reqwest::blocking::RequestBuilder) -> Result<serde_json::Value> {
        let resp = req.send().with_context(|| format!("could not reach {}", self.base_url))?;
        let status = resp.status();
        let text = resp.text()?;
        if !status.is_success() {
            let hint = match status.as_u16() {
                401 | 403 => " (check the API key)",
                404 | 410 => " (this model is not available to your key, or was retired)",
                429 => " (rate limited; wait and try again)",
                _ => "",
            };
            let detail: String = text.chars().take(300).collect();
            bail!("{} answered {status}{hint}: {detail}", self.name);
        }
        serde_json::from_str(&text).with_context(|| format!("{} sent a reply that is not JSON", self.name))
    }

    fn models(&self) -> Result<Vec<String>> {
        let v = self.send(self.request(reqwest::Method::GET, "/models")?)?;
        let mut ids: Vec<String> = v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str())
            // Gemini lists "models/gemini-…" but takes the bare name.
            .map(|id| id.strip_prefix("models/").unwrap_or(id).to_string())
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }
}

impl Provider for OpenAiCompatible {
    fn kind(&self) -> &'static str {
        "openai-compatible"
    }
    fn label(&self) -> String {
        format!("{} ({})", self.name, self.model)
    }
    fn model(&self) -> Option<String> {
        Some(self.model.clone())
    }
    fn list_models(&self) -> Option<Result<Vec<String>>> {
        Some(self.models().map(chat_models))
    }
    fn with_model(&self, model: &str) -> Option<Box<dyn Provider>> {
        Some(Box::new(OpenAiCompatible { model: model.to_string(), ..self.clone() }))
    }
    fn complete(&self, instructions: &str, material: &str) -> Result<String> {
        let body = serde_json::json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": instructions },
                { "role": "user", "content": material },
            ],
            "max_tokens": self.max_tokens,
            "temperature": 0.3,
            "stream": false,
        });
        let mut body = body;
        if let Some(e) = &self.reasoning_effort {
            body["reasoning_effort"] = e.as_str().into();
        }
        let req = self.request(reqwest::Method::POST, "/chat/completions")?
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&body)?);
        let v = match self.send(req) {
            Ok(v) => v,
            Err(e) if e.to_string().contains(" 404 ") || e.to_string().contains(" 410 ") => {
                // Name some models that do work, so the fix is one edit.
                let hint = match self.models() {
                    Ok(ms) => {
                        let chat: Vec<String> = chat_models(ms).into_iter().take(8).collect();
                        format!(". Pick another in the library's Model menu, for example: {}", chat.join(", "))
                    }
                    Err(_) => ". Run reddit-extract --summary-models to see the models your key can use".into(),
                };
                return Err(e.context(format!("model {} is unavailable{hint}", self.model)));
            }
            Err(e) => return Err(e),
        };
        let choice = &v["choices"][0];
        if choice["finish_reason"].as_str() == Some("length") {
            bail!("the reply was cut off; raise \"max_tokens\" in the config");
        }
        let text = choice["message"]["content"].as_str().unwrap_or("");
        if text.trim().is_empty() {
            bail!("{} returned an empty reply", self.name);
        }
        Ok(strip_thinking(text))
    }
}

/// Reasoning models may put their thinking in <think>…</think> before the answer.
fn strip_thinking(text: &str) -> String {
    match text.rfind("</think>") {
        Some(i) => text[i + "</think>".len()..].to_string(),
        None => text.to_string(),
    }
}

// ---------------------------------------------------------------- command

/// Runs a program, writes the prompt to its stdin and reads the reply from stdout.
/// Works with any CLI that answers a prompt, such as `claude -p` (Claude Code).
struct CommandProvider {
    command: Vec<String>,
    label: String,
    timeout: Duration,
}

impl Provider for CommandProvider {
    fn kind(&self) -> &'static str {
        "command"
    }
    fn label(&self) -> String {
        self.label.clone()
    }
    fn model(&self) -> Option<String> {
        Some(self.label.clone())
    }
    fn complete(&self, instructions: &str, material: &str) -> Result<String> {
        let mut child = Command::new(&self.command[0])
            .args(&self.command[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("could not start {}", self.command[0]))?;
        let prompt = format!("{instructions}\n\n{material}");
        let mut stdin = child.stdin.take().expect("piped");
        let writer = std::thread::spawn(move || stdin.write_all(prompt.as_bytes()));
        let mut stdout = child.stdout.take().expect("piped");
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            stdout.read_to_string(&mut s).map(|_| s)
        });
        let mut stderr = child.stderr.take().expect("piped");
        let err_reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let start = Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait()? {
                break st;
            }
            if start.elapsed() > self.timeout {
                let _ = child.kill();
                bail!("{} did not answer within {} s", self.label, self.timeout.as_secs());
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let _ = writer.join();
        let out = reader.join().map_err(|_| anyhow::anyhow!("reader failed"))??;
        let err = err_reader.join().unwrap_or_default();
        if !status.success() {
            bail!("{} failed ({status}): {}", self.label, err.trim());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_config_and_thinking() {
        let cfg: Config = serde_json::from_str(r#"{"provider":"nvidia","model":"m","api_key":"k"}"#).unwrap();
        let p = OpenAiCompatible::from_config(cfg).unwrap();
        assert_eq!(p.base_url, "https://integrate.api.nvidia.com/v1");
        assert_eq!(p.label(), "NVIDIA (m)");
        let cfg: Config = serde_json::from_str(r#"{"provider":"openai-compatible","base_url":"http://localhost:11434/v1/","model":"m"}"#).unwrap();
        assert!(OpenAiCompatible::from_config(cfg).is_ok()); // local: no key needed
        let cfg: Config = serde_json::from_str(r#"{"provider":"gemini","model":"g","api_key":"k"}"#).unwrap();
        let g = OpenAiCompatible::from_config(cfg).unwrap();
        assert_eq!((g.base_url.as_str(), g.label(), g.max_tokens), ("https://generativelanguage.googleapis.com/v1beta/openai", "Gemini (g)".to_string(), 16384));
        assert_eq!(chat_models(vec!["gemini-x-flash".into(), "gemini-embedding-001".into(), "imagen-4".into()]), vec!["gemini-x-flash".to_string()]);
        assert_eq!(strip_thinking("<think>{\"a\":1}</think>\n{\"overview\":\"x\"}").trim(), "{\"overview\":\"x\"}");
    }
}

// ---------------------------------------------------------------- anthropic

#[cfg(not(feature = "anthropic-api"))]
fn anthropic(_cfg: Config) -> Result<Option<Box<dyn Provider>>> {
    bail!(
        "this build cannot call the Claude API. Rebuild with `cargo build --release --features anthropic-api` \
         (needs Rust 1.94.1 or later: run `rustup update` first)"
    )
}

#[cfg(feature = "anthropic-api")]
fn anthropic(cfg: Config) -> Result<Option<Box<dyn Provider>>> {
    let client = match cfg.api_key_env.as_deref() {
        Some(var) => {
            let key = std::env::var(var).with_context(|| format!("environment variable {var} is not set"))?;
            anthropic::Client::new(key).context("could not set up the Claude API client")?
        }
        // Finds ANTHROPIC_API_KEY, or a sign-in made with `ant auth login`.
        None => anthropic::Client::from_env().context("no Claude API credentials: set ANTHROPIC_API_KEY or run `ant auth login`")?,
    };
    let effort = match cfg.effort.as_deref().unwrap_or("medium") {
        e @ ("low" | "medium" | "high" | "xhigh" | "max") => e.to_string(),
        other => bail!("unknown effort \"{other}\" (use low, medium, high, xhigh or max)"),
    };
    Ok(Some(Box::new(AnthropicProvider {
        client,
        model: cfg.model.unwrap_or_else(|| "claude-opus-5-5".into()),
        effort,
    })))
}

#[cfg(feature = "anthropic-api")]
struct AnthropicProvider {
    client: anthropic::Client,
    model: String,
    effort: String,
}

#[cfg(feature = "anthropic-api")]
impl Provider for AnthropicProvider {
    fn kind(&self) -> &'static str {
        "anthropic-api"
    }
    fn label(&self) -> String {
        format!("Claude API ({})", self.model)
    }
    fn model(&self) -> Option<String> {
        Some(self.model.clone())
    }
    fn complete(&self, instructions: &str, material: &str) -> Result<String> {
        use anthropic::types::beta::messages::{
            BetaEffortLevel, BetaFallbacksParam, BetaMessageParam, BetaOutputConfig, BetaStopReason, MessageCreateParams,
        };
        let effort = match self.effort.as_str() {
            "low" => BetaEffortLevel::Low,
            "high" => BetaEffortLevel::High,
            "xhigh" => BetaEffortLevel::XHigh,
            "max" => BetaEffortLevel::Max,
            _ => BetaEffortLevel::Medium,
        };
        let mut params = MessageCreateParams::new(self.model.as_str(), [BetaMessageParam::user(material)], 16000)
            .system(instructions)
            .output_config(BetaOutputConfig::new().effort(effort));
        // If a safety classifier declines, let the API retry on a fallback model.
        // Only these models accept the "default" fallback.
        if matches!(self.model.as_str(), "claude-opus-5-5" | "claude-opus-5" | "claude-fable-5-2" | "claude-fable-5-1" | "claude-sonnet-5-5") {
            params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let message = rt.block_on(async { self.client.beta().messages().create(params).await }).context("Claude API request failed")?;
        match message.stop_reason {
            Some(BetaStopReason::Refusal) => bail!("Claude declined to summarize this post"),
            Some(BetaStopReason::MaxTokens) => bail!("the reply was cut off (max_tokens)"),
            _ => Ok(message.text()),
        }
    }
}
