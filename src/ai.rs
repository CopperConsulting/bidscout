//! AI backends: two modes, many backends at once, tiered routing.
//!
//! Every backend speaks the same interface — propose candidate sites for
//! a region, judge whether a page is a bid-listing page, extract the
//! listing link from a page, deep-analyze a bid document — but the
//! backends behind it differ:
//!
//! * **API mode** — a plain HTTP client against any OpenAI-compatible
//!   chat-completions endpoint. Base URL, key, and model are free
//!   strings, so it works with OpenAI, Anthropic, GLM (Zhipu), local
//!   Ollama, or any other compatible provider. No provider is hardcoded.
//! * **Harness mode** — delegates to an installed coding-agent CLI
//!   (Claude Code `claude`, Kilo Code `kilo`, OpenCode `opencode`, or a
//!   custom command) by piping the prompt to it and reading stdout. The
//!   harness brings its own auth; the tool stores no key for this mode.
//!   A missing harness binary is a clear error, never a crash, never
//!   faked output.
//! * **Rules provider** — deterministic, no key, no model, no harness.
//!   Always available as the fallback.
//!
//! A `BackendSet` holds the whole configured LIST of backends. Work fans
//! out across them in parallel (per-backend timeout, concurrency limit
//! from config), results merge and dedupe by URL, each candidate is
//! tagged with the backend(s) that proposed it, and one backend failing
//! never stops the run.
//!
//! Tiered routing (to save money): light tasks (propose, judge, extract)
//! go to `light` backends by default; heavy tasks (analyze) go to
//! `heavy` backends. A light judgement with low confidence escalates
//! just that item to a heavy backend, and the escalation is recorded.
//!
//! The AI never decides anything on its own: it proposes and judges,
//! the HTTP verifier (the classifier) decides `verified` vs `candidate`.
//! Every AI output is labeled "AI DRAFT — FOR HUMAN REVIEW ONLY".

use crate::ai_config::{AiConfig, AiTask, BackendConfig, BackendMode, Tier};
use crate::classifier;
use crate::registry::Region;
use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, Instant};

/// "AI DRAFT — FOR HUMAN REVIEW ONLY"
pub const DRAFT_LABEL: &str = "AI DRAFT — FOR HUMAN REVIEW ONLY";

/// Truncate page text sent to an AI so prompts stay bounded.
pub const MAX_PAGE_TEXT_CHARS: usize = 12_000;
/// Truncate analysis input (long bid docs) a bit higher.
pub const MAX_ANALYZE_CHARS: usize = 40_000;

