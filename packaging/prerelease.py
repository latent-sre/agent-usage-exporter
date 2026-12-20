"""Prepare one verified tag build. Public staging and announcement are separate owner actions."""
import argparse
from enum import Enum
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from urllib.error import HTTPError
from urllib.request import urlopen
import zipfile

ROOT = Path(__file__).resolve().parents[1]
REPO = "latent-sre/agent-usage-exporter"
REGISTRY = f"ghcr.io/{REPO}"
ARCHES = {"amd64": "x86_64", "arm64": "aarch64"}
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
TAG = f"v{VERSION}"
WORKFLOW = ".github/workflows/verify.yml"
NAMESPACE = "agent-usage-exporter-release"
IDENTITY = "release"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


class Channel(Enum):
    PRIVATE = "private"
    PUBLIC = "public"

    @property
    def registry(self):
        # Visibility applies to an entire GHCR package, including older tags.
        return REGISTRY + "-public" if self is Channel.PUBLIC else REGISTRY


def channel_for(public_tag):
    if public_tag is None:
        return Channel.PRIVATE
    require(public_tag == TAG, f"confirm the exact public tag {TAG}")
    return Channel.PUBLIC


def check_reporting():
    require(repo("/private-vulnerability-reporting").get("enabled") is True,
            "verify private vulnerability reporting before public distribution")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def output(*args):
    return subprocess.check_output(args, cwd=ROOT)


def api(path, *options):
    return output("gh", "api", "--hostname", "github.com", path, *options)


def repo(path=""):
    return json.loads(api(f"repos/{REPO}{path}"))


def check_recovery_diff(revision, head):
    # Recovery may fix the promotion tool after a tag build. Do not allow a
    # different application, build pipeline, version or changelog to use it.
    require(re.fullmatch(r"[0-9a-f]{40}", revision) and re.fullmatch(r"[0-9a-f]{40}", head),
            "expected full commit IDs")
    output("git", "merge-base", "--is-ancestor", revision, head)
    paths = output("git", "diff", "--no-renames", "--name-only", "-z", revision, head, "--")
    allowed = {b".github/workflows/private-release.yml", b".github/workflows/release.yml",
               b"packaging/prerelease.py",
               b"packaging/test_prerelease.py", b"docs/release.md"}
    require(set(paths.split(b"\0")) - {b""} <= allowed, "changes outside release automation")


def requires_signature():
    # Explicit release lines only. A new line must select its policy here.
    match = re.fullmatch(r"0\.([123])\.0-rc\.[1-9][0-9]*", VERSION)
    require(match, "expected a supported private release candidate")
    return match[1] == "3"


def check_source(revision, run, *, current_main=None, channel=Channel.PRIVATE):
    requires_signature()
    check_repository(channel)
    require(repo("/commits/main")["sha"] == (current_main or revision)
            and repo(f"/commits/tags/{TAG}")["sha"] == revision, "unexpected tag or main commit")
    require(run["event"] == "push" and run["head_branch"] == TAG
            and run["path"] == WORKFLOW and run["head_sha"] == revision
            and run["head_repository"]["full_name"] == REPO
            and run["status"] == "completed" and run["conclusion"] == "success",
            "expected a successful tag push from the release workflow")
    # A skipped job can leave the run green. Both archives must have been
    # tested in the same attempt that supplied their provenance records.
    jobs = repo(f"/actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs")["jobs"]
    expected = {"Verify and package", "Native Linux arm64 package"}
    packages = [job for job in jobs if job["name"] in expected]
    require(len(packages) == len(expected) and {job["name"] for job in packages} == expected
            and all(job["conclusion"] == "success" and job["head_sha"] == revision
                    and job["run_attempt"] == run["run_attempt"] for job in packages),
            "both native packaging jobs must pass on this revision and attempt")


