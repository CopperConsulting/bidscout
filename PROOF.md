# PROOF — bidscout (Rust)

Actual terminal output, captured 2026-12-06. Toolchain: `rustc 1.100.1`,
`cargo 1.100.1`. All commands were run from
`~/workspace/portfolio/rust/bidscout` unless a `--registry` /
`--ai-config` flag says otherwise. Nothing here is faked or hand-written:
each block below is the verbatim output of the command shown, including
its exit code. Status: built and tested locally. Live on GitHub:
https://github.com/CopperConsulting/bidscout (pushed Dec 6, 2026).

## 0. Default change (Dec 6, 2026) — rules-only, Ollama opt-in

Owner correction: bidscout must NOT default to Ollama local — local
models are very heavy and most computers cannot run them. What changed
(`data/ai.toml`, `src/ai_config.rs`, `src/ai.rs`, `src/main.rs`,
`README.md`, this file):
- `data/ai.toml` ships with NO backend enabled. The `ollama-local`
  entry is commented out as an opt-in example, with a plain note that
  local models are very heavy and most computers cannot run them.
- The code no longer silently defaults a missing `base_url`/`model`
  to Ollama: `BackendConfig::base_url()` / `model_name()` now return
  `Option` — a missing value is a clear config error at call time
  ("no base_url configured ... no default endpoint is assumed").
- Out of the box the default is the rules provider only (no key, no
  model, no harness, no spend). The tool works fully on rules + live
  checks with a fresh clone and zero AI setup. Sections 4–5 and 9
  below are the Dec 6 record from BEFORE this change (they show the
  old enabled `ollama-local` backend failing fast); the fresh
  verification of the new default is this section.

Command: `./target/debug/bidscout ai list`

```
AI config: data/ai.toml
No backends configured — rules provider only.
Add [[backend]] entries to data/ai.toml, or set BIDSCOUT_AI_MODE=api|harness.

Routing (task -> tier):
  propose  -> light
  judge    -> light
  extract  -> light
  analyze  -> heavy
  light confidence threshold: 0.6 (below this, a light judgement escalates to heavy)

Limits: max_concurrency=3  backend_timeout_secs=60
Rules provider is always available as the fallback (no key, no model, no harness).
AI_LIST_EXIT=0
```

Command: `./target/debug/bidscout ai check`

```
NAME             MODE     TIER    STATUS   DETAIL
rules            rules    light   ok       rules fallback — always available, no key, no model, no harness (0 ms)
AI_CHECK_EXIT=0
```

Command: `./target/debug/bidscout --registry /tmp/verify-sites.toml discover --state LA`
(a copy of the seeded registry, so the shipped `data/sites.toml` is
not mutated by the verification run)

```
Discovering procurement sites for US / LA

AI DRAFT — FOR HUMAN REVIEW ONLY
note: no AI backends configured or enabled — rules fallback: no proposals (add candidates with `bidscout add`, or configure a backend in data/ai.toml)

AI proposed no candidate sites for this region.

Verifying 4 site(s) with a live HTTP check...

[VERIFIED] LaPAC — https://wwwcfprd.doa.louisiana.gov/osp/lapac/srchopen.cfm?comparedate=O&datestart=&keywordscheck=all&catno=all&deptno=all&keywords=&dateend=&order=descending&sort=opendate
  live check: bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (rules): looks like a bid page (confidence 0.80) — rules: bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)

[VERIFIED] BidNet Direct — Louisiana Purchasing Group — https://www.bidnetdirect.com/louisiana
  live check: bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (rules): looks like a bid page (confidence 0.80) — rules: bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)

[candidate] BidExpress — https://bidexpress.com
  live check: HTTP 403 — page did not load

[VERIFIED] Source Louisiana (SupplierOne) — https://louisiana.supplierone.co/
  live check: supplier-directory page: 2 directory keywords (register, business)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (rules): looks like a bid page (confidence 0.80) — rules: supplier-directory page: 2 directory keywords (register, business)

Done: 3 verified, 1 candidate (not verified — see reasons above).
Registry saved. Verified sites are live; candidates are not presented as live.
DISCOVER_EXIT=0
```

Result: with zero AI backends configured, `ai list` shows no
backends, `ai check` shows only the rules provider, and discover
still verifies the same 3 Louisiana sites live (BidExpress still
`candidate` on its 403). No Ollama attempt is made anywhere — the
old `ollama-local (failed)` noise is gone. `cargo build` exit 0,
warning-free; `cargo test` exit 0, 45 passed, 0 failed.

