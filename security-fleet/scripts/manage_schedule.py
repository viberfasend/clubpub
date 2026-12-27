"""Create or delete the weekly full-scan schedule for clubpub-security-scan.

Usage:
    python scripts/manage_schedule.py create   # weekly, Sundays 03:00 UTC
    python scripts/manage_schedule.py delete <schedule_id>
"""

import asyncio
import os
import sys

from mistralai import Mistral, models

WORKFLOW_NAME = "clubpub-security-scan"
DEPLOYMENT_NAME = os.environ.get("SECURITY_FLEET_DEPLOYMENT", "production")
SCAN_INPUT = {
    "repo": "viberfasend/clubpub",
    "ref": "main",
    "pr_number": None,
    "trigger": "schedule",
}


async def create() -> None:
    client = Mistral()
    response = await client.workflows.schedules.schedule_workflow_async(
        workflow_identifier=WORKFLOW_NAME,
        deployment_name=DEPLOYMENT_NAME,
        schedule_id="clubpub-security-scan-weekly",
        schedule=models.ScheduleDefinition(
            input=SCAN_INPUT,
            cron_expressions=["0 3 * * 0"],
            policy=models.SchedulePolicy(overlap=1, pause_on_failure=True),
        ),
    )
    print(response.schedule_id)


async def delete(schedule_id: str) -> None:
    client = Mistral()
    client.workflows.schedules.unschedule_workflow(schedule_id=schedule_id)
    print(f"deleted {schedule_id}")


def main() -> None:
    command = sys.argv[1]
    if command == "create":
        asyncio.run(create())
    elif command == "delete":
        asyncio.run(delete(sys.argv[2]))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
