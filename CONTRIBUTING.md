# Contributing

Run the [local preview](docs/preview.md) and `cargo test --locked --all-features` from the root. The [stack check](examples/README.md) verifies the panel and both Collector outputs.

Start with a workflow from the [v0.1 release plan](docs/roadmap.md) or the [v0.2 proposal](docs/v0.2.md). Describe who needs it, what the source actually exposes and how to tell whether the result is correct. Capture the smallest synthetic example that distinguishes a correct implementation from a plausible wrong one.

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
