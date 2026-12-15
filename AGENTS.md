# AGENTS.md — bidscout

Instructions for any agent, model, or person working in this repository.

## Purpose

bidscout is a Rust discovery tool that finds where government bids
and contracts are posted — state by state, municipality by municipality —
and keeps a verified registry of procurement sites.

This is a business tool for **Copper Consulting Agency** (Baton Rouge, LA),
whose objective is finding more contracts and bids. The agency operates as a
prime-and-subcontractor middleman: it primes small public purchases and
subcontracts delivery. Screening is zero-capital: only zero-cost-to-enter
opportunities are chased (no bid bond, deposit, paid registration, or
insurance purchase required to qualify).

## Hard rules

- **Never submit a bid, send email, create an account, log in to a portal,
  sign anything, or spend money** without the owner's explicit approval for
  that specific action. This tool prepares and screens work; the owner decides.
- **Live data first.** Real/live data is the real mode. Bundled sample data
  is a synthetic, clearly labeled offline fallback only — never overwrite
  sample data with live data, and never commit live bid data, buyer contact
  details, credentials, or API keys.
- **No invented claims.** Never invent past performance, clients, prices,
  insurance, registrations, certifications, experience, or bid data. If a
  fact is not verified, say so.
- **Owner privacy.** Never put the owner's personal name in any file, commit
  message, or output. Use "Copper Consulting Agency" or "the owner" only,
  and keep street addresses and identifiers out of this repo.
- **AI is rules-only by default.** AI output is always a labeled draft for
  human review. No API key, signup, or spend is required or assumed.
  **Ollama / local models are opt-in only — heavy warning:** local models
  download gigabytes and need substantial CPU/GPU and RAM; most machines
  cannot run them well. Never make a local model the default or a
  requirement; the tool must work fully without one. Any provider key is
  supplied by the owner at runtime only and is never stored or logged.
- **JEV gate is advisory.** Classifier confidence is a rules-derived
  heuristic (documented in `src/classifier.rs`), never a calibrated
  probability or an AI score. The local gate in `src/jev_gate.rs` may
  auto-no-go only at confidence >= 0.70 (`JEV_THRESHOLD` env override);
  everything weaker is `review`. The gate never changes registry
  behaviour, and a low-confidence verdict changes nothing. Hosted JEV
  uses `TYPESAFE_API_KEY` from the environment at runtime only — no
  key baked in, logged, or printed; no key means the hosted path
  falls back to `review`.
- **Container-first.** The Dockerfile is the default way to build and run
  this tool (Docker or Podman, same file). Keep it working and non-root
  where the stack allows; bake in no secrets, keys, models, or live data.

## Build / run / test

Build:
```sh
docker build -t bidscout .   # or: podman build -t bidscout .
# native alternative:
cargo build --release --locked
```

Run:
```sh
docker run --rm bidscout --help   # or: podman run --rm bidscout --help
cargo run -- --help               # native
```

Test:
```sh
cargo test --locked
```

Read the manifests (`go.mod` / `Cargo.toml` / `package.json`) and README
before changing commands or dependencies; keep this file in sync with them.

## Collaboration protocol

This repo is one tool in a suite worked on by multiple agents, models, and
people. Coordinate through the agency ops repo's `agents/README.md`
collaboration protocol: self-register before starting, work in your own
section, claim shared files before editing them, and log hand-offs so the
next agent can pick up cold. Keep changes small, verify before claiming
anything is done, and state plainly what is verified vs. unverified.

## License and contact

Proprietary — see `LICENSE`. All rights reserved by Copper Consulting
Agency; no use, copying, modification, or distribution without prior
written permission.

Contact: Copper Consulting Agency, Baton Rouge, LA.
