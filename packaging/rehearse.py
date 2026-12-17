"""Offline rehearsal from two local builds with a disposable signing identity."""
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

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


def rehearse(builds, work):
    rc.require(re.fullmatch(r"0\.2\.0-rc\.[1-9][0-9]*", rc.VERSION), "expected a v0.2 candidate")
    revision = rc.output("git", "rev-parse", "HEAD").decode().strip()
    rc.require(not rc.output("git", "status", "--porcelain", "--untracked-files=no"),
               "tracked files differ from the build revision")
    assembly = work / "assembly"
    assembly.mkdir()
    digest = rc.assemble(builds, assembly, revision, None)
    with tempfile.TemporaryDirectory() as directory:
        consumer = Path(directory)
        for name in ("trusted", "substitute"):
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
        subprocess.run([sys.executable, "-B", Path(__file__).resolve(), "--consume", revision, digest],
                       cwd=consumer, input=expected, text=True, check=True)


def consume(work, revision, digest, expected):
    signers = work / "allowed"
    trust(work / "release.pub", expected, signers)
    assets = work / "assets"
    manifest = (assets / "SHA256SUMS").read_bytes()
    verify = rc.verify_command(signers, work / "trusted.sig")
    subprocess.run(verify, input=manifest, check=True)
    for command, data, reason in [
            (verify, manifest + b"changed", "modified manifest"),
            (rc.verify_command(signers, work / "substitute.sig"), manifest, "substitute signer")]:
        result = subprocess.run(command, input=data, capture_output=True)
        rc.require(result.returncode != 0, reason + " accepted")
        print("Rejected", reason)
    # Recompute the complete inventory independently. Checking a manifest
    # with --check alone silently skips every file the signer omitted.
    names = {"IMAGE", "REVISION", "VERSION"}
    for arch in ("amd64", "arm64"):
        names.update((f"ai-exporter-linux-{arch}.tar.gz", f"ai-exporter-linux-{arch}.docker.tar",
                      f"{arch}-sbom.cdx.json", f"{arch}-provenance.json"))
    rc.require({p.name for p in assets.iterdir()} == names | {"SHA256SUMS"}
               and all(p.is_file() and not p.is_symlink() for p in assets.iterdir()),
               "unexpected release files")
    inventory = subprocess.check_output(["sha256sum", *sorted(names)], cwd=assets)
    rc.require(inventory == manifest, "signed inventory mismatch")
    for name, expected in {"VERSION": rc.VERSION, "REVISION": revision,
                           "IMAGE": f"{rc.REGISTRY}@{digest}"}.items():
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
    print("Local rehearsal passed. Disposable identity only. No tag or upload.")


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--consume":
        consume(Path.cwd(), sys.argv[2], sys.argv[3], sys.stdin.read().strip())
    elif len(sys.argv) == 1:
        with tempfile.TemporaryDirectory() as directory:
            rehearse(rc.ROOT / "target/delivery", Path(directory))
    else:
        raise SystemExit("Run without arguments for the offline rehearsal.")
