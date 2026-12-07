//! bidscout — AI-assisted procurement-site discovery.
//!
//! The discovery front-end for the bidding tools: it finds WHERE bids
//! live — state by state, municipality by municipality — and keeps a
//! verified registry of contracting sites. bidfind / biddesk are the
//! tools that work the bids once bidscout has found where they live.
//!
//! Rules: discovery only. No bid submission, no account creation, no
//! auto-registration anywhere. A site is `verified` only after a live
//! HTTP check in the same run classified the page as a real procurement
//! site. AI proposes and judges; the live check decides.

mod ai;
mod ai_config;
mod classifier;
mod fetch;
mod registry;

use ai::{BackendSet, JudgePage, DRAFT_LABEL};
use ai_config::{AiConfig, Tier};
use clap::{Args, Parser, Subcommand};
use registry::{Region, Registry, Site, Status};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "bidscout", version, about = "AI-assisted procurement-site discovery for Copper Consulting Agency")]
struct Cli {
    /// Path to the site registry (default: data/sites.toml).
    #[arg(long, global = true, value_name = "PATH")]
    registry: Option<PathBuf>,
    /// Path to the AI backend config (default: data/ai.toml).
    #[arg(long, global = true, value_name = "PATH")]
    ai_config: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Args, Clone)]
struct RegionArgs {
    /// Two-letter state code, e.g. LA, TX.
    #[arg(long)]
    state: String,
    /// Country code (default: US).
    #[arg(long, default_value = "US")]
    country: String,
    /// County / parish within the state.
    #[arg(long)]
    county: Option<String>,
    /// Municipality (city / town) within the county.
    #[arg(long)]
    municipality: Option<String>,
}

impl RegionArgs {
    fn region(&self) -> Region {
        Region::new(
            &self.country,
            &self.state,
            self.county.clone(),
            self.municipality.clone(),
        )
    }
}

#[derive(Args, Clone)]
struct AiOverride {
    /// Force one backend by name for this run.
    #[arg(long, value_name = "NAME")]
    ai: Option<String>,
    /// Force a tier for this run: light (cheap/fast) or heavy (big/advanced).
    #[arg(long, value_name = "TIER")]
    tier: Option<String>,
}

impl AiOverride {
    fn tier(&self) -> Result<Option<Tier>, String> {
        match &self.tier {
            None => Ok(None),
            Some(t) => Tier::parse(t)
                .map(Some)
                .ok_or_else(|| format!("--tier must be 'light' or 'heavy', got '{}'", t)),
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Discover procurement sites for a region: AI proposes candidates,
    /// the live HTTP check verifies them, verified sites join the registry.
    Discover {
        #[command(flatten)]
        region: RegionArgs,
        #[command(flatten)]
        ai: AiOverride,
    },
    /// Add one site by URL (verified the same way as discovery).
    Add {
        /// The site URL (bid-listing page, or the site home page).
        url: String,
        #[command(flatten)]
        region: RegionArgs,
        /// Display name for the site.
        #[arg(long)]
        name: Option<String>,
        /// Portal type: lapac, bidnet, bonfire, bidexpress, custom, directory, unknown.
        #[arg(long, default_value = "custom")]
        portal_type: String,
        /// Base/home URL when `url` is a listing page.
        #[arg(long)]
        base_url: Option<String>,
        #[command(flatten)]
        ai: AiOverride,
    },
    /// List sites in the registry, optionally filtered.
    List {
        /// Only sites in this state.
        #[arg(long)]
        state: Option<String>,
        /// Only sites with this status: candidate, verified, dead.
        #[arg(long)]
        status: Option<String>,
    },
    /// Re-verify every site in the registry (or one state) with a live check.
    Check {
        /// Only sites in this state.
        #[arg(long)]
        state: Option<String>,
        #[command(flatten)]
        ai: AiOverride,
    },
    /// Export verified sites as JSON (for bidfind to import later).
    Export {
        /// Only sites in this state.
        #[arg(long)]
        state: Option<String>,
        /// Write to this file instead of stdout.
        #[arg(long, value_name = "PATH")]
        out: Option<PathBuf>,
    },
    /// Deep-analyze a bid page or document (heavy task: big model).
    Analyze {
        /// URL of the bid page / document to analyze.
        #[arg(long, conflicts_with = "file")]
        url: Option<String>,
        /// Local file (bid doc) to analyze.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
        #[command(flatten)]
        ai: AiOverride,
    },
    /// AI backend commands.
    Ai {
        #[command(subcommand)]
        command: AiCommands,
    },
}

#[derive(Subcommand)]
enum AiCommands {
    /// List configured backends, their tiers, and the routing table.
    List,
    /// Ping each backend (API: GET /models; harness: binary + --version).
    Check,
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let registry_path = cli
        .registry
        .clone()
        .unwrap_or_else(registry::default_registry_path);
    let ai_config_path = cli
        .ai_config
        .clone()
        .unwrap_or_else(ai_config::default_ai_config_path);
    match run(cli, &registry_path, &ai_config_path).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::FAILURE
        }
    }
}

