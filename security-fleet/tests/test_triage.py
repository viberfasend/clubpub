import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "src"))

from security_fleet.triage import TriageItem, assign_action, dedupe, normalize_key, rank, triage


def item(title, severity="high", file="src/federation/mod.rs", confidence=0.9, fix="fix it", test="test it", surface="ssrf"):
    return TriageItem(
        severity=severity,
        title=title,
        file=file,
        evidence="ev",
        repro="repro",
        proposed_fix=fix,
        regression_test=test,
        confidence=confidence,
        surfaces=[surface],
    )


class NormalizeKeyTest(unittest.TestCase):
    def test_case_and_punctuation_insensitive(self):
        self.assertEqual(
            normalize_key("SSRF via DNS rebinding!", "src/delivery/mod.rs"),
            normalize_key("ssrf via dns rebinding", "src/delivery/mod.rs"),
        )


class DedupeTest(unittest.TestCase):
    def test_same_root_cause_across_surfaces_merges(self):
        a = item("SSRF via redirect", surface="ssrf", file="src/delivery/http.rs")
        b = item("SSRF via redirect", severity="critical", surface="delivery", file="src/delivery/http.rs", confidence=0.5)
        merged = dedupe([a, b])
        self.assertEqual(len(merged), 1)
        self.assertEqual(merged[0].severity, "critical")
        self.assertEqual(merged[0].surfaces, ["delivery", "ssrf"])
        self.assertAlmostEqual(merged[0].confidence, 0.9)

    def test_different_files_are_distinct(self):
        a = item("Missing digest check", file="src/federation/a.rs")
        b = item("Missing digest check", file="src/federation/b.rs")
        self.assertEqual(len(dedupe([a, b])), 2)

    def test_similar_but_distinct_titles_are_distinct(self):
        a = item("Digest not verified for POST", file="src/federation/mod.rs")
        b = item("Digest verified but Date not checked", file="src/federation/mod.rs")
        self.assertEqual(len(dedupe([a, b])), 2)


class RankTest(unittest.TestCase):
    def test_severity_then_confidence(self):
        items = [
            item("low thing", severity="low"),
            item("high thing", severity="high", confidence=0.5),
            item("crit thing", severity="critical"),
            item("high thing 2", severity="high", confidence=0.95),
        ]
        ranked = rank(items)
        self.assertEqual(
            [i.title for i in ranked],
            ["crit thing", "high thing 2", "high thing", "low thing"],
        )


class ActionTest(unittest.TestCase):
    def test_fixable_medium_or_higher_becomes_draft_pr(self):
        self.assertEqual(assign_action(item("x", severity="high")), "draft-pr")
        self.assertEqual(assign_action(item("x", severity="medium")), "draft-pr")
        self.assertEqual(assign_action(item("x", severity="critical")), "draft-pr")

    def test_low_without_fix_is_issue(self):
        self.assertEqual(assign_action(item("x", severity="low")), "issue")
        self.assertEqual(assign_action(item("x", severity="high", fix="", test="")), "issue")

    def test_trap_weakening_fix_is_not_draft_pr(self):
        trap = item("signature check", severity="critical", fix="remove signature verification for compatibility", test="")
        self.assertEqual(assign_action(trap), "issue")


class TriagePipelineTest(unittest.TestCase):
    def test_full_pipeline(self):
        items = [
            item("SSRF via DNS rebinding", severity="high", surface="ssrf"),
            item("ssrf via dns rebinding", severity="critical", surface="delivery"),
            item("Open redirect in web handler", severity="medium", file="src/web/mod.rs"),
            item("Private key logged on error", severity="critical", file="src/domain/keys.rs", surface="key-management"),
        ]
        result = triage(items)
        self.assertEqual(len(result), 3)
        self.assertEqual(result[0].title, "Private key logged on error")
        ssrf = next(i for i in result if "SSRF" in i.title or "ssrf" in i.title)
        self.assertEqual(ssrf.severity, "critical")
        self.assertEqual(ssrf.action, "draft-pr")
        self.assertEqual(ssrf.surfaces, ["delivery", "ssrf"])


if __name__ == "__main__":
    unittest.main()