#[derive(Debug, Clone)]
pub struct AiError {
    #[allow(dead_code)] // read by tests; part of the public error API
    pub kind: AiErrorKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiErrorKind {
    NotFound,
    Timeout,
    Http,
    Parse,
    Unavailable,
}

impl AiError {
    pub fn new(kind: AiErrorKind, message: impl Into<String>) -> Self {
        AiError {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for AiError {}

/// One candidate site proposed by an AI backend.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProposedSite {
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub listing_url: String,
    #[serde(default)]
    pub portal_type: String,
    #[serde(default)]
    pub notes: String,
    /// Backends that proposed this site (filled in by the merge step).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed_by: Vec<String>,
}

/// An AI judgement on one fetched page (advisory only).
#[derive(Debug, Clone)]
pub struct PageJudgement {
    pub is_bid_page: bool,
    /// 0.0–1.0. Below the configured threshold, the item escalates.
    pub confidence: f64,
    pub reason: String,
    pub listing_url: Option<String>,
}

/// Deep analysis of a bid document (heavy task).
#[derive(Debug, Clone)]
pub struct Analysis {
    pub text: String,
    pub confidence: f64,
    pub backend: String,
}

/// Per-backend run status, reported after every fan-out.
#[derive(Debug, Clone)]
pub struct BackendStatus {
    pub name: String,
    pub mode: &'static str,
    pub tier: &'static str,
    pub status: &'static str, // "ok" | "failed" | "skipped"
    pub detail: String,
    pub millis: u128,
    #[allow(dead_code)] // reported in `detail`; kept for programmatic use
    pub proposals: usize,
}

/// One backend: rules, API, or harness. Same interface for all three.
#[derive(Debug, Clone)]
pub enum Backend {
    Rules,
    Api(BackendConfig),
    Harness(BackendConfig),
}

impl Backend {
    pub fn from_config(cfg: &BackendConfig) -> Backend {
        match cfg.mode {
            BackendMode::Api => Backend::Api(cfg.clone()),
            BackendMode::Harness => Backend::Harness(cfg.clone()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Backend::Rules => "rules",
            Backend::Api(c) | Backend::Harness(c) => &c.name,
        }
    }

    pub fn tier(&self) -> Tier {
        match self {
            Backend::Rules => Tier::Light,
            Backend::Api(c) | Backend::Harness(c) => c.tier,
        }
    }

    pub fn mode(&self) -> &'static str {
        match self {
            Backend::Rules => "rules",
            Backend::Api(_) => "api",
            Backend::Harness(_) => "harness",
        }
    }

    pub fn timeout(&self, default_secs: u64) -> Duration {
        let secs = match self {
            Backend::Rules => 5,
            Backend::Api(c) | Backend::Harness(c) => c.timeout_secs.unwrap_or(default_secs),
        };
        Duration::from_secs(secs.max(1))
    }

    /// Propose candidate procurement sites for a region.
    pub async fn propose(&self, region: &Region) -> Result<Vec<ProposedSite>, AiError> {
        match self {
            Backend::Rules => Ok(vec![]),
            Backend::Api(cfg) => {
                let prompt = format!(
                    "List government procurement / bid-listing websites for the region: {}.\n\
                    Include state procurement portals, county/parish purchasing pages, and city/municipality bid pages. \
                    Only include sites you are reasonably confident exist. If you know of none, return [].\n\
                    Return ONLY a JSON array of objects with keys: name, base_url, listing_url, portal_type (one of lapac, bidnet, bonfire, bidexpress, custom, directory, unknown), notes.",
                    region.display()
                );
                let out = ApiBackend::chat(cfg, &prompt, "You help find government procurement websites. You always answer with only the requested JSON, no other text.").await?;
                parse_proposals(&out)
            }
            Backend::Harness(cfg) => {
                let prompt = format!(
                    "List government procurement / bid-listing websites for the region: {}.\n\
                    Include state procurement portals, county/parish purchasing pages, and city/municipality bid pages. \
                    Only include sites you are reasonably confident exist. If you know of none, return [].\n\
                    Return ONLY a JSON array of objects with keys: name, base_url, listing_url, portal_type (one of lapac, bidnet, bonfire, bidexpress, custom, directory, unknown), notes. No other text.",
                    region.display()
                );
                let out = HarnessBackend::run(cfg, &prompt).await?;
                parse_proposals(&out)
            }
        }
    }

    /// Judge whether a fetched page is a real bid-listing page.
    /// Advisory only — the classifier decides verified vs candidate.
    /// `html` is the raw page (the rules judge classifies it, links and
    /// all); `text` is the visible-text excerpt API/harness judges read.
    pub async fn judge(
        &self,
        url: &str,
        html: &str,
        text: &str,
        portal_type: &str,
    ) -> Result<PageJudgement, AiError> {
        let excerpt = truncate(text, MAX_PAGE_TEXT_CHARS);
        match self {
            Backend::Rules => {
                let v = classifier::classify(200, html, portal_type);
                Ok(PageJudgement {
                    is_bid_page: v.is_bid_page,
                    confidence: 0.8,
                    reason: format!("rules: {}", v.reasons.join("; ")),
                    listing_url: v.listing_links.into_iter().next(),
                })
            }
            Backend::Api(cfg) => {
                let prompt = format!(
                    "Is this web page a real government procurement / bid-listing page?\n\
                    Page URL: {}\nPage text:\n{}\n\
                    Return ONLY JSON: {{\"is_bid_page\": true/false, \"confidence\": 0.0-1.0, \"reason\": \"...\", \"listing_url\": \"the most likely bid-listing URL on this page, or null\"}}.",
                    url, excerpt
                );
                let out = ApiBackend::chat(cfg, &prompt, "You judge whether web pages are government procurement / bid-listing pages. You always answer with only the requested JSON, no other text.").await?;
                parse_judgement(&out)
            }
            Backend::Harness(cfg) => {
                let prompt = format!(
                    "Is this web page a real government procurement / bid-listing page?\n\
                    Page URL: {}\nPage text:\n{}\n\
                    Return ONLY JSON: {{\"is_bid_page\": true/false, \"confidence\": 0.0-1.0, \"reason\": \"...\", \"listing_url\": \"the most likely bid-listing URL on this page, or null\"}}. No other text.",
                    url, excerpt
                );
                let out = HarnessBackend::run(cfg, &prompt).await?;
                parse_judgement(&out)
            }
        }
    }

    /// Extract the bid-listing link from a fetched page. `html` is the
    /// raw page (the rules path classifies it, links and all); `text` is
    /// the visible-text excerpt API/harness backends read.
    pub async fn extract_listing(
        &self,
        url: &str,
        html: &str,
        text: &str,
    ) -> Result<Option<String>, AiError> {
        let excerpt = truncate(text, MAX_PAGE_TEXT_CHARS);
        match self {
            Backend::Rules => {
                let v = classifier::classify(200, html, "custom");
                Ok(v.listing_links.into_iter().next())
            }
            Backend::Api(cfg) => {
                let prompt = format!(
                    "From this web page, what is the most likely URL of the bid-listing / open-bids page?\n\
                    Page URL: {}\nPage text:\n{}\n\
                    Return ONLY JSON: {{\"listing_url\": \"the full URL, or null\", \"confidence\": 0.0-1.0}}.",
                    url, excerpt
                );
                let out = ApiBackend::chat(cfg, &prompt, "You extract bid-listing URLs from web pages. You always answer with only the requested JSON, no other text.").await?;
                Ok(parse_listing_url(&out))
            }
            Backend::Harness(cfg) => {
                let prompt = format!(
                    "From this web page, what is the most likely URL of the bid-listing / open-bids page?\n\
                    Page URL: {}\nPage text:\n{}\n\
                    Return ONLY JSON: {{\"listing_url\": \"the full URL, or null\", \"confidence\": 0.0-1.0}}. No other text.",
                    url, excerpt
                );
                let out = HarnessBackend::run(cfg, &prompt).await?;
                Ok(parse_listing_url(&out))
            }
        }
    }

    /// Deep analysis of a long bid document (heavy task).
    pub async fn analyze(&self, doc_text: &str) -> Result<Analysis, AiError> {
        let excerpt = truncate(doc_text, MAX_ANALYZE_CHARS);
        match self {
            Backend::Rules => Err(AiError::new(
                AiErrorKind::Unavailable,
                "rules provider cannot do deep analysis — configure a heavy backend",
            )),
            Backend::Api(cfg) => {
                let prompt = format!(
                    "Analyze this bid / procurement document and summarize it for a bidder.\n\
                    Document text:\n{}\n\
                    Cover: what is being procured, the buying agency, the due date if shown, \
                    key requirements and qualifications, risks or flags a bidder should know, \
                    and the concrete next steps. Plain text with short headings.",
                    excerpt
                );
                let out = ApiBackend::chat(cfg, &prompt, "You analyze government bid documents for bidders. Be concrete, quote dates and requirements exactly as shown, and flag anything ambiguous instead of guessing.").await?;
                Ok(Analysis {
                    text: out,
                    confidence: 0.8,
                    backend: self.name().to_string(),
                })
            }
            Backend::Harness(cfg) => {
                let prompt = format!(
                    "Analyze this bid / procurement document and summarize it for a bidder.\n\
                    Document text:\n{}\n\
                    Cover: what is being procured, the buying agency, the due date if shown, \
                    key requirements and qualifications, risks or flags a bidder should know, \
                    and the concrete next steps. Plain text with short headings.",
                    excerpt
                );
                let out = HarnessBackend::run(cfg, &prompt).await?;
                Ok(Analysis {
                    text: out,
                    confidence: 0.8,
                    backend: self.name().to_string(),
                })
            }
        }
    }

    /// Health check for `bidscout ai check`. API: GET {base}/models.
    /// Harness: the binary must exist and answer --version. Rules: always ok.
    pub async fn health(&self) -> BackendStatus {
        let started = Instant::now();
        match self {
            Backend::Rules => BackendStatus {
                name: "rules".to_string(),
                mode: "rules",
                tier: "light",
                status: "ok",
                detail: "rules fallback — always available, no key, no model, no harness".to_string(),
                millis: 0,
                proposals: 0,
            },
            Backend::Api(cfg) => {
                let Some(base) = cfg.base_url() else {
                    return BackendStatus {
                        name: cfg.name.clone(),
                        mode: "api",
                        tier: cfg.tier.as_str(),
                        status: "failed",
                        detail: format!(
                            "no base_url configured for API backend '{}' — set base_url in data/ai.toml (no default endpoint is assumed)",
                            cfg.name
                        ),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    };
                };
                let url = format!("{}/models", base.trim_end_matches('/'));
                let client = match reqwest::Client::builder()
                    .timeout(Duration::from_secs(10))
                    .build()
                {
                    Ok(c) => c,
                    Err(e) => {
                        return BackendStatus {
                            name: cfg.name.clone(),
                            mode: "api",
                            tier: cfg.tier.as_str(),
                            status: "failed",
                            detail: format!("cannot build HTTP client: {}", e),
                            millis: started.elapsed().as_millis(),
                            proposals: 0,
                        }
                    }
                };
                let mut req = client.get(&url);
                if let Some(key) = cfg.resolve_api_key() {
                    req = req.bearer_auth(key);
                }
                match req.send().await {
                    Ok(resp) if resp.status().is_success() => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "api",
                        tier: cfg.tier.as_str(),
                        status: "ok",
                        detail: format!(
                            "{} reachable (model: {})",
                            base,
                            cfg.model_name().as_deref().unwrap_or("(no model set)")
                        ),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                    Ok(resp) => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "api",
                        tier: cfg.tier.as_str(),
                        status: "failed",
                        detail: format!("{} returned HTTP {}", url, resp.status()),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                    Err(e) => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "api",
                        tier: cfg.tier.as_str(),
                        status: "failed",
                        detail: format!("{} unreachable: {}", url, e),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                }
            }
            Backend::Harness(cfg) => {
                let prog = HarnessBackend::program(cfg);
                // Built-in harness: run `<prog> --version`. Custom command:
                // check the program itself exists (`command -v`).
                let is_custom = matches!(
                    HarnessBackend::invocation(cfg),
                    HarnessInvocation::Shell(_)
                );
                let mut check = if is_custom {
                    let mut c = tokio::process::Command::new("sh");
                    c.arg("-c").arg(format!("command -v {}", prog));
                    c
                } else {
                    let mut c = tokio::process::Command::new(&prog);
                    c.arg("--version");
                    c
                };
                let out = tokio::time::timeout(Duration::from_secs(10), check.output()).await;
                match out {
                    Ok(Ok(o)) if o.status.success() => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "harness",
                        tier: cfg.tier.as_str(),
                        status: "ok",
                        detail: format!(
                            "harness '{}' found ({})",
                            prog,
                            String::from_utf8_lossy(&o.stdout).trim()
                        ),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                    Ok(Ok(_)) => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "harness",
                        tier: cfg.tier.as_str(),
                        status: "failed",
                        detail: if is_custom {
                            format!("harness program '{}' not found — install it or fix the custom command", prog)
                        } else {
                            format!("harness '{}' exists but --version failed", prog)
                        },
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                    Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "harness",
                        tier: cfg.tier.as_str(),
                        status: "failed",
                        detail: format!("harness '{}' not found — install it or use a custom command", prog),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                    Ok(Err(e)) => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "harness",
                        tier: cfg.tier.as_str(),
                        status: "failed",
                        detail: format!("cannot run harness '{}': {}", prog, e),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                    Err(_) => BackendStatus {
                        name: cfg.name.clone(),
                        mode: "harness",
                        tier: cfg.tier.as_str(),
                        status: "failed",
                        detail: format!("harness '{}' check timed out", prog),
                        millis: started.elapsed().as_millis(),
                        proposals: 0,
                    },
                }
            }
        }
    }
}

struct ApiBackend;

impl ApiBackend {
    /// One chat-completions call against any OpenAI-compatible endpoint.
    async fn chat(cfg: &BackendConfig, prompt: &str, system: &str) -> Result<String, AiError> {
        let Some(base) = cfg.base_url() else {
            return Err(AiError::new(
                AiErrorKind::Unavailable,
                format!(
                    "API backend '{}' has no base_url — set base_url in data/ai.toml (no default endpoint is assumed)",
                    cfg.name
                ),
            ));
        };
        let Some(model) = cfg.model_name() else {
            return Err(AiError::new(
                AiErrorKind::Unavailable,
                format!(
                    "API backend '{}' has no model — set model in data/ai.toml",
                    cfg.name
                ),
            ));
        };
        let url = format!("{}/chat/completions", base.trim_end_matches('/'));
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(cfg.timeout_secs.unwrap_or(60)))
            .build()
            .map_err(|e| AiError::new(AiErrorKind::Http, format!("cannot build HTTP client: {}", e)))?;
        let body = serde_json::json!({
            "model": model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": prompt},
            ],
            "temperature": 0.2,
        });
        let mut req = client.post(&url).json(&body);
        if let Some(key) = cfg.resolve_api_key() {
            req = req.bearer_auth(key);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| AiError::new(AiErrorKind::Http, format!("API call to {} failed: {}", url, e)))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| AiError::new(AiErrorKind::Http, format!("cannot read API response: {}", e)))?;
        if !status.is_success() {
            let excerpt: String = text.chars().take(300).collect();
            return Err(AiError::new(
                AiErrorKind::Http,
                format!("API {} returned HTTP {}: {}", url, status, excerpt),
            ));
        }
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
            AiError::new(AiErrorKind::Parse, format!("API response is not JSON: {}", e))
        })?;
        let content = v
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .ok_or_else(|| {
                AiError::new(
                    AiErrorKind::Parse,
                    "API response has no choices[0].message.content",
                )
            })?;
        Ok(content.to_string())
    }
}

