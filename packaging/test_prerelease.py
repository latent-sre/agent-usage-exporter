"""Release guards. No provider credentials, signing identity or remote writes."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import prerelease as rc
import rehearse
import prepare_candidate


def tag_build(tag):
    rev = "a" * 40
    run = dict(event="push", head_branch=tag, path=rc.WORKFLOW, head_sha=rev,
               head_repository={"full_name": rc.REPO}, status="completed", conclusion="success",
               id=17, run_attempt=1)
    jobs = [dict(name=name, head_sha=rev, run_attempt=1, conclusion="success")
            for name in ("Verify and package", "Native Linux arm64 package")]
    return {"": {"full_name": rc.REPO, "visibility": "private"},
            "/actions/runs/17/attempts/1/jobs": {"jobs": jobs},
            "/commits/main": {"sha": rev}, f"/commits/tags/{tag}": {"sha": rev},
            "/actions/runs/17": run, "/actions/runs/17/artifacts": {"artifacts": []}}


def inventory(assets, version):
    assets.mkdir()
    (assets / "VERSION").write_text(version + "\n")
    (assets / "IMAGE").write_text(f"{rc.REGISTRY}@digest\n")
    (assets / "REVISION").write_text("rev\n")
    for arch in ("amd64", "arm64"):
        for name in (f"ai-exporter-linux-{arch}.tar.gz", f"ai-exporter-linux-{arch}.docker.tar",
                     f"{arch}-sbom.cdx.json", f"{arch}-provenance.json"):
            (assets / name).write_bytes(b"synthetic")
    data = "".join(f"{rc.sha(p.read_bytes())}  {p.name}\n" for p in sorted(assets.iterdir()))
    (assets / "SHA256SUMS").write_text(data)


@patch.multiple(rc, VERSION="0.2.0-rc.3", TAG="v0.2.0-rc.3")
class PublicRelease(unittest.TestCase):
    def test_public_download_pins_source_and_manifest_before_installation(self):
        revision = "a" * 40
        source = "https://github.com/latent-sre/agent-usage-exporter/releases/download/v0.2.0-rc.3/"
        with tempfile.TemporaryDirectory() as tmp:
            files = Path(tmp) / "server"
            inventory(files, rc.VERSION)
            (files / "REVISION").write_text(revision + "\n")

            def download(url, timeout):
                self.assertTrue(url.startswith(source))
                return (files / url.removeprefix(source)).open("rb")

            for fault in ("pin", "revision", "registry", "archive", None):
                target = Path(tmp) / str(fault)
                target.mkdir()
                registry = rc.REGISTRY if fault == "registry" else rc.Channel.PUBLIC.registry
                (files / "IMAGE").write_text(registry + "@sha256:" + "b" * 64 + "\n")
                archive = files / "ai-exporter-linux-arm64.docker.tar"
                archive.write_bytes(b"synthetic")
                manifest = files / "SHA256SUMS"
                manifest.write_text("".join(f"{rc.sha(f.read_bytes())}  {f.name}\n"
                                            for f in sorted(files.iterdir()) if f != manifest))
                pin = "0" * 64 if fault == "pin" else rc.sha(manifest.read_bytes())
                if fault == "archive":
                    archive.write_bytes(b"modified")
                expected = "c" * 40 if fault == "revision" else revision
                with self.subTest(fault=fault), patch.object(rehearse, "urlopen", side_effect=download) as get:
                    if fault:
                        with self.assertRaises(ValueError):
                            rehearse.download_public(target, expected, pin)
                        if fault == "pin":
                            get.assert_called_once()
                            self.assertEqual(list(target.iterdir()), [])
                    else:
                        rehearse.download_public(target, expected, pin)
                        self.assertEqual(get.call_count, 12)
                        self.assertEqual(archive.read_bytes(), (target / archive.name).read_bytes())
                        with self.assertRaisesRegex(ValueError, "empty"):
                            rehearse.download_public(target, expected, pin)

    def test_public_candidates_require_an_exact_opt_in_and_matching_visibility(self):
        fixture = tag_build(rc.TAG)
        run = fixture["/actions/runs/17"]
        fixture[""]["visibility"] = "public"
        with patch.object(rc, "repo", side_effect=lambda path="": fixture[path]):
            with self.assertRaisesRegex(ValueError, "private"):
                rc.check_source(run["head_sha"], run)
            rc.check_source(run["head_sha"], run, channel=rc.Channel.PUBLIC)
            for visibility in ("private", "internal"):
                fixture[""]["visibility"] = visibility
                with self.assertRaisesRegex(ValueError, "public"):
                    rc.check_source(run["head_sha"], run, channel=rc.Channel.PUBLIC)
        self.assertEqual(rc.channel_for(None), rc.Channel.PRIVATE)
        self.assertEqual(rc.channel_for(rc.TAG), rc.Channel.PUBLIC)
        for tag in ("", "main", rc.VERSION, rc.TAG + "0"):
            with self.subTest(tag=tag), self.assertRaisesRegex(ValueError, "public tag"):
                rc.channel_for(tag)

    def test_public_stage_requires_reporting_and_an_isolated_image_destination(self):
        self.assertEqual(rc.Channel.PUBLIC.registry, "ghcr.io/latent-sre/agent-usage-exporter-public")
        self.assertEqual(rc.Channel.PRIVATE.registry, "ghcr.io/latent-sre/agent-usage-exporter")
        for enabled in [True, False, None]:
            with patch.object(rc, "repo", return_value={"enabled": enabled}) as api:
                if enabled:
                    rc.check_reporting()
                else:
                    with self.assertRaisesRegex(ValueError, "reporting"):
                        rc.check_reporting()
                api.assert_called_once_with("/private-vulnerability-reporting")

    def test_public_stage_then_verify_as_an_anonymous_consumer_before_announcement(self):
        fixture = tag_build(rc.TAG)
        fixture[""]["visibility"] = "public"
        fixture["/private-vulnerability-reporting"] = {"enabled": True}
        owner = dict(GITHUB_ACTIONS="true", GITHUB_REPOSITORY=rc.REPO, GITHUB_REF="refs/heads/main",
                     GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_ACTOR="latent-sre",
                     GITHUB_TRIGGERING_ACTOR="latent-sre", GITHUB_SHA="a" * 40)
        remote = f"docker://ghcr.io/latent-sre/agent-usage-exporter-public:{rc.VERSION}"
        digest = "sha256:" + rc.sha(b"index")

        def assemble(builds, directory, revision, run, *, channel):
            self.assertIs(channel, rc.Channel.PUBLIC)
            inventory(directory / "assets", rc.VERSION)
            return digest

        def output(*args):
            if args[:2] == ("git", "status"):
                return b""
            if args[:2] == ("git", "rev-parse"):
                return b"a" * 40
            if args[:2] == ("skopeo", "inspect"):
                self.assertEqual(args[-1], remote)
                return b"index"
            self.fail(f"unexpected call {args[:2]}")

        for operation in ("--stage", "--finish-draft"):
            with (
                self.subTest(operation=operation),
                tempfile.TemporaryDirectory() as tmp,
                patch.dict(rc.os.environ, owner),
                patch("sys.argv", ["prerelease.py", "17", str(Path(tmp) / "out"),
                                   "--public-tag", rc.TAG, operation]),
                patch.object(rc, "repo", side_effect=lambda path="": fixture[path]),
                patch.object(rc, "output", side_effect=output) as commands,
                patch.object(rc, "registry_tags", return_value=None),
                patch.object(rc, "fetch"), patch.object(rc, "assemble", side_effect=assemble),
                patch.object(rc, "verify_inventory") as verify_inventory,
                patch.object(rc, "check_recovery_diff"),
                patch.object(rc, "check_release") as release,
                patch.object(rc, "release_notes", return_value="fixture"),
                patch.object(rc.subprocess, "run") as run,
            ):
                run.return_value = subprocess.CompletedProcess([], 0, b"owner", b"")
                rc.main()
                verify_inventory.assert_called_once()
                calls = [c.args[0] for c in run.call_args_list]
                self.assertEqual(release.call_args_list[0].kwargs, {"draft": True})
                if operation == "--stage":
                    self.assertEqual([c[:2] for c in calls],
                                     [["skopeo", "login"], ["gh", "release"], ["skopeo", "copy"]])
                    self.assertIn("--draft", calls[1])
                    self.assertIn("--verify-tag", calls[1])
                    self.assertIn("--preserve-digests", calls[2])
                    self.assertEqual(calls[2][-1], remote)
                    commands.assert_called_with("skopeo", "inspect", "--raw", remote)
                    release.assert_called_once()
                else:
                    self.assertEqual(len(calls), 1)
                    self.assertEqual(calls[0][:3], ["gh", "release", "edit"])
                    self.assertIn("--latest=false", calls[0])
                    commands.assert_called_with("skopeo", "inspect", "--raw", "--no-creds", remote)
                    self.assertEqual(release.call_args.kwargs, {"draft": False})

    def test_public_publication_rejects_shortcuts_and_unapproved_writers(self):
        for options, reason in [
            (["--stage"], "staging requires"),
            (["--public-tag", rc.TAG, "--publish"], "stage first"),
            (["--public-tag", rc.TAG, "--stage"], "owner dispatch"),
            (["--public-tag", rc.TAG, "--finish-draft"], "owner dispatch"),
        ]:
            with (
                self.subTest(options=options),
                patch.dict(rc.os.environ, {}, clear=True),
                patch("sys.argv", ["prerelease.py", "17", "unused", *options]),
                patch.object(rc, "output", side_effect=[b"", b"a" * 40]),
                patch.object(rc, "repo") as repo,
                self.assertRaisesRegex(ValueError, reason),
            ):
                rc.main()
            repo.assert_not_called()

    def test_public_draft_is_never_announced_on_a_failed_visibility_or_digest_check(self):
        for enabled, image in [(False, b"index"), (True, b"different"), (True, None)]:
            with (
                self.subTest(enabled=enabled, image=image),
                patch.object(rc, "repo", side_effect=[dict(full_name=rc.REPO, visibility="public"),
                                                       dict(enabled=enabled)]),
                patch.object(rc, "check_release"),
                patch.object(rc, "output", return_value=image,
                             side_effect=None if image else subprocess.CalledProcessError(1, "skopeo")),
                patch.object(rc.subprocess, "run") as edit,
                self.assertRaises((ValueError, subprocess.CalledProcessError)),
            ):
                rc.finish_draft(Path("unused"), "sha256:" + rc.sha(b"index"), channel=rc.Channel.PUBLIC)
            edit.assert_not_called()

    def test_public_package_refuses_overwrites_and_private_predecessors(self):
        for tags in ([rc.VERSION], ["older"]):
            with (
                patch.object(rc, "registry_tags", return_value=tags),
                patch.object(rc, "output", side_effect=subprocess.CalledProcessError(1, "skopeo")),
                patch.object(rc.subprocess, "run") as run,
                self.assertRaises((ValueError, subprocess.CalledProcessError)),
            ):
                rc.publish(Path("unused"), "unused", channel=rc.Channel.PUBLIC)
            run.assert_not_called()


class ActionsRelease(unittest.TestCase):
    def test_successful_run_with_skipped_or_unrelated_packages_cannot_ship(self):
        fixture = tag_build(rc.TAG)
        run = fixture["/actions/runs/17"]
        attempt = fixture["/actions/runs/17/attempts/1/jobs"]
        amd, arm = attempt["jobs"]
        with patch.object(rc, "repo", side_effect=lambda path="": fixture[path]):
            rc.check_source(run["head_sha"], run)
            for jobs in [[amd], [arm], [amd, amd], [amd, dict(arm, conclusion="skipped")],
                         [amd, dict(arm, head_sha="b" * 40)], [dict(amd, run_attempt=2), arm]]:
                attempt["jobs"] = jobs
                with self.subTest(jobs=jobs), self.assertRaisesRegex(ValueError, "packaging jobs"):
                    rc.check_source(run["head_sha"], run)

    def test_promotion_is_owner_dispatched_from_main_for_private_unsigned_candidates(self):
        env = dict(GITHUB_REPOSITORY=rc.REPO, GITHUB_REF="refs/heads/main",
                   GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_ACTOR="latent-sre",
                   GITHUB_TRIGGERING_ACTOR="latent-sre", GITHUB_SHA="a" * 40)
        for version in ("0.1.0-rc.1", "0.2.0-rc.1", "0.2.0-rc.10"):
            with patch.object(rc, "VERSION", version):
                rc.check_dispatch(env, "a" * 40)
        with patch.object(rc, "VERSION", "0.2.0-rc.1"):
            for field, other in dict(GITHUB_REPOSITORY="other/repo", GITHUB_REF="refs/heads/topic",
                                     GITHUB_EVENT_NAME="pull_request", GITHUB_ACTOR="other",
                                     GITHUB_TRIGGERING_ACTOR="other", GITHUB_SHA="b" * 40).items():
                with self.subTest(field=field), self.assertRaises(ValueError):
                    rc.check_dispatch(env | {field: other}, "a" * 40)
        for version in ("0.2.0", "0.2.0-rc.0", "0.3.0-rc.1", "0.3.0-rc.10", "0.4.0-rc.1"):
            with patch.object(rc, "VERSION", version), self.assertRaises(ValueError):
                rc.check_dispatch(env, "a" * 40)

    def test_resume_only_allows_changes_to_release_automation(self):
        run = tag_build(rc.TAG)["/actions/runs/17"]
        with patch.object(rc, "output", side_effect=[b"", b"packaging/prerelease.py\0docs/release.md\0"]):
            rc.check_recovery_diff(run["head_sha"], "b" * 40)
        for path in ("Cargo.toml", "src/main.rs", "ci/package-linux", ".github/workflows/verify.yml"):
            with (self.subTest(path=path), patch.object(rc, "output", side_effect=[b"", path.encode()+b"\0"]),
                  self.assertRaisesRegex(ValueError, "release automation")):
                rc.check_recovery_diff(run["head_sha"], "b" * 40)

    def test_resume_requires_matching_draft_and_image_and_never_pushes(self):
        for fault in ("draft", "registry", "visibility", None):
            with (
                self.subTest(fault=fault),
                patch.object(rc, "check_release") as check,
                patch.object(rc, "package_exists", return_value=True),
                patch.object(rc, "repo", return_value={"visibility": "public" if fault == "visibility" else "private"}),
                patch.object(rc, "output", return_value=b"different" if fault == "registry" else b"index"),
                patch.object(rc.subprocess, "run") as run,
            ):
                digest = "sha256:" + rc.sha(b"index")
                if fault == "draft":
                    check.side_effect = ValueError("wrong draft")
                if fault:
                    with self.assertRaises(ValueError):
                        rc.finish_draft(Path("assets"), digest)
                    run.assert_not_called()
                else:
                    rc.finish_draft(Path("assets"), digest)
                    run.assert_called_once()
                    self.assertEqual(run.call_args.args[0][:3], ["gh", "release", "edit"])
                    self.assertEqual([c.kwargs["draft"] for c in check.call_args_list], [True, False])

    @patch.multiple(rc, VERSION="0.2.0-rc.1", TAG="v0.2.0-rc.1")
    def test_resume_main_may_only_advance_for_a_verified_tag(self):
        fixture = tag_build(rc.TAG)
        run = fixture["/actions/runs/17"]
        new_head = "b" * 40
        fixture["/commits/main"]["sha"] = new_head
        with patch.object(rc, "repo", side_effect=lambda path="": fixture[path]):
            with self.assertRaises(ValueError):
                rc.check_source(run["head_sha"], run)
            rc.check_source(run["head_sha"], run, current_main=new_head)
            fixture[f"/commits/tags/{rc.TAG}"]["sha"] = new_head
            with self.assertRaises(ValueError):
                rc.check_source(run["head_sha"], run, current_main=new_head)

    def test_registry_preflight_never_stages_or_publishes(self):
        with (
            patch.dict(rc.os.environ, {"GITHUB_ACTIONS": "true"}),
            patch("sys.argv", ["prerelease.py", "--check-registry"]),
            patch.object(rc, "check_dispatch") as gate,
            patch.object(rc, "output", return_value=b"a" * 40),
            patch.object(rc, "repo", return_value={"full_name": rc.REPO, "visibility": "private"}),
            patch.object(rc, "actions_package_exists", return_value=False) as registry,
            patch.object(rc.subprocess, "run") as run,
            patch.object(rc, "publish") as publish,
        ):
            run.return_value = subprocess.CompletedProcess([], 0, b"owner", b"")
            rc.main()
            gate.assert_called_once()
            registry.assert_called_once()
            run.assert_called_once_with(["skopeo", "login", "--get-login", "ghcr.io"],
                                        capture_output=True)
            publish.assert_not_called()

    def test_unauthenticated_pull_must_be_explicitly_denied(self):
        from urllib.error import HTTPError
        for status, code in [(401, "UNAUTHORIZED"), (403, "DENIED"), (403, "UNKNOWN"),
                             (401, "DENIED"), (500, "DENIED")]:
            body = io.BytesIO(json.dumps({"errors": [{"code": code}]}).encode())
            error = HTTPError("synthetic", status, "error", {}, body)
            with patch.object(rc, "urlopen", side_effect=error):
                if (status, code) in [(401, "UNAUTHORIZED"), (403, "DENIED")]:
                    rc.check_anonymous_pull()
                else:
                    with self.assertRaises(ValueError):
                        rc.check_anonymous_pull()
        with patch.object(rc, "urlopen"), self.assertRaisesRegex(ValueError, "anonymous"):
            rc.check_anonymous_pull()

    def test_existing_version_and_registry_errors_block_staging(self):
        with patch.object(rc, "check_anonymous_pull"), patch.object(rc.subprocess, "run") as run:
            run.return_value = subprocess.CompletedProcess([], 0, b'{"Tags":["test"]}', b"")
            self.assertTrue(rc.actions_package_exists())
            run.return_value = subprocess.CompletedProcess([], 1, b"", b"name unknown: missing")
            self.assertFalse(rc.actions_package_exists())
            for message in (b"access denied", b"timeout", b"unauthorized"):
                run.return_value = subprocess.CompletedProcess([], 1, b"", message)
                with self.assertRaises(ValueError):
                    rc.actions_package_exists()
        with (
            patch.object(rc, "package_exists", return_value=True),
            patch.object(rc, "output", return_value=json.dumps({"Tags": [rc.VERSION]})),
            patch.object(rc.subprocess, "run") as run,
        ):
            run.return_value = subprocess.CompletedProcess([], 0, b"owner", b"")
            with self.assertRaisesRegex(ValueError, "overwrite"):
                rc.publish(Path("unused"), "unused")
            run.assert_not_called()


@patch.dict(rc.os.environ, {"GITHUB_ACTIONS": "false"})
class Candidate(unittest.TestCase):
    def test_candidate_signing_boundary(self):
        for version, signed in [("0.1.0-rc.1", False), ("0.1.0-rc.2", False),
                                ("0.2.0-rc.1", False), ("0.2.0-rc.10", False),
                                ("0.3.0-rc.1", True), ("0.3.0-rc.10", True)]:
            with self.subTest(version=version), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                out = root / "out"
                options = ["prerelease.py", "17", str(out)]
                if signed:
                    key = root / "key"
                    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture",
                                    "-f", key], check=True)
                    signers = root / "signers"
                    signers.write_text("release " + key.with_suffix(".pub").read_text())
                    options += ["--key", str(key), "--signers", str(signers)]

                def assemble(builds, directory, revision, run, *, channel):
                    inventory(directory / "assets", version)
                    return "synthetic"

                fixture = tag_build(f"v{version}")
                log = io.StringIO()
                with (
                    patch.multiple(rc, VERSION=version, TAG=f"v{version}"),
                    patch("sys.argv", options),
                    patch.object(rc, "output", side_effect=[b"", b"a" * 40]),
                    patch.object(rc, "repo", side_effect=lambda path="": fixture[path]),
                    patch.object(rc, "fetch"),
                    patch.object(rc, "assemble", side_effect=assemble),
                    patch.object(rc, "publish") as publish,
                    contextlib.redirect_stdout(log),
                ):
                    rc.main()
                publish.assert_not_called()
                self.assertEqual((out / "assets" / "SHA256SUMS.sig").exists(), signed)
                status = "signed" if signed else "unsigned"
                self.assertIn(f"for {status} candidate", log.getvalue())

    @patch.multiple(rc, VERSION="0.2.0-rc.1", TAG="v0.2.0-rc.1")
    def test_unsigned_candidate_still_checks_assets_before_publication(self):
        def damaged(builds, directory, revision, run, *, channel):
            assets = directory / "assets"
            inventory(assets, rc.VERSION)
            (assets / "ai-exporter-linux-amd64.tar.gz").write_bytes(b"modified")
            return "synthetic"

        fixture = tag_build(rc.TAG)
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch("sys.argv", ["prerelease.py", "17", str(Path(tmp) / "out"), "--publish"]),
            patch.object(rc, "output", side_effect=[b"", b"a" * 40]),
            patch.object(rc, "repo", side_effect=lambda path="": fixture[path]),
            patch.object(rc, "fetch"),
            patch.object(rc, "assemble", side_effect=damaged),
            patch.object(rc, "publish") as publish,
            self.assertRaisesRegex(ValueError, "inventory"),
        ):
            rc.main()
        publish.assert_not_called()

    @patch.multiple(rc, VERSION="0.3.0-rc.1", TAG="v0.3.0-rc.1")
    def test_missing_signing_material_stops_before_network_or_publication(self):
        for options in [[], ["--key", "key"], ["--signers", "signers"]]:
            with (
                self.subTest(options=options),
                patch("sys.argv", ["prerelease.py", "17", "unused", "--publish", *options]),
                patch.object(rc, "repo") as repo,
                patch.object(rc, "publish") as publish,
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as failure,
            ):
                rc.main()
            self.assertEqual(failure.exception.code, 2)
            repo.assert_not_called()
            publish.assert_not_called()

    @patch.multiple(rc, VERSION="0.1.0-rc.1", TAG="v0.1.0-rc.1")
    def test_only_matching_successful_private_tag_build(self):
        fixture = tag_build(rc.TAG)
        run = fixture["/actions/runs/17"]
        rev = run["head_sha"]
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
        for version in ("0.1.0", "0.1.0-dev", "0.1.0-rc.0", "0.2.0", "0.2.0-rc.01", "0.3.0-rc.0", "0.4.0-rc.1"):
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

    def test_missing_registry_login_stops_before_creating_draft(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(rc, "package_exists", return_value=False),
            patch.object(rc, "check_release"),
            patch.object(rc, "repo", return_value={"visibility": "private"}),
            patch.object(rc, "output", return_value=b"index"),
            patch.object(rc.subprocess, "run") as run,
        ):
            out = Path(tmp)
            (out / "assets").mkdir()
            run.return_value = subprocess.CompletedProcess([], 1, b"", b"no login")
            with self.assertRaisesRegex(ValueError, "GHCR login"):
                rc.publish(out, "unused")
            run.assert_called_once_with(["skopeo", "login", "--get-login", "ghcr.io"],
                                        capture_output=True)

    def test_stage_before_push_and_check_remote_index_before_release(self):
        for content in (b"index", b"unexpected"):
            with (
                self.subTest(content=content), tempfile.TemporaryDirectory() as tmp,
                patch.object(rc, "package_exists", side_effect=[False, True]),
                patch.object(rc, "release_notes", return_value="fixture"),
                patch.object(rc, "check_release") as check_release,
                patch.object(rc, "repo", return_value={"visibility": "private"}),
                patch.object(rc, "output", return_value=content),
                patch.object(rc.subprocess, "run") as run,
            ):
                out = Path(tmp)
                (out / "assets").mkdir()
                run.return_value = subprocess.CompletedProcess([], 0, b"user\n", b"")
                digest = "sha256:" + rc.sha(b"index")
                expected = [["skopeo", "login"], ["gh", "release"], ["skopeo", "copy"]]
                if content == b"index":
                    rc.publish(out, digest)
                    expected.append(["gh", "release"])
                    self.assertIn("--draft=false", run.call_args.args[0])
                    check_release.assert_called_with(out / "assets", draft=False)
                else:
                    with self.assertRaisesRegex(ValueError, "registry digest"):
                        rc.publish(out, digest)
                    self.assertEqual([c.kwargs["draft"] for c in check_release.call_args_list], [True, True])
                self.assertEqual([c.args[0][:2] for c in run.call_args_list], expected)
                self.assertIn("--draft", run.call_args_list[1].args[0])
                self.assertIn("--preserve-digests", run.call_args_list[2].args[0])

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

    def candidate_tree(self, version):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        (root / "docs").mkdir()
        package = f'name = "agent-usage-exporter"\nversion = "{version}"\n'
        (root / "Cargo.toml").write_text("[package]\n" + package)
        (root / "Cargo.lock").write_text("version = 4\n\n[[package]]\n" + package)
        (root / "docs/openapi.json").write_text(json.dumps({"info": {"version": version}}) + "\n")
        for path in prepare_candidate.FEATURES:
            marker = root / path
            marker.parent.mkdir(parents=True, exist_ok=True)
            marker.touch()
        return root

    def version_files(self, root):
        return {name: (root / name).read_bytes() for name in prepare_candidate.INPUTS}

    def test_candidate_requires_complete_content_before_any_version_edit(self):
        root = self.candidate_tree("0.2.0-dev")
        (root / prepare_candidate.FEATURES[-1]).unlink()
        before = self.version_files(root)
        with self.assertRaisesRegex(ValueError, "missing candidate"):
            prepare_candidate.prepare(root, apply=True)
        self.assertEqual(before, self.version_files(root))

    def test_candidate_preview_and_apply_advance_exactly_once(self):
        for current, target in [("0.2.0-dev", "0.2.0-rc.1"), ("0.2.0-rc.1", "0.2.0-rc.2"),
                                ("0.2.0-rc.9", "0.2.0-rc.10")]:
            with self.subTest(target=target):
                root = self.candidate_tree(current)
                before = self.version_files(root)
                prepare_candidate.prepare(root, candidate=target, apply=False)
                self.assertEqual(before, self.version_files(root))
                prepare_candidate.prepare(root, candidate=target, apply=True)
                expected = self.version_files(self.candidate_tree(target))
                self.assertEqual(expected, self.version_files(root))
                with self.assertRaisesRegex(ValueError, "unexpected version"):
                    prepare_candidate.prepare(root, candidate=target, apply=True)
                self.assertEqual(expected, self.version_files(root))

    def test_candidate_rejects_skips_and_inconsistent_inputs_before_writing(self):
        root = self.candidate_tree("0.2.0-rc.1")
        before = self.version_files(root)
        for target in ["0.2.0-rc.0", "0.2.0-rc.02", "0.2.0-rc.3", "0.2.0", "0.3.0-rc.2"]:
            with self.subTest(target=target), self.assertRaises(ValueError):
                prepare_candidate.prepare(root, candidate=target, apply=True)
            self.assertEqual(before, self.version_files(root))
        # The old version might still appear elsewhere in a mismatched document.
        for name, content in [
            ("docs/openapi.json", '{"info":{"version":"0.2.0-rc.9"},"example":"0.2.0-rc.1"}'),
            ("Cargo.lock", '[[package]]\nname = "another-crate"\nversion = "0.2.0-rc.1"\n'),
            ("Cargo.toml", '[package]\nname = "another-crate"\nversion = "0.2.0-rc.1"\n'),
        ]:
            with self.subTest(name=name):
                (root / name).write_text(content)
                mismatched = self.version_files(root)
                with self.assertRaisesRegex(ValueError, "unexpected version"):
                    prepare_candidate.prepare(root, candidate="0.2.0-rc.2", apply=True)
                self.assertEqual(mismatched, self.version_files(root))
                (root / name).write_bytes(before[name])

    @patch.object(rc, "VERSION", "0.2.0-rc.1")
    def test_unsigned_consumer_checks_every_file_before_extraction(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            assets = work / "assets"
            inventory(assets, rc.VERSION)
            manifest = assets / "SHA256SUMS"
            lines = manifest.read_text().splitlines(keepends=True)
            self.assertEqual(len(lines), 11)
            for index in range(len(lines)):
                manifest.write_text("".join(lines[:index] + lines[index + 1:]))
                with self.subTest(omitted=index), self.assertRaisesRegex(ValueError, "inventory"):
                    rehearse.consume(work, "rev", "digest", "")
                self.assertFalse((work / "amd64").exists())
            manifest.write_text("".join(lines))
            with self.assertRaisesRegex(ValueError, "metadata"):
                rehearse.consume(work, "wrong-revision", "digest", "")

    def test_release_notes_cover_only_the_selected_candidate(self):
        with tempfile.TemporaryDirectory() as tmp, patch.multiple(
                rc, ROOT=Path(tmp), VERSION="0.2.0-rc.1", TAG="v0.2.0-rc.1"):
            changelog = rc.ROOT / "CHANGELOG.md"
            section = "## 0.2.0-rc.1 (private candidate)\n\n[Install](docs/release.md)\n"
            changelog.write_text("## 0.2.0-rc.10 (later)\n" + section + "## 0.1.0-rc.1 (older)\n")
            notes = rc.release_notes()
            self.assertIn("/blob/v0.2.0-rc.1/docs/release.md", notes)
            self.assertNotIn("older", notes)
            self.assertNotIn("later", notes)
            for text in ("## Unreleased\n", section * 2):
                changelog.write_text(text)
                with self.assertRaisesRegex(ValueError, "changelog"):
                    rc.release_notes()

    @patch.object(rc, "VERSION", "0.3.0-rc.1")
    def test_consumer_rejects_incomplete_signed_inventory_before_extraction(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            assets = work / "assets"
            inventory(assets, rc.VERSION)
            # Both signatures are genuine, but the signed bytes cover only VERSION.
            manifest = work / "SHA256SUMS"
            manifest.write_text(f"{rc.sha((assets / 'VERSION').read_bytes())}  VERSION\n")
            (assets / "SHA256SUMS").write_bytes(manifest.read_bytes())
            for key, signature in (("release", "trusted.sig"), ("other", "substitute.sig")):
                subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture",
                                "-f", work / key], check=True)
                signers = work / "signers"
                signers.write_text("release " + (work / f"{key}.pub").read_text())
                rc.sign(work, work / key, signers)
                (work / "SHA256SUMS.sig").rename(work / signature)
            pin = rehearse.fingerprint(work / "release.pub")
            with self.assertRaisesRegex(ValueError, "release inventory"):
                rehearse.consume(work, "rev", "digest", pin)
            self.assertFalse((work / "amd64").exists())
            self.assertFalse((work / "arm64").exists())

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
            fingerprint = rehearse.fingerprint(d / "test.pub")
            rehearse.trust(d / "test.pub", fingerprint, d / "accepted")
            with self.assertRaisesRegex(ValueError, "fingerprint"):
                rehearse.trust(d / "other.pub", fingerprint, d / "rejected")
            self.assertFalse((d / "rejected").exists())
            with (d / "test.pub").open("a") as f:
                f.write((d / "other.pub").read_text())
            with self.assertRaises(ValueError):
                rehearse.trust(d / "test.pub", fingerprint, d / "multi")
            for key, content in [("other", data.read_bytes()), ("test", b"modified")]:
                signers.write_text("release " + (d / (key + ".pub")).read_text())
                result = subprocess.run(rc.verify_command(signers, d / "SHA256SUMS.sig"),
                                        input=content, capture_output=True)
                self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
