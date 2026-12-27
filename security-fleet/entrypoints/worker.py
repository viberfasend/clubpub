import asyncio

import mistralai.workflows as workflows

from security_fleet.workflows.scan import ClubpubSecurityScan

if __name__ == "__main__":
    asyncio.run(workflows.run_worker([ClubpubSecurityScan]))
