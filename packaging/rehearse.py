"""Exercise the candidate verification policy using two local builds."""
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
from urllib.request import urlopen

import prerelease as rc


def fingerprint(public):
    lines = rc.output("ssh-keygen", "-lf", public, "-E", "sha256").decode().splitlines()
    rc.require(len(lines) == 1, "expected one public key")
    return lines[0].split()[1]


def trust(public, expected, signers):
    keys = public.read_text().splitlines()
    rc.require(len(keys) == 1 and keys[0].startswith("ssh-ed25519 "), "expected one Ed25519 key")
    rc.require(fingerprint(public) == expected, "public key fingerprint mismatch")
    signers.write_text(f"{rc.IDENTITY} {keys[0]}\n")


def rehearse(builds, work, channel=rc.Channel.PRIVATE):
    signing = rc.requires_signature()
    revision = rc.output("git", "rev-parse", "HEAD").decode().strip()
    rc.require(not rc.output("git", "status", "--porcelain", "--untracked-files=no"),
               "tracked files differ from the build revision")
    assembly = work / "assembly"
    assembly.mkdir()
    digest = rc.assemble(builds, assembly, revision, None, channel=channel)
    with tempfile.TemporaryDirectory() as directory:
        consumer = Path(directory)
        expected = ""
        identities = ("trusted", "substitute") if signing else ()
        for name in identities:
            key = work / name
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "rehearsal",
                            "-f", key], check=True)
            public = key.with_suffix(".pub")
            signers = work / "allowed"
            signers.write_text(f"{rc.IDENTITY} " + public.read_text())
            signed = assembly / name
            signed.mkdir()
            shutil.copyfile(assembly / "assets/SHA256SUMS", signed / "SHA256SUMS")
            rc.sign(signed, key, signers)
            key.unlink()
            shutil.copyfile(signed / "SHA256SUMS.sig", consumer / f"{name}.sig")
            if name == "trusted":
                expected = fingerprint(public)
                shutil.copyfile(public, consumer / "release.pub")
        shutil.copytree(assembly / "assets", consumer / "assets")
        # Simulate the independently delivered pin on stdin. No private
        # key, signer-generated allowlist or signer workspace is an input.
        subprocess.run([sys.executable, "-B", Path(__file__).resolve(), "--consume", revision, digest,
                        channel.value],
                       cwd=consumer, input=expected, text=True, check=True)


def check_signature(work, expected, manifest):
    signers = work / "allowed"
    trust(work / "release.pub", expected, signers)
    verify = rc.verify_command(signers, work / "trusted.sig")
    subprocess.run(verify, input=manifest, check=True)
    for command, data, reason in [
            (verify, manifest + b"changed", "modified manifest"),
            (rc.verify_command(signers, work / "substitute.sig"), manifest, "substitute signer")]:
        result = subprocess.run(command, input=data, capture_output=True)
        rc.require(result.returncode != 0, reason + " accepted")
        print("Rejected", reason)


def consume(work, revision, digest, expected, channel=rc.Channel.PRIVATE):
    assets = work / "assets"
    manifest = (assets / "SHA256SUMS").read_bytes()
    if rc.requires_signature():
        check_signature(work, expected, manifest)
    rc.verify_inventory(assets, manifest)
    for name, expected in {"VERSION": rc.VERSION, "REVISION": revision,
                           "IMAGE": f"{channel.registry}@{digest}"}.items():
        rc.require((assets / name).read_text().strip() == expected, "unexpected release metadata")
    for arch, machine in rc.ARCHES.items():
        folder = work / arch
        folder.mkdir()
        subprocess.run(["tar", "-xzf", assets / f"ai-exporter-linux-{arch}.tar.gz"],
                       cwd=folder, check=True)
        cmd = [] if platform.machine() == machine else [f"qemu-{machine}"]
        cmd.append(str(folder / "agent-usage-exporter"))
        version = subprocess.check_output([*cmd, "--version"], cwd=folder, text=True).strip()
        rc.require(version == f"agent-usage-exporter {rc.VERSION}", "unexpected version")
        result = json.loads(subprocess.check_output([*cmd, "demo"], cwd=folder, timeout=120))
        rc.require((result["events"], result["tokens"]) == (32, 33511), "demo mismatch")
        print(arch, version, "32 events and 33,511 tokens")
    policy = "Disposable identity" if rc.requires_signature() else "Unsigned SHA-256"
    print(f"Local rehearsal passed. {policy}. No tag or upload.")


def download_public(work, revision, manifest_sha):
    """Download a public prerelease without credentials. Never execute a downloaded file."""
    rc.require(not rc.requires_signature(), "signed candidates require signature verification")
    rc.require(re.fullmatch(r"[0-9a-f]{40}", revision)
               and re.fullmatch(r"[0-9a-f]{64}", manifest_sha), "expected revision and manifest pins")
    rc.require(not any(work.iterdir()), "use an empty download directory")
    base = f"https://github.com/{rc.REPO}/releases/download/{rc.TAG}"
    with urlopen(f"{base}/SHA256SUMS", timeout=60) as response:
        manifest = response.read(8192)
    rc.require(rc.sha(manifest) == manifest_sha, "unexpected manifest checksum")
    (work / "SHA256SUMS").write_bytes(manifest)
    # The program defines the allowlist. No URL or path comes from the manifest.
    for name in sorted(rc.inventory_names()):
        with urlopen(f"{base}/{name}", timeout=120) as response, (work / name).open("xb") as target:
            shutil.copyfileobj(response, target)
    rc.verify_inventory(work, manifest)
    rc.require((work / "REVISION").read_text().strip() == revision
               and (work / "VERSION").read_text().strip() == rc.VERSION, "unexpected release metadata")
    registry = re.escape(rc.Channel.PUBLIC.registry)
    rc.require(re.fullmatch(registry + r"@sha256:[0-9a-f]{64}", (work / "IMAGE").read_text().strip()),
               "unexpected public image")
    print(f"Verified {rc.TAG} at {revision}. Both Linux downloads are ready.")


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "--consume":
        consume(Path.cwd(), sys.argv[2], sys.argv[3], sys.stdin.read().strip(), rc.Channel(sys.argv[4]))
    elif len(sys.argv) == 4 and sys.argv[1] == "--download-public":
        download_public(Path.cwd(), sys.argv[2], sys.argv[3])
    elif sys.argv[1:] == ["--check-download"]:
        rc.require(not rc.requires_signature(), "expected an unsigned candidate")
        rc.verify_inventory(Path.cwd(), Path("SHA256SUMS").read_bytes())
        rc.require(Path("VERSION").read_text().strip() == rc.VERSION, "unexpected version")
    elif sys.argv[1:] in ([], ["--public"]):
        channel = rc.Channel.PUBLIC if "--public" in sys.argv else rc.Channel.PRIVATE
        with tempfile.TemporaryDirectory() as directory:
            rehearse(rc.ROOT / "target/delivery", Path(directory), channel)
    else:
        raise SystemExit("Run without arguments for the offline rehearsal.")
