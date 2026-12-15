# bidscout — Rust

AI-assisted procurement-site discovery for **Copper Consulting Agency** (Baton Rouge, LA).

The discovery front-end for the bidding tools: it finds **where bids live** — state by state, municipality by municipality — and keeps a verified registry of contracting sites. `bidfind` / `biddesk` are the tools that work the bids once bidscout has found where they live.

**Status: built and tested locally. Live on GitHub: https://github.com/CopperConsulting/bidscout.** There are no clients, no past-performance claims, no testimonials, and no deployed links associated with this tool. See `PROOF.md` for the actual terminal output of the build, tests, and live discovery runs.

Built for Copper Consulting Agency's prime-and-subcontractor middleman
model: the agency primes small public purchases and subcontracts delivery,
chasing only work that is within spec and zero-capital / zero-cost to enter
(no bid bond, deposit, paid registration, or insurance purchase required to
qualify). This tool supports finding and screening those contracts; it does
not replace reading the full solicitation or the owner's decision.
### Sample snapshot (fictional data)

The bundled examples use invented sample data only — no real bids,
no real suppliers, no real prices. A sample pipeline snapshot
(reference date 2026-12-06): State Transport Dept lighting
1000000007 due Dec 7 — sample supplier quote $12,480, conditional
go; sample biosolids 1000000009 due Dec 8 — sample hauler top sub,
sample bid only if under $64/ton; sample grass cutting 1000000010
due Dec 15, open; sample meters 1000000003 due Dec 9, target — no
sample supplier reply yet; sample pharma 1000000005 due Dec 17,
open; sample tobacco 1000000004 due Dec 16, target; sample debris
removal 1000000011 due Dec 17, open. No-go samples: concrete
leveling 1000000006, sample grass cutting 1000000002 (Dec 22),
sample hauling 1000000001 (Dec 18), sample courier 1000000012
(Dec 28, no-go on current facts). Sample bulk salt 1000000008
(Dec 17, sample supplier acknowledgement only) is not counted in
the sample file. `data/sites.toml` is unchanged — site statuses
come only from live checks. Multi-state expansion is a separate
search in progress, not a registry update.

**Discovery only.** bidscout never submits a bid, never creates an account, never auto-registers anywhere. A site is `verified` only after a live HTTP check in the same run classified the page as a real procurement site. The AI proposes and judges; the live check decides.

## What it does

- **Region tree as data, not code** — country → state → county/parish → municipality lives in `data/sites.toml`. Add a region by adding a site record (or by discovering one); no code change.
- **Site registry** (`data/sites.toml`) — each site: name, region path, base URL, bid-listing URL, portal type (`lapac`, `bidnet`, `bonfire`, `bidexpress`, `custom`, `directory`, `unknown`), auth required, status (`candidate` / `verified` / `dead`), discovered date, last-checked date, failure count, last check reason, notes. A `candidate` never overwrites a `verified` site; three consecutive failed live checks mark a site `dead`; a passing check can revive one.
- **Discovery flow** — `bidscout discover --state TX --municipality Austin`: (1) AI proposes candidate sites for that region; (2) the tool's own HTTP fetcher (timeout + 3 retries) GETs each candidate and the classifier checks it is a real, live procurement/bid page (HTTP 200, bid/procurement keywords, a listing link present); (3) verified sites join the registry as `verified`, failures stay `candidate` with the reason recorded — never presented as live.
- **Manual adds** — `bidscout add <url>` verifies the URL the same way. If the URL is a home page rather than a listing page, the AI extract task finds the listing link and that link is verified too.
- **Re-verification** — `bidscout check` re-checks every site (or one state) and updates statuses.
- **Export** — `bidscout export` writes verified sites as JSON, so bidfind can import them later.
- **Deep analysis** — `bidscout analyze --url <page>` / `--file <doc>` sends a bid page or document to a heavy backend for a structured summary (heavy task — see tiers below).
- **AI, maximally flexible** — see the AI section below. Two modes (direct API to any OpenAI-compatible endpoint, or harness mode delegating to a coding-agent CLI), a LIST of backends that run in parallel, tiered light/heavy routing to save money, and a deterministic rules fallback so the tool works with no key, no model, and no harness.

