//! AI backend configuration: a LIST of backends, not a single one.
//!
//! The owner configures backends in `data/ai.toml` (or points at another
//! file with `--ai-config`). Each backend entry is:
//!
//! ```toml
//! [[backend]]
//! name = "ollama-local"      # unique name, used by `--ai <name>`
//! mode = "api"               # "api" or "harness"
//! tier = "light"             # "light" (cheap/fast) or "heavy" (big/advanced)
//! base_url = "http://localhost:11434/v1"
//! model = "hermes3"          # free string — whatever the owner types
//! cost_hint = 0.0            # optional relative cost hint (0 = free/local)
//! enabled = true
//! ```
//!
//! API mode is a plain HTTP client against any OpenAI-compatible
//! chat-completions endpoint — OpenAI, Anthropic, GLM (Zhipu), local
//! Ollama, or anything else. Nothing is hardcoded: base URL, key, and
//! model are free strings. The key is never stored in the config file
//! itself: use `api_key_env = "OPENAI_API_KEY"` and put the key in the
//! environment, or a direct `api_key` field (not recommended — never
//! commit a key).
//!
//! Harness mode delegates to an installed coding-agent CLI by piping the
//! prompt to it and reading stdout: `claude` (Claude Code), `kilo`
//! (Kilo Code), `opencode` (OpenCode), or any custom command. The harness
//! brings its own auth — the tool stores no key for this mode.
//!
//! If no config file exists, a single backend is built from environment
//! variables (`BIDSCOUT_AI_MODE`, `BIDSCOUT_AI_BASE_URL`,
//! `BIDSCOUT_AI_API_KEY`, `BIDSCOUT_AI_MODEL`, `BIDSCOUT_AI_HARNESS`,
//! `BIDSCOUT_AI_TIER`). If neither exists, the rules provider runs
//! alone: no key, no model, no harness, no spend.
//!
//! Tiered routing (to save money): light tasks (propose, judge, extract)
//! go to `light` backends by default; heavy tasks (analyze) go to `heavy`
//! backends. The routing table below is config-driven; `--tier` and
//! `--ai` override it per run.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Light,
    Heavy,
}

impl Tier {
    pub fn parse(s: &str) -> Option<Tier> {
        match s.to_ascii_lowercase().as_str() {
            "light" => Some(Tier::Light),
            "heavy" => Some(Tier::Heavy),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Tier::Light => "light",
            Tier::Heavy => "heavy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendMode {
    Api,
    Harness,
}

impl BackendMode {
    pub fn parse(s: &str) -> Option<BackendMode> {
        match s.to_ascii_lowercase().as_str() {
            "api" => Some(BackendMode::Api),
            "harness" => Some(BackendMode::Harness),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            BackendMode::Api => "api",
            BackendMode::Harness => "harness",
        }
    }
}

/// The four tasks the AI layer performs, each with its own difficulty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiTask {
    /// Propose candidate procurement sites for a region (generic).
    Propose,
    /// Judge whether a fetched page is a real bid-listing page (generic).
    Judge,
    /// Extract the bid-listing link from a fetched page (generic).
    Extract,
    /// Deep analysis of a long bid doc / complex multi-page reasoning.
    Analyze,
}

impl AiTask {
    pub fn as_str(&self) -> &'static str {
        match self {
            AiTask::Propose => "propose",
            AiTask::Judge => "judge",
            AiTask::Extract => "extract",
            AiTask::Analyze => "analyze",
        }
    }
}

/// One backend entry in the config list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendConfig {
    pub name: String,
    pub mode: BackendMode,
    #[serde(default = "default_tier")]
    pub tier: Tier,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    /// Name of the environment variable holding the API key.
    /// Preferred over `api_key`: the key never lives in the config file.
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Harness mode: `claude`, `kilo`, `opencode`, or a custom command.
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Optional relative cost hint (0 = free/local). Used for display and
    /// for choosing the cheapest backend inside a tier.
    #[serde(default)]
    pub cost_hint: Option<f64>,
    /// Per-backend timeout override in seconds.
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

fn default_tier() -> Tier {
    Tier::Light
}

fn default_true() -> bool {
    true
}