struct HarnessBackend;

/// How a harness is invoked: a built-in CLI directly, or a custom
/// command run through `sh -c` (so quoting inside the command works —
/// a naive whitespace split would break on spaces inside quotes).
enum HarnessInvocation {
    Direct(Vec<String>),
    Shell(String),
}

impl HarnessBackend {
    pub fn invocation(cfg: &BackendConfig) -> HarnessInvocation {
        let h = cfg.harness.clone().unwrap_or_default();
        match h.trim() {
            "claude" => HarnessInvocation::Direct(vec!["claude".to_string(), "-p".to_string()]),
            "kilo" => HarnessInvocation::Direct(vec!["kilo".to_string(), "-p".to_string()]),
            "opencode" => {
                HarnessInvocation::Direct(vec!["opencode".to_string(), "run".to_string()])
            }
            "" => HarnessInvocation::Direct(vec!["claude".to_string(), "-p".to_string()]),
            other => HarnessInvocation::Shell(other.to_string()),
        }
    }

    /// Program name for error messages / health checks.
    pub fn program(cfg: &BackendConfig) -> String {
        match Self::invocation(cfg) {
            HarnessInvocation::Direct(argv) => argv.first().cloned().unwrap_or_default(),
            HarnessInvocation::Shell(cmd) => cmd
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(|c| c == '\'' || c == '"')
                .to_string(),
        }
    }

