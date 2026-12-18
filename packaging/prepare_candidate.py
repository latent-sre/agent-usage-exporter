"""Preview one v0.2 candidate increment. Never commit, tag, sign or publish."""
import argparse
import json
import re
import tomllib

import prerelease as rc

FIRST_CANDIDATE = "0.2.0-rc.1"
PACKAGE = "agent-usage-exporter"
INPUTS = ("Cargo.toml", "Cargo.lock", "docs/openapi.json")
# A release branch by itself has none of these. Keep the application on
# development versions until all seven sections have landed together.
FEATURES = (
    "tests/history/opencode.rs", "src/quota/opencode.rs", "examples/opencode-load.py",
    "src/history/attribution.rs", "src/dashboard/activity.rs", "src/quota/forecast.rs",
    "src/history/statement.rs",
)


def previous_version(candidate):
    match = re.fullmatch(r"0\.2\.0-rc\.([1-9][0-9]*)", candidate)
    rc.require(match, "expected a v0.2 candidate such as 0.2.0-rc.2")
    number = int(match[1])
    return "0.2.0-dev" if number == 1 else f"0.2.0-rc.{number - 1}"


def version_in(name, text):
    if name == "docs/openapi.json":
        return json.loads(text)["info"]["version"]
    package = tomllib.loads(text)["package"]
    packages = [package] if name == "Cargo.toml" else package
    version, = (p["version"] for p in packages if p["name"] == PACKAGE and "source" not in p)
    return version


def prepare(root, *, apply, candidate=FIRST_CANDIDATE):
    previous = previous_version(candidate)
    missing = [name for name in FEATURES if not (root / name).is_file()]
    rc.require(not missing, "missing candidate components: " + ", ".join(missing))
    edits = {}
    for name in INPUTS:
        path = root / name
        rc.require(path.is_file() and not path.is_symlink(), "expected a regular version file")
        text = path.read_text()
        # Validate the actual package/API field on both sides of the edit.
        # Preserve formatting and refuse to touch an unrelated matching string.
        old = f'"{previous}"'
        updated = text.replace(old, f'"{candidate}"', 1)
        try:
            valid = (text.count(old) == 1 and version_in(name, text) == previous
                     and version_in(name, updated) == candidate)
        except (KeyError, TypeError, ValueError):
            valid = False
        rc.require(valid, f"unexpected version in {name}, expected {previous}")
        edits[path] = updated
    if apply:
        for path, text in edits.items():
            path.write_text(text)
    print("Applied" if apply else "Preview", previous, "→", candidate, *INPUTS)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", default=FIRST_CANDIDATE,
                        help="exact next version without v (default: %(default)s)")
    parser.add_argument("--apply", action="store_true", help="edit only the three version files")
    args = parser.parse_args()
    if args.apply and rc.output("git", "status", "--porcelain", "--untracked-files=no"):
        parser.error("start with a clean branch")
    tracked = rc.output("git", "ls-files", "-z", "--", *FEATURES).decode().split("\0")
    if set(FEATURES).difference(tracked):
        parser.error("missing candidate components in the Git index")
    try:
        prepare(rc.ROOT, apply=args.apply, candidate=args.candidate)
    except ValueError as error:
        parser.error(str(error))
