# ClubPub security fleet

A Mistral Studio system that continuously siccs specialized **Mistral Large 4 (high effort)** agents on the ClubPub backend to find and file attack vectors, so every pull request and every weekly scan gets an adversarial security review.

## What a run does

1. A run starts from the **weekly schedule** (full scan of `main`, Sundays 03:00 UTC) or the **GitHub `pull_request` trigger** (`triggers/github.json` filter) on every PR to `viberfasend/clubpub`.
2. The `clubpub-security-scan` workflow normalizes the input (repo, ref, PR number), then runs **9 surface agents in parallel**, one per attack surface from `SECURITY.md`: HTTP signatures, SSRF, HTML sanitizing, feed import, sessions/CSRF/passwords, key management, the JSON API, outbound delivery, web handlers.
3. A **triage agent** dedupes cross-surface findings, ranks them by severity and confidence, and assigns an action per finding (`draft-pr` when a fix + regression test exist, otherwise `issue`).
4. A **reporter agent** files results via the authenticated `github_app` connector: draft PRs with fix + regression test (never merged automatically), GitHub issues, and one summary comment on the triggering PR. Genuinely sensitive findings are routed to private security advisories instead of public issues.

## Layout

- `src/security_fleet/surfaces.py` — the 9 attack surfaces and their code paths.
- `src/security_fleet/agents.py` — agent definitions (model, instructions, connectors, iteration caps).
- `src/security_fleet/prompts.py` — system prompts, including the read-only and never-merge rules.
- `src/security_fleet/triage.py` — pure dedupe/rank/action logic (unit-tested in `tests/`).
- `src/security_fleet/workflows/scan.py` — the `clubpub-security-scan` workflow.
- `src/security_fleet/activities/run_scan.py` — activities wrapping each agent run + event normalization.
- `triggers/github.json` — trigger filter expression for the Studio webhook.
- `scripts/manage_schedule.py` — create/delete the weekly schedule via the Workflows API.

## Safety rails

- Surface and triage agents are instructed read-only; only the reporter agent may write to GitHub, and only draft PRs, issues and comments. Nothing merges or pushes to `main`.
- Per-agent budget caps via `max_iterations` (`SECURITY_FLEET_MAX_ITERATIONS_*`) plus activity timeouts bound each run's cost.
- Cost: each run is 11 high-effort Large 4 agent runs; the schedule is weekly and PR runs are skipped for non-PR actions.

## Deploy

1. Push this directory to GitHub (it is a subdirectory of the repo; deploy with `build_directory=security-fleet`).
2. Deploy the managed workflow (`mistral workflows` / Studio deploy) with the `github_app` connector available to the deployment identity.
3. Create the GitHub webhook (provider `github`, secret stored as a workspace secret) and the trigger with the filter in `triggers/github.json`; point a repository webhook on `viberfasend/clubpub` (events: `pull_request`) at the webhook URL.
4. Create the weekly schedule: `python scripts/manage_schedule.py create`.
5. Run once manually on a test branch/PR and verify findings land as drafts/issues before enabling the trigger.

## Test

```
python tests/test_triage.py
```