    /// Pipe the prompt to the harness CLI and read stdout.
    async fn run(cfg: &BackendConfig, prompt: &str) -> Result<String, AiError> {
        let prog = Self::program(cfg);
        let timeout = Duration::from_secs(cfg.timeout_secs.unwrap_or(60).max(1));
        // Custom commands run through the shell, which would mask a
        // missing binary as exit 127 — pre-check so a missing harness is
        // reported clearly as "not found" instead.
        if let HarnessInvocation::Shell(_) = Self::invocation(cfg) {
            let found = tokio::process::Command::new("sh")
                .arg("-c")
                .arg(format!("command -v {}", prog))
                .output()
                .await
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !found {
                return Err(AiError::new(
                    AiErrorKind::NotFound,
                    format!(
                        "harness '{}' not found — install it or set a custom command; falling back to the rules provider",
                        prog
                    ),
                ));
            }
        }
        let mut cmd = match Self::invocation(cfg) {
            HarnessInvocation::Direct(argv) => {
                let mut c = tokio::process::Command::new(&argv[0]);
                c.args(&argv[1..]);
                c
            }
            HarnessInvocation::Shell(shell_cmd) => {
                let mut c = tokio::process::Command::new("sh");
                c.arg("-c").arg(&shell_cmd);
                c
            }
        };
        let mut child = cmd
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    AiError::new(
                        AiErrorKind::NotFound,
                        format!(
                            "harness '{}' not found — install it or set a custom command; falling back to the rules provider",
                            prog
                        ),
                    )
                } else {
                    AiError::new(AiErrorKind::Unavailable, format!("cannot start harness '{}': {}", prog, e))
                }
            })?;
        use tokio::io::AsyncWriteExt;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
        let out = tokio::time::timeout(timeout, child.wait_with_output())
            .await
            .map_err(|_| {
                AiError::new(
                    AiErrorKind::Timeout,
                    format!("harness '{}' timed out after {}s", prog, timeout.as_secs()),
                )
            })
            .and_then(|r| {
                r.map_err(|e| AiError::new(AiErrorKind::Unavailable, format!("harness '{}' failed: {}", prog, e)))
            })?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let excerpt: String = err.chars().take(300).collect();
            return Err(AiError::new(
                AiErrorKind::Unavailable,
                format!("harness '{}' exited {}: {}", prog, out.status, excerpt),
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }
}

/// Parse a JSON array of proposed sites out of model output. The model
/// is asked for JSON only, but output is leniently extracted: the first
/// balanced JSON value in the text is used.
pub fn parse_proposals(text: &str) -> Result<Vec<ProposedSite>, AiError> {
    let v = extract_json(text).ok_or_else(|| {
        AiError::new(AiErrorKind::Parse, "AI output contained no JSON array of sites")
    })?;
    let arr = v.as_array().ok_or_else(|| {
        AiError::new(AiErrorKind::Parse, "AI output JSON is not an array of sites")
    })?;
    let mut out = Vec::new();
    for item in arr {
        let site: ProposedSite = serde_json::from_value(item.clone()).map_err(|e| {
            AiError::new(AiErrorKind::Parse, format!("AI site entry is malformed: {}", e))
        })?;
        if site.base_url.trim().is_empty() && site.listing_url.trim().is_empty() {
            continue;
        }
        out.push(site);
    }
    Ok(out)
}

pub fn parse_judgement(text: &str) -> Result<PageJudgement, AiError> {
    let v = extract_json(text)
        .ok_or_else(|| AiError::new(AiErrorKind::Parse, "AI output contained no JSON judgement"))?;
    let is_bid = v.get("is_bid_page").and_then(|x| x.as_bool()).unwrap_or(false);
    let confidence = v
        .get("confidence")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.5)
        .clamp(0.0, 1.0);
    let reason = v
        .get("reason")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let listing_url = v
        .get("listing_url")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    Ok(PageJudgement {
        is_bid_page: is_bid,
        confidence,
        reason,
        listing_url,
    })
}

pub fn parse_listing_url(text: &str) -> Option<String> {
    let v = extract_json(text)?;
    v.get("listing_url")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty() && s.starts_with("http"))
        .map(|s| s.to_string())
}

/// Extract the first balanced JSON value (`{...}` or `[...]`) from text.
pub fn extract_json(text: &str) -> Option<serde_json::Value> {
    let bytes = text.as_bytes();
    let mut start = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'{' || b == b'[' {
            start = Some(i);
            break;
        }
    }
    let start = start?;
    let open = bytes[start];
    let close = if open == b'{' { b'}' } else { b']' };
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return serde_json::from_str(&text[start..=i]).ok();
            }
        }
        i += 1;
    }
    None
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