Two real bugs were found and fixed during this build, by the tests and
the live runs themselves:
1. The page classifier panicked on a multi-byte character (a zero-width
   space, U+200B, in the live LaPAC page) — the byte-indexed scanner
   sliced inside a character. Rewrote it as a byte-level scan; regression
   test `visible_text_handles_multibyte_chars_without_panic` added.
2. The rules AI judge classified the page's *visible text* (no tags, no
   links), so it wrongly reported "no listing link found" on pages the
   verifier had just verified. The judge now classifies the raw HTML;
   API/harness judges still read the visible-text excerpt.

## 1. Build

Command: `cargo build`

```
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.18s
BUILD_EXIT=0
```

Warning-free (a `touch src/main.rs` + rebuild printed no warnings).

## 2. Tests

Command: `cargo test`

```
test ai::tests::extract_json_finds_balanced_value_in_prose ... ok
test ai::tests::extract_json_handles_nested_braces_and_strings ... ok
test ai::tests::extract_json_returns_none_without_json ... ok
test ai::tests::harness_non_json_output_is_a_parse_error ... ok
test ai::tests::harness_custom_command_can_return_json ... ok
test ai::tests::normalize_url_dedupes_case_trailing_slash_and_fragment ... ok
test ai::tests::parse_judgement_reads_fields ... ok
test ai::tests::parse_proposals_skips_entries_without_urls ... ok
test ai::tests::harness_custom_command_cat_round_trips_prompt ... ok
test ai::tests::harness_not_found_reports_clearly ... ok
test ai::tests::propose_all_with_no_backends_is_rules_fallback ... ok
test ai::tests::rules_analyze_is_unavailable ... ok
test ai::tests::rules_propose_is_empty_and_judge_uses_classifier ... ok
test ai_config::tests::api_key_resolves_from_env_var_name ... ok
test ai_config::tests::backends_for_empty_tier_falls_back_with_cost_note ... ok
test ai_config::tests::backends_for_forced_name_and_unknown_name ... ok
test ai_config::tests::backends_for_heavy_task_never_silently_falls_back_to_light ... ok
test ai::tests::propose_all_survives_a_failing_backend ... ok
test ai_config::tests::backends_for_routes_by_tier ... ok
test ai_config::tests::config_parses_with_all_fields ... ok
test ai_config::tests::from_env_empty_when_mode_unset ... ok
test ai_config::tests::routing_defaults_light_for_generic_heavy_for_analyze ... ok
test classifier::tests::bid_page_classifies_verified ... ok
test classifier::tests::blog_page_does_not_classify ... ok
test ai::tests::propose_all_merges_and_dedupes_by_url ... ok
test classifier::tests::empty_body_does_not_verify ... ok
test classifier::tests::keyword_matching_is_whole_word ... ok
test classifier::tests::directory_portal_type_uses_directory_keywords ... ok
test classifier::tests::non_200_never_verifies ... ok
test classifier::tests::keywords_present_but_no_listing_link_is_not_verified ... ok
test classifier::tests::visible_text_handles_multibyte_chars_without_panic ... ok
test classifier::tests::visible_text_strips_tags_and_scripts ... ok
test registry::tests::civil_from_days_known_dates ... ok
test registry::tests::record_check_failures_downgrade_then_kill ... ok
test registry::tests::region_display_omits_empty_levels ... ok
test registry::tests::record_check_pass_verifies_and_resets_failures ... ok
test registry::tests::region_matching_is_level_aware ... ok
test registry::tests::registry_toml_round_trip ... ok
test registry::tests::today_utc_is_a_plausible_date ... ok
test registry::tests::upsert_never_downgrades_verified_with_candidate ... ok
test registry::tests::upsert_identical_is_noop ... ok
test registry::tests::upsert_verified_promotes_candidate ... ok
test registry::tests::upsert_verified_revives_dead ... ok
test ai::tests::api_backend_unreachable_is_an_error_not_a_panic ... ok
test fetch::tests::unreachable_host_returns_error_not_panic ... ok

test result: ok. 45 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.15s
```

## 3. Help

Command: `./target/debug/bidscout --help`

