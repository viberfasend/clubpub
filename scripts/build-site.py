#!/usr/bin/env python3
"""Builds the project page (GitHub Pages) from site/ into an output directory.

Usage:
  build-site.py --openapi openapi.json --redoc DIR --commit SHA --out DIR

--openapi  output of `cargo run --example openapi`
--redoc    unpacked npm package `redoc` (the folder with package.json)
--commit   commit the page is built from (shown on the page)
--out      output directory; must not exist yet

Copies the hand-written pages, adds the generated API overview and the
self-hosted reference renderer, and fails when the hand-written parts no
longer match the code:
- every documented operation needs a title in site/operations.json, and no
  title may be left over;
- every request body without a schema must be described in site/api/index.html
  (`data-body`), and nothing else;
- every route of src/web/routes.rs must be listed there (`data-route`);
- routes listed as not built (`data-unbuilt`) must not exist.

Standard library only. Tests: scripts/tests/test_build_site.py.
"""

import argparse
import copy
import html
import json
import re
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
METHODS = ("get", "post", "put", "patch", "delete")
IMAGES = ("ui-start.jpg", "ui-event.jpg")
# The renderer loads its "powered by" logo from this CDN. The page must not
# contact third parties, so an inline text image takes its place.
REDOC_LOGO = re.compile(r"https://cdn\.redoc\.ly/redoc/logo-mini(?:-full)?\.svg")
REDOC_CREDIT = (
    "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='46' height='14'%3E"
    "%3Ctext y='11' font-family='sans-serif' font-size='12' fill='%233f8fb5'%3ERedocly"
    "%3C/text%3E%3C/svg%3E"
)


class SiteError(Exception):
    """The site sources do not match the code or the renderer."""


def operations(doc):
    """{"GET /path": operation} of an OpenAPI document."""
    return {
        f"{method.upper()} {path}": item[method]
        for path, item in doc["paths"].items()
        for method in METHODS
        if method in item
    }


def titles(groups):
    """{"GET /path": title} of site/operations.json."""
    return {route: title for group in groups for route, title in group["operations"].items()}


def untyped_bodies(doc):
    """Operations that take a JSON body whose schema is empty."""
    found = set()
    for route, operation in operations(doc).items():
        for media in operation.get("requestBody", {}).get("content", {}).values():
            if not media.get("schema"):
                found.add(route)
    return found


def router_routes(source):
    """Routes of src/web/routes.rs, `:param` written as `{param}`."""
    pattern = re.compile(r'\.route\(\s*"([^"]+)",\s*(get|post|put|patch|delete)\(')
    return {
        f"{method.upper()} {re.sub(r':(\w+)', r'{\1}', path)}"
        for path, method in pattern.findall(source)
    }


def attribute_values(page, name):
    return set(re.findall(rf'{name}="([^"]+)"', page))


def expect_equal(what, documented, actual):
    missing = sorted(actual - documented)
    extra = sorted(documented - actual)
    if missing or extra:
        raise SiteError(f"{what}: missing {missing}, no longer valid {extra}")


def check(doc, groups, api_page, routes_source):
    """Raises SiteError when hand-written content does not match the code."""
    documented = set(operations(doc))
    expect_equal("titles in site/operations.json", set(titles(groups)), documented)
    expect_equal(
        "data-body in site/api/index.html",
        attribute_values(api_page, "data-body"),
        untyped_bodies(doc),
    )
    routed = router_routes(routes_source)
    expect_equal(
        "data-route in site/api/index.html", attribute_values(api_page, "data-route"), routed
    )
    built = attribute_values(api_page, "data-unbuilt") & (documented | routed)
    if built:
        raise SiteError(f"data-unbuilt in site/api/index.html: built by now {sorted(built)}")


def overview(doc, groups):
    """Static HTML list of all operations, readable without JavaScript. Each
    entry links to the operation in the rendered reference."""
    documented = operations(doc)
    out = []
    for group in groups:
        rows = []
        for route, title in group["operations"].items():
            method, path = route.split()
            target = f"api/#/{group['tag']}/{documented[route]['operationId']}"
            rows.append(
                f'<li><a href="{html.escape(target)}">{html.escape(title)}</a>'
                f'<code class="route"><b>{method}</b> {html.escape(path)}</code></li>'
            )
        out.append(
            f'<section class="ops">\n<h3>{html.escape(group["name"])}</h3>\n'
            f"<p>{html.escape(group['access'])}</p>\n<ul>\n" + "\n".join(rows) + "\n</ul>\n</section>"
        )
    return "\n".join(out)


