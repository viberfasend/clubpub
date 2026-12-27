import re
from dataclasses import dataclass, field

SEVERITY_ORDER = ("critical", "high", "medium", "low", "info")


@dataclass
class TriageItem:
    severity: str
    title: str
    file: str
    evidence: str
    repro: str
    proposed_fix: str
    regression_test: str
    confidence: float
    surfaces: list[str] = field(default_factory=list)
    action: str = "issue"
    duplicate_of: str | None = None


def normalize_key(title: str, file: str) -> str:
    text = re.sub(r"[^a-z0-9]+", " ", f"{title} {file}".lower())
    return " ".join(text.split())


def dedupe(items: list[TriageItem]) -> list[TriageItem]:
    best: dict[str, TriageItem] = {}
    for item in items:
        key = normalize_key(item.title, item.file)
        current = best.get(key)
        if current is None:
            item.duplicate_of = None
            best[key] = item
            continue
        current.surfaces = sorted(set(current.surfaces + item.surfaces))
        current.confidence = max(current.confidence, item.confidence)
        if SEVERITY_ORDER.index(item.severity) < SEVERITY_ORDER.index(current.severity):
            item.surfaces = current.surfaces
            item.confidence = max(item.confidence, current.confidence)
            item.duplicate_of = None
            best[key] = item
        else:
            item.duplicate_of = current.title
    return list(best.values())


def rank(items: list[TriageItem]) -> list[TriageItem]:
    return sorted(
        items,
        key=lambda i: (SEVERITY_ORDER.index(i.severity), -i.confidence, i.file, i.title),
    )


def assign_action(item: TriageItem) -> str:
    fixable = bool(item.proposed_fix.strip() and item.regression_test.strip())
    if fixable and item.severity in ("critical", "high", "medium"):
        return "draft-pr"
    return "issue"


def triage(items: list[TriageItem]) -> list[TriageItem]:
    deduped = dedupe(items)
    for item in deduped:
        item.action = assign_action(item)
    return rank(deduped)
