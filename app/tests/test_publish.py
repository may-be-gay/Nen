"""Exercise the publish job with a local GitHub stand-in. Never invoke gh."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "packaging"))
import publish  # noqa: E402

SHA = "a" * 40
NEW = b"MZ" + b"2" * 2048
OLD = b"MZ" + b"1" * 2048


def asset(data, state="uploaded"):
    return {"name": "Nen-Setup.exe", "id": len(data) + 1, "size": len(data), "state": state,
            "digest": "sha256:" + hashlib.sha256(data).hexdigest()}


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        version = "0.0.0-gaaaaaaa"
        self.file = self.folder / f"Nen-Setup-{version}.exe"
        self.file.write_bytes(NEW)
        self.meta = {"runtime": "rust", "installer": self.file.name,
                     "commit": SHA, "run": 38, "version": version}
        self.manifest = self.folder / "development.json"
        self.manifest.write_text(json.dumps(self.meta))
        self.enterContext(patch.dict(os.environ, {
            "GITHUB_ACTIONS": "true", "GITHUB_REF": "refs/heads/main",
            "GITHUB_REPOSITORY": publish.REPO, "GH_REPO": publish.REPO,
            "GITHUB_WORKFLOW_REF": f"{publish.REPO}/.github/workflows/development.yml@refs/heads/main",
            "GITHUB_SHA": SHA, "GITHUB_RUN_NUMBER": "38", "GITHUB_RUN_ATTEMPT": "1",
            "GITHUB_EVENT_NAME": "push", "INSTALLER_SHA256": hashlib.sha256(NEW).hexdigest(),
        }))
        self.enterContext(patch.object(publish, "gh", self.github))
        self.enterContext(patch.object(publish.time, "sleep"))
        self.release = {"id": 100, "tag_name": "latest", "draft": False,
                        "prerelease": False, "immutable": False}
        self.live = asset(OLD)
        self.backup, self.head, self.mode = OLD, SHA, "success"
        self.uploads = []

    def github(self, *args):
        if args == ("api", f"repos/{publish.REPO}/releases/tags/latest"):
            other = {"name": "extra.zip", "id": 2}
            return json.dumps({**self.release, "assets": [other] + ([self.live] if self.live else [])})
        if args == ("api", f"repos/{publish.REPO}/commits/main", "--jq", ".sha"):
            return self.head
        if args[:5] == ("release", "download", "latest", "--pattern", "Nen-Setup.exe"):
            self.assertEqual(args[5], "--dir")
            (Path(args[6]) / publish.NAME).write_bytes(self.backup)
            if self.mode == "race":
                self.live["id"] += 1
            return
        self.assertEqual(args[:3], ("release", "upload", "latest"))
        path = Path(args[3])
        self.assertEqual(path.name, "Nen-Setup.exe")
        self.assertEqual(args[4:], ("--clobber",) if self.live else ())
        data = path.read_bytes()
        self.uploads.append(data)
        if len(self.uploads) == 1 and self.mode != "success":
            self.live = {"missing": None, "partial": asset(b"", "starter"), "preserved": asset(OLD),
                         "concurrent": asset(b"third party"), "lost response": asset(NEW)}[self.mode]
            raise subprocess.CalledProcessError(1, "gh")
        self.live = asset(data)

    def test_replaces_only_the_existing_installer(self):
        publish.replace(self.folder)
        self.assertEqual(self.live, asset(NEW))
        publish.replace(self.folder)
        self.assertEqual(self.uploads, [NEW])

    def test_manual_release_with_interrupted_response(self):
        os.environ["GITHUB_EVENT_NAME"] = "workflow_dispatch"
        self.mode = "lost response"
        publish.replace(self.folder)
        self.assertEqual(self.uploads, [NEW])

    def test_forbids_forks_other_branches_reruns_and_stale_builds(self):
        for key, value in {"GH_REPO": "fork/Nen", "GITHUB_REPOSITORY": "fork/Nen",
                           "GITHUB_RUN_ATTEMPT": "2", "GITHUB_WORKFLOW_REF": "checks.yml",
                           "GITHUB_REF": "refs/heads/other", "GITHUB_EVENT_NAME": "pull_request",
                           "GITHUB_SHA": "f" * 40, "GITHUB_RUN_NUMBER": "37"}.items():
            with self.subTest(key=key), patch.dict(os.environ, {key: value}), self.assertRaises(ValueError):
                publish.replace(self.folder)
        self.head = "b" * 40
        with self.assertRaises(ValueError):
            publish.replace(self.folder)
        self.assertFalse(self.uploads)

    def test_requires_existing_public_editable_release_and_backup(self):
        for field, value in (("draft", True), ("prerelease", True), ("immutable", True),
                             ("tag_name", "other")):
            with patch.dict(self.release, {field: value}), self.assertRaises(ValueError):
                publish.replace(self.folder)
        for self.live in (None, asset(b"", "starter"), {**asset(OLD), "digest": None}):
            with self.assertRaises(ValueError):
                publish.replace(self.folder)
        self.live = asset(OLD)
        self.backup = b"damaged"
        with self.assertRaises(ValueError):
            publish.replace(self.folder)
        self.assertFalse(self.uploads)

    def test_rejects_changed_build_or_concurrent_edit(self):
        for key, value in (("installer", "../test.exe"), ("version", "1.0.0"), ("runtime", "other")):
            self.manifest.write_text(json.dumps({**self.meta, key: value}))
            with self.assertRaises(ValueError):
                publish.replace(self.folder)
        self.manifest.write_text(json.dumps(self.meta))
        self.file.write_bytes(OLD)
        with self.assertRaises(ValueError):
            publish.replace(self.folder)
        self.file.write_bytes(NEW)
        self.mode = "race"
        with self.assertRaises(ValueError):
            publish.replace(self.folder)
        self.assertFalse(self.uploads)

    def test_restores_missing_and_incomplete_uploads(self):
        for self.mode in ("missing", "partial"):
            self.uploads.clear()
            with self.subTest(mode=self.mode), self.assertRaisesRegex(RuntimeError, "previous"):
                publish.replace(self.folder)
            self.assertEqual(self.uploads, [NEW, OLD])
            self.assertEqual(self.live, asset(OLD))

    def test_leaves_an_existing_file_alone_after_failure(self):
        for self.mode, data in (("preserved", OLD), ("concurrent", b"third party")):
            self.uploads.clear()
            with self.subTest(mode=self.mode), self.assertRaises(RuntimeError):
                publish.replace(self.folder)
            self.assertEqual(self.uploads, [NEW])
            self.assertEqual(self.live, asset(data))


if __name__ == "__main__":
    unittest.main()