/// Normalize a URL for dedupe: lowercase scheme+host, drop fragment,
/// drop trailing slash.
pub fn normalize_url(url: &str) -> String {
    let mut u = url.trim().to_string();
    if let Some(pos) = u.find('#') {
        u.truncate(pos);
    }
    while u.ends_with('/') {
        u.pop();
    }
    if let Some(pos) = u.find("://") {
        let (scheme, rest) = u.split_at(pos);
        let rest = &rest[3..];
        if let Some(slash) = rest.find('/') {
            let (host, path) = rest.split_at(slash);
            return format!("{}://{}{}", scheme.to_lowercase(), host.to_lowercase(), path);
        }
        return format!("{}://{}", scheme.to_lowercase(), rest.to_lowercase());
    }
    u.to_lowercase()
}

/// One page to judge, with its fetched HTML and visible text.
#[derive(Debug, Clone)]
pub struct JudgePage {
    pub url: String,
    /// Raw HTML (what the rules judge classifies — it needs the links).
    pub html: String,
    /// Visible text excerpt (what API/harness judges read).
    pub text: String,
    pub portal_type: String,
}

/// Outcome for one judged page.
#[derive(Debug, Clone)]
pub struct JudgeOutcome {
    pub url: String,
    pub judgement: Option<PageJudgement>,
    pub backend: String,
    /// Set when a low-confidence light judgement was escalated to heavy.
    pub escalation: Option<String>,
}

/// Outcome of a fan-out propose run.
#[derive(Debug)]
pub struct ProposeOutcome {
    pub candidates: Vec<ProposedSite>,
    pub statuses: Vec<BackendStatus>,
    pub notes: Vec<String>,
}

/// The whole configured backend list, plus the always-on rules fallback.
pub struct BackendSet {
    pub config: AiConfig,
    pub backends: Vec<Backend>,
}

impl BackendSet {
    pub fn from_config(config: AiConfig) -> BackendSet {
        let backends = config
            .enabled_backends()
            .into_iter()
            .map(Backend::from_config)
            .collect();
        BackendSet { config, backends }
    }

    /// Backends to use for a task, honoring `--ai` / `--tier` overrides.
    /// Always includes the rules provider as the last resort.
    fn select(
        &self,
        task: AiTask,
        force_name: Option<&str>,
        force_tier: Option<Tier>,
    ) -> (Vec<Backend>, Option<String>) {
        let (cfgs, note) = self.config.backends_for(task, force_name, force_tier);
        let backends = cfgs.iter().map(Backend::from_config).collect();
        (backends, note)
    }

    fn semaphore(&self) -> std::sync::Arc<tokio::sync::Semaphore> {
        std::sync::Arc::new(tokio::sync::Semaphore::new(self.config.max_concurrency.max(1)))
    }

    /// Fan out `propose` across the routed backends in parallel, merge
    /// and dedupe by URL, tag each candidate with its proposing backends.
    /// One backend failing never stops the run.
    pub async fn propose_all(
        &self,
        region: &Region,
        force_name: Option<&str>,
        force_tier: Option<Tier>,
    ) -> ProposeOutcome {
        let (backends, note) = self.select(AiTask::Propose, force_name, force_tier);
        let mut notes = Vec::new();
        if let Some(n) = note {
            notes.push(n);
        }
        if backends.is_empty() {
            notes.push(
                "no AI backends configured or enabled — rules fallback: no proposals (add candidates with `bidscout add`, or configure a backend in data/ai.toml)".to_string(),
            );
            return ProposeOutcome {
                candidates: vec![],
                statuses: vec![],
                notes,
            };
        }
        let sem = self.semaphore();
        let timeout_secs = self.config.backend_timeout_secs;
        let mut handles = Vec::new();
        for b in backends {
            let sem = sem.clone();
            let region = region.clone();
            let timeout = b.timeout(timeout_secs);
            handles.push(tokio::spawn(async move {
                let started = Instant::now();
                let _permit = sem.acquire().await;
                // Capture display fields before `b` is moved into the result.
                let bname = b.name().to_string();
                let bmode = b.mode();
                let btier = b.tier().as_str();
                let out = tokio::time::timeout(timeout, b.propose(&region)).await;
                let millis = started.elapsed().as_millis();
                match out {
                    Ok(Ok(sites)) => (
                        b,
                        BackendStatus {
                            name: bname,
                            mode: bmode,
                            tier: btier,
                            status: "ok",
                            detail: format!("{} candidate(s) proposed", sites.len()),
                            millis,
                            proposals: sites.len(),
                        },
                        Some(sites),
                    ),
                    Ok(Err(e)) => (
                        b,
                        BackendStatus {
                            name: bname,
                            mode: bmode,
                            tier: btier,
                            status: "failed",
                            detail: e.to_string(),
                            millis,
                            proposals: 0,
                        },
                        None,
                    ),
                    Err(_) => (
                        b,
                        BackendStatus {
                            name: bname,
                            mode: bmode,
                            tier: btier,
                            status: "failed",
                            detail: format!("timed out after {}s", timeout.as_secs()),
                            millis,
                            proposals: 0,
                        },
                        None,
                    ),
                }
            }));
        }
        let mut merged: HashMap<String, ProposedSite> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut statuses = Vec::new();
        for h in handles {
            let (backend, status, sites) = match h.await {
                Ok(v) => v,
                // A spawned task itself failed; the other backends continue.
                Err(_) => continue,
            };
            if let Some(sites) = sites {
                for mut site in sites {
                    site.proposed_by = vec![backend.name().to_string()];
                    let key = normalize_url(if site.listing_url.is_empty() {
                        &site.base_url
                    } else {
                        &site.listing_url
                    });
                    match merged.get_mut(&key) {
                        Some(existing) => {
                            if !existing.proposed_by.contains(&site.proposed_by[0]) {
                                existing.proposed_by.push(site.proposed_by[0].clone());
                            }
                            if existing.notes.is_empty() {
                                existing.notes = site.notes.clone();
                            }
                        }
                        None => {
                            order.push(key.clone());
                            merged.insert(key, site);
                        }
                    }
                }
            }
            statuses.push(status);
        }
        let candidates = order
            .into_iter()
            .filter_map(|k| merged.remove(&k))
            .collect();
        ProposeOutcome {
            candidates,
            statuses,
            notes,
        }
    }