def verify_files(directory, arch, revision, run):
    prefix = f"ai-exporter-linux-{arch}"
    subjects = [f"{prefix}.tar.gz", f"{prefix}.docker.tar", "sbom.cdx.json"]
    names = [*subjects, "provenance.json", "REVISION"]
    require({p.name for p in directory.iterdir()} == {*names, "SHA256SUMS"}, "unexpected files")
    expected = {name: sha((directory / name).read_bytes()) for name in names}
    lines = (directory / "SHA256SUMS").read_text().splitlines()
    require(sorted(lines) == sorted(f"{v}  {k}" for k, v in expected.items()), "checksum mismatch")
    record = json.loads((directory / "provenance.json").read_bytes())
    require((directory / "REVISION").read_text().strip() == revision == record["revision"]
            and record["target"] == f"{ARCHES[arch]}-unknown-linux-musl"
            and record["lock_sha256"] == sha((ROOT / "Cargo.lock").read_bytes())
            and record["subjects"] == {k: expected[k] for k in subjects}, "incorrect build provenance")
    if run is not None:
        require(record["run"] == str(run["id"]) and record["attempt"] == str(run["run_attempt"])
                and record["workflow"] == f"{REPO}/{WORKFLOW}@refs/tags/{TAG}",
                "mixed workflows or attempts")
    return subjects[0], subjects[1]


def fetch(directory, arch, revision, artifacts):
    name = f"ai-exporter-linux-{arch}-{revision}"
    artifact, = [a for a in artifacts if a["name"] == name and not a["expired"]]
    blob = api(f"repos/{REPO}/actions/artifacts/{int(artifact['id'])}/zip")
    require(artifact["digest"] == f"sha256:{sha(blob)}", "artifact digest mismatch")
    with zipfile.ZipFile(io.BytesIO(blob)) as archive:
        for file in archive.infolist():
            require(re.fullmatch(r"[a-zA-Z0-9._-]+", file.filename), "invalid artifact member")
            with (directory / file.filename).open("xb") as dest:
                dest.write(archive.read(file))


def image_index(layout, revision):
    # Wrap both platform manifests in one OCI index, so Skopeo can copy it
    # by digest without adding floating tags or rebuilding either platform.
    index = layout / "index.json"
    manifests = json.loads(index.read_bytes())["manifests"]
    platforms = set()
    for entry in manifests:
        arch = entry.pop("annotations")["org.opencontainers.image.ref.name"]
        require(arch in ARCHES and arch not in platforms, "duplicate or unexpected platform")
        platforms.add(arch)
        info = json.loads(output("skopeo", "inspect", "--config", f"oci:{layout}:{arch}"))
        labels = info["config"]["Labels"]
        require(info["os"] == "linux" and info["architecture"] == arch
                and labels["org.opencontainers.image.revision"] == revision
                and labels["org.opencontainers.image.version"] == VERSION, "wrong image")
        entry["platform"] = {"os": "linux", "architecture": arch}
    require(platforms == ARCHES.keys(), "incomplete platform set")
    media = "application/vnd.oci.image.index.v1+json"
    data = json.dumps({"schemaVersion": 2, "mediaType": media, "manifests": manifests},
                      separators=(",", ":")).encode()
    digest = sha(data)
    (layout / "blobs" / "sha256" / digest).write_bytes(data)
    descriptor = {"mediaType": media, "digest": f"sha256:{digest}", "size": len(data)}
    index.write_text(json.dumps({"schemaVersion": 2, "manifests": [descriptor]}))
    require(output("skopeo", "inspect", "--raw", f"oci:{layout}") == data, "index changed")
    return f"sha256:{digest}"