```
AI-assisted procurement-site discovery for Copper Consulting Agency

Usage: bidscout [OPTIONS] <COMMAND>

Commands:
  discover  Discover procurement sites for a region: AI proposes candidates, the live HTTP check verifies them, verified sites join the registry
  add       Add one site by URL (verified the same way as discovery)
  list      List sites in the registry, optionally filtered
  check     Re-verify every site in the registry (or one state) with a live check
  export    Export verified sites as JSON (for bidfind to import later)
  analyze   Deep-analyze a bid page or document (heavy task: big model)
  ai        AI backend commands
  help      Print this message or the help of the given subcommand(s)

Options:
      --registry <PATH>   Path to the site registry (default: data/sites.toml)
      --ai-config <PATH>  Path to the AI backend config (default: data/ai.toml)
  -h, --help              Print help
  -V, --version           Print version
```

## 4. AI backend status — `ai list` and `ai check`

Command: `./target/debug/bidscout ai list`

```
AI config: data/ai.toml
NAME             MODE     TIER    ENABLED  CONFIG
ollama-local     api      light   true     http://localhost:11434/v1 model=hermes3

Routing (task -> tier):
  propose  -> light
  judge    -> light
  extract  -> light
  analyze  -> heavy
  light confidence threshold: 0.6 (below this, a light judgement escalates to heavy)

Limits: max_concurrency=3  backend_timeout_secs=60
Rules provider is always available as the fallback (no key, no model, no harness).
```

Command: `./target/debug/bidscout ai check`

```
NAME             MODE     TIER    STATUS   DETAIL
ollama-local     api      light   failed   http://localhost:11434/v1/models unreachable: error sending request for url (http://localhost:11434/v1/models) (58 ms)
rules            rules    light   ok       rules fallback — always available, no key, no model, no harness (0 ms)
```

No Ollama is installed on this machine, so the local backend fails
fast and honestly; the rules fallback carries the run. No key exists
anywhere in the config.

## 5. LIVE discover — Louisiana (the real run)

The registry was reset to its seeded state first (all four Louisiana
sites `candidate`). Command: `./target/debug/bidscout discover --state LA`

```
Discovering procurement sites for US / LA

AI DRAFT — FOR HUMAN REVIEW ONLY

Backend status:
NAME             MODE     TIER    STATUS   DETAIL
ollama-local     api      light   failed   API call to http://localhost:11434/v1/chat/completions failed: error sending request for url (http://localhost:11434/v1/chat/completions) (62 ms)

AI proposed no candidate sites for this region.

Verifying 4 site(s) with a live HTTP check...

[VERIFIED] LaPAC — https://wwwcfprd.doa.louisiana.gov/osp/lapac/srchopen.cfm?comparedate=O&datestart=&keywordscheck=all&catno=all&deptno=all&keywords=&dateend=&order=descending&sort=opendate
  live check: bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (ollama-local (failed) + rules): looks like a bid page (confidence 0.80) — rules: bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)

[VERIFIED] BidNet Direct — Louisiana Purchasing Group — https://www.bidnetdirect.com/louisiana
  live check: bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (ollama-local (failed) + rules): looks like a bid page (confidence 0.80) — rules: bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)

[candidate] BidExpress — https://bidexpress.com
  live check: HTTP 403 — page did not load

[VERIFIED] Source Louisiana (SupplierOne) — https://louisiana.supplierone.co/
  live check: supplier-directory page: 2 directory keywords (register, business)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (ollama-local (failed) + rules): looks like a bid page (confidence 0.80) — rules: supplier-directory page: 2 directory keywords (register, business)

Done: 3 verified, 1 candidate (not verified — see reasons above).
Registry saved. Verified sites are live; candidates are not presented as live.
DISCOVER_EXIT=0
```

Result: LaPAC, BidNet Direct, and Source Louisiana verified live;
BidExpress stayed `candidate` (HTTP 403 from its bot protection).
No AI backend was reachable, so no candidates were proposed — the
run is honest about that instead of inventing sites.

## 6. List after discovery

Command: `./target/debug/bidscout list`

```
NAME                         STATE STATUS     FAILURES  LISTING URL
LaPAC                        LA    verified 0         https://wwwcfprd.doa.louisiana.gov/osp/lapac/srchopen.cfm?comparedate=O&datestart=&keywordscheck=all&catno=all&deptno=all&keywords=&dateend=&order=descending&sort=opendate
    last check: bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)
BidNet Direct — Louisiana P… LA    verified 0         https://www.bidnetdirect.com/louisiana
    last check: bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)
BidExpress                   LA    candidate 1         https://bidexpress.com
    last check: HTTP 403 — page did not load
Source Louisiana (SupplierO… LA    verified 0         https://louisiana.supplierone.co/
    last check: supplier-directory page: 2 directory keywords (register, business)

4 site(s) shown, 4 total in registry.
```

