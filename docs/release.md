# Private release candidates

Agent Usage Exporter targets Linux amd64 and arm64. The first candidate is `v0.1.0-rc.1`. A version in the source tree does not establish that a package has been released. See the [changelog](../CHANGELOG.md) and [verification evidence](qualification.md#rc1-package-rehearsal).

## Install a private candidate

**Signing starts at `v0.2.0-rc.1`.** All private `v0.1.0-rc.N` builds use unsigned SHA-256 manifests. Their checksums detect mismatched or corrupted files. Anyone able to replace both the files and the manifest can change them together. Use the authenticated [private GitHub Releases page](https://github.com/latent-sre/agent-usage-exporter/releases) and check the approved tag commit independently.

Choose the version before downloading. In a new directory, download all assets with the authenticated GitHub CLI. Use GNU coreutils and stop on any failure.

### Unsigned v0.1.0 candidates

No signing key or trusted signers file is needed. For RC1 use the following commands.

```sh
set -eu
umask 077
gh release download v0.1.0-rc.1 --repo latent-sre/agent-usage-exporter
sha256sum --strict --check SHA256SUMS
test "$(cat VERSION)" = 0.1.0-rc.1
cat REVISION IMAGE
```

### Signed v0.2.0 candidates

Before downloading, obtain the maintainer's OpenSSH public key through a separately trusted channel and confirm its fingerprint. Put a single line containing `release`, a space and that public key in a protected allowed-signers file. Set `SIGNERS` to its absolute path. Require [signature verification](https://man.openbsd.org/ssh-keygen#Y) for every v0.2.0 candidate. Stop if the signature is missing or invalid.

```sh
set -eu
umask 077
gh release download v0.2.0-rc.1 --repo latent-sre/agent-usage-exporter
ssh-keygen -Y verify -f "$SIGNERS" -I release -n agent-usage-exporter-release \
  -s SHA256SUMS.sig < SHA256SUMS
sha256sum --strict --check SHA256SUMS
test "$(cat VERSION)" = 0.2.0-rc.1
cat REVISION IMAGE
```

### Run the verified files

Compare `REVISION` with the approved tag commit. The manifest covers the original native and Docker archives, both CycloneDX inventories, both provenance records, version, revision and the exact multi-platform registry digest. The architecture prefix on each downloaded SBOM and provenance file disambiguates the corresponding per-build filename.

For Linux amd64 use the following commands. Substitute `arm64` on Linux arm64.

```sh
mkdir candidate
tar -xzf ai-exporter-linux-amd64.tar.gz -C candidate
candidate/agent-usage-exporter --version
candidate/agent-usage-exporter demo
```

Expect the candidate version and 32 events totaling 33,511 synthetic tokens. Keep the directory together for the license notices and `ai-exporter` compatibility link. For a new profile, [preview and select session directories](preview.md#find-and-select-session-directories). Before switching an installed watch, run the [synthetic upgrade exercise](../examples/README.md#restart-recovery) and follow the [upgrade checks](preview.md#service-and-upgrade-checks).

Alternatively authenticate to the [private container registry](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry) with read access. Pull the exact registry digest recorded in the checked `IMAGE` file.

```sh
image=$(cat IMAGE)
docker pull "$image"
docker run --rm --network none --read-only --tmpfs /tmp:mode=1777,size=16m "$image" demo
```

For an offline install, load the verified `ai-exporter-linux-amd64.docker.tar` and use the local image name printed by Docker. The [Compose example](../examples/README.md#try-the-synthetic-month) uses a disposable dataset.

## Maintainer procedure

**Unverified against live release endpoints.** Keep the repository and package private. The [build workflow](../.github/workflows/verify.yml) retains artifacts for 14 days. It has read-only repository access and cannot publish. The [promotion tool](../packaging/prerelease.py) runs locally. It creates no tag and never needs a signing key in Actions.

Check package access **before tagging**. The following read-only checks require the owner account, [package metadata access](https://docs.github.com/en/rest/packages/packages#list-packages-for-the-authenticated-users-namespace) and a [stored Skopeo login](https://github.com/containers/skopeo/blob/main/docs/skopeo-login.1.md) for GHCR. They do not prove write access.

```sh
set -eu
test "$(gh api --hostname github.com user --jq .login)" = latent-sre
gh api --hostname github.com 'user/packages?package_type=container&per_page=1' --silent
skopeo login --get-login ghcr.io >/dev/null
```

If the metadata check returns 403 for missing scope, the owner can [refresh the CLI login](https://cli.github.com/manual/gh_auth_refresh) with `gh auth refresh --hostname github.com --scopes read:packages`. Separately, [authenticate for GHCR uploads](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry#authenticating-to-the-container-registry) with a classic token scoped to `write:packages`. Use a private credential store and feed secrets through standard input. Keep tokens out of command arguments, logs and the checkout. Missing registry login stops promotion before draft creation. Local preparation needs neither package permission nor a registry login.

1. Confirm authorization for the tag and private release. Merge the reviewed version change and confirm `main` passed verification. Check the candidate version, changelog, security policy, dependency review and [PR checks](../CONTRIBUTING.md#verification-and-private-delivery). Continue production monitoring in parallel. v0.1 has no fixed waiting period.
2. Use a clean checkout at the current main commit. Create and push the approved version tag at that exact commit. Wait for both architecture jobs in the **tag push** run. Use its numeric run ID as `RUN`. Rerun the whole workflow if necessary to keep both builds on one attempt.
3. Use Python 3.11+, Git, GNU coreutils, a GitHub CLI with asset digest support and Skopeo with OCI index support. The version in `Cargo.toml` determines which command applies. Use a new directory outside the checkout.

For private v0.1.0 candidates use the following command without signing options.

```sh
python3 -B packaging/prerelease.py "$RUN" "$HOME/rc1-check"
```

For v0.2.0 candidates use OpenSSH. Set `KEY` to a dedicated signing key or its agent-backed public key, and `SIGNERS` to the independent trust file. Keep both outside the checkout. Never reuse an infrastructure login key.

```sh
python3 -B packaging/prerelease.py "$RUN" "$HOME/v0.2-rc1-check" --key "$KEY" --signers "$SIGNERS"
```

Inspect `assets/` and run the matching install checks above against it. Both paths verify the repository, tag, workflow, artifact ZIP digests, checksums, revision, target, lock digest and provenance. Both assemble the two tested Docker archives into a multi-platform OCI index without rebuilding. Signed candidates also include a detached signature covering the manifest and its image digest.

4. For an approved publication, use the package owner account for GitHub CLI with release write and package read permissions, and authenticate Skopeo separately for GHCR package writes. Ensure exclusive control of the version tag and visibility during publication. Repeat the matching preparation command with a new output directory and add `--publish`. Keep both signing options for v0.2.0. This invocation repeats preparation, creates a draft, checks its asset digests, copies the OCI index and verifies the remote digest and private visibility before publishing the GitHub prerelease. It does not set a floating `latest` tag.

5. Repeat the consumer checks from a fresh directory. Keep the verified revision and digest in the release record. On failure, inspect both destinations before retrying. A private draft or pushed image can remain if a later step fails. The tool refuses an existing image tag. Never silently replace a candidate. Withdraw a faulty release under owner approval and use a new candidate version for corrected bytes.

Before public distribution, review third-party obligations, verify [private vulnerability reporting](../SECURITY.md#reporting-a-vulnerability) and make a separate publication decision. This procedure supports only private v0.1.0 and v0.2.0 release candidates.