def assemble(builds, out, revision, run, *, channel=Channel.PRIVATE):
    assets = out / "assets"
    assets.mkdir()
    layout = out / "oci"
    for arch in ARCHES:
        source = builds / arch
        native, image = verify_files(source, arch, revision, run)
        for name in (native, image, "sbom.cdx.json", "provenance.json"):
            dest = name if name in (native, image) else f"{arch}-{name}"
            shutil.copyfile(source / name, assets / dest)
        subprocess.run(["skopeo", "copy", "--format", "oci", f"docker-archive:{assets / image}",
                        f"oci:{layout}:{arch}"], check=True)
    digest = image_index(layout, revision)
    (assets / "IMAGE").write_text(f"{channel.registry}@{digest}\n")
    (assets / "REVISION").write_text(revision + "\n")
    (assets / "VERSION").write_text(VERSION + "\n")
    files = sorted(assets.iterdir())
    (assets / "SHA256SUMS").write_text("".join(f"{sha(f.read_bytes())}  {f.name}\n" for f in files))
    return digest


def inventory_names():
    # Enumerate the required files independently of the assembly loop.
    # sha256sum --check alone silently skips files omitted by the producer.
    names = {"IMAGE", "REVISION", "VERSION"}
    for arch in ("amd64", "arm64"):
        names.update((f"ai-exporter-linux-{arch}.tar.gz", f"ai-exporter-linux-{arch}.docker.tar",
                      f"{arch}-sbom.cdx.json", f"{arch}-provenance.json"))
    return names


def verify_inventory(assets, manifest):
    names = inventory_names()
    require({p.name for p in assets.iterdir()} == names | {"SHA256SUMS"}
            and all(p.is_file() and not p.is_symlink() for p in assets.iterdir()),
            "unexpected release files")
    inventory = subprocess.check_output(["sha256sum", *sorted(names)], cwd=assets)
    require(inventory == manifest, "release inventory mismatch")


def verify_command(signers, signature):
    return ["ssh-keygen", "-Y", "verify", "-f", signers, "-I", IDENTITY,
            "-n", NAMESPACE, "-s", signature]


def sign(assets, key, signers):
    subprocess.run(["ssh-keygen", "-Y", "sign", "-f", key, "-n", NAMESPACE,
                    assets / "SHA256SUMS"], check=True)
    subprocess.run(verify_command(signers, assets / "SHA256SUMS.sig"),
                   input=(assets / "SHA256SUMS").read_bytes(), check=True)


def check_dispatch(env, revision):
    owner = REPO.split("/")[0]
    require(not requires_signature()
            and env.get("GITHUB_REPOSITORY") == REPO and env.get("GITHUB_SHA") == revision
            and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_REF") == "refs/heads/main"
            and env.get("GITHUB_ACTOR") == owner and env.get("GITHUB_TRIGGERING_ACTOR") == owner,
            "only an owner dispatch on main can promote an unsigned candidate")


def check_anonymous_pull():
    # GHCR allows anonymous pulls of public images. Check the exact repository
    # without sending the workflow credential. Network failures cannot prove privacy.
    url = f"https://ghcr.io/token?service=ghcr.io&scope=repository:{REPO}:pull"
    try:
        with urlopen(url, timeout=20):
            raise ValueError("refusing package with anonymous pull access")
    except HTTPError as error:
        # GHCR returns DENIED before first push and UNAUTHORIZED for a private image.
        denial = {401: "UNAUTHORIZED", 403: "DENIED"}.get(error.code)
        require(denial and [e.get("code") for e in json.load(error).get("errors", [])] == [denial],
                "could not verify GHCR access restrictions")


def registry_tags(registry):
    # A repository installation token cannot enumerate the owner's /user/packages.
    # Require an explicit absence on first push. Access errors are inconclusive.
    result = subprocess.run(["skopeo", "list-tags", f"docker://{registry}"], capture_output=True)
    if result.returncode:
        require(b"name unknown" in result.stderr.lower(), "cannot determine existing GHCR tags")
        return None
    tags = json.loads(result.stdout)["Tags"]
    require(isinstance(tags, list), "invalid tag list")
    return tags


def actions_package_exists():
    check_anonymous_pull()
    return registry_tags(REGISTRY) is not None