## Install Rust

```sh
curl https://sh.rustup.rs -sSf | sh -s -- -y
source "$HOME/.cargo/env"
```

Verified toolchain: `rustc 1.100.1`, `cargo 1.100.1`.

## Build

```sh
cd bidscout
cargo build
```

## Run

```sh
# Discover procurement sites for a region (Louisiana, statewide)
cargo run -- discover --state LA

# Discover for one municipality
cargo run -- discover --state TX --municipality Austin
cargo run -- discover --state LA --county "East Baton Rouge" --municipality "Baton Rouge"

# Add one site by URL (verified the same way as discovery)
cargo run -- add https://example.com/bids --state LA --name "Example Bids"
cargo run -- add https://bids.example.gov --state TX --municipality Austin --portal-type custom

# List sites (optionally filtered)
cargo run -- list
cargo run -- list --state LA
cargo run -- list --state LA --status verified

# Re-verify every site (or one state)
cargo run -- check
cargo run -- check --state LA

# Export verified sites as JSON (stdout, or --out file for bidfind)
cargo run -- export
cargo run -- export --state LA --out verified-sites.json

# Deep-analyze a bid page or document (heavy task)
cargo run -- analyze --url https://wwwcfprd.doa.louisiana.gov/osp/lapac/pubmain.cfm
cargo run -- analyze --file bid-doc.txt

# AI backend commands
cargo run -- ai list
cargo run -- ai check

# Force one backend / one tier for a run
cargo run -- discover --state LA --ai flash-api
cargo run -- discover --state LA --tier heavy
cargo run -- analyze --file bid-doc.txt --ai frontier-api

# Help (every subcommand has --help)
cargo run -- --help
cargo run -- discover --help
```

Run from this directory: the default registry is `data/sites.toml` and the default AI config is `data/ai.toml`, resolved relative to the working directory. Override with `--registry PATH` / `--ai-config PATH` (global flags, before the subcommand).

## The registry and the region tree

`data/sites.toml` is the source of truth. A site record:

```toml
[[site]]
name = "LaPAC"
country = "US"
state = "LA"
county = ""
municipality = ""
base_url = "https://wwwcfprd.doa.louisiana.gov/osp/lapac/pubmain.cfm"
listing_url = "https://wwwcfprd.doa.louisiana.gov/osp/lapac/srchopen.cfm?comparedate=O&..."
portal_type = "lapac"
auth_required = false
status = "verified"
discovered = "2026-12-06"
last_checked = "2026-12-06"
failures = 0
check_reason = "bid-listing page: 9 bid keywords (...) and 9 listing link(s)"
notes = "Louisiana Procurement and Contract Network — public, no login."
```

**How regions get added.** Regions are not a fixed list. Three ways:
1. `bidscout discover --state XX [--county ...] [--municipality ...]` — the AI proposes sites for that region and the live check verifies them into the registry.
2. `bidscout add <url> --state XX ...` — one site, verified on the spot.
3. Edit `data/sites.toml` directly — add a `[[site]]` block with its region path. New hand-added sites start as `candidate` until a live check verifies them.

**Portal types.** `lapac` (LaPAC-style), `bidnet`, `bonfire` (Bonfire/Euna), `bidexpress`, `custom` (any HTML bid page), `directory` (a supplier directory, not a bid-listing page — checked with directory keywords instead of bid keywords), `unknown`.

**Status rules (enforced in code, covered by tests).**
- `candidate` — known or proposed, not yet proven live. Never presented as a live site.
- `verified` — a live HTTP check in the same run returned 200 and the classifier confirmed a real bid-listing page (or directory page for `directory` sites).
- `dead` — three consecutive failed live checks.
- A `candidate` result never overwrites a `verified` record. A passing check resets the failure count and can revive a `candidate` or `dead` site.

