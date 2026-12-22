"""Tests for scripts/release.py (`python3 -m unittest discover -s scripts/tests`)."""

import contextlib
import importlib.util
import io
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "release.py"
spec = importlib.util.spec_from_file_location("release", SCRIPT)
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)

CHANGELOG = """# Changelog

## [Unreleased]

## [0.5.0](https://example.org/compare/v0.4.0...v0.5.0) - 2026-12-23

### Added

- A thing

## [0.4.0] - 2026-12-22

- An older thing
"""


class Repo:
    """A throwaway git repository that is also its own tag remote."""

    def __init__(self, path, version="0.5.0"):
        self.path = Path(path)
        self.git("init", "-q", "-b", "main")
        (self.path / "Cargo.toml").write_text(
            f'[package]\nname = "clubpub"\nversion = "{version}"\n', encoding="utf-8"
        )
        (self.path / "CHANGELOG.md").write_text(CHANGELOG, encoding="utf-8")
        self.git("add", ".")
        self.commit("feat: start")

    def git(self, *args):
        config = ["-c", "user.name=t", "-c", "user.email=t@example.org"]
        config += ["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]
        subprocess.run(
            ["git", "-C", str(self.path), *config, *args], check=True, capture_output=True
        )

    def commit(self, *messages):
        args = [part for message in messages for part in ("-m", message)]
        self.git("commit", "-q", "--allow-empty", *args)

    def run(self, command, event="push"):
        out, err = io.StringIO(), io.StringIO()
        outputs = self.path / "outputs"
        outputs.write_text("", encoding="utf-8")
        env = {"GITHUB_EVENT_NAME": event, "GITHUB_OUTPUT": str(outputs)}
        with mock.patch.dict(os.environ, env):
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = release.main([command, "--repo", str(self.path), "--remote", "."])
        values = dict(
            line.split("=", 1) for line in outputs.read_text("utf-8").splitlines()
        )
        return code, values, out.getvalue(), err.getvalue()


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Repo(directory.name)
        self.repo.git("tag", "v0.4.0")

    def assert_plan(self, expected, event="push"):
        code, values, _, err = self.repo.run("plan", event)
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(values, {"release": expected, "version": "0.5.0"})

    def test_merged_release_pr_releases(self):
        self.repo.commit("chore: release v0.5.0 (#104)", "Body\n\nmore lines")
        self.assert_plan("true")

    def test_title_without_pr_number_releases(self):
        self.repo.commit("chore: release v0.5.0")
        self.assert_plan("true")

    def test_other_commits_do_not_release(self):
        for subject in ["feat: a", "fix(api): b", "feat!: c", "docs: chore: release v0.5.0"]:
            with self.subTest(subject):
                self.repo.commit(subject, "BREAKING CHANGE: something")
                self.assert_plan("false")

    def test_release_title_in_the_body_only_does_not_release(self):
        self.repo.commit("docs: d", "chore: release v0.5.0")
        self.assert_plan("false")

    def test_dispatch_retries_an_untagged_version(self):
        self.repo.commit("fix: the release")
        self.assert_plan("true", "workflow_dispatch")

    def test_tagged_version_is_never_released_again(self):
        self.repo.commit("chore: release v0.5.0 (#104)")
        self.repo.git("tag", "-a", "v0.5.0", "-m", "v0.5.0")
        for event in ["push", "workflow_dispatch"]:
            with self.subTest(event):
                self.assert_plan("false", event)

    def test_release_title_for_another_version_fails(self):
        self.repo.commit("chore: release v0.6.0 (#104)")
        code, values, _, err = self.repo.run("plan")
        self.assertEqual((code, values), (1, {}))
        self.assertIn("Cargo.toml says 0.5.0", err)

    def test_pending_fails_until_the_version_is_tagged(self):
        self.assertEqual(self.repo.run("pending")[0], 1)
        self.repo.git("tag", "v0.5.0")
        self.assertEqual(self.repo.run("pending")[0], 0)

    def test_latest_only_for_the_highest_version(self):
        self.assertEqual(self.repo.run("latest")[1], {"latest": "true"})
        self.repo.git("tag", "v0.10.0")
        self.assertEqual(self.repo.run("latest")[1], {"latest": "false"})

    def test_notes_are_the_section_of_the_version(self):
        code, _, out, _ = self.repo.run("notes")
        self.assertEqual((code, out), (0, "### Added\n\n- A thing\n"))

    def test_missing_or_empty_section_fails(self):
        for changelog in ["", "## [0.5.0] - 2026-12-23\n\n## [0.4.0]\n- x\n"]:
            with self.subTest(changelog):
                with self.assertRaises(release.ReleaseError):
                    release.notes(changelog, "0.5.0")

    def test_unreadable_remote_fails_instead_of_releasing(self):
        with contextlib.redirect_stderr(io.StringIO()):
            code = release.main(
                ["plan", "--repo", str(self.repo.path), "--remote", "nowhere"]
            )
        self.assertEqual(code, 1)


class CiGateTest(unittest.TestCase):
    """`CI passed` is the only required check, so it must need every job."""

    def test_gate_needs_every_other_job(self):
        ci = (SCRIPT.parents[1] / ".github/workflows/ci.yml").read_text("utf-8")
        jobs = ci.split("\njobs:\n", 1)[1]
        ids = [
            line[2:-1]
            for line in jobs.splitlines()
            if line.startswith("  ") and not line.startswith("   ") and line.endswith(":")
        ]
        needs = jobs.split("  ci-passed:\n", 1)[1].split("needs: [", 1)[1].split("]", 1)[0]
        self.assertEqual(
            sorted(needs.replace(" ", "").split(",")),
            sorted(job for job in ids if job != "ci-passed"),
        )


if __name__ == "__main__":
    unittest.main()