def package_exists():
    if os.environ.get("GITHUB_ACTIONS") == "true":
        return actions_package_exists()
    owner, name = REPO.split("/")
    require(json.loads(api("user"))["login"] == owner, "package owner account required")
    pages = json.loads(api("user/packages?package_type=container&per_page=100", "--paginate", "--slurp"))
    for page in pages:
        for package in page:
            if package["name"] == name:
                require(package["visibility"] == "private", "refusing non-private package")
                return True
    return False


def check_release(assets, draft):
    release = json.loads(output("gh", "release", "view", TAG, "--repo", f"github.com/{REPO}",
                                "--json", "isDraft,isPrerelease,tagName,assets"))
    require(release["isDraft"] == draft and release["isPrerelease"] and release["tagName"] == TAG,
            "unexpected release state")
    remote = {a["name"]: a["digest"] for a in release["assets"]}
    local = {f.name: "sha256:" + sha(f.read_bytes()) for f in assets.iterdir()}
    require(remote == local, "release asset digest mismatch")


def check_registry(channel=Channel.PRIVATE):
    remote = f"docker://{channel.registry}"
    if channel is Channel.PUBLIC:
        tags = registry_tags(channel.registry)
        if tags is not None:
            require(VERSION not in tags, "refusing to overwrite an existing image tag")
            # Only bootstrap an absent package. Never add to a private package
            # and then ask the owner to expose unrelated old images.
            public = json.loads(output("skopeo", "list-tags", "--no-creds", remote))
            require(isinstance(public["Tags"], list), "expected a public package")
    elif package_exists():
        require(VERSION not in json.loads(output("skopeo", "list-tags", remote))["Tags"],
                "refusing to overwrite an existing image tag")
    # A first push has no remote tag list to check. Catch a missing login
    # before staging a draft. Only the push can establish write access.
    login = subprocess.run(["skopeo", "login", "--get-login", REGISTRY.split("/")[0]],
                           capture_output=True)
    require(login.returncode == 0 and login.stdout.strip(), "GHCR login required before publication")


def release_notes():
    sections = re.split(r"^## ", (ROOT / "CHANGELOG.md").read_text(), flags=re.MULTILINE)[1:]
    matches = [section for section in sections
               if section.startswith((VERSION + " ", "[" + VERSION + "]("))]
    require(len(matches) == 1, "expected one changelog section for this candidate")
    notes = "## " + matches[0].strip() + "\n"
    for folder in ("docs", "examples"):
        notes = notes.replace(f"]({folder}/", f"](https://github.com/{REPO}/blob/{TAG}/{folder}/")
    return notes


def publish(out, digest, *, channel=Channel.PRIVATE):
    check_registry(channel)
    remote = f"docker://{channel.registry}"
    # Stage as a draft first. A failed push must never announce a release.
    release = ["gh", "release"]
    project = ["--repo", f"github.com/{REPO}"]
    notes = release_notes()
    subprocess.run([*release, "create", TAG, *project, "--draft", "--prerelease", "--verify-tag",
                    "--title", TAG, "--notes-file", "-", *sorted((out / "assets").iterdir())],
                   input=notes.encode(), check=True)
    check_release(out / "assets", draft=True)
    if channel is Channel.PUBLIC:
        check_repository(channel)
        check_reporting()
    subprocess.run(["skopeo", "copy", "--all", "--preserve-digests",
                    f"oci:{out / 'oci'}", f"{remote}:{VERSION}"], check=True)
    if channel is Channel.PUBLIC:
        verify_image(channel, digest)
        print("Public candidate staged. Verify package visibility before finishing the draft.")
        return
    finish_draft(out / "assets", digest)


def check_repository(channel):
    project = repo()
    require(project["full_name"] == REPO and project["visibility"] == channel.value,
            f"{channel.value} repository required")


def verify_image(channel, digest, *, anonymous=False):
    options = ["--no-creds"] if anonymous else []
    raw = output("skopeo", "inspect", "--raw", *options, f"docker://{channel.registry}:{VERSION}")
    require(f"sha256:{sha(raw)}" == digest, "registry digest mismatch")