**Seeded data.** The registry ships with four public Louisiana procurement portals as its seed registry (LaPAC, BidNet Direct — Louisiana Purchasing Group, BidExpress, Source Louisiana / SupplierOne). They were seeded as `candidate` and their current statuses are the result of the live Dec 6, 2026 runs (see `PROOF.md`): LaPAC, BidNet Direct, and Source Louisiana verified live; BidExpress stayed `candidate` (HTTP 403 from its bot protection). No other states' sites are seeded — other regions start empty and the AI proposes candidates for them. Nothing here is invented.

## The live check (the verifier)

The classifier (`src/classifier.rs`) decides `verified` vs `candidate` from the fetched page alone:
- HTTP status must be 200 (a 403/404/500 never verifies).
- Bid-listing pages need ≥ 3 bid/procurement keywords in the visible text (`bid`, `bids`, `bidding`, `procurement`, `solicitation`, `RFP`, `RFQ`, `vendor`, … — whole-word matched, so "forbidden" never counts as "bid") **and** at least one link that looks like a bid listing.
- `directory` sites need ≥ 2 directory keywords (`supplier`, `directory`, `register`, `business`, …).
- Login-gated portals are checked as guests: if the public page loads and reads as a bid page, it verifies; if bot protection or a login wall blocks the fetch, it stays `candidate` with the reason recorded. A logged-in check is future work, not faked.


## Rules confidence + JEV gate

Every classifier verdict carries a **rules-derived confidence** (`f64`, `0.0..=1.0`) — a documented heuristic, not a calibrated probability and not an AI score. It is computed only from the deterministic evidence already collected (HTTP status, keyword hits, listing links; exact table in `src/classifier.rs` `confidence_for`). Strong corroborated evidence scores high; ambiguous evidence scores low on purpose: a 403 bot wall is 0.30, an empty body 0.40, keywords with no listing link 0.45, a failed fetch 0.25, while a page with no bid evidence at all is a confident negative at 0.90. A bare-minimum pass (3 keywords, 1 listing link) scores 0.65.

`src/jev_gate.rs` turns that into a **screening verdict** so weak evidence can never auto-kill a chaseable site:

- `no_go` **only** when the classifier says "not a bid page" with confidence **>= 0.70** (threshold overridable via the `JEV_THRESHOLD` environment variable; invalid values fall back to 0.70).
- Confident pass (>= threshold) is `go`; everything else is `review` for a human/agent.
- `check` and `discover` print the confidence, the gate decision, and the verdict as JSON — the same `ScreeningVerdict` shape the gateway accepts at `POST /api/jev/gate`. A gateway reply is parsed tolerantly, and a hosted `no_go` below its own threshold is downgraded to `review` locally.
- Hosted JEV access, when enabled by the owner, takes its key at runtime only from the `TYPESAFE_API_KEY` environment variable. No key is baked into source, config, or the container image, and the value is never logged or printed. With no key, the hosted path falls back to `review`; the local rules gate works offline with no key. No gateway base URL is configured in this repo, so bidscout itself makes no hosted call — the gateway caller owns that transport.
- The gate is advisory output only. It never changes registry behaviour: `is_bid_page` alone still drives `verified` / `candidate` / `dead`, and a low-confidence verdict changes nothing.

## AI — two modes, many backends, tiered routing

**Every AI output is labeled `AI DRAFT — FOR HUMAN REVIEW ONLY`.** The AI proposes and judges; the live HTTP check decides. **Out of the box, no AI backend is enabled — the default is the rules provider only** (no key, no model, no harness, no spend), and the tool works fully that way: the AI proposes nothing, the live check decides. No key is configured now, no AI service signup, no spend — backends are configured by the owner later, and only by opting in.

### Config: a list of backends (`data/ai.toml`)

