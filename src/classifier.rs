//! Page classifier: decides, from a fetched page alone, whether it looks
//! like a real procurement / bid-listing page. This is the HTTP verifier —
//! it, not any AI, decides whether a site is `verified` in the registry.
//! The AI judge is advisory only; the classifier's verdict is decisive.

/// Outcome of classifying one fetched page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageVerdict {
    /// Does this look like a live bid-listing page (or, for `directory`
    /// portal types, a live supplier directory)?
    pub is_bid_page: bool,
    /// Rules-derived confidence in `is_bid_page`, in `0.0..=1.0`.
    ///
    /// This is a documented heuristic, not a calibrated probability and
    /// not an AI/model score. It is derived only from the deterministic
    /// evidence the classifier already collected (HTTP status, keyword
    /// hits, listing links; see `confidence_for` for the exact table).
    /// Strong, corroborated evidence scores high; ambiguous evidence
    /// (e.g. keywords with no listing link, a 403 bot wall, an empty
    /// body, a failed fetch) scores below the JEV gate threshold so the
    /// gate routes it to review instead of auto-no-go. Confidence never
    /// changes `is_bid_page` or any registry status by itself.
    pub confidence: f64,
    /// Bid/procurement keywords found in the visible text.
    pub keyword_hits: Vec<String>,
    /// Links on the page that look like they lead to bid listings.
    pub listing_links: Vec<String>,
    /// Human-readable reasons for the verdict, recorded in the registry.
    pub reasons: Vec<String>,
}


impl PageVerdict {
    /// Verdict for a page that could not be fetched at all. Confidence
    /// is deliberately low (0.25): a network failure says almost
    /// nothing about whether the site is a bid page, so the JEV gate
    /// must route it to review, never auto-no-go.
    pub fn fetch_failed(reason: String) -> Self {
        PageVerdict {
            is_bid_page: false,
            confidence: 0.25,
            keyword_hits: vec![],
            listing_links: vec![],
            reasons: vec![reason],
        }
    }
}

/// Rules-derived confidence heuristic (see `PageVerdict::confidence`).
///
/// Exact table (`hits` = distinct keyword hits, `links` = listing links):
/// - HTTP 404/410: 0.85 (page is gone); 401/403: 0.30 (auth/bot wall —
///   the page may well exist behind it); any other non-200: 0.50.
/// - Empty body on HTTP 200: 0.40.
/// - Directory pass (`hits >= 2`): `0.62 + 0.08*(hits-2)`, capped 0.95.
/// - Directory fail: `hits == 0` => 0.85, `hits == 1` => 0.55.
/// - Bid pass (`hits >= 3` and `links >= 1`):
///   `0.65 + 0.05*min(hits-3, 4) + 0.04*min(links-1, 3)`, capped 0.97.
///   A bare-minimum pass therefore scores 0.65 — below the default
///   0.70 gate threshold — and is flagged for review in gate output,
///   while registry behaviour is unchanged.
/// - Bid keywords but no listing link (`hits >= 3`, `links == 0`): 0.45.
/// - Otherwise (weak/no keywords): `hits == 2` => 0.60 with links /
///   0.65 without; `hits == 1` => 0.75; `hits == 0` => 0.80 with
///   links / 0.90 without. A page with no bid evidence at all is the
///   one negative verdict confident enough to auto-no-go.
fn confidence_for(
    status: u16,
    empty_body: bool,
    is_directory: bool,
    is_bid_page: bool,
    hits: usize,
    links: usize,
) -> f64 {
    let c: f64 = if status != 200 {
        match status {
            404 | 410 => 0.85,
            401 | 403 => 0.30,
            _ => 0.50,
        }
    } else if empty_body {
        0.40
    } else if is_directory {
        if is_bid_page {
            0.62 + 0.08 * (hits.saturating_sub(2) as f64)
        } else if hits == 0 {
            0.85
        } else {
            0.55
        }
    } else if is_bid_page {
        0.65 + 0.05 * (hits.saturating_sub(3).min(4) as f64)
            + 0.04 * (links.saturating_sub(1).min(3) as f64)
    } else if hits >= 3 {
        0.45 // keywords present but no listing link: ambiguous
    } else {
        match (hits, links > 0) {
            (2, true) => 0.60,
            (2, false) => 0.65,
            (1, _) => 0.75,
            _ if links > 0 => 0.80,
            _ => 0.90,
        }
    };
    c.clamp(0.0, 0.97)
}

const BID_KEYWORDS: &[&str] = &[
    "bid",
    "bids",
    "bidding",
    "procurement",
    "solicitation",
    "solicitations",
    "rfp",
    "rfq",
    "ifb",
    "invitation to bid",
    "request for proposal",
    "request for quotation",
    "tender",
    "contract opportunities",
    "vendor",
    "vendors",
];

