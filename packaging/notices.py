"""Assemble license and notice texts from the locked Cargo target graph."""
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def texts(pkg, tonic):
    root = Path(pkg["manifest_path"]).parent
    files = []
    for entry in sorted(root.iterdir()):
        if entry.name.lower().startswith(("license", "licence", "notice", "copyright", "copying")):
            files.extend(sorted(entry.rglob("*")) if entry.is_dir() else [entry])
    # Some crates leave the workspace license at the repository root.
    if not files and pkg["license"] == "Apache-2.0":
        files = [ROOT / "LICENSE"]
    if not files and pkg["name"] == "tonic-prost" and pkg["license"] == "MIT":
        if (pkg["repository"], pkg["version"]) == (tonic["repository"], tonic["version"]):
            files = [Path(tonic["manifest_path"]).parent / "LICENSE"]
    for file in files:
        if file.is_file():
            yield file.read_text(encoding="utf-8").strip()


def main(target):
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", target,
    ], cwd=ROOT))
    packages = metadata["packages"]
    tonic = next(p for p in packages if p["name"] == "tonic")
    by_text = {}
    for pkg in sorted(packages, key=lambda p: p["id"]):
        if pkg["id"] == metadata["resolve"]["root"]:
            continue
        name = f'{pkg["name"]} {pkg["version"]} ({pkg["license"]})'
        notices = list(texts(pkg, tonic))
        if not notices or not all(notices):
            raise SystemExit(f"Review missing license text for {name}")
        for text in notices:
            by_text.setdefault(text, []).append(name)
    print("Third-party notices for the Cargo target graph, including build dependencies.")
    print("License alternatives are preserved. See also RUST-COPYRIGHT.html and MUSL-COPYRIGHT.")
    for text, crates in by_text.items():
        print("\n" + "=" * 72)
        print("\n".join(crates))
        print("\n" + text)


if __name__ == "__main__":
    main(sys.argv[1])