```toml
max_concurrency = 3        # max parallel backend calls in a fan-out
backend_timeout_secs = 60  # per-backend timeout

# No [[backend]] entries are enabled by default. Uncomment one below
# (and fill it in) to opt in. Every backend is opt-in.

[[backend]]
name = "flash-api"         # unique name, used by `--ai <name>`
mode = "api"               # "api" or "harness"
tier = "light"             # "light" (cheap/fast) or "heavy" (big/advanced)
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-4o-mini"      # free string — whatever the owner types
cost_hint = 0.1            # optional relative cost hint
enabled = true
```

### Mode 1: API (direct)

A plain HTTP client against any OpenAI-compatible chat-completions endpoint. Config is just base URL + API key + model name as free strings — no provider is hardcoded. Works with OpenAI, Anthropic, GLM (Zhipu), local Ollama, or any other OpenAI-compatible provider; the model name is whatever the owner types.

```toml
# Local Ollama (free, no key) — OPT-IN ONLY, off by default.
# Local models are VERY heavy: they download gigabytes, need a strong
# CPU/GPU and lots of RAM, and most computers cannot run them. Do NOT
# enable this unless the machine can handle it.
# [[backend]]
# name = "ollama-local"
# mode = "api"
# tier = "light"
# base_url = "http://localhost:11434/v1"
# model = "hermes3"
# cost_hint = 0.0
# enabled = true

# OpenAI — flash model for generic tasks
[[backend]]
name = "flash-api"
mode = "api"
tier = "light"
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-4o-mini"
cost_hint = 0.1

# Anthropic — frontier model for heavy lifting
[[backend]]
name = "frontier-api"
mode = "api"
tier = "heavy"
base_url = "https://api.anthropic.com/v1"
api_key_env = "ANTHROPIC_API_KEY"
model = "claude-haiku-4-5"
cost_hint = 1.0

# GLM (Zhipu) — also an OpenAI-compatible endpoint
[[backend]]
name = "glm-api"
mode = "api"
tier = "light"
base_url = "https://open.bigmodel.cn/api/paas/v4"
api_key_env = "GLM_API_KEY"
model = "glm-5"
cost_hint = 0.1
```

Keys are **never** stored in the config file: use `api_key_env = "OPENAI_API_KEY"` and put the key in the environment. A direct `api_key` field exists but is not recommended — never commit a key. The key is only checked for emptiness, never logged, never written anywhere.

To use local Ollama (opt-in only): install Ollama, then `ollama pull hermes3 && ollama serve` (any OpenAI-compatible local model works — change `model` to its name), then uncomment the `ollama-local` entry in `data/ai.toml`. Plain warning: local models are very heavy — gigabytes to download, a strong CPU/GPU and lots of RAM to run — and most computers cannot run them. That is why it is off by default; the tool works fully on rules + live checks without it.

### Mode 2: harness

Delegate to an installed coding-agent CLI by piping the prompt to it and reading its stdout. The harness brings its own auth — the tool stores no key for this mode. If the harness binary is not installed, the run reports it clearly (e.g. `harness 'claude' not found`) and falls back to the rules provider — never a crash, never faked output.

```toml
# Claude Code (heavy tier)
[[backend]]
name = "claude-code"
mode = "harness"
tier = "heavy"
harness = "claude"

# Kilo Code
[[backend]]
name = "kilo-code"
mode = "harness"
tier = "heavy"
harness = "kilo"

# OpenCode
[[backend]]
name = "opencode"
mode = "harness"
tier = "heavy"
harness = "opencode"

# Custom command escape hatch: any command that reads the prompt on
# stdin and prints its answer on stdout (run through `sh -c`, so
# quoting works).
[[backend]]
name = "my-wrapper"
mode = "harness"
tier = "heavy"
harness = "/home/owner/bin/my-ai-wrapper --quiet"
```

Built-in harness commands: `claude` → `claude -p`, `kilo` → `kilo -p`, `opencode` → `opencode run`, prompt on stdin. Anything else is run through `sh -c`. (If your Kilo/OpenCode CLI wants different flags, use a custom command or a wrapper script.)

### One config picks the mode — switching is a config change, not a rebuild