impl BackendConfig {
    /// Resolve the API key for this backend: direct value first, then the
    /// named environment variable. Only checks for emptiness — the key is
    /// never logged, never written anywhere.
    pub fn resolve_api_key(&self) -> Option<String> {
        if let Some(k) = &self.api_key {
            if !k.trim().is_empty() {
                return Some(k.clone());
            }
        }
        if let Some(var) = &self.api_key_env {
            if let Ok(v) = std::env::var(var) {
                if !v.trim().is_empty() {
                    return Some(v);
                }
            }
        }
        None
    }

    /// The model name to send, if one is configured. There is no
    /// implicit default: a missing model is a config error at call
    /// time, never a silent fallback to a local model.
    pub fn model_name(&self) -> Option<String> {
        self.model.clone().filter(|m| !m.trim().is_empty())
    }

    /// The base URL to call, if one is configured. There is no
    /// implicit default: a missing base URL is a config error at call
    /// time, never a silent fallback to a local Ollama server.
    pub fn base_url(&self) -> Option<String> {
        self.base_url.clone().filter(|u| !u.trim().is_empty())
    }
}

/// Routing table: which tier each task uses by default. Light is the
/// default wherever it is safe — the cheap model does the generic work,
/// the big model is only spent where it matters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Routing {
    #[serde(default = "tier_light")]
    pub propose: Tier,
    #[serde(default = "tier_light")]
    pub judge: Tier,
    #[serde(default = "tier_light")]
    pub extract: Tier,
    #[serde(default = "tier_heavy")]
    pub analyze: Tier,
    /// Confidence below this escalates a light judgement to a heavy backend.
    #[serde(default = "default_threshold")]
    pub light_confidence_threshold: f64,
}

fn tier_light() -> Tier {
    Tier::Light
}

fn tier_heavy() -> Tier {
    Tier::Heavy
}

fn default_threshold() -> f64 {
    0.6
}

impl Default for Routing {
    fn default() -> Self {
        Routing {
            propose: Tier::Light,
            judge: Tier::Light,
            extract: Tier::Light,
            analyze: Tier::Heavy,
            light_confidence_threshold: 0.6,
        }
    }
}

impl Routing {
    pub fn tier_for(&self, task: AiTask) -> Tier {
        match task {
            AiTask::Propose => self.propose,
            AiTask::Judge => self.judge,
            AiTask::Extract => self.extract,
            AiTask::Analyze => self.analyze,
        }
    }
}

/// The whole AI config file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiConfig {
    /// Max parallel backend calls in a fan-out.
    #[serde(default = "default_concurrency")]
    pub max_concurrency: usize,
    /// Per-backend timeout in seconds.
    #[serde(default = "default_timeout")]
    pub backend_timeout_secs: u64,
    #[serde(default)]
    pub routing: Routing,
    #[serde(default)]
    pub backend: Vec<BackendConfig>,
}

fn default_concurrency() -> usize {
    3
}

fn default_timeout() -> u64 {
    60
}