fn load_registry(path: &PathBuf) -> Result<Registry, String> {
    if !path.exists() {
        return Ok(Registry::default());
    }
    Registry::load(path)
}

fn load_ai(path: &PathBuf) -> Result<BackendSet, String> {
    let cfg = AiConfig::load(path)?;
    Ok(BackendSet::from_config(cfg))
}

async fn run(cli: Cli, registry_path: &PathBuf, ai_config_path: &PathBuf) -> Result<(), String> {
    match cli.command {
        Commands::Discover { region, ai } => {
            let tier = ai.tier()?;
            let region = region.region();
            let mut reg = load_registry(registry_path)?;
            let set = load_ai(ai_config_path)?;
            discover(&mut reg, &set, &region, ai.ai.as_deref(), tier).await?;
            reg.save(registry_path)?;
            Ok(())
        }
        Commands::Add {
            url,
            region,
            name,
            portal_type,
            base_url,
            ai,
        } => {
            let tier = ai.tier()?;
            let region = region.region();
            let mut reg = load_registry(registry_path)?;
            let set = load_ai(ai_config_path)?;
            add_site(
                &mut reg,
                &set,
                &url,
                &region,
                name.as_deref(),
                &portal_type,
                base_url.as_deref(),
                ai.ai.as_deref(),
                tier,
            )
            .await?;
            reg.save(registry_path)?;
            Ok(())
        }
        Commands::List { state, status } => {
            let reg = load_registry(registry_path)?;
            let wanted = match status.as_deref() {
                None => None,
                Some(s) => Some(Status::parse(s).ok_or_else(|| {
                    format!("--status must be candidate, verified, or dead, got '{}'", s)
                })?),
            };
            list_sites(&reg, state.as_deref(), wanted);
            Ok(())
        }
        Commands::Check { state, ai } => {
            let tier = ai.tier()?;
            let mut reg = load_registry(registry_path)?;
            let set = load_ai(ai_config_path)?;
            check_all(&mut reg, &set, state.as_deref(), ai.ai.as_deref(), tier).await?;
            reg.save(registry_path)?;
            Ok(())
        }
        Commands::Export { state, out } => {
            let reg = load_registry(registry_path)?;
            export_verified(&reg, state.as_deref(), out.as_deref())
        }
        Commands::Analyze { url, file, ai } => {
            let tier = ai.tier()?;
            let set = load_ai(ai_config_path)?;
            analyze(&set, url.as_deref(), file.as_deref(), ai.ai.as_deref(), tier).await
        }
        Commands::Ai { command } => match command {
            AiCommands::List => {
                let cfg = AiConfig::load(ai_config_path)?;
                ai_list(&cfg, ai_config_path);
                Ok(())
            }
            AiCommands::Check => {
                let set = load_ai(ai_config_path)?;
                ai_check(&set).await;
                Ok(())
            }
        },
    }
}