    /// Judge pages, sharding them round-robin across the routed (light)
    /// backends so a large job runs faster with more backends. A backend
    /// failure on a page falls back to the rules provider for that page;
    /// a low-confidence light judgement escalates just that page to a
    /// heavy backend, and the escalation is recorded on the outcome.
    pub async fn judge_pages(
        &self,
        pages: Vec<JudgePage>,
        force_name: Option<&str>,
        force_tier: Option<Tier>,
    ) -> Vec<JudgeOutcome> {
        if pages.is_empty() {
            return vec![];
        }
        let (backends, _note) = self.select(AiTask::Judge, force_name, force_tier);

        // Judge every page, remembering original order.
        let mut indexed: Vec<(usize, JudgeOutcome)> = Vec::new();
        if backends.is_empty() {
            for (i, p) in pages.iter().enumerate() {
                let j = Backend::Rules
                    .judge(&p.url, &p.html, &p.text, &p.portal_type)
                    .await
                    .ok();
                indexed.push((
                    i,
                    JudgeOutcome {
                        url: p.url.clone(),
                        judgement: j,
                        backend: "rules".to_string(),
                        escalation: None,
                    },
                ));
            }
        } else {
            // Shard pages round-robin across backends.
            let mut shards: Vec<(Backend, Vec<(usize, JudgePage)>)> = backends
                .into_iter()
                .map(|b| (b, Vec::new()))
                .collect();
            let n = shards.len();
            for (i, p) in pages.into_iter().enumerate() {
                shards[i % n].1.push((i, p));
            }
            let sem = self.semaphore();
            let timeout_secs = self.config.backend_timeout_secs;
            let mut handles = Vec::new();
            for (backend, shard) in shards {
                if shard.is_empty() {
                    continue;
                }
                let sem = sem.clone();
                let timeout = backend.timeout(timeout_secs);
                handles.push(tokio::spawn(async move {
                    let _permit = sem.acquire().await;
                    let mut results = Vec::new();
                    for (i, p) in shard {
                        let out = tokio::time::timeout(
                            timeout,
                            backend.judge(&p.url, &p.html, &p.text, &p.portal_type),
                        )
                        .await;
                        match out {
                            Ok(Ok(j)) => results.push((
                                i,
                                JudgeOutcome {
                                    url: p.url.clone(),
                                    judgement: Some(j),
                                    backend: backend.name().to_string(),
                                    escalation: None,
                                },
                            )),
                            // Backend failed on this page: rules fallback
                            // (rules never fails) so the run continues.
                            _ => {
                                let fallback = Backend::Rules
                                    .judge(&p.url, &p.html, &p.text, &p.portal_type)
                                    .await
                                    .ok();
                                results.push((
                                    i,
                                    JudgeOutcome {
                                        url: p.url.clone(),
                                        judgement: fallback,
                                        backend: format!("{} (failed) + rules", backend.name()),
                                        escalation: None,
                                    },
                                ));
                            }
                        }
                    }
                    results
                }));
            }
            for h in handles {
                if let Ok(results) = h.await {
                    indexed.extend(results);
                }
            }
        }
        indexed.sort_by_key(|(i, _)| *i);
        // Escalation (real re-judging by a heavy backend) lives in
        // judge_pages_escalating; this method judges + falls back only.
        indexed.into_iter().map(|(_, o)| o).collect()
    }

    /// Judge pages with escalation that actually re-judges: same as
    /// `judge_pages`, but low-confidence light judgements are re-judged
    /// by a heavy backend using the full page text, and the heavy verdict
    /// replaces the light one.
    pub async fn judge_pages_escalating(
        &self,
        pages: Vec<JudgePage>,
        force_name: Option<&str>,
        force_tier: Option<Tier>,
    ) -> Vec<JudgeOutcome> {
        let page_by_url: HashMap<String, (String, String, String)> = pages
            .iter()
            .map(|p| {
                (
                    p.url.clone(),
                    (p.html.clone(), p.text.clone(), p.portal_type.clone()),
                )
            })
            .collect();
        let mut outcomes = self.judge_pages(pages, force_name, force_tier).await;
        let threshold = self.config.routing.light_confidence_threshold;
        if force_name.is_some() || force_tier == Some(Tier::Heavy) {
            return outcomes;
        }
        let (heavy_cfgs, _) = self.config.backends_for(AiTask::Analyze, None, force_tier);
        let heavy: Vec<Backend> = heavy_cfgs
            .into_iter()
            .map(|c| Backend::from_config(&c))
            .filter(|b| b.tier() == Tier::Heavy)
            .collect();
        if heavy.is_empty() {
            return outcomes;
        }
        let timeout = heavy[0].timeout(self.config.backend_timeout_secs);
        for o in outcomes.iter_mut() {
            let low = o
                .judgement
                .as_ref()
                .map(|j| j.confidence < threshold)
                .unwrap_or(false);
            let light_backend =
                !o.backend.starts_with("rules") && !heavy.iter().any(|h| h.name() == o.backend);
            if !low || !light_backend {
                continue;
            }
            let Some((html, text, portal_type)) = page_by_url.get(&o.url) else {
                continue;
            };
            match tokio::time::timeout(
                timeout,
                heavy[0].judge(&o.url, html, text, portal_type),
            )
            .await {
                Ok(Ok(heavy_j)) => {
                    let from = o.backend.clone();
                    o.escalation = Some(format!(
                        "light '{}' confidence {:.2} < {:.2} — escalated to heavy '{}' (confidence {:.2})",
                        from, o.judgement.as_ref().map(|j| j.confidence).unwrap_or(0.0),
                        threshold, heavy[0].name(), heavy_j.confidence
                    ));
                    o.judgement = Some(heavy_j);
                    o.backend = heavy[0].name().to_string();
                }
                _ => {
                    o.escalation = Some(format!(
                        "low-confidence ({:.2}) — escalation to heavy '{}' failed; keeping the light verdict",
                        o.judgement.as_ref().map(|j| j.confidence).unwrap_or(0.0),
                        heavy[0].name()
                    ));
                }
            }
        }
        outcomes
    }