impl AiConfig {
    /// Load from `path`. If the file does not exist, build a single-backend
    /// config from environment variables, or an empty config (rules only).
    pub fn load(path: &Path) -> Result<AiConfig, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|e| format!("cannot parse AI config {}: {}", path.display(), e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::from_env()),
            Err(e) => Err(format!("cannot read AI config {}: {}", path.display(), e)),
        }
    }

    /// Single-backend config from environment variables. No key is ever
    /// required: if the mode is unset, this is an empty config and the
    /// rules provider runs alone.
    pub fn from_env() -> AiConfig {
        let mode = std::env::var("BIDSCOUT_AI_MODE").unwrap_or_default();
        let mode = BackendMode::parse(&mode);
        let Some(mode) = mode else {
            return AiConfig::default();
        };
        let tier = std::env::var("BIDSCOUT_AI_TIER")
            .ok()
            .and_then(|t| Tier::parse(&t))
            .unwrap_or(Tier::Light);
        let backend = BackendConfig {
            name: "env".to_string(),
            mode,
            tier,
            base_url: std::env::var("BIDSCOUT_AI_BASE_URL").ok(),
            api_key: std::env::var("BIDSCOUT_AI_API_KEY").ok(),
            api_key_env: None,
            model: std::env::var("BIDSCOUT_AI_MODEL").ok(),
            harness: std::env::var("BIDSCOUT_AI_HARNESS").ok(),
            enabled: true,
            cost_hint: None,
            timeout_secs: None,
        };
        AiConfig {
            backend: vec![backend],
            ..Default::default()
        }
    }

    /// Enabled backends, in config order.
    pub fn enabled_backends(&self) -> Vec<&BackendConfig> {
        self.backend.iter().filter(|b| b.enabled).collect()
    }

    pub fn find(&self, name: &str) -> Option<&BackendConfig> {
        self.backend
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
    }

    /// Backends for a task: forced name wins, else forced tier, else the
    /// routing table's tier. Returns the chosen backends plus a note when
    /// the choice fell back (e.g. routed tier empty, so the other tier is
    /// used — with a cost warning the caller should show).
    pub fn backends_for(
        &self,
        task: AiTask,
        force_name: Option<&str>,
        force_tier: Option<Tier>,
    ) -> (Vec<BackendConfig>, Option<String>) {
        if let Some(name) = force_name {
            if name.eq_ignore_ascii_case("rules") {
                return (
                    vec![],
                    Some("rules provider only (forced with --ai rules)".to_string()),
                );
            }
            if let Some(b) = self.find(name) {
                if b.enabled {
                    return (vec![b.clone()], None);
                }
                return (
                    vec![],
                    Some(format!("backend '{}' is disabled in the AI config", name)),
                );
            }
            return (
                vec![],
                Some(format!("backend '{}' is not in the AI config", name)),
            );
        }
        let tier = force_tier.unwrap_or_else(|| self.routing.tier_for(task));
        let in_tier: Vec<BackendConfig> = self
            .enabled_backends()
            .into_iter()
            .filter(|b| b.tier == tier)
            .cloned()
            .collect();
        if !in_tier.is_empty() {
            return (in_tier, None);
        }
        // Routed tier is empty. Fall back to the other tier ONLY when the
        // routed tier is light: a heavy backend can do light work safely
        // (it just costs more, and the note says so). Never silently fall
        // back the other way — a light backend doing a heavy task would
        // quietly produce a worse answer; for heavy tasks with no heavy
        // backend, the run fails clearly instead.
        if tier == Tier::Heavy {
            return (
                vec![],
                Some(
                    "no heavy backends configured — configure one in data/ai.toml or pass --ai <name> to force a backend"
                        .to_string(),
                ),
            );
        }
        let other: Vec<BackendConfig> = self
            .enabled_backends()
            .into_iter()
            .filter(|b| b.tier != tier)
            .cloned()
            .collect();
        if other.is_empty() {
            return (vec![], None);
        }
        let note = format!(
            "no {} backends configured — using {} backend(s) for a {} task (costs more; add a {} backend to save money)",
            tier.as_str(),
            other[0].tier.as_str(),
            task.as_str(),
            tier.as_str()
        );
        (other, Some(note))
    }
}