fn print_backend_statuses(statuses: &[ai::BackendStatus]) {
    if statuses.is_empty() {
        return;
    }
    println!("\nBackend status:");
    println!("{:<16} {:<8} {:<7} {:<8} {}", "NAME", "MODE", "TIER", "STATUS", "DETAIL");
    for s in statuses {
        println!(
            "{:<16} {:<8} {:<7} {:<8} {} ({} ms)",
            s.name, s.mode, s.tier, s.status, s.detail, s.millis
        );
    }
}

/// Discover procurement sites for a region.
async fn discover(
    reg: &mut Registry,
    set: &BackendSet,
    region: &Region,
    force_ai: Option<&str>,
    force_tier: Option<Tier>,
) -> Result<(), String> {
    println!("Discovering procurement sites for {}", region.display());
    println!();
    println!("{}", DRAFT_LABEL);
    let outcome = set.propose_all(region, force_ai, force_tier).await;
    for note in &outcome.notes {
        println!("note: {}", note);
    }
    print_backend_statuses(&outcome.statuses);
    println!();
    if outcome.candidates.is_empty() {
        println!("AI proposed no candidate sites for this region.");
    } else {
        println!("AI proposed {} candidate site(s):", outcome.candidates.len());
        for c in &outcome.candidates {
            println!(
                "  - {} — {} (proposed by: {})",
                c.name,
                if c.listing_url.is_empty() {
                    &c.base_url
                } else {
                    &c.listing_url
                },
                c.proposed_by.join(", ")
            );
        }
    }

    // Candidates to verify: AI proposals + registry sites already known
    // for this region (re-verified, so the registry stays honest).
    let mut to_check: Vec<Site> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for c in &outcome.candidates {
        let listing = if c.listing_url.is_empty() {
            c.base_url.clone()
        } else {
            c.listing_url.clone()
        };
        let key = ai::normalize_url(&listing);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        to_check.push(Site {
            name: c.name.clone(),
            country: region.country.clone(),
            state: region.state.clone(),
            county: region.county.clone().unwrap_or_default(),
            municipality: region.municipality.clone().unwrap_or_default(),
            base_url: c.base_url.clone(),
            listing_url: c.listing_url.clone(),
            portal_type: if c.portal_type.is_empty() {
                "custom".to_string()
            } else {
                c.portal_type.clone()
            },
            auth_required: false,
            status: Status::Candidate,
            discovered: registry::today_utc(),
            last_checked: String::new(),
            failures: 0,
            check_reason: String::new(),
            notes: format!("AI proposal ({}); {}", c.proposed_by.join(", "), c.notes),
        });
    }
    for idx in reg.in_region(region) {
        let site = &reg.site[idx];
        let key = ai::normalize_url(site.check_url());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        to_check.push(site.clone());
    }
    if to_check.is_empty() {
        println!("\nNothing to verify for this region.");
        return Ok(());
    }

    println!("\nVerifying {} site(s) with a live HTTP check...", to_check.len());
    let today = registry::today_utc();
    let mut verified = 0;
    let mut stayed_candidate = 0;
    // Fetch all pages first (concurrent), then classify + AI-judge.
    let mut fetched: Vec<(Site, fetch::FetchOutcome)> = Vec::new();
    for site in &to_check {
        let url = site.check_url().to_string();
        let out = fetch::fetch(&url, 15).await;
        fetched.push((site.clone(), out));
    }
    let judge_pages: Vec<JudgePage> = fetched
        .iter()
        .filter(|(_, o)| o.is_success() && !o.body.is_empty())
        .map(|(s, o)| JudgePage {
            url: s.check_url().to_string(),
            html: o.body.clone(),
            text: classifier::visible_text(&o.body),
            portal_type: s.portal_type.clone(),
        })
        .collect();
    let judgements = set
        .judge_pages_escalating(judge_pages, force_ai, force_tier)
        .await;
    let judgement_by_url: std::collections::HashMap<String, &ai::JudgeOutcome> =
        judgements.iter().map(|j| (j.url.clone(), j)).collect();

    for (site, outcome) in fetched {
        let verdict = match &outcome.error {
            Some(e) => classifier::PageVerdict {
                is_bid_page: false,
                keyword_hits: vec![],
                listing_links: vec![],
                reasons: vec![format!("fetch failed: {}", e)],
            },
            None => classifier::classify(outcome.status, &outcome.body, &site.portal_type),
        };
        let passed = verdict.is_bid_page;
        let reason = verdict.reasons.join("; ");
        println!(
            "\n[{}] {} — {}",
            if passed { "VERIFIED" } else { "candidate" },
            site.name,
            site.check_url()
        );
        println!("  live check: {}", reason);
        if let Some(j) = judgement_by_url.get(site.check_url()) {
            if let Some(judgement) = &j.judgement {
                println!(
                    "  {} AI judge ({}): {} (confidence {:.2}) — {}",
                    DRAFT_LABEL,
                    j.backend,
                    if judgement.is_bid_page {
                        "looks like a bid page"
                    } else {
                        "does not look like a bid page"
                    },
                    judgement.confidence,
                    judgement.reason
                );
                if let Some(esc) = &j.escalation {
                    println!("  escalation: {}", esc);
                }
            }
        }
        // Build the record to upsert: keep the existing registry row when
        // there is one (so a failed check downgrades via record_check
        // instead of replacing the row), otherwise the candidate row.
        let mut record = site.clone();
        record.last_checked = today.clone();
        record.check_reason = reason.clone();
        match reg.find_by_listing_url(&record.listing_url_for_match()) {
            Some(idx) => {
                reg.record_check(idx, passed, &reason, &today);
                if passed {
                    verified += 1;
                } else {
                    stayed_candidate += 1;
                }
            }
            None => {
                record.status = if passed {
                    Status::Verified
                } else {
                    Status::Candidate
                };
                if !passed {
                    record.failures = 1;
                }
                if reg.upsert(record) {
                    if passed {
                        verified += 1;
                    } else {
                        stayed_candidate += 1;
                    }
                }
            }
        }
    }
    println!(
        "\nDone: {} verified, {} candidate (not verified — see reasons above).",
        verified, stayed_candidate
    );
    println!("Registry saved. Verified sites are live; candidates are not presented as live.");
    Ok(())
}