    /// Extract the bid-listing link from one fetched page: first routed
    /// (light) backend that returns a link wins; rules fallback uses the
    /// classifier's listing links.
    pub async fn extract_listing(
        &self,
        url: &str,
        html: &str,
        text: &str,
        force_name: Option<&str>,
        force_tier: Option<Tier>,
    ) -> Option<String> {
        let (backends, _) = self.select(AiTask::Extract, force_name, force_tier);
        if backends.is_empty() {
            return Backend::Rules
                .extract_listing(url, html, text)
                .await
                .ok()
                .flatten();
        }
        let timeout = self.config.backend_timeout_secs;
        for b in backends {
            let t = b.timeout(timeout);
            if let Ok(Ok(Some(link))) =
                tokio::time::timeout(t, b.extract_listing(url, html, text)).await
            {
                return Some(link);
            }
        }
        Backend::Rules
            .extract_listing(url, html, text)
            .await
            .ok()
            .flatten()
    }

    /// Deep analysis: first healthy heavy backend wins; try each in turn.
    pub async fn analyze(
        &self,
        text: &str,
        force_name: Option<&str>,
        force_tier: Option<Tier>,
    ) -> Result<Analysis, AiError> {
        let (backends, note) = self.select(AiTask::Analyze, force_name, force_tier);
        if backends.is_empty() {
            return Err(AiError::new(
                AiErrorKind::Unavailable,
                note.unwrap_or_else(|| {
                    "no heavy backend configured for analysis. Configure one in data/ai.toml or pass --ai <name> to force a backend".to_string()
                }),
            ));
        }
        let timeout_secs = self.config.backend_timeout_secs;
        let mut last_err: Option<AiError> = None;
        for b in backends {
            let timeout = b.timeout(timeout_secs);
            match tokio::time::timeout(timeout, b.analyze(text)).await {
                Ok(Ok(a)) => return Ok(a),
                Ok(Err(e)) => last_err = Some(e),
                Err(_) => {
                    last_err = Some(AiError::new(
                        AiErrorKind::Timeout,
                        format!("backend '{}' timed out", b.name()),
                    ));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            AiError::new(AiErrorKind::Unavailable, "all heavy backends failed")
        }))
    }

