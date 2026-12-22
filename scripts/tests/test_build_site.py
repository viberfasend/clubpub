"""Tests for scripts/build-site.py (`python3 -m unittest discover -s scripts/tests`)."""

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "build-site.py"
spec = importlib.util.spec_from_file_location("build_site", SCRIPT)
site = importlib.util.module_from_spec(spec)
spec.loader.exec_module(site)

DOC = {
    "info": {"title": "ClubPub", "version": "1.2.3"},
    "paths": {
        "/api/v1/things": {
            "get": {"operationId": "list", "summary": "Long text", "description": "Spec: §1"},
            "post": {
                "operationId": "create",
                "requestBody": {"content": {"application/json": {"schema": {}}}},
            },
        }
    },
}
GROUPS = [
    {
        "tag": "public",
        "name": "Public",
        "access": "Open",
        "operations": {"GET /api/v1/things": "List", "POST /api/v1/things": "Create <one>"},
    }
]
ROUTES = '.route("/healthz", get(healthz))\n.route(\n "/v/:slug/inbox",\n post(x),\n)'
PAGE = (
    '<tr data-route="GET /healthz"><tr data-route="POST /v/{slug}/inbox">'
    '<tr data-body="POST /api/v1/things"><li data-unbuilt="GET /api/v1/later">'
)


class Check(unittest.TestCase):
    def test_matching_content_passes(self):
        site.check(DOC, GROUPS, PAGE, ROUTES)

    def test_drift_fails(self):
        cases = {
            "title missing": (DOC, [], PAGE, ROUTES),
            "body undocumented": (DOC, GROUPS, PAGE.replace("data-body", "x"), ROUTES),
            "route undocumented": (DOC, GROUPS, PAGE, ROUTES + '.route("/new", get(x))'),
            "route gone": (DOC, GROUPS, PAGE, ""),
            "unbuilt route built": (DOC, GROUPS, PAGE.replace("later", "things"), ROUTES),
        }
        for name, args in cases.items():
            with self.subTest(name), self.assertRaises(site.SiteError):
                site.check(*args)


class Output(unittest.TestCase):
    def test_overview_links_to_the_reference_and_escapes(self):
        self.assertIn(
            '<a href="api/#/public/create">Create &lt;one&gt;</a>', site.overview(DOC, GROUPS)
        )

    def test_display_document_keeps_the_generated_text(self):
        item = site.display_document(DOC, GROUPS)["paths"]["/api/v1/things"]
        shown = item["get"]
        self.assertIn("(#bodies)", item["post"]["description"])
        self.assertEqual(shown["summary"], "List")
        self.assertEqual(shown["description"], "Long text\n\nSpec: §1")
        self.assertEqual(DOC["paths"]["/api/v1/things"]["get"]["summary"], "Long text")

    def test_unknown_placeholder_fails(self):
        self.assertEqual(site.fill("v{{A}}", {"A": "1"}), "v1")
        with self.assertRaises(site.SiteError):
            site.fill("{{B}}", {"A": "1"})

    def test_renderer_drops_the_remote_logo(self):
        patched = site.renderer("`https://cdn.redoc.ly/redoc/logo-mini.svg`")
        self.assertEqual(patched, f"`{site.REDOC_CREDIT}`")
        with self.assertRaises(site.SiteError):
            site.renderer("no logo")


if __name__ == "__main__":
    unittest.main()