/// Add one site by URL, verified the same way as discovery.
#[allow(clippy::too_many_arguments)]
async fn add_site(
    reg: &mut Registry,
    set: &BackendSet,
    url: &str,
    region: &Region,
    name: Option<&str>,
    portal_type: &str,
    base_url: Option<&str>,
    force_ai: Option<&str>,
    force_tier: Option<Tier>,
) -> Result<(), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!("url must start with http:// or https://, got '{}'", url));
    }
    let today = registry::today_utc();
    println!("Checking {} ...", url);
    let fetched = fetch::fetch(url, 15).await;
    let mut verdict = match &fetched.error {
        Some(e) => classifier::PageVerdict {
            is_bid_page: false,
            keyword_hits: vec![],
            listing_links: vec![],
            reasons: vec![format!("fetch failed: {}", e)],
        },
        None => classifier::classify(fetched.status, &fetched.body, portal_type),
    };
    let mut listing_url = if verdict.is_bid_page {
        url.to_string()
    } else {
        String::new()
    };
    // If the URL is a home page rather than a listing page, ask the AI to
    // extract the listing link, then verify that link too.
    if !verdict.is_bid_page && fetched.error.is_none() && !fetched.body.is_empty() {
        let text = classifier::visible_text(&fetched.body);
        let pages = vec![JudgePage {
            url: url.to_string(),
            html: fetched.body.clone(),
            text: text.clone(),
            portal_type: portal_type.to_string(),
        }];
        let judgements = set
            .judge_pages_escalating(pages, force_ai, force_tier)
            .await;
        if let Some(j) = judgements.into_iter().next() {
            if let Some(judgement) = j.judgement {
                println!(
                    "{} AI judge ({}): {} (confidence {:.2}) — {}",
                    DRAFT_LABEL,
                    j.backend,
                    if judgement.is_bid_page {
                        "looks like a bid page"
                    } else {
                        "does not look like a bid page"
                    },
                    judgement.confidence,
                    judgement.reason
                );
                if let Some(esc) = j.escalation {
                    println!("  escalation: {}", esc);
                }
                if let Some(link) = judgement.listing_url {
                    println!("AI suggests the listing page is: {}", link);
                    let fetched2 = fetch::fetch(&link, 15).await;
                    let v2 = match &fetched2.error {
                        Some(e) => classifier::PageVerdict {
                            is_bid_page: false,
                            keyword_hits: vec![],
                            listing_links: vec![],
                            reasons: vec![format!("fetch failed: {}", e)],
                        },
                        None => classifier::classify(fetched2.status, &fetched2.body, portal_type),
                    };
                    println!("  live check on suggested link: {}", v2.reasons.join("; "));
                    if v2.is_bid_page {
                        verdict = v2;
                        listing_url = link;
                    }
                }
            }
        }
        // If the judge gave no link, ask the extract task (light tier)
        // for the listing link and verify that too.
        if listing_url.is_empty() {
            if let Some(link) = set
                .extract_listing(url, &fetched.body, &text, force_ai, force_tier)
                .await
            {
                println!("AI extract suggests the listing page is: {}", link);
                let fetched3 = fetch::fetch(&link, 15).await;
                let v3 = match &fetched3.error {
                    Some(e) => classifier::PageVerdict {
                        is_bid_page: false,
                        keyword_hits: vec![],
                        listing_links: vec![],
                        reasons: vec![format!("fetch failed: {}", e)],
                    },
                    None => classifier::classify(fetched3.status, &fetched3.body, portal_type),
                };
                println!("  live check on extracted link: {}", v3.reasons.join("; "));
                if v3.is_bid_page {
                    verdict = v3;
                    listing_url = link;
                }
            }
        }
    }
    let passed = verdict.is_bid_page;
    let reason = verdict.reasons.join("; ");
    let site = Site {
        name: name.unwrap_or(url).to_string(),
        country: region.country.clone(),
        state: region.state.clone(),
        county: region.county.clone().unwrap_or_default(),
        municipality: region.municipality.clone().unwrap_or_default(),
        base_url: base_url.unwrap_or(url).to_string(),
        listing_url: if listing_url.is_empty() {
            url.to_string()
        } else {
            listing_url
        },
        portal_type: portal_type.to_string(),
        auth_required: false,
        status: if passed {
            Status::Verified
        } else {
            Status::Candidate
        },
        discovered: today.clone(),
        last_checked: today,
        failures: if passed { 0 } else { 1 },
        check_reason: reason.clone(),
        notes: String::new(),
    };
    println!("\nlive check: {}", reason);
    match reg.find_by_listing_url(&site.listing_url_for_match()) {
        Some(idx) => {
            if reg.site[idx].status == Status::Verified && !passed {
                println!(
                    "already in the registry as VERIFIED — a candidate result does not overwrite it."
                );
                return Ok(());
            }
            reg.record_check(idx, passed, &reason, &registry::today_utc());
        }
        None => {
            reg.upsert(site);
        }
    }
    println!(
        "{} — {}",
        if passed { "VERIFIED and added" } else { "added as CANDIDATE (not verified)" },
        url
    );
    Ok(())
}

