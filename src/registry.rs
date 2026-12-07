//! Site registry: the data model for procurement sites, the region tree,
//! and the load/save + upsert rules.
//!
//! Regions are data, not code. A site carries its full region path
//! (country -> state -> county/parish -> municipality) and the registry
//! file (`data/sites.toml`) is the source of truth the user edits or the
//! tool extends. Nothing here hard-codes a region.
//!
//! Status rules (the honest core of the tool):
//! * `verified` only after a live HTTP check in the same run classified
//!   the page as a real procurement site.
//! * A `candidate` never overwrites a `verified` site.
//! * A failed live check downgrades a site to `candidate` with the reason
//!   recorded; three consecutive failures mark it `dead`.
//! * A `verified` check can revive a `candidate` or `dead` site.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// How many consecutive failed live checks mark a site dead.
pub const DEAD_AFTER_FAILURES: u32 = 3;

/// A region in the country -> state -> county/parish -> municipality tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Region {
    pub country: String,
    pub state: String,
    pub county: Option<String>,
    pub municipality: Option<String>,
}

impl Region {
    pub fn new(country: &str, state: &str, county: Option<String>, municipality: Option<String>) -> Self {
        Region {
            country: country.to_string(),
            state: state.to_string(),
            county,
            municipality,
        }
    }

    /// Human-readable region path, e.g. `US / LA / East Baton Rouge / Baton Rouge`.
    pub fn display(&self) -> String {
        let mut parts = vec![self.country.clone(), self.state.clone()];
        if let Some(c) = &self.county {
            if !c.is_empty() {
                parts.push(c.clone());
            }
        }
        if let Some(m) = &self.municipality {
            if !m.is_empty() {
                parts.push(m.clone());
            }
        }
        parts.join(" / ")
    }

    /// Does this site belong to this region filter? A filter field that is
    /// `None` (or empty) matches anything at that level.
    pub fn matches(&self, site: &Site) -> bool {
        if !self.country.is_empty() && !site.country.eq_ignore_ascii_case(&self.country) {
            return false;
        }
        if !self.state.is_empty() && !site.state.eq_ignore_ascii_case(&self.state) {
            return false;
        }
        if let Some(c) = &self.county {
            // An empty level on the site means "covers the whole state",
            // so it matches any county filter.
            if !c.is_empty() && !site.county.is_empty() && !site.county.eq_ignore_ascii_case(c) {
                return false;
            }
        }
        if let Some(m) = &self.municipality {
            if !m.is_empty() && !site.municipality.is_empty() && !site.municipality.eq_ignore_ascii_case(m) {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Candidate,
    Verified,
    Dead,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Status::Candidate => write!(f, "candidate"),
            Status::Verified => write!(f, "verified"),
            Status::Dead => write!(f, "dead"),
        }
    }
}

impl Status {
    pub fn parse(s: &str) -> Option<Status> {
        match s.to_ascii_lowercase().as_str() {
            "candidate" => Some(Status::Candidate),
            "verified" => Some(Status::Verified),
            "dead" => Some(Status::Dead),
            _ => None,
        }
    }
}

/// One procurement site in the registry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Site {
    pub name: String,
    #[serde(default = "default_country")]
    pub country: String,
    pub state: String,
    #[serde(default)]
    pub county: String,
    #[serde(default)]
    pub municipality: String,
    pub base_url: String,
    #[serde(default)]
    pub listing_url: String,
    #[serde(default = "default_portal_type")]
    pub portal_type: String,
    #[serde(default)]
    pub auth_required: bool,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub discovered: String,
    #[serde(default)]
    pub last_checked: String,
    #[serde(default)]
    pub failures: u32,
    #[serde(default)]
    pub check_reason: String,
    #[serde(default)]
    pub notes: String,
}

fn default_country() -> String {
    "US".to_string()
}

fn default_portal_type() -> String {
    "unknown".to_string()
}

impl Default for Status {
    fn default() -> Self {
        Status::Candidate
    }
}

impl Site {
    /// The URL the live check fetches: the bid-listing URL when known,
    /// otherwise the base URL.
    pub fn check_url(&self) -> &str {
        if self.listing_url.is_empty() {
            &self.base_url
        } else {
            &self.listing_url
        }
    }

