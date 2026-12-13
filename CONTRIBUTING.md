# Contributing

Run the [local preview](docs/preview.md) and `./ci/verify` from the root. The [stack check](examples/README.md) verifies the panel and both Collector outputs.

Start with a workflow from the [v0.1 release plan](docs/roadmap.md) or the [v0.2 proposal](docs/v0.2.md). Describe who needs it, what the source actually exposes and how to tell whether the result is correct. Capture the smallest synthetic example that distinguishes a correct implementation from a plausible wrong one.

## Branches and pull requests

### v0.1 release work

Use the existing branch `release/v0.1` and [PR #5](https://github.com/latent-sre/agent-usage-exporter/pull/5) for **all remaining v0.1 milestones**. Keep this PR open through the release. Commit verified milestones locally, update the [roadmap](docs/roadmap.md) with its evidence and address review findings on this branch. Merge new work from `origin/main` when needed. Preserve other contributors’ commits and avoid force pushes. Push the accumulated commits once the private v0.1 candidate is complete.

```sh
git fetch origin
git switch release/v0.1
git merge --ff-only origin/release/v0.1
# Commit the intended changes and verify the milestone.
./ci/verify
# Keep local commits here until the private candidate is complete.
```

### Other changes

Keep `main` releasable. For work outside v0.1, start a short-lived branch from the latest remote main. Use a descriptive name such as `feat/claude-cache`, `fix/codex-replay`, `ci/static-build` or `docs/quickstart`.

```sh
git fetch origin
git switch --no-track -c fix/codex-replay origin/main
# Make the change and commit the intended files.
./ci/verify
git push -u origin HEAD
```

Open a GitHub pull request against `main`. Describe operator impact and verification in the [PR template](.github/pull_request_template.md). Resolve review findings, update the branch if the base changes, and wait for the current revision to pass. Prefer squash merge for a single change. Keep independently useful milestones as separate commits. Delete the topic branch after merge. Use a new PR for follow-up work or a revert.

To catch accidental direct pushes locally, optionally copy the [pre-push check](.githooks/pre-push) into an unused hooks directory. Check `git config --get core.hooksPath` and existing hooks first. For a standard clone without a custom hook, use the following commands.

```sh
hook=$(git rev-parse --git-path hooks/pre-push)
test ! -e "$hook" && install -m 755 .githooks/pre-push "$hook"
```

### Developer checks

Run `./ci/verify` with the pinned Rust toolchain. It checks formatting, Clippy across all targets, rustdoc including private items, and the synthetic tests. The exporter forbids unsafe code and rejects debug macros and unfinished implementations. Non-test builds also reject explicit `panic!`, `unwrap()` and `expect()` through Clippy. Return a safe error or report lost coverage when a provider sends unexpected data.

Run `./ci/lint` for the same workflow, shell and dependency checks as GitHub. It requires ShellCheck, actionlint, cargo-machete, cargo-deny and cargo-audit. On Linux amd64 with ShellCheck installed, use a new directory for the [checksum-pinned tools](ci/install-tools). This also installs Syft for packaging.

```sh
tools=$(mktemp -d)
./ci/install-tools "$tools/bin"
PATH="$tools/bin:$PATH" ./ci/lint
```

The [dependency policy](deny.toml) covers the application and its locked dependencies. Review a new license or registry before changing the allowlist. The unpublished root crate has no selected distribution license yet. The independent trial packages retain their own dependency checks. Cargo Audit fetches the current RustSec advisory database.

### Verification and private delivery

The [GitHub Actions workflow](.github/workflows/verify.yml) runs on PRs targeting `main`, pushes to `main`, version tags matching `v*`, manual dispatch and a weekly schedule. It uses GitHub-hosted Linux amd64 and arm64 runners and the [pinned Rust toolchain](rust-toolchain.toml). The workflow has read-only repository access. It needs no provider credentials or registry login.

Draft PRs report `Draft checks`. Marking a PR ready for review starts `Verify and package`. A new push to the same PR cancels its superseded run. The [scope check](ci/pr-scope) compares the **whole PR** with its base, including both sides of renames.

| Event | Checks |
|---|---|
| Draft changing only supported Markdown, the example dashboard or verification script | [Dashboard JSON, Python syntax and repository links](ci/check-content), plus whitespace and conflict markers |
| Other draft changes | Content checks, lint, dependency and license checks, formatting, Clippy, Rust documentation and tests |
| Ready for review, updates to a ready PR, missing base, main, version tag, manual or scheduled run | All developer checks, static Linux packaging, Docker smoke test and build metadata |

Run `./ci/check-content` offline to check the dashboard structure, Python syntax and inline local Markdown links, including simple heading anchors. It never runs example programs or follows external links. Use the [stack check](examples/README.md) for live panel behavior.

For a full build while the PR stays in draft, select **Actions → Exporter → Run workflow**, choose the topic branch and run it. For v0.1, the CLI equivalent is `gh workflow run verify.yml --ref release/v0.1`. The manual job leaves the merge check to the ready PR and uploads no artifacts.

CI caches Cargo downloads and compiled dependencies. Draft and full builds use separate compiled caches keyed by runner platform, toolchain, manifests, lockfile, Cargo configuration and CI inputs. CI removes the application from newly compiled caches before saving. Weekly verification skips the compiled cache.

1. [Linting](ci/lint) and [Rust verification](ci/verify) run the developer checks above. Full amd64 jobs also exercise direct and hybrid stores in [an isolated PostgreSQL cluster](ci/verify-postgres). The native arm64 packaging job runs for non-draft PRs and the full build triggers.
2. [Packaging](ci/package-linux) repeats the tests in release mode for musl. It [checks for embedded local paths](SECURITY.md#build-path-privacy) and compares the native archive against the tested executable. It builds a single-layer Docker archive from that executable using umoci and Skopeo, then verifies the platform, unprivileged user, entrypoint, revision and binary bytes. The hosted job loads the archive in Docker and runs the version command with a read-only filesystem and networking disabled.
3. [Build metadata](ci/build-metadata) uses Syft to inventory the application lockfile, including development and platform-specific dependencies. It excludes the separate trial graphs. The unsigned provenance file identifies the source revision, workflow run, compiler, target and artifact digests.
4. Successful pushes to `main` and version tags retain private Actions artifacts named `ai-exporter-linux-<arch>-<commit>` for amd64 and arm64 for 14 days. Extract it into an empty directory and run `sha256sum -c SHA256SUMS`. Compare `REVISION` with the intended commit. Use `docker load -i ai-exporter-linux-amd64.docker.tar` for the image or unpack the native tarball to preserve executable permissions. These are development builds. Publishing or deploying requires separate authorization.

To reproduce locally on Linux amd64, install rustup, a C toolchain, musl-tools, Python 3.11+, umoci, Skopeo and Syft. Run `./ci/verify`, `./ci/package-linux` and `./ci/build-metadata` on a clean checkout of the same revision. Packages appear in `target/delivery/<arch>/`. On a native arm64 host use the same packaging and metadata scripts with the arm64 Syft tool from `ci/install-tools NEW_DIRECTORY metadata`. An amd64 host with a configured arm64 musl cross-toolchain and qemu-aarch64 can run `./ci/package-linux arm64` and `./ci/build-metadata arm64` for an emulated smoke check. [Dependabot](.github/dependabot.yml) checks the application Cargo project, GitHub Actions and Docker weekly. Keep changes to historical trials intentional.

### Maintainer setup

The main branch requires pull requests with resolved discussions. A solo maintainer can merge without a second approver. GitHub allows merges while checks are pending or failing because the required status check list is empty. Review the results before merging. Keep action references pinned to full commit hashes.

## Adding a provider

1. Link the provider documentation and state the exact version, platform, entry point and signal tested. Separate documented behavior from local observations.
2. Specify discovery roots, permission needs, opt-ins, identity keys, archive behavior and whether categories overlap. Include quota scope, reset semantics and what is unknowable.
3. Supply **invented fixtures** with expected values independent of the parser. Cover partial records, revisions, duplicates across files, restarts and missing fields. Use no private source records, even in a private fork.
4. Map to the [accounting contract](docs/accounting.md) and [metrics catalog](docs/metrics.md). Document each new instrument’s source, units, labels, missing values, reset behavior and example in both outputs. Add no database-specific logic in adapters. Demonstrate the same totals and exclusions across storage modes and live versus replay paths.
5. Include a [privacy regression](SECURITY.md), a supported-version entry and an example of a safe diagnosis when the format changes.

## Documentation and review

Keep planned capabilities labeled. Link to a decision or contract instead of copying it. Record any compatibility break, migration, test command, expected result and actual result. For diagrams include a readable text explanation. Check relative links, Markdown rendering and parseable examples.

Run the [locked compatibility matrix](trials/compatibility/README.md) from its own directory. When changing readers, rerun the [isolated comparison](trials/parser-comparison/README.md) and check the shared wire assertions for each package. Keep experiments separate from production dependencies. Start with the [first export walkthrough](docs/telemetry.md). Document how to reproduce the fixture offline, the expected delta and the observed numbers at both outputs. Keep real verification data on the operator’s machine. See [open decisions](docs/decisions.md) before importing third-party code or granting distribution rights.

## Rust and dependency updates

Use the repository's [Rust pin](rust-toolchain.toml) for every package. When starting a package or refreshing dependencies, check the current stable release with `rustup check` and verify the active compiler with `rustc -Vv`. Update the pin after the new toolchain passes the affected tests.

Run `cargo update --dry-run --verbose` in each affected package. Check direct dependencies against upstream releases too, since Cargo respects the version ranges in each manifest. Review breaking changes and licenses. Keep Git dependencies at reviewed revisions. Document compatibility constraints with the evidence that would let us remove them.

Commit the tested lockfiles. Run `cargo fmt --check`, `cargo clippy --locked --all-features --all-targets -- -D warnings` and the relevant locked tests. Keep the two trial packages independent because their SQLite bindings differ.