## 7. Export (verified sites only, for bidfind)

Command: `./target/debug/bidscout export`

```
[
  {
    "name": "LaPAC",
    "country": "US",
    "state": "LA",
    "county": "",
    "municipality": "",
    "base_url": "https://wwwcfprd.doa.louisiana.gov/osp/lapac/pubmain.cfm",
    "listing_url": "https://wwwcfprd.doa.louisiana.gov/osp/lapac/srchopen.cfm?comparedate=O&datestart=&keywordscheck=all&catno=all&deptno=all&keywords=&dateend=&order=descending&sort=opendate",
    "portal_type": "lapac",
    "auth_required": false,
    "status": "verified",
    "discovered": "2026-12-06",
    "last_checked": "2026-12-06",
    "failures": 0,
    "check_reason": "bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)",
    "notes": "Louisiana Procurement and Contract Network — public, no login. Listing URL is the one bidfind's live sync fetches."
  },
  {
    "name": "BidNet Direct — Louisiana Purchasing Group",
    "country": "US",
    "state": "LA",
    "county": "",
    "municipality": "",
    "base_url": "https://www.bidnetdirect.com/louisiana",
    "listing_url": "https://www.bidnetdirect.com/louisiana",
    "portal_type": "bidnet",
    "auth_required": true,
    "status": "verified",
    "discovered": "2026-12-06",
    "last_checked": "2026-12-06",
    "failures": 0,
    "check_reason": "bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)",
    "notes": "Login-gated portal; free Basic vendor account registered Dec 6, 2026. Bot protection is inconsistent: curl got HTTP 403, while the live check with a browser user-agent got through Dec 6, 2026."
  },
  {
    "name": "Source Louisiana (SupplierOne)",
    "country": "US",
    "state": "LA",
    "county": "",
    "municipality": "",
    "base_url": "https://louisiana.supplierone.co/",
    "listing_url": "https://louisiana.supplierone.co/",
    "portal_type": "directory",
    "auth_required": true,
    "status": "verified",
    "discovered": "2026-12-06",
    "last_checked": "2026-12-06",
    "failures": 0,
    "check_reason": "supplier-directory page: 2 directory keywords (register, business)",
    "notes": "Statewide supplier directory and connection hub (LED), not a bid-listing page — portal_type 'directory' is checked with directory keywords. Free profile registered Dec 6, 2026, under review."
  }
]
```

BidExpress (candidate) is correctly absent from the export — only
verified sites are exported.

## 8. Re-verify — `check --state LA`

Command: `./target/debug/bidscout check --state LA`

```
Re-verifying 4 site(s)...
[VERIFIED] LaPAC — https://wwwcfprd.doa.louisiana.gov/osp/lapac/srchopen.cfm?comparedate=O&datestart=&keywordscheck=all&catno=all&deptno=all&keywords=&dateend=&order=descending&sort=opendate
  live check: bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (ollama-local (failed) + rules): confidence 0.80 — rules: bid-listing page: 9 bid keywords (bid, bids, bidding, procurement, solicitation, solicitations, rfp, vendor, vendors) and 9 listing link(s)
[VERIFIED] BidNet Direct — Louisiana Purchasing Group — https://www.bidnetdirect.com/louisiana
  live check: bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (ollama-local (failed) + rules): confidence 0.80 — rules: bid-listing page: 7 bid keywords (bid, bids, bidding, solicitation, solicitations, vendor, vendors) and 52 listing link(s)
[candidate] BidExpress — https://bidexpress.com
  live check: HTTP 403 — page did not load
[VERIFIED] Source Louisiana (SupplierOne) — https://louisiana.supplierone.co/
  live check: supplier-directory page: 2 directory keywords (register, business)
  AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (ollama-local (failed) + rules): confidence 0.80 — rules: supplier-directory page: 2 directory keywords (register, business)

Done: 3 verified, 1 candidate, 0 dead.
CHECK_EXIT=0
```

Same result on re-verification. BidExpress is now at 2 consecutive
failures (one more makes it `dead` per the registry rules).

## 9. Empty region — `discover --state TX --municipality Austin`

Command: `./target/debug/bidscout discover --state TX --municipality Austin`

```
Discovering procurement sites for US / TX / Austin

AI DRAFT — FOR HUMAN REVIEW ONLY

Backend status:
NAME             MODE     TIER    STATUS   DETAIL
ollama-local     api      light   failed   API call to http://localhost:11434/v1/chat/completions failed: error sending request for url (http://localhost:11434/v1/chat/completions) (80 ms)

AI proposed no candidate sites for this region.

Nothing to verify for this region.
EXIT=0
```