    #[allow(dead_code)] // public API: region path for a site
    pub fn region(&self) -> Region {
        Region {
            country: self.country.clone(),
            state: self.state.clone(),
            county: if self.county.is_empty() {
                None
            } else {
                Some(self.county.clone())
            },
            municipality: if self.municipality.is_empty() {
                None
            } else {
                Some(self.municipality.clone())
            },
        }
    }
}

/// The whole registry file: a list of sites.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub site: Vec<Site>,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Registry, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("cannot read registry {}: {}", path.display(), e))?;
        toml::from_str(&text).map_err(|e| format!("cannot parse registry {}: {}", path.display(), e))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self)
            .map_err(|e| format!("cannot serialize registry: {}", e))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {}", parent.display(), e))?;
            }
        }
        fs::write(path, text).map_err(|e| format!("cannot write registry {}: {}", path.display(), e))
    }

    pub fn find_by_listing_url(&self, url: &str) -> Option<usize> {
        self.site.iter().position(|s| {
            s.listing_url.eq_ignore_ascii_case(url) || s.base_url.eq_ignore_ascii_case(url)
        })
    }

    /// Insert or update a site. The one hard rule: a `candidate` never
    /// overwrites a `verified` site. Returns `true` if the registry
    /// changed.
    pub fn upsert(&mut self, incoming: Site) -> bool {
        match self.find_by_listing_url(&incoming.listing_url_for_match()) {
            None => {
                self.site.push(incoming);
                true
            }
            Some(idx) => {
                let existing = &self.site[idx];
                if existing.status == Status::Verified && incoming.status != Status::Verified {
                    // Never downgrade a verified site on the strength of a
                    // candidate. Keep the verified record as-is.
                    return false;
                }
                if existing == &incoming {
                    return false;
                }
                self.site[idx] = incoming;
                true
            }
        }
    }

    /// Record a live-check outcome for the site at `idx`.
    /// A pass marks it verified and resets the failure counter.
    /// A failure downgrades it to candidate with the reason recorded, and
    /// after `DEAD_AFTER_FAILURES` consecutive failures marks it dead.
    pub fn record_check(&mut self, idx: usize, passed: bool, reason: &str, today: &str) {
        let site = &mut self.site[idx];
        site.last_checked = today.to_string();
        site.check_reason = reason.to_string();
        if passed {
            site.status = Status::Verified;
            site.failures = 0;
        } else {
            site.failures += 1;
            if site.failures >= DEAD_AFTER_FAILURES {
                site.status = Status::Dead;
            } else {
                site.status = Status::Candidate;
            }
        }
    }

    pub fn in_region(&self, region: &Region) -> Vec<usize> {
        self.site
            .iter()
            .enumerate()
            .filter(|(_, s)| region.matches(s))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn verified(&self) -> Vec<&Site> {
        self.site.iter().filter(|s| s.status == Status::Verified).collect()
    }
}

impl Site {
    /// URL used to match an incoming site against the registry: prefer the
    /// listing URL, fall back to the base URL.
    pub fn listing_url_for_match(&self) -> String {
        if self.listing_url.is_empty() {
            self.base_url.clone()
        } else {
            self.listing_url.clone()
        }
    }
}

