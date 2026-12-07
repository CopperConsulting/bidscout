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
    /// Bid/procurement keywords found in the visible text.
    pub keyword_hits: Vec<String>,
    /// Links on the page that look like they lead to bid listings.
    pub listing_links: Vec<String>,
    /// Human-readable reasons for the verdict, recorded in the registry.
    pub reasons: Vec<String>,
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
            keyword_hits: vec![],
            listing_links: vec![],
            reasons,
        };
    }
    if html.trim().is_empty() {
        reasons.push("empty response body".to_string());
        return PageVerdict {
            is_bid_page: false,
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
            return PageVerdict {
                is_bid_page: true,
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
        return PageVerdict {
            is_bid_page: false,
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
        PageVerdict {
            is_bid_page: true,
            keyword_hits: hits,
            listing_links,
            reasons,
        }
    } else if hits.len() >= 3 {
        reasons.push(format!(
            "bid keywords present ({}) but no listing link found",
            hits.join(", ")
        ));
        PageVerdict {
            is_bid_page: false,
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
        PageVerdict {
            is_bid_page: false,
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
}
