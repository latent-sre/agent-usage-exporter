"""Private release guards. No provider credentials, signing identity or remote writes."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import prerelease as rc


class Candidate(unittest.TestCase):
    @patch.multiple(rc, VERSION="0.1.0-rc.1", TAG="v0.1.0-rc.1")
    def test_only_matching_successful_private_tag_build(self):
        rev = "a" * 40
        run = dict(event="push", head_branch=rc.TAG, path=rc.WORKFLOW, head_sha=rev,
                   head_repository={"full_name": rc.REPO}, status="completed", conclusion="success")
        fixture = {"": {"full_name": rc.REPO, "visibility": "private"}, "/commits/main": {"sha": rev},
                   f"/commits/tags/{rc.TAG}": {"sha": rev}}
        with patch.object(rc, "repo", side_effect=lambda path="": fixture[path]):
            rc.check_source(rev, run)
            for change in [dict(event="pull_request"), dict(head_branch="main"), dict(head_sha="b" * 40),
                           dict(conclusion="failure"), dict(path="unrelated.yml")]:
                with self.subTest(change=change), self.assertRaises(ValueError):
                    rc.check_source(rev, run | change)
            fixture["/commits/main"]["sha"] = "b" * 40
            with self.assertRaises(ValueError):
                rc.check_source(rev, run)
            fixture[""]["visibility"] = "public"
            with self.assertRaisesRegex(ValueError, "private"):
                rc.check_source(rev, run)

    def test_reject_non_candidate_versions_before_remote_access(self):
        for version in ("0.1.0", "0.1.0-dev", "0.2.0-rc.1"):
            with self.subTest(version=version), patch.object(rc, "VERSION", version), \
                    patch.object(rc, "repo") as repo:
                with self.assertRaisesRegex(ValueError, "candidate"):
                    rc.check_source("a" * 40, {})
                repo.assert_not_called()

    def test_reject_public_package_before_any_write(self):
        user, package = rc.REPO.split("/")
        responses = [json.dumps({"login": user}),
                     json.dumps([[{"name": package, "visibility": "public"}]])]
        with patch.object(rc, "api", side_effect=responses), patch.object(rc.subprocess, "run") as run:
            with self.assertRaisesRegex(ValueError, "non-private"):
                rc.publish(Path("unused"), "unused")
            run.assert_not_called()

    def test_release_requires_every_remote_digest(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "asset").write_bytes(b"verified")
            entry = {"name": "asset", "digest": "sha256:" + rc.sha(b"verified")}
            view = dict(tagName=rc.TAG, isDraft=True, isPrerelease=True, assets=[entry])
            with patch.object(rc, "output", side_effect=lambda *args: json.dumps(view)):
                rc.check_release(d, draft=True)
                entry["digest"] = "sha256:" + rc.sha(b"incorrect")
                with self.assertRaisesRegex(ValueError, "digest"):
                    rc.check_release(d, draft=True)
                view["assets"] = []
                with self.assertRaisesRegex(ValueError, "digest"):
                    rc.check_release(d, draft=True)

    def test_reject_mixed_or_modified_artifacts(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "REVISION").write_text("revision\n")
            subjects = ["ai-exporter-linux-amd64.tar.gz", "ai-exporter-linux-amd64.docker.tar",
                        "sbom.cdx.json"]
            for name in subjects:
                (d / name).write_bytes(b"synthetic")
            record = dict(revision="revision", target="x86_64-unknown-linux-musl",
                          lock_sha256=rc.sha((rc.ROOT / "Cargo.lock").read_bytes()),
                          subjects={name: rc.sha(b"synthetic") for name in subjects}, run="17", attempt="1",
                          workflow=f"{rc.REPO}/{rc.WORKFLOW}@refs/tags/{rc.TAG}")
            (d / "provenance.json").write_text(json.dumps(record))
            sums = "".join(f"{rc.sha(f.read_bytes())}  {f.name}\n" for f in d.iterdir())
            (d / "SHA256SUMS").write_text(sums)
            run = dict(id=17, run_attempt=1)
            rc.verify_files(d, "amd64", "revision", run)
            with self.assertRaisesRegex(ValueError, "attempt"):
                rc.verify_files(d, "amd64", "revision", dict(id=17, run_attempt=2))
            (d / subjects[0]).write_bytes(b"tampered")
            with self.assertRaisesRegex(ValueError, "checksum"):
                rc.verify_files(d, "amd64", "revision", run)

    def test_signature_requires_exact_manifest_and_trusted_key(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            for name in ("test", "other"):
                subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture",
                                "-f", d / name], check=True)
            signers = d / "signers"
            signers.write_text("release " + (d / "test.pub").read_text())
            data = d / "SHA256SUMS"
            (d / "demo").write_bytes(b"fixture")
            data.write_text(f"{rc.sha(b'fixture')}  demo\n")
            rc.sign(d, d / "test", signers)
            for key, content in [("other", data.read_bytes()), ("test", b"modified")]:
                signers.write_text("release " + (d / (key + ".pub")).read_text())
                result = subprocess.run(["ssh-keygen", "-Y", "verify", "-f", signers, "-I", "release",
                                         "-n", rc.NAMESPACE, "-s", d / "SHA256SUMS.sig"],
                                        input=content, capture_output=True)
                self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