/// Today's date as `YYYY-MM-DD` (UTC), standard-library only.
pub fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's
/// civil-from-days algorithm; no date crate needed.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Default registry path: `data/sites.toml` next to the working directory.
pub fn default_registry_path() -> PathBuf {
    PathBuf::from("data").join("sites.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_site(name: &str, status: Status) -> Site {
        Site {
            name: name.to_string(),
            country: "US".to_string(),
            state: "LA".to_string(),
            county: String::new(),
            municipality: String::new(),
            base_url: format!("https://example.com/{}", name.to_lowercase()),
            listing_url: format!("https://example.com/{}/bids", name.to_lowercase()),
            portal_type: "custom".to_string(),
            auth_required: false,
            status,
            discovered: "2026-12-06".to_string(),
            last_checked: String::new(),
            failures: 0,
            check_reason: String::new(),
            notes: String::new(),
        }
    }

    #[test]
    fn upsert_never_downgrades_verified_with_candidate() {
        let mut reg = Registry::default();
        reg.upsert(sample_site("LaPAC", Status::Verified));
        // A later candidate for the same URL must not touch the record.
        let mut cand = sample_site("LaPAC", Status::Candidate);
        cand.notes = "re-discovered as candidate".to_string();
        assert!(!reg.upsert(cand));
        assert_eq!(reg.site.len(), 1);
        assert_eq!(reg.site[0].status, Status::Verified);
        assert_eq!(reg.site[0].notes, "");
    }

    #[test]
    fn upsert_verified_promotes_candidate() {
        let mut reg = Registry::default();
        reg.upsert(sample_site("LaPAC", Status::Candidate));
        assert!(reg.upsert(sample_site("LaPAC", Status::Verified)));
        assert_eq!(reg.site[0].status, Status::Verified);
    }

    #[test]
    fn upsert_verified_revives_dead() {
        let mut reg = Registry::default();
        let mut dead = sample_site("LaPAC", Status::Dead);
        dead.failures = 3;
        reg.upsert(dead);
        let mut revived = sample_site("LaPAC", Status::Verified);
        revived.failures = 0;
        assert!(reg.upsert(revived));
        assert_eq!(reg.site[0].status, Status::Verified);
        assert_eq!(reg.site[0].failures, 0);
    }

    #[test]
    fn upsert_identical_is_noop() {
        let mut reg = Registry::default();
        assert!(reg.upsert(sample_site("LaPAC", Status::Candidate)));
        assert!(!reg.upsert(sample_site("LaPAC", Status::Candidate)));
        assert_eq!(reg.site.len(), 1);
    }

    #[test]
    fn record_check_pass_verifies_and_resets_failures() {
        let mut reg = Registry::default();
        let mut s = sample_site("LaPAC", Status::Candidate);
        s.failures = 2;
        reg.upsert(s);
        reg.record_check(0, true, "live bid page, 5 keywords, listing link found", "2026-12-06");
        assert_eq!(reg.site[0].status, Status::Verified);
        assert_eq!(reg.site[0].failures, 0);
        assert_eq!(reg.site[0].last_checked, "2026-12-06");
    }

    #[test]
    fn record_check_failures_downgrade_then_kill() {
        let mut reg = Registry::default();
        reg.upsert(sample_site("LaPAC", Status::Verified));
        reg.record_check(0, false, "HTTP 404", "2026-12-06");
        assert_eq!(reg.site[0].status, Status::Candidate);
        assert_eq!(reg.site[0].failures, 1);
        assert_eq!(reg.site[0].check_reason, "HTTP 404");
        reg.record_check(0, false, "HTTP 404", "2026-12-07");
        assert_eq!(reg.site[0].status, Status::Candidate);
        reg.record_check(0, false, "HTTP 404", "2026-12-08");
        assert_eq!(reg.site[0].status, Status::Dead);
        assert_eq!(reg.site[0].failures, 3);
    }

    #[test]
    fn region_matching_is_level_aware() {
        let region = Region::new("US", "LA", None, Some("Baton Rouge".to_string()));
        let mut in_region = sample_site("City", Status::Candidate);
        in_region.municipality = "Baton Rouge".to_string();
        let mut out_region = sample_site("Other", Status::Candidate);
        out_region.municipality = "New Orleans".to_string();
        let mut statewide = sample_site("State", Status::Candidate);
        statewide.municipality = String::new();
        assert!(region.matches(&in_region));
        assert!(!region.matches(&out_region));
        // A statewide site (no municipality) matches a municipality filter:
        // the site covers the whole state, so it covers the city too.
        assert!(region.matches(&statewide));
    }

    #[test]
    fn region_display_omits_empty_levels() {
        let r = Region::new("US", "TX", None, Some("Austin".to_string()));
        assert_eq!(r.display(), "US / TX / Austin");
    }

    #[test]
    fn registry_toml_round_trip() {
        let mut reg = Registry::default();
        reg.upsert(sample_site("LaPAC", Status::Verified));
        reg.upsert(sample_site("BidNet", Status::Candidate));
        let text = toml::to_string_pretty(&reg).unwrap();
        let back: Registry = toml::from_str(&text).unwrap();
        assert_eq!(back.site.len(), 2);
        assert_eq!(back.site[0].name, "LaPAC");
        assert_eq!(back.site[1].status, Status::Candidate);
    }

    #[test]
    fn today_utc_is_a_plausible_date() {
        let t = today_utc();
        assert_eq!(t.len(), 10);
        assert!(t.starts_with("2026-"));
        assert_eq!(&t[4..5], "-");
        assert_eq!(&t[7..8], "-");
    }

    #[test]
    fn civil_from_days_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(20_793), (2026, 12, 6));
    }
}
