"""Offline rehearsal from two local builds with a disposable signing identity."""
import json
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile

import prerelease as rc


def rehearse(builds, work):
    rc.require(re.fullmatch(r"0\.2\.0-rc\.[1-9][0-9]*", rc.VERSION), "expected a v0.2 candidate")
    revision = rc.output("git", "rev-parse", "HEAD").decode().strip()
    rc.require(not rc.output("git", "status", "--porcelain", "--untracked-files=no"),
               "tracked files differ from the build revision")
    assembly = work / "assembly"
    assembly.mkdir()
    digest = rc.assemble(builds, assembly, revision, None)
    key = work / "disposable"
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "rehearsal",
                    "-f", key], check=True)
    signers = work / "allowed"
    signers.write_text("release " + key.with_suffix(".pub").read_text())
    rc.sign(assembly / "assets", key, signers)
    key.unlink()

    # A separate consumer has only public trust data and the copied files.
    assets = work / "consumer"
    shutil.copytree(assembly / "assets", assets)
    manifest = (assets / "SHA256SUMS").read_bytes()
    verify = ["ssh-keygen", "-Y", "verify", "-f", signers, "-I", "release", "-n", rc.NAMESPACE,
              "-s", assets / "SHA256SUMS.sig"]
    subprocess.run(verify, input=manifest, check=True)
    rejected = subprocess.run(verify, input=manifest + b"changed", capture_output=True)
    rc.require(rejected.returncode != 0, "modified manifest accepted")
    subprocess.run(["sha256sum", "--strict", "--check", "SHA256SUMS"], cwd=assets, check=True)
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
    with tempfile.TemporaryDirectory() as directory:
        rehearse(rc.ROOT / "target/delivery", Path(directory))