fn list_sites(reg: &Registry, state: Option<&str>, status: Option<Status>) {
    let mut shown = 0;
    println!(
        "{:<28} {:<5} {:<10} {:<9} {}",
        "NAME", "STATE", "STATUS", "FAILURES", "LISTING URL"
    );
    for s in &reg.site {
        if let Some(st) = state {
            if !s.state.eq_ignore_ascii_case(st) {
                continue;
            }
        }
        if let Some(want) = status {
            if s.status != want {
                continue;
            }
        }
        shown += 1;
        println!(
            "{:<28} {:<5} {:<10} {:<9} {}",
            truncate_str(&s.name, 28),
            s.state,
            s.status,
            s.failures,
            s.check_url()
        );
        if !s.check_reason.is_empty() {
            println!("    last check: {}", s.check_reason);
        }
    }
    println!("\n{} site(s) shown, {} total in registry.", shown, reg.site.len());
}

/// Re-verify sites with a live check.
async fn check_all(
    reg: &mut Registry,
    set: &BackendSet,
    state: Option<&str>,
    force_ai: Option<&str>,
    force_tier: Option<Tier>,
) -> Result<(), String> {
    let indices: Vec<usize> = reg
        .site
        .iter()
        .enumerate()
        .filter(|(_, s)| state.map(|st| s.state.eq_ignore_ascii_case(st)).unwrap_or(true))
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        println!("No sites to check.");
        return Ok(());
    }
    println!("Re-verifying {} site(s)...", indices.len());
    let today = registry::today_utc();
    // Fetch all first, then one AI-judge fan-out over the fetched pages.
    let mut fetched: Vec<(usize, fetch::FetchOutcome)> = Vec::new();
    for idx in &indices {
        let url = reg.site[*idx].check_url().to_string();
        let out = fetch::fetch(&url, 15).await;
        fetched.push((*idx, out));
    }
    let judge_pages: Vec<JudgePage> = fetched
        .iter()
        .filter(|(_, o)| o.is_success() && !o.body.is_empty())
        .map(|(idx, o)| JudgePage {
            url: reg.site[*idx].check_url().to_string(),
            html: o.body.clone(),
            text: classifier::visible_text(&o.body),
            portal_type: reg.site[*idx].portal_type.clone(),
        })
        .collect();
    let judgements = set
        .judge_pages_escalating(judge_pages, force_ai, force_tier)
        .await;
    let judgement_by_url: std::collections::HashMap<String, &ai::JudgeOutcome> =
        judgements.iter().map(|j| (j.url.clone(), j)).collect();
    let mut verified = 0;
    let mut candidates = 0;
    let mut dead = 0;
    for (idx, outcome) in fetched {
        let site = &reg.site[idx];
        let verdict = match &outcome.error {
            Some(e) => classifier::PageVerdict {
                is_bid_page: false,
                keyword_hits: vec![],
                listing_links: vec![],
                reasons: vec![format!("fetch failed: {}", e)],
            },
            None => classifier::classify(outcome.status, &outcome.body, &site.portal_type),
        };
        let passed = verdict.is_bid_page;
        let reason = verdict.reasons.join("; ");
        println!(
            "[{}] {} — {}",
            if passed { "VERIFIED" } else { "candidate" },
            site.name,
            site.check_url()
        );
        println!("  live check: {}", reason);
        if let Some(j) = judgement_by_url.get(site.check_url()) {
            if let Some(judgement) = &j.judgement {
                println!(
                    "  {} AI judge ({}): confidence {:.2} — {}",
                    DRAFT_LABEL, j.backend, judgement.confidence, judgement.reason
                );
                if let Some(esc) = &j.escalation {
                    println!("  escalation: {}", esc);
                }
            }
        }
        reg.record_check(idx, passed, &reason, &today);
        match reg.site[idx].status {
            Status::Verified => verified += 1,
            Status::Candidate => candidates += 1,
            Status::Dead => dead += 1,
        }
    }
    println!(
        "\nDone: {} verified, {} candidate, {} dead.",
        verified, candidates, dead
    );
    Ok(())
}