/// Default AI config path: `data/ai.toml` next to the working directory.
pub fn default_ai_config_path() -> std::path::PathBuf {
    std::path::PathBuf::from("data").join("ai.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
max_concurrency = 2
backend_timeout_secs = 45

[[backend]]
name = "ollama-local"
mode = "api"
tier = "light"
base_url = "http://localhost:11434/v1"
model = "hermes3"
cost_hint = 0.0

[[backend]]
name = "flash-api"
mode = "api"
tier = "light"
base_url = "https://api.example.com/v1"
api_key_env = "EXAMPLE_API_KEY"
model = "flash-model"
cost_hint = 0.1

[[backend]]
name = "frontier"
mode = "api"
tier = "heavy"
base_url = "https://api.example.com/v1"
api_key_env = "EXAMPLE_API_KEY"
model = "big-model"
cost_hint = 1.0

[[backend]]
name = "claude-code"
mode = "harness"
tier = "heavy"
harness = "claude"
"#;

    #[test]
    fn config_parses_with_all_fields() {
        let cfg: AiConfig = toml::from_str(SAMPLE).unwrap();
        assert_eq!(cfg.backend.len(), 4);
        assert_eq!(cfg.max_concurrency, 2);
        assert_eq!(cfg.backend_timeout_secs, 45);
        assert_eq!(cfg.backend[0].tier, Tier::Light);
        assert_eq!(cfg.backend[2].tier, Tier::Heavy);
        assert_eq!(cfg.backend[3].mode, BackendMode::Harness);
        assert_eq!(cfg.backend[1].api_key_env.as_deref(), Some("EXAMPLE_API_KEY"));
    }

    #[test]
    fn routing_defaults_light_for_generic_heavy_for_analyze() {
        let cfg = AiConfig::default();
        assert_eq!(cfg.routing.tier_for(AiTask::Propose), Tier::Light);
        assert_eq!(cfg.routing.tier_for(AiTask::Judge), Tier::Light);
        assert_eq!(cfg.routing.tier_for(AiTask::Extract), Tier::Light);
        assert_eq!(cfg.routing.tier_for(AiTask::Analyze), Tier::Heavy);
        assert!((cfg.routing.light_confidence_threshold - 0.6).abs() < f64::EPSILON);
    }

    #[test]
    fn backends_for_routes_by_tier() {
        let cfg: AiConfig = toml::from_str(SAMPLE).unwrap();
        let (light, note) = cfg.backends_for(AiTask::Propose, None, None);
        assert_eq!(light.len(), 2);
        assert!(note.is_none());
        let (heavy, _) = cfg.backends_for(AiTask::Analyze, None, None);
        assert_eq!(heavy.len(), 2);
    }

    #[test]
    fn backends_for_empty_tier_falls_back_with_cost_note() {
        let mut cfg: AiConfig = toml::from_str(SAMPLE).unwrap();
        cfg.backend.retain(|b| b.tier == Tier::Heavy);
        let (backends, note) = cfg.backends_for(AiTask::Propose, None, None);
        assert_eq!(backends.len(), 2);
        let note = note.expect("fallback must be noted");
        assert!(note.contains("costs more"), "note: {}", note);
    }

    #[test]
    fn backends_for_heavy_task_never_silently_falls_back_to_light() {
        // Only light backends configured: a heavy task (analyze) must NOT
        // silently use a light backend — it fails clearly instead.
        let mut cfg: AiConfig = toml::from_str(SAMPLE).unwrap();
        cfg.backend.retain(|b| b.tier == Tier::Light);
        let (backends, note) = cfg.backends_for(AiTask::Analyze, None, None);
        assert!(backends.is_empty());
        let note = note.expect("heavy fallback must be explained");
        assert!(note.contains("no heavy backends"), "note: {}", note);
    }

    #[test]
    fn backends_for_forced_name_and_unknown_name() {
        let cfg: AiConfig = toml::from_str(SAMPLE).unwrap();
        let (one, note) = cfg.backends_for(AiTask::Propose, Some("frontier"), None);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].name, "frontier");
        assert!(note.is_none());
        let (none, note) = cfg.backends_for(AiTask::Propose, Some("nope"), None);
        assert!(none.is_empty());
        assert!(note.unwrap().contains("not in the AI config"));
    }

    #[test]
    fn api_key_resolves_from_env_var_name() {
        std::env::set_var("BIDSCOUT_TEST_KEY_VAR", "secret-value");
        let b = BackendConfig {
            name: "t".to_string(),
            mode: BackendMode::Api,
            tier: Tier::Light,
            base_url: None,
            api_key: None,
            api_key_env: Some("BIDSCOUT_TEST_KEY_VAR".to_string()),
            model: None,
            harness: None,
            enabled: true,
            cost_hint: None,
            timeout_secs: None,
        };
        assert_eq!(b.resolve_api_key().as_deref(), Some("secret-value"));
        std::env::remove_var("BIDSCOUT_TEST_KEY_VAR");
        let b2 = BackendConfig {
            api_key_env: Some("BIDSCOUT_TEST_KEY_VAR".to_string()),
            ..b.clone()
        };
        assert_eq!(b2.resolve_api_key(), None);
    }

    #[test]
    fn from_env_empty_when_mode_unset() {
        std::env::remove_var("BIDSCOUT_AI_MODE");
        let cfg = AiConfig::from_env();
        assert!(cfg.backend.is_empty());
    }
}
