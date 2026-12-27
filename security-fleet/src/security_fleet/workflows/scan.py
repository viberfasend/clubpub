import asyncio
import json
import logging

import mistralai.workflows as workflows

from security_fleet.activities.run_scan import (
    normalize_event,
    run_reporter_agent,
    run_surface_agent,
    run_triage_agent,
)
from security_fleet.surfaces import SURFACE_KEYS

logger = logging.getLogger("security-fleet")


@workflows.workflow.define(name="clubpub-security-scan")
class ClubpubSecurityScan:
    @workflows.workflow.entrypoint
    async def run(self, event: dict) -> str:
        scan = normalize_event(event if isinstance(event, dict) else json.loads(event))
        if scan["skip"]:
            return f"skipped: {scan['reason']}"
        repo, ref, pr_number = scan["repo"], scan["ref"], scan["pr_number"]
        if not repo:
            return "skipped: no repository in event"
        logger.info("scan_start repo=%s ref=%s pr=%s trigger=%s", repo, ref, pr_number, scan["trigger"])

        reports = await asyncio.gather(*[
            run_surface_agent(key, repo, ref, pr_number) for key in SURFACE_KEYS
        ])
        triage = await run_triage_agent(list(reports))
        summary = await run_reporter_agent(triage, repo, ref, pr_number)

        counts: dict[str, int] = {}
        for finding in triage.get("findings", []):
            counts[finding["severity"]] = counts.get(finding["severity"], 0) + 1
        return f"scan done repo={repo} ref={ref} findings={counts} reporter={summary[:500]}"
