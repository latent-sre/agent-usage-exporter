# Privacy and security requirements

## Reporting a vulnerability

During private testing, use a restricted GitHub repository or advisory channel already shared with the maintainer and accessible only to the intended recipients. If no such channel exists, open a **contact request only** in the private repository and ask the owner to arrange a restricted GitHub discussion. Withhold vulnerability details until that channel exists. Anyone with repository access can see ordinary issues.

When the repository becomes public, the owner must enable and verify [GitHub private vulnerability reporting](https://docs.github.com/en/code-security/security-advisories/working-with-repository-security-advisories/configuring-private-vulnerability-reporting-for-a-repository). Once enabled, use **Security → Report a vulnerability**. This feature requires a public repository. Never use ordinary issues or pull requests to disclose a vulnerability.

Include the affected revision, installation mode, impact and a minimal synthetic reproduction. Never attach live transcripts, databases, credentials or unredacted diagnostics. The maintainer should confirm the affected versions, reproduce privately, add a regression test, prepare a fix and coordinate disclosure through GitHub. Replace affected candidates with a new version.

## Supported versions

Security fixes target the current private v0.1 candidate. Superseded development builds and experimental readers have no separate maintenance branch. The [local preview](docs/preview.md) uses synthetic fixtures. [Qualification notes](docs/qualification.md) distinguish those checks from installed CLI observations.

## Trust boundaries

| Boundary | Exposure | Required behavior |
| --- | --- | --- |
| Provider files → adapter | Prompts, code, credentials and arbitrary content | Limit readers to configured usage roots and the OS user's existing access. Avoid broad home-directory mounts and symlink escapes. Treat input as data |
| OTLP → receiver | Untrusted fields, identity, malformed messages and oversized requests | Make listeners opt-in. Validate client identity and payload bounds. Drop arbitrary attributes and content before persistence or logging |
| Operator statement → daily report API | Charges, subscriptions, credits, payments, net and comparison bounds | Every report bearer holder can read the configured totals for the fixed interval. Use a private statement file and omit it for audiences without financial access |
| Local records → shared database | Cross-account correlation and activity history | Sync only explicitly selected, normalized facts. Verify TLS, use restricted credentials and isolate reporting permissions |
| Scrape bearer → optional forecast API | Last observed ratios even after expiry, reset times, nanosecond observation times and backtest counts | Enable recording only if every scrape bearer holder may read this history. Keep one protected directory per account profile |
| Metrics, HTTP, CLI and support bundles → users | Sensitive labels, stack traces and excessive detail | Limit fields and response size. Redact errors. Separate diagnostic detail from public liveness |
| Config and release artifacts → installations | Secret leakage and supply-chain risk | Reference secrets through protected runtime configuration. Keep them out of command lines, examples, fixtures, Git, crash dumps and logs |

## Defaults

- No external analytics, mandatory login, automatic cloud uploads or online pricing fetch. A local install must work offline. Any optional quota query that contacts a provider must be disclosed and separately enabled.
- No prompt, response, command, tool argument, environment dump, transcript body, source code, raw email, account ID, repository URL or absolute user path in exported data. Do not persist raw payloads for replay.
- Use a positive list of typed fields and bounded labels. Opaque correlation keys are private accounting data. Avoid unsalted hashes of guessable names. Design cross-host identifier scope and rotation before enabling shared reconciliation.
- Prefer passive usage files and supported provider interfaces. Never scrape OAuth token stores. Preserve existing provider settings and interactive status lines.
- Bind locally by default. Protect local sockets against other users on a shared machine. Require scoped authentication and transport encryption for remote endpoints. Reject unsafe configurations at startup. Apply equivalent restrictions to HTTP and gRPC.
- Protect the local database, WAL, pending deliveries and backups with private file permissions. Use short-lived or externally managed secrets where available. Ensure deletion policies cover recovered backups and reconnecting peers.
- Do not permit unrestricted SQL or arbitrary path lookups through the API. Keep diagnostic commands separate from changes to provider settings.

## Deployment privacy

Prove local-only operation with outbound access disabled. For personal use, enable each integration separately. For shared deployments, preview the exact normalized fields leaving the machine. A future aggregate-only profile should exclude per-user and per-session detail before transmission, including identifiers in diagnostics. Evaluate organization-managed policies separately. A privacy profile may further restrict the defaults.

## Build path privacy

Source locations in Rust binaries can reveal the build user's home directory even after symbol stripping. Build from the checkout root so [Cargo configuration](.cargo/config.toml) loads the [compiler wrapper](ci/rustc-private) for both the application and its dependencies. It uses [Rust source path remapping](https://doc.rust-lang.org/rustc/remap-source-paths.html) for object files. Diagnostics and local development caches can retain the original paths. Keep those private.

Run `./ci/check-paths target/release/agent-usage-exporter` before installing a local release. The [Linux package job](ci/package-linux) runs the same check before archiving. It rejects known build roots and common home paths without printing a match. It then compares both packaged executables with the checked binary. If the check fails, examine compiler wrapper overrides and build flags, rebuild in a fresh target directory and repeat the check. Treat old archives as unchecked. This check only covers recognizable paths. Continue to check for credentials and private data separately.

## Release tests

Inject unique synthetic markers into nested attributes, labels, payloads, filenames and errors. Inspect the resulting databases, queues, logs, diagnostic bundles, HTTP responses, Prometheus samples and decoded OTLP output. No marker may reach an unauthorized destination, including on rejected requests and crashes.

Test unauthorized and cross-account requests, forged labels, malformed compression, excessive series, symlink traversal, certificate failure, a full local disk and remote endpoint failure. Verify the synthetic demo produces no unexpected egress. Record tested limits and residual risk.