/// Export verified sites as JSON for bidfind to import later.
fn export_verified(
    reg: &Registry,
    state: Option<&str>,
    out: Option<&std::path::Path>,
) -> Result<(), String> {
    let sites: Vec<&Site> = reg
        .verified()
        .into_iter()
        .filter(|s| state.map(|st| s.state.eq_ignore_ascii_case(st)).unwrap_or(true))
        .collect();
    let json = serde_json::to_string_pretty(&sites)
        .map_err(|e| format!("cannot serialize export: {}", e))?;
    match out {
        Some(path) => {
            std::fs::write(path, &json)
                .map_err(|e| format!("cannot write {}: {}", path.display(), e))?;
            println!(
                "Exported {} verified site(s) to {}.",
                sites.len(),
                path.display()
            );
        }
        None => {
            println!("{}", json);
        }
    }
    Ok(())
}

/// Deep-analyze a bid page or document (heavy task).
async fn analyze(
    set: &BackendSet,
    url: Option<&str>,
    file: Option<&std::path::Path>,
    force_ai: Option<&str>,
    force_tier: Option<Tier>,
) -> Result<(), String> {
    let text = match (url, file) {
        (Some(u), None) => {
            println!("Fetching {} ...", u);
            let out = fetch::fetch(u, 30).await;
            if let Some(e) = out.error {
                return Err(format!("fetch failed: {}", e));
            }
            if out.status != 200 {
                return Err(format!("HTTP {} fetching {}", out.status, u));
            }
            classifier::visible_text(&out.body)
        }
        (None, Some(path)) => std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {}", path.display(), e))?,
        _ => return Err("analyze needs --url <URL> or --file <PATH>".to_string()),
    };
    if text.trim().is_empty() {
        return Err("nothing to analyze — empty page/document".to_string());
    }
    println!("{}", DRAFT_LABEL);
    match set.analyze(&text, force_ai, force_tier).await {
        Ok(a) => {
            println!(
                "(analyzed by heavy backend '{}', confidence {:.2})\n",
                a.backend, a.confidence
            );
            println!("{}", a.text);
            Ok(())
        }
        Err(e) => Err(format!("analysis failed: {}", e)),
    }
}

