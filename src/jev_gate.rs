//! JEV confidence gate on screening verdicts.
//!
//! Purpose: never auto-kill a chaseable site/bid on weak evidence.
//! The local, deterministic gate may return `no_go` **only** when the
//! rules classifier says "not a bid page" with confidence at or above
//! the threshold (default 0.70, overridable via `JEV_THRESHOLD`).
//! Everything else that is not a confident pass is `review` — a human
//! or agent looks before anything is dropped. A confident pass is `go`.
//!
//! `ScreeningVerdict` is the JSON shape exchanged with the gateway at
//! `POST /api/jev/gate` (`GATE_PATH`): this module builds that payload
//! (`gate_request_json`) and parses a gateway response tolerantly
//! (`parse_gateway_response`, unknown fields ignored, common aliases
//! accepted). No gateway base URL is configured in this repo, so no
//! hosted call is made from here; the transport belongs to the gateway
//! caller.
//!
//! Hosted JEV access, when the owner enables it, uses a key supplied
//! at runtime only via the `TYPESAFE_API_KEY` environment variable.
//! No key is baked into source, config, or the container image, and
//! the key value is never read into a verdict, logged, or printed —
//! only its presence is checked. Without a key, the hosted path falls
//! back to `review` (`hosted_or_review`); the local rules gate above
//! remains available offline and is what `check`/`discover` print.
//!
//! The gate is advisory output only: it never changes registry
//! behaviour. In particular a low-confidence verdict changes nothing —
//! `is_bid_page` alone still drives verified/candidate/dead exactly
//! as before.

use crate::classifier::PageVerdict;
use serde::{Deserialize, Serialize};

/// Gateway endpoint this verdict JSON is compatible with.
pub const GATE_PATH: &str = "/api/jev/gate";
/// Environment variable overriding the auto-no-go threshold.
pub const THRESHOLD_ENV: &str = "JEV_THRESHOLD";
/// Environment variable carrying the hosted JEV key (runtime only).
#[allow(dead_code)]
pub const HOSTED_KEY_ENV: &str = "TYPESAFE_API_KEY";
/// Default auto-no-go threshold: auto-no-go only at >= 0.70.
pub const DEFAULT_THRESHOLD: f64 = 0.70;

/// Gate decision. Serialized as `go` / `no_go` / `review`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateDecision {
    Go,
    #[serde(alias = "no-go", alias = "auto_no_go", alias = "nogo")]
    NoGo,
    Review,
}

impl GateDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            GateDecision::Go => "go",
            GateDecision::NoGo => "no_go",
            GateDecision::Review => "review",
        }
    }
}

/// Where a verdict came from. Serialized snake_case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateSource {
    /// Deterministic local rules gate (offline, no key needed).
    LocalRules,
    /// Hosted JEV via the gateway.
    Hosted,
    /// Hosted path unavailable (e.g. no key): fell back to review.
    LocalFallback,
}

/// Screening verdict JSON, compatible with gateway `POST /api/jev/gate`
/// as both request payload and response body. Deserialization is
/// tolerant: missing optional fields default, unknown fields are
/// ignored, and `decision` accepts common aliases.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreeningVerdict {
    pub decision: GateDecision,
    /// Confidence in the underlying classification, `0.0..=1.0`.
    pub confidence: f64,
    /// Threshold the decision was made against.
    #[serde(default = "default_threshold")]
    pub threshold: f64,
    /// Underlying classifier outcome, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_bid_page: Option<bool>,
    #[serde(default)]
    pub reasons: Vec<String>,
    #[serde(default)]
    pub keyword_hits: Vec<String>,
    #[serde(default)]
    pub listing_link_count: usize,
    #[serde(default = "default_source")]
    pub source: GateSource,
    /// Site/page the verdict is about, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

fn default_threshold() -> f64 {
    DEFAULT_THRESHOLD
}
fn default_source() -> GateSource {
    GateSource::LocalRules
}

/// Parse a threshold value: must be a finite number in `0.0..=1.0`;
/// anything else (unset, unparseable, out of range) falls back to the
/// default rather than silently weakening or strengthening the gate.
pub fn parse_threshold(raw: Option<&str>) -> f64 {
    raw.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
        .unwrap_or(DEFAULT_THRESHOLD)
}

/// Threshold from the `JEV_THRESHOLD` environment variable.
pub fn threshold_from_env() -> f64 {
    parse_threshold(std::env::var(THRESHOLD_ENV).ok().as_deref())
}