Add, remove, enable, or disable `[[backend]]` entries in `data/ai.toml`, or point at another file with `--ai-config`. With no config file at all, a single backend can be bootstrapped from environment variables:

```sh
BIDSCOUT_AI_MODE=api
BIDSCOUT_AI_BASE_URL=https://api.openai.com/v1
BIDSCOUT_AI_API_KEY=...
BIDSCOUT_AI_MODEL=gpt-4o-mini
BIDSCOUT_AI_TIER=light
# or: BIDSCOUT_AI_MODE=harness, BIDSCOUT_AI_HARNESS=claude
```

With neither a config file nor those variables, the rules provider runs alone.

### Multiple backends at once — fan-out, merge, resilience

The config holds a LIST of backends. Discovery and analysis fan out across all enabled backends in the routed tier in parallel (async tasks, per-backend timeout, `max_concurrency` limit in config). Work is split: proposals fan out to every backend in the tier; page judgements are sharded round-robin across backends, so a very large discovery job runs faster with more backends, not just on one.

- **Aggregate:** candidate lists merge and dedupe by URL (normalized: lowercase scheme/host, no trailing slash, no fragment). Each candidate is tagged with the backend(s) that proposed it (`proposed by: demo-h1, demo-h2`).
- **Resilience:** one backend failing (missing key, harness not installed, timeout, rate limit, bad response) never stops the run — the others continue, and the run reports per-backend status (`ok` / `failed` / `skipped` + reason). If no backend is available, the rules provider handles it.
- **The verifier still decides:** merged AI candidates are all live-checked; only the live check promotes a site to `verified`.

```sh
bidscout ai list    # configured backends + health-relevant config + routing table
bidscout ai check   # ping each backend: API = GET {base}/models, harness = binary + --version
bidscout discover --state TX --ai flash-api   # force one backend for the run
```

### Tiered routing — cheap model for generic work, big model for heavy lifting

This is a cost feature, stated plainly: **using the cheap model where it won't screw up saves money.** Every backend has a tier, `light` (cheap/fast/flash/small) or `heavy` (big/advanced/expensive), plus an optional relative `cost_hint`. Tasks are classified by difficulty:

| Task | Difficulty | Default tier | What it is |
| --- | --- | --- | --- |
| `propose` | light | `light` | Propose candidate sites for a region |
| `judge` | light | `light` | Judge whether a fetched page is a bid-listing page |
| `extract` | light | `light` | Extract the bid-listing link from a page |
| `analyze` | heavy | `heavy` | Deep analysis of a long bid doc / complex multi-page reasoning |

Routing is config-driven (`[routing]` in `data/ai.toml` — task → tier, plus `light_confidence_threshold`, default 0.6). Light is the default wherever it is safe.

**Escalation:** if a light backend returns a low-confidence or ambiguous judgement (confidence below the threshold), just that item escalates to a heavy backend, the heavy verdict replaces the light one, and the escalation is recorded in the run output. Heavy backends are only spent where needed.

**Fallback rules (deliberate, not accidental):** if the routed tier is light and no light backend exists, a heavy backend does the light work — safe, just pricier, and the run says so. If the routed tier is heavy and no heavy backend exists, the run **fails clearly** instead of silently letting a light model do heavy work (`no heavy backend configured for analysis — configure one in data/ai.toml or pass --ai <name>`). The owner can always force a backend explicitly:

```sh
bidscout discover --state LA --tier light    # force the light tier for this run
bidscout discover --state LA --tier heavy    # force the heavy tier for this run
bidscout analyze --file bid-doc.txt --ai frontier-api  # force one backend (owner's call)
```

**Example multi-backend config** (OpenAI flash + GLM + Claude Code harness together — the pattern the tool is built for; local Ollama can be added as an opt-in light backend on a machine that can run it — see the commented entry in `data/ai.toml`):

