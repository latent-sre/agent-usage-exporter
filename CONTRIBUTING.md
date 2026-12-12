# Contributing

Run the [local preview](docs/preview.md) and `./ci/verify` from the root. The [stack check](examples/README.md) verifies the panel and both Collector outputs.

Start with a workflow from the [v0.1 release plan](docs/roadmap.md) or the [v0.2 proposal](docs/v0.2.md). Describe who needs it, what the source actually exposes and how to tell whether the result is correct. Capture the smallest synthetic example that distinguishes a correct implementation from a plausible wrong one.

## Branches and pull requests

Keep `main` releasable. Start a short-lived branch from the latest remote main for each change. Use a descriptive name such as `feat/claude-cache`, `fix/codex-replay`, `ci/static-build` or `docs/quickstart`.

```sh
git fetch origin
git switch --no-track -c fix/codex-replay origin/main
# Make the change and commit the intended files.
./ci/verify
git push -u origin HEAD
```

Open a Forgejo pull request against `main`. Describe operator impact and verification in the [PR template](.forgejo/pull_request_template.md). Resolve review findings, update the branch if the base changes, and wait for the current revision to pass. Prefer squash merge for a single change. Keep independently useful milestones as separate commits. Delete the topic branch after merge. Use a new PR for follow-up work or a revert.

To catch accidental direct pushes locally, optionally copy the [pre-push check](.githooks/pre-push) into an unused hooks directory. Check `git config --get core.hooksPath` and existing hooks first. For a standard clone without a custom hook, use the following commands.

```sh
hook=$(git rev-parse --git-path hooks/pre-push)
test ! -e "$hook" && install -m 755 .githooks/pre-push "$hook"
```

### Verification and private delivery

The [Forgejo workflow](.forgejo/workflows/verify.yml) runs on pull requests targeting `main`, pushes to `main` and manual dispatch. It uses a Linux amd64 Docker-compatible runner with the `docker` label, a pinned Node job image for the checkout and artifact actions, and the [repository Rust toolchain](rust-toolchain.toml). The job needs outbound access for tools, packages, actions and crates. It requires no provider account, registry write credentials or Docker socket in the job.

1. [Verification](ci/verify) checks formatting, Clippy and the locked synthetic suite.
2. [Packaging](ci/package-linux-amd64) repeats the tests in release mode for musl. It builds a single-layer Docker archive offline from that executable using umoci and Skopeo, then verifies the platform, unprivileged user, entrypoint, revision and binary bytes. To reproduce on Linux amd64, install rustup, a C toolchain, musl-tools, Python 3, umoci and Skopeo and run `./ci/package-linux-amd64`.
3. Only a successful push to `main` retains a private Actions artifact named `ai-exporter-linux-amd64-<commit>` for 14 days. Extract it into an empty directory and run `sha256sum -c SHA256SUMS` there. Check `REVISION` against the intended commit. The native tarball preserves executable permissions. The image archive is suitable for `docker load -i ai-exporter-linux-amd64.docker.tar`. These builds are unsigned development previews. Publishing a release or deploying a service requires separate authorization.

### Maintainer setup

Enable Actions and confirm an isolated runner is available under repository settings. Protect `main` against direct and forced pushes, including administrator pushes. Keep branch deletion disabled. Require an up-to-date branch and resolve blocking reviews. For a solo-maintained project, permit a maintainer to merge a passing PR without a second approver.

Require the actual successful PR check from the Forgejo status picker **after** it has run. A missing runner or a guessed check name can block every PR. Preserve the workflow filename, workflow name and job ID while protection refers to them. When changing a required check, run its replacement first and update the rule before removing the old job.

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
