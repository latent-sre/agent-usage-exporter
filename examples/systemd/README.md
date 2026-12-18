# Keep file collection running through logout

For a Linux operator whose CLI sessions live in a private home directory, the [watch template](ai-exporter-watch@.service) starts one exporter from the system manager at boot. The process runs as the existing unprivileged account. Other user services keep their own login behavior. [Lingering](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html#enable-linger) would also keep the whole user manager running.

Choose the [user unit](ai-exporter-user.service) instead when login unlocks the home directory. The [dedicated service account](ai-exporter.service) suits native loopback OTLP without access to personal files. All three modes require one writer per state directory and one listener per port.

## Exercise without installing

Run from the repository root as an ordinary user on Linux with Python 3.10+, systemd tools, Bubblewrap and unprivileged namespaces.

```sh
cargo build --locked --release
python3 examples/systemd/check.py --offline-seconds 180
```

The [exercise](check.py) verifies the unit and boot-target links in temporary storage. It discovers 375 matching files and two missing roots, previews and applies a Claude watch, and runs doctor. It runs the exporter in an isolated network and filesystem with a read-only synthetic watch root, private state, and a separate writable fixture path for the producer. The source becomes inaccessible while the process stays alive. Expect readiness 503, liveness 200, and a single +80 after restoring access despite duplicate rows. A forced process exit, one offline append and a restart must leave the live baseline at zero. The next 256 appends must add 20,480 live output tokens. Finally it restores and compares the exact original configuration.

The probe prints CPU as a share of one core, process peak RSS and Linux `rchar`/`wchar` deltas for idle, outage and burst windows. The byte counts include socket and other system calls. Timing includes polling. The process runs directly under the harness. Actual system-manager sandboxing, logout and reboot require the host checks below.

## Rehearse an upgrade and rollback

Run the exercise from a current checkout on Linux with the same prerequisites as above. Extract the [verified archives](../../docs/release.md#run-the-verified-files) for the current and replacement versions in separate private directories. Set `old` and `new` to their absolute executable paths. For example, with both releases extracted under a private `releases` directory in your home directory, run

```sh
old="$HOME/releases/v0.1.0-rc.1/agent-usage-exporter"
new="$HOME/releases/v0.2.0-rc.2/agent-usage-exporter"
python3 examples/systemd/check.py --upgrade-from "$old" --binary "$new" --offline-seconds 1
```

For a functional check of arm64 packages on an amd64 host, set both paths to the extracted arm64 binaries and supply a static QEMU user-mode executable. The harness mounts only that executable in addition to the two binaries and runs both versions through it. Keep emulated timing and memory figures separate from native performance measurements.

```sh
python3 examples/systemd/check.py --upgrade-from "$old" --binary "$new" --offline-seconds 1 \
  --emulator "$(command -v qemu-aarch64)"
```

The exercise requires two different versions. It runs each writer separately with the same read-only synthetic watch root and private settings. Your installed service and actual provider files stay outside the sandbox.

| Phase | What the exercise checks |
| --- | --- |
| Previous binary | Run discovery, configuration and `doctor` using the previous binary. Establish the 375-file baseline, lose access, recover one 80-token increment from duplicate rows and force the writer to exit with SIGKILL. Copy the complete stopped checkpoint including any SQLite sidecars. |
| Candidate | Run the candidate’s `doctor` against the saved configuration. Append 80 while offline. Expect 80 recovered, zero live and then 20,480 live from 256 fresh rows. Stop the candidate and preserve its state separately. |
| Restored binary | Restore the previous checkpoint to its original path. Expect 20,560 recovered and zero live. Append the same new 80-token request twice and expect a single increment. Verify the original configuration after rollback. |

**Recovery counters can overlap after a rollback.** The restored checkpoint predates the offline append and the entire burst. Its recovery total includes work that the candidate already saw. Keep recovery separate from live counters and reconcile historical usage with the [ledger](../../docs/history.md). This trial covers live checkpoints. Database upgrades and hybrid delivery have [different rollback requirements](../../docs/history.md#upgrading-history).

## Measured behavior

On 2026-12-12 the Linux amd64 release binary from `55e6d06` watched 375 synthetic files at one-second intervals. One run under systemd 259 tools and Bubblewrap measured 0.80% of one core over five idle seconds, with 248,120 bytes read and 32 written. During 180 seconds without source access it measured 0.17%, zero bytes read and 3,770 written. The highest sampled peak RSS was 14,712 KiB. Recovery credited one +80 and the forced restart produced no live spike. The +20,480 burst appeared within 1.01 seconds, including polling. These short samples are workload-specific, with CPU resolution limited to clock ticks.

## Prepare a watch instance

The template expects a local non-root account with a conventional name, home at `/home/ACCOUNT` available at boot, the [private profile](../../docs/preview.md#private-configuration-and-diagnostics) at `~/.config/ai-exporter/exporter.toml` and an existing private state directory at `~/.local/state/ai-exporter`. Set `state_dir` to its absolute path. Use a dedicated config directory, mode 0700, mode 0600 files, and a scrape bearer file readable by the service account. Keep the scraper's matching credential private. Preserve the existing state, paths and credentials across the switch.

[Systemd filesystem isolation](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#ProtectHome=) hides homes and user runtime directories, then exposes the config read-only and the state directory writable. Select only existing session directories. Bind the directories at their original absolute paths so the exporter retains its checkpoint identities. Check that the account owns the state directory, all mount paths resolve without symlinks and the selected directories contain no sign-in stores. Avoid binding an entire home or provider configuration tree. If a bound directory is replaced, restart to bind the new directory.

The existing units use the compatibility name. Install the verified, root-owned `agent-usage-exporter` and its relative `ai-exporter` link together in `/usr/local/bin`, or install the executable there as `ai-exporter`. From the repository root, as the source owner, check the profile and stage the template. Review any existing installation before replacing files.

```sh
account=$(id -un)
unit="ai-exporter-watch@$account.service"
/usr/local/bin/ai-exporter doctor --config "$HOME/.config/ai-exporter/exporter.toml"
sudo install -o root -g root -m 0644 examples/systemd/ai-exporter-watch@.service /etc/systemd/system/
sudo systemctl edit "$unit"
```

Add an instance override for **each** configured watch root. Here is an example for two roots. Replace the paths with the ones in the TOML file. Add separate read-only bindings for any other required files under the masked home.

```ini
[Service]
BindReadOnlyPaths=/home/%i/.claude/projects
BindReadOnlyPaths=/home/%i/.codex/sessions
```

## Switch and verify

Schedule a quiet interval. A restart resets the live counters. Identify the current user unit first. These commands assume it is enabled as `ai-exporter.service`. If yours has another name, use it consistently.

```sh
sudo systemctl daemon-reload
sudo systemd-analyze verify "$unit"
systemctl --user disable --now ai-exporter.service
```

With collection stopped, [back up the complete private state](../../docs/preview.md#service-and-upgrade-checks), executable and configuration. Start the new instance only after the old writer has exited.

```sh
sudo systemctl enable --now "$unit"
systemctl is-enabled "$unit"
systemctl is-active "$unit"
systemctl show "$unit" -p User -p NRestarts
curl -fsS http://127.0.0.1:9108/readyz
curl -sS -o /dev/null -w '%{http_code}\n' http://127.0.0.1:9108/metrics
```

Expect the selected non-root user, an enabled and active unit, readiness 200 after indexing and anonymous metrics 401. Substitute the configured port. Check the scraper and the [dashboard](../README.md) for a fresh scan and healthy token inputs. Confirm one known increment. If the instance fails, check the source mounts, bearer access, checkpoint path and port before retrying.

From an independent authorized session or monitoring host, check that scrapes and scan timestamps continue after the operator logs out. At the next approved reboot, confirm the same before the operator logs in, with no replay spike. A test that opens a new login for the operator first cannot establish boot coverage.

## Roll back

Stop and disable the system instance before enabling the previous user unit. For the same executable and configuration, keep the latest compatible checkpoint. If also reverting a binary upgrade, follow the complete [upgrade rollback](../../docs/preview.md#service-and-upgrade-checks).

```sh
sudo systemctl disable --now "$unit"
systemctl --user enable --now ai-exporter.service
curl -fsS http://127.0.0.1:9108/readyz
```

Verify the same authenticated scrape and reader checks. Preserve the original login and lingering settings.