```toml
[[backend]]
name = "flash-api"
mode = "api"
tier = "light"
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-4o-mini"
cost_hint = 0.1

[[backend]]
name = "glm-api"
mode = "api"
tier = "light"
base_url = "https://open.bigmodel.cn/api/paas/v4"
api_key_env = "GLM_API_KEY"
model = "glm-5"
cost_hint = 0.1

[[backend]]
name = "claude-code"
mode = "harness"
tier = "heavy"
harness = "claude"
cost_hint = 0.5
```

Generic work (propose/judge/extract) fans out across `flash-api` + `glm-api`; deep analysis goes to `claude-code`; a shaky light judgement escalates to `claude-code` for a second opinion. The full commented version lives in `data/ai.toml`.

### Rules fallback

Deterministic, no key, no model, no harness: proposes nothing (candidates come from `bidscout add` or a configured backend), judges pages with the same classifier the verifier uses, extracts listing links from the page's own links, and cannot do deep analysis (it says so). It is always available as the last resort, and `bidscout ai check` always lists it as `ok`.

## Portal coverage (honest)

| Portal | How bidscout handles it |
| --- | --- |
| LaPAC (public, no login) | Live-verified by the classifier (Dec 6, 2026 run) |
| BidNet Direct (login required) | Public page live-verified; login-gated bidding itself is out of scope |
| BidExpress (login required) | Stays `candidate` — bot protection returns HTTP 403 to plain fetches (Dec 6, 2026); a logged-in check is future work |
| Source Louisiana / SupplierOne (directory) | Live-verified as a supplier directory (`portal_type = "directory"`), not a bid-listing page |

bidscout **never logs in to any portal, never fetches listings itself beyond the discovery check, and never submits a bid**. Submission always waits for the owner's explicit approval for that specific bid.

## Test

```sh
cargo test
```

61 unit tests, covering the registry (upsert never downgrades verified with candidate, verified promotes candidate, verified revives dead, identical upsert is a no-op, check pass/fail transitions incl. dead after 3 failures, region matching incl. statewide sites matching municipality filters, TOML round-trip, date math), the page classifier (bid page vs blog, non-200 never verifies, empty body, directory portal type, keywords without a listing link, whole-word matching, multi-byte characters, and the synthetic rules-confidence heuristic), the JEV gate (auto-no-go only at/above threshold, weak pass/fail to review, strict `JEV_THRESHOLD` parsing, no-key hosted fallback to review, gateway JSON round-trip and weak-`no_go` downgrade), the fetcher (unreachable host errors, no panic), the AI config (parsing, routing defaults, tier fallback rules, key resolution from env), and the AI backends (JSON extraction, proposal parsing, judgement parsing, URL normalization/dedupe, rules propose/judge/analyze, API unreachable is an error, harness not-found is a clear error, custom harness round-trips via `cat` and via `printf` JSON, fan-out merge/dedupe, fan-out survives a failing backend, no-backends rules fallback).

## Files

| File | What it is |
| --- | --- |
| `Cargo.toml` | Package manifest (clap, reqwest, serde, serde_json, tokio, toml) |
| `src/main.rs` | CLI (clap) + discover/add/list/check/export/analyze orchestration |
| `src/registry.rs` | Site record, region tree, registry load/save, upsert + status rules |
| `src/classifier.rs` | Page classifier — the HTTP verifier, plus rules-derived confidence |
| `src/jev_gate.rs` | JEV confidence gate — `ScreeningVerdict` JSON for gateway `POST /api/jev/gate`, auto-no-go only >= threshold |
| `src/fetch.rs` | HTTP fetch with timeout + retries |
| `src/ai_config.rs` | Backend list config, tiers, routing table, env bootstrap |
| `src/ai.rs` | Backends (rules / API / harness), fan-out + merge, judge sharding, escalation |
| `data/sites.toml` | Site registry (seeded with 4 public Louisiana procurement portals) |
| `data/ai.toml` | AI backend config (no backend enabled by default — rules only; all backends are opt-in examples) |
| `PROOF.md` | Actual terminal output of `cargo build`, `cargo test`, and live runs |
| `Cargo.lock` | Generated lockfile |
| `.gitignore` | Ignores `target/` |