const DIRECTORY_KEYWORDS: &[&str] = &[
    "supplier",
    "suppliers",
    "directory",
    "register",
    "registration",
    "business",
    "businesses",
    "vendor",
    "vendors",
];

const LISTING_LINK_HINTS: &[&str] = &[
    "bid",
    "solicitation",
    "rfp",
    "rfq",
    "opportunit",
    "listing",
    "search",
    "open",
    "contract",
    "tender",
];

/// Strip HTML tags and decode the few entities that matter, leaving
/// visible text (lowercased) for keyword matching. Byte-level scan, so
/// multi-byte characters (e.g. zero-width spaces in real pages) can
/// never panic it.
pub fn visible_text(html: &str) -> String {
    let lower = html.to_lowercase();
    let bytes = lower.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(lower.len());
    let mut i = 0;
    let mut in_tag = false;
    let mut skip = false; // inside <script> / <style> content
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"<script") || rest.starts_with(b"<style") {
            skip = true;
            in_tag = true;
            i += 1;
            continue;
        }
        if rest.starts_with(b"</script") || rest.starts_with(b"</style") {
            skip = false;
            while i < bytes.len() && bytes[i] != b'>' {
                i += 1;
            }
            i += 1; // past '>'
            continue;
        }
        match bytes[i] {
            b'<' => in_tag = true,
            b'>' => {
                in_tag = false;
                out.push(b' ');
            }
            _ => {
                if !in_tag && !skip {
                    out.push(bytes[i]);
                }
            }
        }
        i += 1;
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    text.replace("&amp;", "&")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

/// Whole-word / whole-phrase keyword hits in the visible text.
/// The text is first normalized (every non-alphanumeric char becomes a
/// space, runs collapsed), so word boundaries are exact and punctuation
/// like "bids," still matches "bids" — while "forbidden" never matches
/// "bid".
fn keyword_hits(text: &str, keywords: &[&str]) -> Vec<String> {
    let clean: String = text
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let padded = format!(" {} ", clean.split_whitespace().collect::<Vec<_>>().join(" "));
    let mut hits = Vec::new();
    for kw in keywords {
        if padded.contains(&format!(" {} ", kw)) {
            hits.push(kw.to_string());
        }
    }
    hits
}

/// Extract `href` values from the HTML.
fn hrefs(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = html.to_lowercase();
    let mut start = 0;
    while let Some(pos) = lower[start..].find("href=") {
        let mut idx = start + pos + 5;
        // Skip whitespace and quote.
        while idx < lower.len()
            && (lower.as_bytes()[idx] == b' ' || lower.as_bytes()[idx] == b'"' || lower.as_bytes()[idx] == b'\'')
        {
            idx += 1;
        }
        let mut end = idx;
        while end < lower.len()
            && lower.as_bytes()[end] != b'"'
            && lower.as_bytes()[end] != b'\''
            && lower.as_bytes()[end] != b' '
            && lower.as_bytes()[end] != b'>'
        {
            end += 1;
        }
        if end > idx {
            out.push(lower[idx..end].to_string());
        }
        start = end;
    }
    out
}

