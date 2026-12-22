#!/usr/bin/env python3
"""Release decisions for .github/workflows (spec §5.7.5, ADR 0025).

release-plz owns the version and CHANGELOG.md (release-plz.toml). This script
only answers what the workflows need:

  plan     is this run of `release.yml` a release? Writes `release` and
           `version` to $GITHUB_OUTPUT.
  pending  fail if the version in Cargo.toml has no tag yet.
  latest   is this version the highest release? Writes `latest`.
  notes    print the CHANGELOG.md section of this version.

Tags are read from a git remote (`--remote`, default `origin`). Tests:
`python3 -m unittest discover -s scripts/tests`.
"""

import argparse
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

VERSION = re.compile(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)")
# The release PR's title. The squash merge appends " (#123)".
RELEASE_PREFIX = "chore: release v"


class ReleaseError(Exception):
    pass


def git(repo, *args):
    return subprocess.run(
        ["git", "-C", str(repo), *args], check=True, capture_output=True, text=True
    ).stdout.strip()


def cargo_version(repo):
    with open(Path(repo) / "Cargo.toml", "rb") as handle:
        version = tomllib.load(handle)["package"]["version"]
    if not VERSION.fullmatch(version):
        raise ReleaseError(f"Cargo.toml version '{version}' is not X.Y.Z")
    return version


def released_versions(repo, remote):
    """Versions that have a tag `vX.Y.Z` on the remote, as integer tuples."""
    refs = git(repo, "ls-remote", "--tags", "--refs", remote, "v*")
    found = set()
    for line in refs.splitlines():
        match = VERSION.fullmatch(line.split("refs/tags/v", 1)[-1])
        if match:
            found.add(tuple(int(part) for part in match.groups()))
    return found


def as_tuple(version):
    return tuple(int(part) for part in version.split("."))


def plan(version, released, subject, event):
    """Returns (release?, message). Raises when the commit claims to be a
    release that cannot happen, so that it does not pass unnoticed."""
    title = re.fullmatch(re.escape(RELEASE_PREFIX) + r"(\S+)(?: \(#\d+\))?", subject)
    if title and title.group(1) != version:
        raise ReleaseError(
            f"the commit is titled '{subject}', but Cargo.toml says {version}"
        )
    if as_tuple(version) in released:
        return False, f"v{version} is already tagged; nothing to release"
    if event == "workflow_dispatch":
        return True, f"releasing v{version} (started by hand)"
    if title:
        return True, f"releasing v{version} (release PR merged)"
    return False, (
        f"v{version} is not tagged, but this commit is not its release PR; "
        "to retry a failed release, run the workflow Release by hand"
    )


def is_highest(version, released):
    return as_tuple(version) >= max(released, default=(0, 0, 0))


def notes(changelog, version):
    """The body of the `## [X.Y.Z]` section."""
    section = []
    found = False
    for line in changelog.splitlines():
        if line.startswith(f"## [{version}]"):
            found = True
        elif found and line.startswith("## ["):
            break
        elif found:
            section.append(line)
    body = "\n".join(section).strip("\n")
    if not body.strip():
        raise ReleaseError(f"CHANGELOG.md has no section '## [{version}]'")
    return body + "\n"


def output(**values):
    lines = "".join(f"{key}={value}\n" for key, value in values.items())
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(lines)
    print(lines, end="")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("command", choices=["plan", "pending", "latest", "notes"])
    parser.add_argument("--repo", default=".")
    parser.add_argument("--remote", default="origin")
    args = parser.parse_args(argv)
    try:
        version = cargo_version(args.repo)
        if args.command == "notes":
            changelog = (Path(args.repo) / "CHANGELOG.md").read_text(encoding="utf-8")
            print(notes(changelog, version), end="")
            return 0
        released = released_versions(args.repo, args.remote)
        if args.command == "pending":
            if as_tuple(version) not in released:
                raise ReleaseError(
                    f"v{version} is in Cargo.toml but not tagged: finish that "
                    "release first (docs/maintainers/releasing.md)"
                )
        elif args.command == "latest":
            output(latest=str(is_highest(version, released)).lower())
        else:
            release, message = plan(
                version,
                released,
                git(args.repo, "log", "-1", "--format=%s"),
                os.environ.get("GITHUB_EVENT_NAME", "push"),
            )
            print(f"::notice title=release::{message}")
            output(release=str(release).lower(), version=version)
    except ReleaseError as error:
        print(f"::error title=release::{error}", file=sys.stderr)
        return 1
    except subprocess.CalledProcessError as error:
        print(f"::error title=release::git failed: {error.stderr}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
