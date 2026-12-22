# Release candidates

Agent Usage Exporter targets Linux amd64 and arm64. See the [releases](https://github.com/latent-sre/agent-usage-exporter/releases), [changelog](../CHANGELOG.md) and [verification evidence](qualification.md).

## Install a verified candidate

**Dedicated Ed25519 signing starts at `v0.3.0-rc.1`.** All v0.1.0 and v0.2.0 candidates use unsigned SHA-256 manifests. Checksums detect corruption. Anyone able to replace both an archive and its checksum can change them together. Confirm the approved commit and manifest independently.

Use a new directory and stop on any failure. The public helper performs its own complete inventory check. For older or signed releases run the matching download block and the complete inventory check in the same shell.

### Public v0.2 RC3 download

The [RC3 prerelease](https://github.com/latent-sre/agent-usage-exporter/releases/tag/v0.2.0-rc.3) is available without credentials. For an earlier build use the [RC2 procedure](#unsigned-private-candidates). Obtain the approved 40-character Git revision and 64-character SHA-256 digest of `SHA256SUMS` from an independently trusted copy of the [RC3 release record](qualification.md#public-v020-rc3-release). A digest from the download alone cannot establish its origin.

Use a trusted checkout at the approved revision with Python 3.11+ and GNU coreutils. Set `REVISION` and `MANIFEST` to those two pins. From the checkout root, run the following commands.

```sh
set -eu
: "${REVISION:?Set the approved revision}" "${MANIFEST:?Set the approved SHA-256 digest}"
test "$(git rev-parse HEAD)" = "$REVISION"
test -z "$(git status --porcelain -- packaging Cargo.toml)"
verify="$PWD/packaging/rehearse.py"
mkdir -m 700 rc3-download
cd rc3-download
python3 -B "$verify" --download-public "$REVISION" "$MANIFEST"
```

The [download helper](../packaging/rehearse.py) uses GitHub's public release URLs without a token. It checks the manifest pin before requesting the eleven fixed filenames, then verifies every file, the revision, version and public registry name. A failed check can leave a partial directory. Stop and use a new directory for a retry. After a successful check go to [Run the verified files](#run-the-verified-files). The public image uses `ghcr.io/latent-sre/agent-usage-exporter-public`. No registry login is needed.

### Unsigned private candidates

Use an authenticated GitHub CLI in an empty directory. Set `version` to the approved version without the leading `v`. Keep a trusted copy of the release record separate from the downloaded assets. The default is [v0.2 RC2](qualification.md#private-v020-rc2-release). For a later candidate, independently verify its tag revision and manifest hash before adding a matching case.

```sh
set -eu
umask 077
version=0.2.0-rc.2
case "$version" in
  0.2.0-rc.2)
    revision=f11616f1b026699448fc8233da188fb471a4be29
    manifest=23ed8c54434077eb76b75b623451997e8d8acc2222d164d8564c6d1c04dd6bb0
    ;;
  0.2.0-rc.1)
    revision=f8ef2ce46dd01d5a1984c6074b9bd26a9119e665
    manifest=28a5642612226616ced52d9ce6a4c32c80a15b1b94eba478b2631e0b58f20a43
    ;;
  0.1.0-rc.1)
    revision=41b9b9190cc7ecbaceb1de1b05eeacc3ba6b8e21
    manifest=54ca81a422a3690f44e26b7e897cc696a5adf9ad61efda3c72aebe6564c13846
    ;;
  *) echo "No verified release record for this version" >&2; exit 1 ;;
esac
gh release download "v$version" --repo latent-sre/agent-usage-exporter
printf '%s  SHA256SUMS\n' "$manifest" | sha256sum --strict --check -
test "$(cat REVISION)" = "$revision"
```

Continue with the [complete inventory check](#complete-inventory-check). Compare the verified `IMAGE` with the record for [v0.2 RC2](qualification.md#private-v020-rc2-release), [v0.2 RC1](qualification.md#private-v020-rc1-release) or [v0.1 RC1](qualification.md#private-rc1-release). The release notes describe the upgrade requirements for each version.

### Signed v0.3.0 candidates

Before downloading, obtain the dedicated Ed25519 public key from `latent-sre`. Compare its full SHA256 fingerprint **in person or by calling the maintainer on an independently known number**. Do not take the expected fingerprint from the release assets. Set `PUBLIC_KEY` to the protected public key path, `EXPECTED_FINGERPRINT` to the separately confirmed value and `SIGNERS` to a new absolute path in a private directory. No production fingerprint has been issued in this repository. Require [signature verification](https://man.openbsd.org/ssh-keygen#Y) for every v0.3.0 candidate. Stop if the signature is missing or invalid.

```sh
set -eu
umask 077
test -n "$EXPECTED_FINGERPRINT"
awk 'NR > 1 || $1 != "ssh-ed25519" {exit 1} END {if (NR != 1) exit 1}' "$PUBLIC_KEY"
actual=$(ssh-keygen -lf "$PUBLIC_KEY" -E sha256)
test "$(printf '%s\n' "$actual" | awk '{print $2}')" = "$EXPECTED_FINGERPRINT"
(set -C && printf 'release %s\n' "$(cat "$PUBLIC_KEY")" > "$SIGNERS")
version=0.3.0-rc.1
gh release download "v$version" --repo latent-sre/agent-usage-exporter
ssh-keygen -Y verify -f "$SIGNERS" -I release -n agent-usage-exporter-release \
  -s SHA256SUMS.sig < SHA256SUMS
```

### Complete inventory check

For older private builds and signed candidates, verify every required file before extracting an archive or pulling an image. Checking only the names listed in a manifest would miss an omitted file.

```sh
sums=$(sha256sum IMAGE REVISION VERSION \
  ai-exporter-linux-amd64.docker.tar ai-exporter-linux-amd64.tar.gz \
  ai-exporter-linux-arm64.docker.tar ai-exporter-linux-arm64.tar.gz \
  amd64-provenance.json amd64-sbom.cdx.json arm64-provenance.json arm64-sbom.cdx.json)
printf '%s\n' "$sums" | cmp - SHA256SUMS
test "$(cat VERSION)" = "$version"
test "$(cat REVISION)" = "$(gh api "repos/latent-sre/agent-usage-exporter/commits/tags/v$version" --jq .sha)"
grep -Ex 'ghcr\.io/latent-sre/agent-usage-exporter@sha256:[0-9a-f]{64}' IMAGE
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

Check the candidate version and [expected demo totals](../examples/README.md#try-the-synthetic-month). Keep the directory together for the license notices and `ai-exporter` compatibility link. For a new profile, [preview and select session directories](preview.md#find-and-select-session-directories). Before switching an installed watch, run the [two-version checkpoint exercise](../examples/systemd/README.md#rehearse-an-upgrade-and-rollback) and follow the [upgrade checks](preview.md#service-and-upgrade-checks).

Public RC3 images support anonymous pulls. For a private package, authenticate to the [private container registry](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry) with read access. Pull the exact registry digest recorded in the checked `IMAGE` file.

```sh
image=$(cat IMAGE)
docker pull "$image"
docker run --rm --network none --read-only --tmpfs /tmp:mode=1777,size=16m "$image" demo
```

For an offline install, load the verified `ai-exporter-linux-amd64.docker.tar` and use the local image name printed by Docker. The [Compose example](../examples/README.md#try-the-synthetic-month) uses a disposable dataset.

## Maintainer procedure

The [build workflow](../.github/workflows/verify.yml) retains artifacts for 14 days. A tag builds packages. Only a separate owner dispatch of [Release candidate](../.github/workflows/release.yml) from `main` can promote a public v0.2 build. The original actor and any rerun actor must be the repository owner. The workflow uses the temporary GitHub token for asset and package writes. It never changes repository or package visibility.

### Public RC3 checklist

1. Check the [public distribution review](roadmap.md#6-package-benchmark-and-qualify-upgrades), retained history, licensing, support scope and [private reporting channel](../SECURITY.md#reporting-a-vulnerability). Review [branch rules and bypass lists](../CONTRIBUTING.md#maintainer-setup). Obtain explicit owner authorization before tagging, staging or announcing. An image pushed to an already public package is immediately downloadable even while the GitHub release is a draft.
2. Check the candidate version and release notes. Confirm both native jobs on the reviewed `main` commit and repeat the [offline rehearsal](#offline-v02-rehearsal). For a read-only preflight use **Actions → Release candidate** on `main`, specify the exact `public_tag` and leave `tag_run` blank. The preflight checks repository visibility, private reporting, registry access and tag availability. It cannot prove write permission.

```sh
TAG=v0.2.0-rc.3
gh workflow run release.yml --ref main -f public_tag="$TAG"
```

3. Push the approved tag at that exact commit. Wait for the **Exporter** tag push run and set `RUN` to its numeric ID. Both **Verify and package** and **Native Linux arm64 package** must pass on the same attempt. Rerun the whole build if needed. From a clean checkout of the tag, assemble and inspect the build locally without publishing.

```sh
: "${RUN:?Set the tag push run ID}"
python3 -B packaging/prerelease.py "$RUN" "$HOME/rc3-check" --public-tag "$TAG"
```

4. **Stage** the GitHub draft and upload the two-platform image only with approval for public distribution. Retain the workflow summary's revision, manifest SHA-256 and image digest. The workflow checks the uploaded draft files against the verified tag artifacts and refuses an existing image version.

```sh
gh workflow run release.yml --ref main -f tag_run="$RUN" -f public_tag="$TAG"
```

5. Inspect the new package `ghcr.io/latent-sre/agent-usage-exporter-public`. [GHCR starts new packages as private](https://docs.github.com/en/packages/learn-github-packages/configuring-a-packages-access-control-and-visibility). The owner must check all its versions and make a separate decision to make that package public. This is irreversible. Leave the original `agent-usage-exporter` package alone. Existing public packages need no visibility change. Confirm the staged digest can be read anonymously.
6. **Announce** the exact draft with the same inputs and `finish_draft=true`. This reruns assembly and checks the tag, attempt, draft assets, repository, reporting channel and anonymous registry digest. It cannot push an image or replace an asset. It publishes a prerelease without changing the latest stable release.

```sh
gh workflow run release.yml --ref main -f tag_run="$RUN" -f public_tag="$TAG" -f finish_draft=true
```

7. Verify both independent Linux download jobs. Each compares the source revision with the tag, checks the manifest from promotion, downloads all files without credentials, pulls the public image by digest and runs both demos. Share the verified pins through an independent channel. Record results and update the download instructions only after success.

**Recovery.** If staging fails, inspect the draft and registry first. Use the finish operation only for an exact draft and complete image. Keep the original tag, run, assets and Skopeo version. The [recovery restrictions](#recover-an-unsigned-private-draft) on changes to `main` apply to both channels. Stop on any mismatch. Do not replace uploaded bytes or reuse an existing version. Withdrawal requires separate owner approval. For installed systems, [restore the previous binary, configuration and matching checkpoints](../examples/systemd/README.md#rehearse-an-upgrade-and-rollback).

### Owner dispatch for unsigned candidates

This legacy path requires a private repository and a private package. Leave the public tag field blank.

1. Confirm authorization for the private release and check the version, changelog and successful `main` build. Use a clean checkout. Check the registry first with **Actions → Release candidate → Run workflow** on `main` and leave the tag run field empty. The equivalent CLI invocation is `gh workflow run release.yml --ref main`. Confirm the promotion job ran and passed. This checks access without writing a release or image. Only a successful upload proves write permission.
2. Push the approved version tag at the exact successful `main` commit. Wait for both native architecture jobs in the **Exporter** tag push run. Use its numeric ID as `RUN`. Rerun the entire build if necessary so both artifacts come from the same attempt.
3. Prepare the [local verification](#local-verification-and-promotion) without publishing. Inspect the revision, assets and recorded digest. To publish, run `gh workflow run release.yml --ref main -f tag_run="$RUN"` or enter the same run ID in the workflow form. Supplying an ID authorizes publication of that verified build.
4. Confirm both independent download jobs succeed. On native Linux amd64 and arm64 they validate the release checksums and revision, pull GHCR by digest and run both demos. Verify the [consumer download](#unsigned-private-candidates) with a separate authenticated client.

The promotion job uses the repository's [temporary GitHub token](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry#authenticating-in-a-github-actions-workflow) with artifact read, release write and package write permissions. It checks for denied anonymous pulls, checks existing authenticated tags and refuses to replace an image version. It verifies draft asset digests before copying the two-platform OCI index. The remote digest, authenticated registry access, denial of anonymous pulls and private repository visibility must all pass before announcing the prerelease. The download jobs use read-only tokens. No personal package token or signing key is stored in Actions.

On a failure, check for a partial draft or uploaded image before retrying. Do not overwrite a version. A failed consumer check after publication requires review of both destinations. Withdraw faulty releases only with owner approval.

### Recover an unsigned private draft

If an upload succeeded but publication stopped, keep the tag and image unchanged. Inspect the draft and the original tag run. Compare the downloaded files with a fresh local assembly. Use the same Skopeo version as the promotion runner. Different versions can encode the OCI index differently. In the RC1 trial, Ubuntu 24.04 Skopeo 1.13.3 reproduced all 12 draft files exactly. A local 1.21.0 development build changed `IMAGE` and its checksum. The native and Docker archives matched in both cases.

For an existing matching draft **and** a complete registry upload, use the original tag run ID with the explicit recovery operation.

```sh
gh workflow run release.yml --ref main -f tag_run="$RUN" -f finish_draft=true
```

Recovery performs no image push or asset upload. It checks that the tag is an ancestor of current main, with changes allowed only to the promotion workflow, tool, tests and this procedure. It verifies the original artifact and draft digests, authenticated registry access, denied anonymous access, private repository and exact uploaded image digest before marking the draft as a prerelease. Missing files, a moved tag, changed application or build workflow, and mismatched digests must stop publication. The read-only jobs compare the downloaded revision with the tag commit.

### Local verification and promotion

Local verification needs Python 3.11+, Git, GNU coreutils, an authenticated GitHub CLI with asset digest support and Skopeo with OCI index support. Use a new directory outside the checkout. The [promotion tool](../packaging/prerelease.py) supports local publication for **private** candidates. Public staging and announcement require the owner workflow above. Use the local path for signed candidates starting at v0.3.0 RC1.

For local publication only, check package access **before tagging**. The following read-only checks require the owner account, [package metadata access](https://docs.github.com/en/rest/packages/packages#list-packages-for-the-authenticated-users-namespace) and a [stored Skopeo login](https://github.com/containers/skopeo/blob/main/docs/skopeo-login.1.md) for GHCR. They do not prove write access.

```sh
set -eu
test "$(gh api --hostname github.com user --jq .login)" = latent-sre
gh api --hostname github.com 'user/packages?package_type=container&per_page=1' --silent
skopeo login --get-login ghcr.io >/dev/null
```

If the metadata check returns 403 for missing scope, the owner can [refresh the CLI login](https://cli.github.com/manual/gh_auth_refresh) with `gh auth refresh --hostname github.com --scopes read:packages`. Separately, [authenticate for GHCR uploads](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry#authenticating-to-the-container-registry) with a classic token scoped to `write:packages`. Use a private credential store and feed secrets through standard input. Keep tokens out of command arguments, logs and the checkout. Missing registry login stops promotion before draft creation. Local preparation needs neither package permission nor a registry login.

1. Confirm authorization for the tag and private release. Merge the reviewed version change and confirm `main` passed verification. Check the candidate version, changelog, security policy, dependency review and [PR checks](../CONTRIBUTING.md#verification-and-delivery). Continue production monitoring in parallel. v0.1 has no fixed waiting period.
2. Use a clean checkout at the current main commit. Create and push the approved version tag at that exact commit. Wait for both architecture jobs in the **tag push** run. Use its numeric run ID as `RUN`. Rerun the whole workflow if necessary to keep both builds on one attempt.
3. Use Python 3.11+, Git, GNU coreutils, a GitHub CLI with asset digest support and Skopeo with OCI index support. The version in `Cargo.toml` determines which command applies. Use a new directory outside the checkout.

For private v0.1.0 and v0.2.0 candidates use the following command without signing options.

```sh
python3 -B packaging/prerelease.py "$RUN" "$HOME/v0.2-rc2-check"
```

For v0.3.0 candidates use OpenSSH. Set `KEY` to a dedicated signing key or its agent-backed public key, and `SIGNERS` to the independent trust file. Keep both outside the checkout. Never reuse an infrastructure login key.

```sh
python3 -B packaging/prerelease.py "$RUN" "$HOME/v0.3-rc1-check" --key "$KEY" --signers "$SIGNERS"
```

Inspect `assets/` and run the matching install checks above against it. Both paths verify the repository, tag, workflow, artifact ZIP digests, checksums, revision, target, lock digest and provenance. Both assemble the two tested Docker archives into a multi-platform OCI index without rebuilding. Signed candidates also include a detached signature covering the manifest and its image digest.

4. For an approved local publication, use the package owner account for GitHub CLI with release write and package read permissions, and authenticate Skopeo separately for GHCR package writes. Ensure exclusive control of the version tag and visibility during publication. Repeat the matching preparation command with a new output directory and add `--publish`. Keep both signing options for v0.3.0. This invocation repeats preparation, creates a draft, checks its asset digests, copies the OCI index and verifies the remote digest and private visibility before publishing the GitHub prerelease. It does not set a floating `latest` tag.

5. Repeat the consumer checks from a fresh directory. Keep the verified revision and digest in the release record. On failure, inspect both destinations before retrying. A private draft or pushed image can remain if a later step fails. The tool refuses an existing image tag. Never silently replace a candidate. Withdraw a faulty release under owner approval and use a new candidate version for corrected bytes.

Before public distribution, review third-party obligations, verify [private vulnerability reporting](../SECURITY.md#reporting-a-vulnerability) and make a separate publication decision. The [public RC3 checklist](#public-rc3-checklist) is separate from local private publication.

## Prepare the v0.2 version

Start from a clean, short-lived branch of the approved main revision. Specify the exact target without a leading `v`. For example, to advance a v0.2 RC1 checkout to RC2, run

```sh
candidate=0.2.0-rc.2
python3 -B packaging/prepare_candidate.py --candidate "$candidate"
python3 -B packaging/prepare_candidate.py --candidate "$candidate" --apply
git diff -- Cargo.toml Cargo.lock docs/openapi.json
./ci/verify
```

The [preparation tool](../packaging/prepare_candidate.py) checks the seven feature markers and the exporter version in the manifest, lockfile and OpenAPI document before writing. RC1 requires `0.2.0-dev`. Later candidates require the immediately preceding number. A repeated target, skipped number, different release line or inconsistent version stops the edit. Omitting the target keeps the original RC1-only behavior.

Review the three edits, add the candidate’s own changelog section and submit the branch for owner approval. Repeat qualification on the resulting main commit. Version preparation creates no tag, release or deployment. Record the independently verified manifest hash and image digest after the authorized tag build and private promotion.

## Offline v0.2 rehearsal

On a clean candidate checkout with the tools in [Contributing](../CONTRIBUTING.md#verification-and-delivery), build both architectures at the same revision. Use native runners or the documented musl cross-toolchain and QEMU. Retain each `target/delivery/<arch>` directory including its checksum file. Run the following on a compatible Linux host with OpenSSH signing support and both native or emulated targets.

```sh
python3 -B packaging/rehearse.py --public
```

Omit `--public` to rehearse the legacy private package name. The [rehearsal](../packaging/rehearse.py) checks local provenance and checksums, then assembles both Docker archives into a local OCI index. A separate consumer recomputes the eleven-file manifest before extracting either demo. For v0.2 this exercises the unsigned release path. For v0.3 the rehearsal additionally creates two disposable identities, verifies a simulated fingerprint and rejects a changed manifest and substitute signer. It needs no registry login and creates no tags or uploads. The [earlier signed rehearsals](qualification.md#v02-combined-rehearsal) remain historical evidence. They do not establish trust in a production key.
