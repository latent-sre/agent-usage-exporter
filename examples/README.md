# Verify the operator view

Run on a disposable single-user Linux machine. Build the exporter with `cargo build --locked --release`. Put `alloy`, `prometheus`, `otelcol` and `grafana` on PATH. Use Python 3.10 or newer. Pass Grafana's installation directory containing `conf/defaults.ini` and `public`.

```sh
python3 examples/verify.py --grafana-home /usr/share/grafana --hold
```

The script runs all five processes on ephemeral loopback ports with temporary storage and synthetic files. Grafana permits anonymous viewing inside this test. Use an isolated host or network namespace. The script prints the URL after numerical checks. Open the [dashboard](dashboard.json), then press Enter to stop and clean up. Omit `--hold` for automated verification. To reuse the dashboard, provision a Prometheus datasource with UID `agent-prom` or replace the UID. Scope queries to one job and instance in a shared backend.

The first measurement warms up Codex with one output token. The script checks raw samples, queries the backend receiving Alloy remote writes, reads the provisioned panel query through Grafana and compares independent Collector file exports for HTTP and gRPC. It repeats one identical append. Expect Claude 0 → 80, Codex 1 → 81 with zero reasoning and agy 0 → 31 inclusive. The chart uses a five-minute rate estimate. The stat panel supplies the exact test values. Times printed are cumulative elapsed times for sequential checks and include polling delays.

Add `--native` to send the same synthetic Claude cumulative interval from a second OpenTelemetry Collector to both input transports. The sender uses a disposable private token and uncompressed protobuf. The exporter keeps observing the Claude file for reader diagnostics. Only the native 120 → 200 interval contributes to live usage. The script waits for two deliveries per sample, then checks the same three deltas at every output. Neither mode reads personal sessions or changes any CLI configuration.