def finish_draft(assets, digest, *, channel=Channel.PRIVATE):
    check_release(assets, draft=True)
    if channel is Channel.PUBLIC:
        check_repository(channel)
        check_reporting()
        verify_image(channel, digest, anonymous=True)
    else:
        require(package_exists() and repo()["visibility"] == "private", "recheck visibility")
        verify_image(channel, digest)
    subprocess.run(["gh", "release", "edit", TAG, "--repo", f"github.com/{REPO}",
                    "--draft=false", "--prerelease", "--latest=false"], check=True)
    check_release(assets, draft=False)


def main():
    signed = requires_signature()
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--public-tag", help="explicit public candidate tag including the v prefix")
    if "--check-registry" in sys.argv[1:]:
        parser.add_argument("--check-registry", action="store_true", required=True)
        channel = channel_for(parser.parse_args().public_tag)
        if os.environ.get("GITHUB_ACTIONS") == "true":
            check_dispatch(os.environ, output("git", "rev-parse", "HEAD").decode().strip())
        check_repository(channel)
        if channel is Channel.PUBLIC:
            check_reporting()
        check_registry(channel)
        print("Registry preflight passed. No write attempted.")
        return
    parser.add_argument("run", type=int, help="successful tag workflow run ID")
    parser.add_argument("directory", type=Path, help="new private directory outside the repository")
    if signed:
        parser.add_argument("--key", type=Path, required=True)
        parser.add_argument("--signers", type=Path, required=True)
    operation = parser.add_mutually_exclusive_group()
    operation.add_argument("--publish", action="store_true", help="publish a private candidate")
    operation.add_argument("--stage", action="store_true", help="upload public image and draft only")
    if not signed:
        operation.add_argument("--finish-draft", action="store_true",
                               help="verify an existing draft and uploaded image before announcement")
    args = parser.parse_args()
    channel = channel_for(args.public_tag)
    recovery = not signed and args.finish_draft
    writing = args.publish or args.stage or recovery
    require(not args.stage or channel is Channel.PUBLIC, "staging requires --public-tag")
    require(not args.publish or channel is Channel.PRIVATE, "public candidates require --stage first")
    os.umask(0o077)
    require(not output("git", "status", "--porcelain"), "clean checkout required")
    if signed:
        require(args.key.is_file() and args.signers.is_file(), "signing key and trusted signers required")
    head = output("git", "rev-parse", "HEAD").decode().strip()
    if writing and (channel is Channel.PUBLIC or os.environ.get("GITHUB_ACTIONS") == "true"):
        check_dispatch(os.environ, head)
    run = repo(f"/actions/runs/{args.run}")
    revision = run["head_sha"] if recovery else head
    check_source(revision, run, current_main=head, channel=channel)
    if recovery:
        check_recovery_diff(revision, head)
    artifacts = repo(f"/actions/runs/{args.run}/artifacts")["artifacts"]
    out = args.directory.resolve()
    require(not out.is_relative_to(ROOT), "use a new directory outside the repository")
    out.mkdir()
    with tempfile.TemporaryDirectory() as tmp:
        builds = Path(tmp)
        for arch in ARCHES:
            (builds / arch).mkdir()
            fetch(builds / arch, arch, revision, artifacts)
        digest = assemble(builds, out, revision, run, channel=channel)
    assets = out / "assets"
    verify_inventory(assets, (assets / "SHA256SUMS").read_bytes())
    if signed:
        sign(assets, args.key, args.signers)
    if writing:
        latest = repo(f"/actions/runs/{args.run}")
        check_source(revision, latest, current_main=head, channel=channel)
        require(latest["run_attempt"] == run["run_attempt"], "workflow ran again during preparation")
        if channel is Channel.PUBLIC:
            check_reporting()
        if recovery:
            finish_draft(assets, digest, channel=channel)
        else:
            publish(out, digest, channel=channel)
    else:
        status = "signed" if signed else "unsigned"
        print(f"Verified checksums for {status} candidate. No release or registry writes.")


if __name__ == "__main__":
    main()
