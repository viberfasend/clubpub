from pydantic import BaseModel, Field

SEVERITIES = ("critical", "high", "medium", "low", "info")


class Finding(BaseModel):
    surface: str
    severity: str = Field(description="one of: critical, high, medium, low, info")
    title: str
    file: str = Field(description="repo-relative path of the vulnerable code")
    evidence: str = Field(description="code excerpt or reasoning that proves the issue")
    repro: str = Field(description="how an attacker triggers this")
    proposed_fix: str = Field(description="concrete fix direction; empty string if not actionable automatically")
    regression_test: str = Field(description="test that would fail before the fix and pass after; empty string if not actionable automatically")
    confidence: float = Field(ge=0.0, le=1.0)


class SurfaceReport(BaseModel):
    surface: str
    findings: list[Finding]
    notes: str = Field(default="", description="areas checked and found sound, or blockers encountered")


class TriageFinding(BaseModel):
    severity: str
    title: str
    file: str
    evidence: str
    repro: str
    proposed_fix: str
    regression_test: str
    confidence: float
    surfaces: list[str]
    action: str = Field(description="'draft-pr' when a fix with regression test exists, otherwise 'issue'")
    duplicate_of: str | None = None


class TriageResult(BaseModel):
    findings: list[TriageFinding]
    summary: str