fn ai_list(cfg: &AiConfig, path: &PathBuf) {
    println!("AI config: {}", path.display());
    if cfg.backend.is_empty() {
        println!("No backends configured — rules provider only.");
        println!("Add [[backend]] entries to data/ai.toml, or set BIDSCOUT_AI_MODE=api|harness.");
    } else {
        println!(
            "{:<16} {:<8} {:<7} {:<8} {}",
            "NAME", "MODE", "TIER", "ENABLED", "CONFIG"
        );
        for b in &cfg.backend {
            let detail = match b.mode {
                ai_config::BackendMode::Api => format!(
                    "{} model={}",
                    b.base_url().as_deref().unwrap_or("(no base_url set)"),
                    b.model_name().as_deref().unwrap_or("(no model set)")
                ),
                ai_config::BackendMode::Harness => format!(
                    "harness={}",
                    b.harness.clone().unwrap_or_else(|| "claude".to_string())
                ),
            };
            println!(
                "{:<16} {:<8} {:<7} {:<8} {}",
                b.name,
                b.mode.as_str(),
                b.tier.as_str(),
                b.enabled,
                detail
            );
        }
    }
    println!("\nRouting (task -> tier):");
    println!("  propose  -> {}", cfg.routing.propose.as_str());
    println!("  judge    -> {}", cfg.routing.judge.as_str());
    println!("  extract  -> {}", cfg.routing.extract.as_str());
    println!("  analyze  -> {}", cfg.routing.analyze.as_str());
    println!(
        "  light confidence threshold: {} (below this, a light judgement escalates to heavy)",
        cfg.routing.light_confidence_threshold
    );
    println!("\nLimits: max_concurrency={}  backend_timeout_secs={}",
        cfg.max_concurrency, cfg.backend_timeout_secs);
    println!("Rules provider is always available as the fallback (no key, no model, no harness).");
}

async fn ai_check(set: &BackendSet) {
    let statuses = set.health_all().await;
    println!(
        "{:<16} {:<8} {:<7} {:<8} {}",
        "NAME", "MODE", "TIER", "STATUS", "DETAIL"
    );
    for s in statuses {
        println!(
            "{:<16} {:<8} {:<7} {:<8} {} ({} ms)",
            s.name, s.mode, s.tier, s.status, s.detail, s.millis
        );
    }
}

fn truncate_str(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