An unseeded region with no reachable AI stays empty — no invented
sites, clean exit.

## 10. Multi-backend fan-out demo (harness backends)

A throwaway config (`/tmp/demo-ai.toml`, not shipped) with two
`printf` harness backends proposing the same test site and one missing
binary, run against an empty throwaway registry. This exercises the
real fan-out, merge/dedupe, and resilience paths.

Command: `./target/debug/bidscout --registry /tmp/demo-sites.toml --ai-config /tmp/demo-ai.toml discover --state TX --municipality Austin`

```
Discovering procurement sites for US / TX / Austin

AI DRAFT — FOR HUMAN REVIEW ONLY

Backend status:
NAME             MODE     TIER    STATUS   DETAIL
demo-h1          harness  light   ok       1 candidate(s) proposed (3 ms)
demo-h2          harness  light   ok       1 candidate(s) proposed (3 ms)
demo-ghost       harness  light   failed   harness 'definitely-not-a-real-binary-xyz' not found — install it or set a custom command; falling back to the rules provider (1 ms)

AI proposed 1 candidate site(s):
  - Test City Bids — https://bids.testcity.example/open (proposed by: demo-h1, demo-h2)

Verifying 1 site(s) with a live HTTP check...

[candidate] Test City Bids — https://bids.testcity.example/open
  live check: fetch failed: request failed after 3 attempts: error sending request for url (https://bids.testcity.example/open)

Done: 0 verified, 1 candidate (not verified — see reasons above).
Registry saved. Verified sites are live; candidates are not presented as live.
EXIT=0
```

Two backends proposed the same site → merged to one candidate tagged
with both. The missing harness failed clearly and did not stop the
run. The AI-proposed test site is unreachable, so the live check kept
it a candidate — the AI proposes, the live check decides.

Command: `./target/debug/bidscout --ai-config /tmp/demo-ai.toml ai check`

```
NAME             MODE     TIER    STATUS   DETAIL
demo-h1          harness  light   ok       harness 'printf' found (printf) (1 ms)
demo-h2          harness  light   ok       harness 'printf' found (printf) (1 ms)
demo-ghost       harness  light   failed   harness program 'definitely-not-a-real-binary-xyz' not found — install it or fix the custom command (1 ms)
rules            rules    light   ok       rules fallback — always available, no key, no model, no harness (0 ms)
```

## 11. Manual add — a non-bid site stays a candidate

Command: `./target/debug/bidscout --registry /tmp/demo-sites2.toml add https://example.com --state LA --name "Example (not a bid site)"`

```
Checking https://example.com ...
AI DRAFT — FOR HUMAN REVIEW ONLY AI judge (ollama-local (failed) + rules): does not look like a bid page (confidence 0.80) — rules: does not look like a bid-listing page (0 bid keywords: )

live check: does not look like a bid-listing page (0 bid keywords: )
added as CANDIDATE (not verified) — https://example.com
EXIT=0
```

## 12. Analyze with no heavy backend — fails clearly

Command: `./target/debug/bidscout analyze --file /tmp/sample-bid-doc.txt`

```
AI DRAFT — FOR HUMAN REVIEW ONLY
error: analysis failed: no heavy backends configured — configure one in data/ai.toml or pass --ai <name> to force a backend
ANALYZE_EXIT=1
```

A heavy task with no heavy backend does not silently fall back to a
light model — it says so. (Forcing one with `--ai ollama-local` then
fails only because Ollama is not running on this machine, which is
the honest outcome for a forced backend.)

## Results summary

- `cargo build` — exit 0, warning-free.
- `cargo test` — exit 0, **45 passed, 0 failed**.
- LIVE discover LA — exit 0, **3 verified** (LaPAC, BidNet Direct,
  Source Louisiana), **1 candidate** (BidExpress, HTTP 403). No AI
  backend was reachable, so zero candidates were proposed and none
  invented.
- `list` / `export` / `check` — exit 0, consistent with the discover
  run; export contains only the 3 verified sites.
- Empty-region discover (TX/Austin) — exit 0, nothing invented.
- Multi-backend fan-out demo — exit 0, merge/dedupe + per-backend
  status + missing-harness failure all demonstrated live; the
  unreachable AI-proposed site stayed a candidate.
- `add` of a non-bid site — exit 0, added as candidate, not verified.
- `analyze` with no heavy backend — exit 1 with a clear message, by
  design.