def display_document(doc, groups):
    """Copy of the document for the renderer: same paths and schemas, with a
    short title per operation. The generated text moves to the description."""
    doc = copy.deepcopy(doc)
    names = titles(groups)
    untyped = untyped_bodies(doc)
    tags = {route: group["tag"] for group in groups for route in group["operations"]}
    for route, operation in operations(doc).items():
        text = [operation.get("summary", ""), operation.get("description", "")]
        if route in untyped:
            text.insert(
                0, "**Request body:** JSON. The fields are listed under [Request bodies](#bodies)."
            )
        operation["description"] = "\n\n".join(t for t in text if t)
        operation["summary"] = names[route]
        operation["tags"] = [tags[route]]
    doc["tags"] = [
        {"name": g["tag"], "x-displayName": g["name"], "description": g["access"]} for g in groups
    ]
    doc["info"]["title"] = "ClubPub JSON API"
    doc["info"]["description"] = (
        "Generated from the code. Section numbers (§) refer to the "
        "[specification](https://github.com/viberfasend/clubpub/blob/main/docs/spec.md)."
    )
    return doc


def fill(template, values):
    """Replaces every {{NAME}}; an unknown name is an error."""

    def value(match):
        if match[1] not in values:
            raise SiteError(f"unknown placeholder {match[0]}")
        return values[match[1]]

    return re.sub(r"\{\{(\w+)\}\}", value, template)


def renderer(source):
    """The Redoc bundle with a text credit instead of its remote logo."""
    patched, count = REDOC_LOGO.subn(lambda _: REDOC_CREDIT, source)
    if count == 0:
        raise SiteError("Redoc bundle: logo URL not found; check a new version for remote requests")
    return patched


def build(openapi, redoc, commit, out):
    site = ROOT / "site"
    raw = openapi.read_text(encoding="utf-8")
    doc = json.loads(raw)
    groups = json.loads((site / "operations.json").read_text(encoding="utf-8"))["groups"]
    api_page = (site / "api/index.html").read_text(encoding="utf-8")
    routes_source = (ROOT / "src/web/routes.rs").read_text(encoding="utf-8")
    check(doc, groups, api_page, routes_source)

    package = json.loads((redoc / "package.json").read_text(encoding="utf-8"))
    values = {
        "VERSION": html.escape(doc["info"]["version"]),
        "COMMIT": html.escape(commit),
        "COMMIT_SHORT": html.escape(commit[:7]),
        "OPERATION_COUNT": str(len(operations(doc))),
        "OVERVIEW": overview(doc, groups),
        "REDOC_VERSION": html.escape(package["version"]),
    }
    (out / "api").mkdir(parents=True)
    (out / "images").mkdir()
    for page in ("index.html", "api/index.html"):
        text = fill((site / page).read_text(encoding="utf-8"), values)
        (out / page).write_text(text, encoding="utf-8")
    for name in ("style.css", "icon.svg", "social-card.png", "api/reference.js"):
        shutil.copyfile(site / name, out / name)
    for name in IMAGES:
        shutil.copyfile(ROOT / "docs/images" / name, out / "images" / name)

    (out / "api/openapi.json").write_text(raw, encoding="utf-8")
    (out / "api/reference.json").write_text(
        json.dumps(display_document(doc, groups), ensure_ascii=False), encoding="utf-8"
    )
    bundle = (redoc / "bundles/redoc.standalone.js").read_text(encoding="utf-8")
    (out / "api/redoc.standalone.js").write_text(renderer(bundle), encoding="utf-8")
    shutil.copyfile(redoc / "LICENSE", out / "api/redoc.LICENSE.txt")


def main():
    parser = argparse.ArgumentParser(description="Build the project page.")
    parser.add_argument("--openapi", type=Path, required=True)
    parser.add_argument("--redoc", type=Path, required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if args.out.exists():
        sys.exit(f"{args.out} exists already")
    try:
        build(args.openapi, args.redoc, args.commit, args.out)
    except SiteError as err:
        sys.exit(f"error: {err}")


if __name__ == "__main__":
    main()
