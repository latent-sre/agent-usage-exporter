"""Preview the v0.2 RC1 version edit. Never commit, tag, sign or publish."""
import argparse

import prerelease as rc

DEVELOPMENT = "0.2.0-dev"
CANDIDATE = "0.2.0-rc.1"
INPUTS = ("Cargo.toml", "Cargo.lock", "docs/openapi.json")
# A release branch by itself has none of these. Keep the application on
# development versions until all seven sections have landed together.
FEATURES = (
    "tests/history/opencode.rs", "src/quota/opencode.rs", "examples/opencode-load.py",
    "src/history/attribution.rs", "src/dashboard/activity.rs", "src/quota/forecast.rs",
    "src/history/statement.rs",
)


def prepare(root, *, apply):
    missing = [name for name in FEATURES if not (root / name).is_file()]
    rc.require(not missing, "missing candidate components: " + ", ".join(missing))
    edits = {}
    for name in INPUTS:
        path = root / name
        rc.require(path.is_file() and not path.is_symlink(), "expected a regular version file")
        text = path.read_text()
        rc.require(text.count(f'"{DEVELOPMENT}"') == 1, f"unexpected version in {name}")
        edits[path] = text.replace(f'"{DEVELOPMENT}"', f'"{CANDIDATE}"')
    if apply:
        for path, text in edits.items():
            path.write_text(text)
    print("Applied" if apply else "Preview", DEVELOPMENT, "→", CANDIDATE, *INPUTS)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apply", action="store_true", help="edit only the three version files")
    args = parser.parse_args()
    if args.apply and rc.output("git", "status", "--porcelain", "--untracked-files=no"):
        parser.error("start with a clean branch")
    tracked = rc.output("git", "ls-files", "-z", "--", *FEATURES).decode().split("\0")
    if set(FEATURES).difference(tracked):
        parser.error("missing candidate components in the Git index")
    try:
        prepare(rc.ROOT, apply=args.apply)
    except ValueError as error:
        parser.error(str(error))
