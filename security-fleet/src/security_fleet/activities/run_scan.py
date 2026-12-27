import json
from datetime import timedelta

import mistralai.workflows as workflows

from security_fleet import agents as fleet_agents
from security_fleet.surfaces import SURFACES, Surface


@workflows.activity(start_to_close_timeout=timedelta(minutes=30), retry_policy_max_attempts=2)
async def run_surface_agent(surface_key: str, repo: str, ref: str, pr_number: int | None) -> dict:
    surface = next(s for s in SURFACES if s.key == surface_key)
    report = await fleet_agents.run_surface(surface, repo, ref, pr_number)
    return report.model_dump()


@workflows.activity(start_to_close_timeout=timedelta(minutes=15), retry_policy_max_attempts=2)
async def run_triage_agent(reports: list[dict]) -> dict:
    from security_fleet.findings import SurfaceReport, TriageResult

    parsed = [SurfaceReport.model_validate(r) for r in reports]
    result = await fleet_agents.run_triage(parsed)
    return result.model_dump()


@workflows.activity(start_to_close_timeout=timedelta(minutes=30), retry_policy_max_attempts=2)
async def run_reporter_agent(triage: dict, repo: str, ref: str, pr_number: int | None) -> str:
    from security_fleet.findings import TriageResult

    result = TriageResult.model_validate(triage)
    return await fleet_agents.run_reporter(result, repo, ref, pr_number)


def normalize_event(event: dict) -> dict:
    body = event.get("body") or {}
    if event.get("headers", {}).get("x-github-event") == "pull_request" or "pull_request" in body:
        pr = body.get("pull_request") or {}
        repo_full = (body.get("repository") or {}).get("full_name", "")
        action = body.get("action", "")
        if action not in ("opened", "synchronize", "reopened"):
            return {"skip": True, "reason": f"action={action}"}
        return {
            "skip": False,
            "repo": repo_full,
            "ref": (pr.get("head") or {}).get("sha", "main"),
            "pr_number": pr.get("number"),
            "trigger": "pull_request",
        }
    if "repo" in event:
        return {
            "skip": False,
            "repo": event["repo"],
            "ref": event.get("ref", "main"),
            "pr_number": event.get("pr_number"),
            "trigger": event.get("trigger", "manual"),
        }
    return {"skip": True, "reason": "unrecognized input"}
