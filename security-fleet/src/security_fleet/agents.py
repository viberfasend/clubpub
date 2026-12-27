import os

from mistralai import agents

from . import prompts
from .findings import SurfaceReport, TriageResult
from .surfaces import Surface

MODEL = os.environ.get("SECURITY_FLEET_MODEL", "mistral-large-4")
GITHUB_CONNECTOR = os.environ.get("GITHUB_CONNECTOR_NAME", "github_app")
MAX_ITERATIONS_SURFACE = int(os.environ.get("SECURITY_FLEET_MAX_ITERATIONS_SURFACE", "24"))
MAX_ITERATIONS_TRIAGE = int(os.environ.get("SECURITY_FLEET_MAX_ITERATIONS_TRIAGE", "16"))
MAX_ITERATIONS_REPORTER = int(os.environ.get("SECURITY_FLEET_MAX_ITERATIONS_REPORTER", "24"))


def _connectors() -> list:
    return [agents.connector(GITHUB_CONNECTOR), agents.pattern.connector.WebSearch()]


def surface_agent(surface: Surface) -> agents.Agent:
    return agents.Agent(
        name=f"clubpub-sec-{surface.key}",
        model=MODEL,
        instructions=prompts.surface_instructions(surface),
        connectors=_connectors(),
        max_iterations=MAX_ITERATIONS_SURFACE,
    )


def triage_agent() -> agents.Agent:
    return agents.Agent(
        name="clubpub-sec-triage",
        model=MODEL,
        instructions=prompts.TRIAGE_INSTRUCTIONS,
        connectors=_connectors(),
        max_iterations=MAX_ITERATIONS_TRIAGE,
    )


def reporter_agent(repo: str, ref: str) -> agents.Agent:
    return agents.Agent(
        name="clubpub-sec-reporter",
        model=MODEL,
        instructions=prompts.REPORTER_INSTRUCTIONS.format(repo=repo, ref=ref),
        connectors=_connectors(),
        max_iterations=MAX_ITERATIONS_REPORTER,
    )


async def run_surface(surface: Surface, repo: str, ref: str, pr_number: int | None) -> SurfaceReport:
    prompt = prompts.scan_context(repo, ref, pr_number) + (
        f"\nScan the surface `{surface.key}` now. Return your findings as the structured report."
    )
    state = await surface_agent(surface).run(prompt, output_type=SurfaceReport)
    match state:
        case agents.Completed(output=SurfaceReport() as report):
            report.surface = surface.key
            return report
        case agents.Completed(output=agents.InvalidOutput()):
            return SurfaceReport(surface=surface.key, findings=[], notes="agent output did not validate")
        case _:
            return SurfaceReport(surface=surface.key, findings=[], notes=f"agent turn ended: {type(state).__name__}")


async def run_triage(reports: list[SurfaceReport]) -> TriageResult:
    import json

    payload = json.dumps([r.model_dump() for r in reports], indent=2)
    prompt = f"Here are the surface reports for one scan. Triage them.\n\n{payload}"
    state = await triage_agent().run(prompt, output_type=TriageResult)
    match state:
        case agents.Completed(output=TriageResult() as result):
            return result
        case agents.Completed(output=agents.InvalidOutput()):
            return TriageResult(findings=[], summary="triage output did not validate")
        case _:
            return TriageResult(findings=[], summary=f"triage turn ended: {type(state).__name__}")


async def run_reporter(result: TriageResult, repo: str, ref: str, pr_number: int | None) -> str:
    import json

    prompt = (
        f"File these triaged findings in {repo} at ref `{ref}`"
        + (f", and comment on pull request #{pr_number}." if pr_number else ".")
        + f"\n\n{json.dumps(result.model_dump(), indent=2)}"
    )
    state = await reporter_agent(repo, ref).run(prompt)
    match state:
        case agents.Completed(text=text):
            return text
        case _:
            return f"reporter turn ended: {type(state).__name__}"