/// Is a hosted key present in the environment? Presence only — the
/// value is never returned, stored, or logged.
#[allow(dead_code)]
pub fn hosted_key_present() -> bool {
    std::env::var(HOSTED_KEY_ENV)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

/// Local deterministic gate over a classifier verdict.
///
/// - Confident pass (`is_bid_page` and confidence >= threshold): `go`.
/// - Confident fail (not a bid page and confidence >= threshold):
///   `no_go` — the only auto-no-go path.
/// - Everything else: `review`.
pub fn evaluate_local(
    verdict: &PageVerdict,
    threshold: f64,
    url: Option<&str>,
) -> ScreeningVerdict {
    let threshold = parse_threshold(Some(&threshold.to_string()));
    let confidence = verdict.confidence.clamp(0.0, 1.0);
    let decision = if confidence >= threshold {
        if verdict.is_bid_page {
            GateDecision::Go
        } else {
            GateDecision::NoGo
        }
    } else {
        GateDecision::Review
    };
    ScreeningVerdict {
        decision,
        confidence,
        threshold,
        is_bid_page: Some(verdict.is_bid_page),
        reasons: verdict.reasons.clone(),
        keyword_hits: verdict.keyword_hits.clone(),
        listing_link_count: verdict.listing_links.len(),
        source: GateSource::LocalRules,
        url: url.map(str::to_string),
    }
}

/// Hosted-path entry point. With no `TYPESAFE_API_KEY` in the
/// environment there is no hosted call to make, so this falls back to
/// `review` (never auto-no-go, never a crash, never a baked-in key).
/// With a key present it still makes no network call from this repo —
/// no gateway base URL is configured here — and returns `review`
/// saying so; callers that own the gateway transport should POST
/// `gate_request_json(..)` to `GATE_PATH` and parse the reply with
/// `parse_gateway_response`. `key_present` is a parameter (rather
/// than read here) so tests never touch the real environment.
#[allow(dead_code)]
pub fn hosted_or_review(
    verdict: &PageVerdict,
    threshold: f64,
    url: Option<&str>,
    key_present: bool,
) -> ScreeningVerdict {
    let mut v = evaluate_local(verdict, threshold, url);
    v.decision = GateDecision::Review;
    v.source = GateSource::LocalFallback;
    v.reasons.push(if key_present {
        format!(
            "hosted JEV key present via {} but no gateway transport configured in bidscout; \
             POST the verdict JSON to {} from the gateway caller — review until then",
            HOSTED_KEY_ENV, GATE_PATH
        )
    } else {
        format!(
            "no {} in environment; hosted JEV unavailable, falling back to review \
             (local rules gate remains available offline)",
            HOSTED_KEY_ENV
        )
    });
    v
}

/// JSON payload for gateway `POST /api/jev/gate`.
pub fn gate_request_json(verdict: &ScreeningVerdict) -> Result<String, String> {
    serde_json::to_string(verdict).map_err(|e| format!("cannot serialize screening verdict: {}", e))
}

/// Parse a gateway response body into a `ScreeningVerdict`.
/// Confidence is clamped into `0.0..=1.0`; a `no_go` below its own
/// threshold is downgraded to `review`, so a malformed or over-eager
/// hosted reply can never auto-kill on weak evidence.
#[allow(dead_code)]
pub fn parse_gateway_response(body: &str) -> Result<ScreeningVerdict, String> {
    let mut v: ScreeningVerdict =
        serde_json::from_str(body).map_err(|e| format!("invalid gateway verdict JSON: {}", e))?;
    v.confidence = v.confidence.clamp(0.0, 1.0);
    v.threshold = parse_threshold(Some(&v.threshold.to_string()));
    if v.decision == GateDecision::NoGo && v.confidence < v.threshold {
        v.decision = GateDecision::Review;
        v.reasons
            .push("gateway no_go below threshold downgraded to review by local gate".to_string());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(is_bid_page: bool, confidence: f64) -> PageVerdict {
        PageVerdict {
            is_bid_page,
            confidence,
            keyword_hits: vec!["bid".to_string()],
            listing_links: vec!["/bids".to_string()],
            reasons: vec!["synthetic".to_string()],
        }
    }

    #[test]
    fn auto_no_go_only_at_or_above_threshold() {
        assert_eq!(
            evaluate_local(&verdict(false, 0.69), 0.70, None).decision,
            GateDecision::Review
        );
        assert_eq!(
            evaluate_local(&verdict(false, 0.70), 0.70, None).decision,
            GateDecision::NoGo
        );
        assert_eq!(
            evaluate_local(&verdict(false, 0.95), 0.70, None).decision,
            GateDecision::NoGo
        );
    }

    #[test]
    fn confident_pass_is_go_weak_pass_is_review() {
        assert_eq!(
            evaluate_local(&verdict(true, 0.90), 0.70, None).decision,
            GateDecision::Go
        );
        assert_eq!(
            evaluate_local(&verdict(true, 0.65), 0.70, None).decision,
            GateDecision::Review
        );
    }

    #[test]
    fn threshold_env_parsing_is_strict_with_default() {
        assert_eq!(parse_threshold(None), DEFAULT_THRESHOLD);
        assert_eq!(parse_threshold(Some("0.85")), 0.85);
        assert_eq!(parse_threshold(Some(" 0.5 ")), 0.5);
        assert_eq!(parse_threshold(Some("banana")), DEFAULT_THRESHOLD);
        assert_eq!(parse_threshold(Some("1.5")), DEFAULT_THRESHOLD);
        assert_eq!(parse_threshold(Some("-0.1")), DEFAULT_THRESHOLD);
        assert_eq!(parse_threshold(Some("")), DEFAULT_THRESHOLD);
    }

    #[test]
    fn custom_threshold_moves_the_gate() {
        assert_eq!(
            evaluate_local(&verdict(false, 0.80), 0.85, None).decision,
            GateDecision::Review
        );
        assert_eq!(
            evaluate_local(&verdict(false, 0.80), 0.75, None).decision,
            GateDecision::NoGo
        );
    }

    #[test]
    fn no_key_hosted_path_falls_back_to_review() {
        // Even a confident negative must not auto-no-go via the
        // hosted path when no key is configured.
        let v = hosted_or_review(&verdict(false, 0.95), 0.70, None, false);
        assert_eq!(v.decision, GateDecision::Review);
        assert_eq!(v.source, GateSource::LocalFallback);
        assert!(v.reasons.iter().any(|r| r.contains(HOSTED_KEY_ENV)));
        // Key present but no transport configured here: still review,
        // and no key value can appear in the output.
        let v2 = hosted_or_review(&verdict(false, 0.95), 0.70, None, true);
        assert_eq!(v2.decision, GateDecision::Review);
        assert!(v2.reasons.iter().any(|r| r.contains(GATE_PATH)));
    }

    #[test]
    fn verdict_json_round_trips_for_gateway() {
        let v = evaluate_local(
            &verdict(false, 0.90),
            0.70,
            Some("https://example.gov/bids"),
        );
        let json = gate_request_json(&v).unwrap();
        assert!(json.contains("\"decision\":\"no_go\""), "{}", json);
        assert!(json.contains("\"confidence\":0.9"), "{}", json);
        assert!(json.contains("\"threshold\":0.7"), "{}", json);
        assert!(json.contains("\"source\":\"local_rules\""), "{}", json);
        let back = parse_gateway_response(&json).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn gateway_response_parsing_is_tolerant_and_safe() {
        // Minimal body, alias decision, unknown field: parses.
        let v =
            parse_gateway_response(r#"{"decision":"no-go","confidence":0.9,"extra":"ignored"}"#)
                .unwrap();
        assert_eq!(v.decision, GateDecision::NoGo);
        assert_eq!(v.threshold, DEFAULT_THRESHOLD);
        // Weak no_go from the gateway is downgraded to review.
        let weak = parse_gateway_response(r#"{"decision":"no_go","confidence":0.4}"#).unwrap();
        assert_eq!(weak.decision, GateDecision::Review);
        // Garbage is an error, never a silent verdict.
        assert!(parse_gateway_response("not json").is_err());
        assert!(parse_gateway_response(r#"{"confidence":0.9}"#).is_err());
    }

    #[test]
    fn confidence_is_clamped() {
        let v = evaluate_local(&verdict(false, 1.7), 0.70, None);
        assert_eq!(v.confidence, 1.0);
        let v = parse_gateway_response(r#"{"decision":"go","confidence":2.5}"#).unwrap();
        assert_eq!(v.confidence, 1.0);
    }
}