    /// Health of every configured backend plus the rules fallback.
    pub async fn health_all(&self) -> Vec<BackendStatus> {
        let mut out = Vec::new();
        for b in &self.backends {
            out.push(b.health().await);
        }
        out.push(Backend::Rules.health().await);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_config::BackendConfig;

    fn api_cfg(name: &str, tier: Tier) -> BackendConfig {
        BackendConfig {
            name: name.to_string(),
            mode: BackendMode::Api,
            tier,
            base_url: Some("http://127.0.0.1:1/v1".to_string()),
            api_key: None,
            api_key_env: None,
            model: Some("test-model".to_string()),
            harness: None,
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(2),
        }
    }

    #[test]
    fn extract_json_finds_balanced_value_in_prose() {
        let text = "Here are the sites:\n[{\"name\": \"X\", \"base_url\": \"https://example.com\"}]\nDone.";
        let v = extract_json(text).expect("json found");
        assert!(v.is_array());
        assert_eq!(v[0]["name"], "X");
    }

    #[test]
    fn extract_json_handles_nested_braces_and_strings() {
        let text = "{\"a\": {\"b\": \"x} y\"}, \"c\": [1, 2]}";
        let v = extract_json(text).expect("json found");
        assert_eq!(v["a"]["b"], "x} y");
    }

    #[test]
    fn extract_json_returns_none_without_json() {
        assert!(extract_json("no json here at all").is_none());
    }

    #[test]
    fn parse_proposals_skips_entries_without_urls() {
        let text = "[{\"name\": \"A\", \"base_url\": \"https://a.example.com\", \"listing_url\": \"https://a.example.com/bids\"}, {\"name\": \"B\", \"base_url\": \"\", \"listing_url\": \"\"}]";
        let sites = parse_proposals(text).unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].name, "A");
    }

    #[test]
    fn parse_judgement_reads_fields() {
        let text = "{\"is_bid_page\": true, \"confidence\": 0.92, \"reason\": \"open bids listed\", \"listing_url\": \"https://x.example.com/bids\"}";
        let j = parse_judgement(text).unwrap();
        assert!(j.is_bid_page);
        assert!((j.confidence - 0.92).abs() < 1e-9);
        assert_eq!(j.listing_url.as_deref(), Some("https://x.example.com/bids"));
    }

    #[test]
    fn normalize_url_dedupes_case_trailing_slash_and_fragment() {
        assert_eq!(
            normalize_url("HTTPS://Example.COM/bids/"),
            "https://example.com/bids"
        );
        assert_eq!(
            normalize_url("https://example.com/bids#section"),
            "https://example.com/bids"
        );
        assert_eq!(normalize_url("https://example.com/bids"), normalize_url("https://EXAMPLE.com/bids/"));
    }

    #[tokio::test]
    async fn rules_propose_is_empty_and_judge_uses_classifier() {
        let b = Backend::Rules;
        let region = Region::new("US", "TX", None, Some("Austin".to_string()));
        assert!(b.propose(&region).await.unwrap().is_empty());
        let html = "<html><body><h1>Open Bids</h1><p>Procurement portal with solicitations and vendor registration.</p><a href=\"/bids/open\">Open bids</a></body></html>";
        let j = b.judge("https://example.com", html, html, "custom").await.unwrap();
        assert!(j.is_bid_page);
        assert!(j.listing_url.is_some());
        let blog = "<html><body><p>City council news and park updates.</p></body></html>";
        let j2 = b.judge("https://example.com", blog, blog, "custom").await.unwrap();
        assert!(!j2.is_bid_page);
    }

    #[tokio::test]
    async fn rules_analyze_is_unavailable() {
        let err = Backend::Rules.analyze("some bid text").await.unwrap_err();
        assert_eq!(err.kind, AiErrorKind::Unavailable);
    }

    #[tokio::test]
    async fn api_backend_unreachable_is_an_error_not_a_panic() {
        let cfg = api_cfg("dead-api", Tier::Light);
        let b = Backend::Api(cfg);
        let region = Region::new("US", "TX", None, None);
        let err = b.propose(&region).await.unwrap_err();
        assert_eq!(err.kind, AiErrorKind::Http);
    }

    #[tokio::test]
    async fn harness_not_found_reports_clearly() {
        let cfg = BackendConfig {
            name: "ghost".to_string(),
            mode: BackendMode::Harness,
            tier: Tier::Heavy,
            base_url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            harness: Some("definitely-not-a-real-binary-xyz".to_string()),
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(5),
        };
        let b = Backend::Harness(cfg);
        let region = Region::new("US", "TX", None, None);
        let err = b.propose(&region).await.unwrap_err();
        assert_eq!(err.kind, AiErrorKind::NotFound);
        assert!(err.to_string().contains("not found"), "err: {}", err);
    }

    #[tokio::test]
    async fn harness_custom_command_cat_round_trips_prompt() {
        // `cat` echoes stdin, proving the prompt-piping path works end
        // to end. The propose prompt itself contains `[]` ("return []"),
        // so the lenient parser reads that as an empty array.
        let cfg = BackendConfig {
            name: "cat-harness".to_string(),
            mode: BackendMode::Harness,
            tier: Tier::Light,
            base_url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            harness: Some("cat".to_string()),
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(10),
        };
        let b = Backend::Harness(cfg);
        let region = Region::new("US", "TX", None, None);
        let sites = b.propose(&region).await.unwrap();
        assert!(sites.is_empty());
    }

    #[tokio::test]
    async fn harness_non_json_output_is_a_parse_error() {
        // A harness that prints plain text (no JSON at all) must fail at
        // parse — never faked output.
        let cfg = BackendConfig {
            name: "hello-harness".to_string(),
            mode: BackendMode::Harness,
            tier: Tier::Light,
            base_url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            harness: Some("printf 'hello, no json here'".to_string()),
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(10),
        };
        let b = Backend::Harness(cfg);
        let region = Region::new("US", "TX", None, None);
        let err = b.propose(&region).await.unwrap_err();
        assert_eq!(err.kind, AiErrorKind::Parse);
    }

    #[tokio::test]
    async fn harness_custom_command_can_return_json() {
        // A printf command that emits a fixed JSON array: proves a working
        // harness round-trips through propose.
        let cfg = BackendConfig {
            name: "printf-harness".to_string(),
            mode: BackendMode::Harness,
            tier: Tier::Light,
            base_url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            harness: Some("printf '[{\"name\":\"Test City Bids\",\"base_url\":\"https://bids.testcity.example\",\"listing_url\":\"https://bids.testcity.example/open\",\"portal_type\":\"custom\",\"notes\":\"from harness\"}]'".to_string()),
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(10),
        };
        let b = Backend::Harness(cfg);
        let region = Region::new("US", "TX", None, None);
        let sites = b.propose(&region).await.unwrap();
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].name, "Test City Bids");
    }

    #[tokio::test]
    async fn propose_all_merges_and_dedupes_by_url() {
        // Two identical printf harnesses propose the same site: merged to one,
        // tagged with both backends.
        let mk = |name: &str| BackendConfig {
            name: name.to_string(),
            mode: BackendMode::Harness,
            tier: Tier::Light,
            base_url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            harness: Some("printf '[{\"name\":\"Test City Bids\",\"base_url\":\"https://bids.testcity.example\",\"listing_url\":\"https://bids.testcity.example/open\",\"portal_type\":\"custom\",\"notes\":\"\"}]'".to_string()),
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(10),
        };
        let mut cfg = AiConfig::default();
        cfg.backend = vec![mk("h1"), mk("h2")];
        let set = BackendSet::from_config(cfg);
        let region = Region::new("US", "TX", None, None);
        let out = set.propose_all(&region, None, None).await;
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(out.candidates[0].proposed_by.len(), 2);
        assert!(out.statuses.iter().all(|s| s.status == "ok"));
    }

    #[tokio::test]
    async fn propose_all_survives_a_failing_backend() {
        let good = BackendConfig {
            name: "good".to_string(),
            mode: BackendMode::Harness,
            tier: Tier::Light,
            base_url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            harness: Some("printf '[{\"name\":\"Test City Bids\",\"base_url\":\"https://bids.testcity.example\",\"listing_url\":\"https://bids.testcity.example/open\",\"portal_type\":\"custom\",\"notes\":\"\"}]'".to_string()),
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(10),
        };
        let bad = BackendConfig {
            name: "ghost".to_string(),
            mode: BackendMode::Harness,
            tier: Tier::Light,
            base_url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            harness: Some("definitely-not-a-real-binary-xyz".to_string()),
            enabled: true,
            cost_hint: None,
            timeout_secs: Some(5),
        };
        let mut cfg = AiConfig::default();
        cfg.backend = vec![good, bad];
        let set = BackendSet::from_config(cfg);
        let region = Region::new("US", "TX", None, None);
        let out = set.propose_all(&region, None, None).await;
        assert_eq!(out.candidates.len(), 1);
        assert_eq!(out.statuses.len(), 2);
        assert!(out.statuses.iter().any(|s| s.status == "failed"));
        assert!(out.statuses.iter().any(|s| s.status == "ok"));
    }

    #[tokio::test]
    async fn propose_all_with_no_backends_is_rules_fallback() {
        let set = BackendSet::from_config(AiConfig::default());
        let region = Region::new("US", "TX", None, None);
        let out = set.propose_all(&region, None, None).await;
        assert!(out.candidates.is_empty());
        assert!(out.notes.iter().any(|n| n.contains("rules fallback")));
    }
}