/// Classify a fetched page. `status` is the HTTP status code, `html` the
/// body, `portal_type` the registry portal type (e.g. `lapac`, `bidnet`,
/// `bonfire`, `directory`, `custom`, `unknown`).
pub fn classify(status: u16, html: &str, portal_type: &str) -> PageVerdict {
    let mut reasons = Vec::new();
    if status != 200 {
        reasons.push(format!("HTTP {} — page did not load", status));
        return PageVerdict {
            is_bid_page: false,
            confidence: confidence_for(status, false, false, false, 0, 0),
            keyword_hits: vec![],
            listing_links: vec![],
            reasons,
        };
    }
    if html.trim().is_empty() {
        reasons.push("empty response body".to_string());
        return PageVerdict {
            is_bid_page: false,
            confidence: confidence_for(status, true, false, false, 0, 0),
            keyword_hits: vec![],
            listing_links: vec![],
            reasons,
        };
    }

    let text = visible_text(html);
    let links = hrefs(html);
    let listing_links: Vec<String> = links
        .into_iter()
        .filter(|h| LISTING_LINK_HINTS.iter().any(|hint| h.contains(hint)))
        .collect();

    if portal_type.eq_ignore_ascii_case("directory") {
        let hits = keyword_hits(&text, DIRECTORY_KEYWORDS);
        if hits.len() >= 2 {
            reasons.push(format!(
                "supplier-directory page: {} directory keywords ({})",
                hits.len(),
                hits.join(", ")
            ));
            let confidence =
                confidence_for(status, false, true, true, hits.len(), listing_links.len());
            return PageVerdict {
                is_bid_page: true,
                confidence,
                keyword_hits: hits,
                listing_links,
                reasons,
            };
        }
        reasons.push(format!(
            "directory keywords too weak ({} found: {})",
            hits.len(),
            hits.join(", ")
        ));
        let confidence =
            confidence_for(status, false, true, false, hits.len(), listing_links.len());
        return PageVerdict {
            is_bid_page: false,
            confidence,
            keyword_hits: hits,
            listing_links,
            reasons,
        };
    }

    let hits = keyword_hits(&text, BID_KEYWORDS);
    if hits.len() >= 3 && !listing_links.is_empty() {
        reasons.push(format!(
            "bid-listing page: {} bid keywords ({}) and {} listing link(s)",
            hits.len(),
            hits.join(", "),
            listing_links.len()
        ));
        let confidence =
            confidence_for(status, false, false, true, hits.len(), listing_links.len());
        PageVerdict {
            is_bid_page: true,
            confidence,
            keyword_hits: hits,
            listing_links,
            reasons,
        }
    } else if hits.len() >= 3 {
        reasons.push(format!(
            "bid keywords present ({}) but no listing link found",
            hits.join(", ")
        ));
        let confidence =
            confidence_for(status, false, false, false, hits.len(), listing_links.len());
        PageVerdict {
            is_bid_page: false,
            confidence,
            keyword_hits: hits,
            listing_links,
            reasons,
        }
    } else {
        reasons.push(format!(
            "does not look like a bid-listing page ({} bid keywords: {})",
            hits.len(),
            hits.join(", ")
        ));
        let confidence =
            confidence_for(status, false, false, false, hits.len(), listing_links.len());
        PageVerdict {
            is_bid_page: false,
            confidence,
            keyword_hits: hits,
            listing_links,
            reasons,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BID_PAGE: &str = r#"<!doctype html><html><head><title>Open Bids</title></head><body>
        <h1>Current Solicitations</h1>
        <p>Welcome to the procurement portal. Browse open bids and submit your vendor registration.</p>
        <a href="/bids/open">View open bids</a>
        <a href="/solicitations/search">Search solicitations</a>
        <a href="/about">About us</a>
        </body></html>"#;

    const BLOG_PAGE: &str = r#"<!doctype html><html><head><title>City News</title></head><body>
        <h1>Mayor announces park renovation</h1>
        <p>The city council met on Tuesday to discuss the new playground.</p>
        <a href="/news">More news</a>
        </body></html>"#;

    const DIRECTORY_PAGE: &str = r#"<!doctype html><html><head><title>Source Louisiana</title></head><body>
        <h1>Supplier Directory</h1>
        <p>Register your business to get discovered by corporate buyers. Join the supplier network today.</p>
        <a href="/register">Get registered</a>
        </body></html>"#;

    #[test]
    fn bid_page_classifies_verified() {
        let v = classify(200, BID_PAGE, "custom");
        assert!(v.is_bid_page, "reasons: {:?}", v.reasons);
        assert!(v.keyword_hits.len() >= 3);
        assert!(!v.listing_links.is_empty());
    }

    #[test]
    fn blog_page_does_not_classify() {
        let v = classify(200, BLOG_PAGE, "custom");
        assert!(!v.is_bid_page);
        assert!(v.keyword_hits.is_empty());
    }

    #[test]
    fn non_200_never_verifies() {
        let v = classify(403, BID_PAGE, "custom");
        assert!(!v.is_bid_page);
        assert!(v.reasons[0].contains("403"));
        let v = classify(404, BID_PAGE, "custom");
        assert!(!v.is_bid_page);
    }

    #[test]
    fn empty_body_does_not_verify() {
        let v = classify(200, "   ", "custom");
        assert!(!v.is_bid_page);
    }

    #[test]
    fn directory_portal_type_uses_directory_keywords() {
        let v = classify(200, DIRECTORY_PAGE, "directory");
        assert!(v.is_bid_page, "reasons: {:?}", v.reasons);
        // The same page as a bid-listing portal type must NOT verify:
        // a directory is not a bid-listing page.
        let v2 = classify(200, DIRECTORY_PAGE, "custom");
        assert!(!v2.is_bid_page);
    }

    #[test]
    fn keywords_present_but_no_listing_link_is_not_verified() {
        let html = r#"<html><body><p>Procurement policy, bids, solicitations, RFP and vendor
            information for the city. Contact the procurement office.</p>
            <a href="/contact">Contact</a></body></html>"#;
        let v = classify(200, html, "custom");
        assert!(!v.is_bid_page);
        assert!(v.reasons[0].contains("no listing link"));
    }

    #[test]
    fn visible_text_handles_multibyte_chars_without_panic() {
        // Regression: a zero-width space (U+200B, 3 bytes) inside the
        // page used to panic the old byte-indexed scanner.
        let html = "<p>Open bids\u{200b} and solicitations for vendors</p>";
        let t = visible_text(html);
        assert!(t.contains("bids"));
        let hits = keyword_hits(&t, BID_KEYWORDS);
        assert!(hits.iter().any(|h| h == "bids"));
    }

    #[test]
    fn visible_text_strips_tags_and_scripts() {
        let html = "<p>Hello <b>bid</b> world</p><script>var bid = 1;</script>";
        let t = visible_text(html);
        assert!(t.contains("hello"));
        assert!(t.contains("bid"));
        assert!(!t.contains("var bid"));
    }

    #[test]
    fn keyword_matching_is_whole_word() {
        // "forbidden" must not count as a hit for "bid".
        let t = visible_text("<p>The forbidden fruit</p>");
        let hits = keyword_hits(&t, BID_KEYWORDS);
        assert!(!hits.iter().any(|h| h == "bid"), "hits: {:?}", hits);
        let t2 = visible_text("<p>Open bid opportunities</p>");
        let hits2 = keyword_hits(&t2, BID_KEYWORDS);
        assert!(hits2.iter().any(|h| h == "bid"));
    }

    // --- Synthetic confidence-heuristic tests (no live data) ---

    fn assert_conf(v: &PageVerdict, expected: f64) {
        assert!(
            (v.confidence - expected).abs() < 1e-9,
            "confidence {} != expected {} (reasons: {:?})",
            v.confidence,
            expected,
            v.reasons
        );
        assert!((0.0..=1.0).contains(&v.confidence));
    }

    #[test]
    fn confidence_strong_bid_page_is_high() {
        let v = classify(200, BID_PAGE, "custom");
        assert!(v.is_bid_page);
        assert!(v.confidence >= 0.70, "confidence {}", v.confidence);
    }

    #[test]
    fn confidence_bare_minimum_pass_is_below_gate_threshold() {
        // Exactly 3 keywords + exactly 1 listing link => 0.65.
        let html = r#"<html><body><p>bid procurement vendor</p>
            <a href="/bids">open</a></body></html>"#;
        let v = classify(200, html, "custom");
        assert!(v.is_bid_page, "hits: {:?}", v.keyword_hits);
        assert_conf(&v, 0.65);
    }

    #[test]
    fn confidence_no_evidence_page_is_confident_negative() {
        let v = classify(200, BLOG_PAGE, "custom");
        assert!(!v.is_bid_page);
        assert_conf(&v, 0.90);
    }

    #[test]
    fn confidence_keywords_without_link_is_ambiguous() {
        let html = r#"<html><body><p>Procurement bids solicitations RFP vendor</p>
            <a href="/contact">Contact</a></body></html>"#;
        let v = classify(200, html, "custom");
        assert!(!v.is_bid_page);
        assert_conf(&v, 0.45);
    }

    #[test]
    fn confidence_status_codes_reflect_ambiguity() {
        assert_conf(&classify(403, BID_PAGE, "custom"), 0.30);
        assert_conf(&classify(401, BID_PAGE, "custom"), 0.30);
        assert_conf(&classify(404, BID_PAGE, "custom"), 0.85);
        assert_conf(&classify(500, BID_PAGE, "custom"), 0.50);
        assert_conf(&classify(200, "   ", "custom"), 0.40);
    }

    #[test]
    fn confidence_directory_pass_and_fail() {
        let v = classify(200, DIRECTORY_PAGE, "directory");
        assert!(v.is_bid_page);
        assert!(v.confidence >= 0.62 && v.confidence <= 0.95);
        let weak = classify(200, "<p>supplier</p>", "directory");
        assert!(!weak.is_bid_page);
        assert_conf(&weak, 0.55);
        let none = classify(200, BLOG_PAGE, "directory");
        assert!(!none.is_bid_page);
        assert_conf(&none, 0.85);
    }

    #[test]
    fn confidence_fetch_failed_is_low() {
        let v = PageVerdict::fetch_failed("fetch failed: timeout".to_string());
        assert!(!v.is_bid_page);
        assert_conf(&v, 0.25);
    }

    #[test]
    fn confidence_always_in_unit_range() {
        for (status, html, portal) in [
            (200, BID_PAGE, "custom"),
            (200, BLOG_PAGE, "custom"),
            (200, DIRECTORY_PAGE, "directory"),
            (403, BID_PAGE, "custom"),
            (200, "", "custom"),
        ] {
            let v = classify(status, html, portal);
            assert!((0.0..=1.0).contains(&v.confidence), "{}", v.confidence);
        }
    }
}
