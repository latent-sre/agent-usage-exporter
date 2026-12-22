# Local inference and energy

Use this source-build experiment to compare throughput and energy for **the same workload**. The Rust `energy` command only reads a private measurement file. The optional Python runner sends an invented counting prompt to one explicitly selected, already-running local model. Neither imports usage into the historical ledger nor increments the exporter's live counters.

## Measure a local model

Use a dedicated local-only server with the model already installed. Verify that it has no upstream routing, cloud fallback or billing. The runner always connects to IPv4 loopback, ignores environment proxies, rejects redirects and sends no credentials. The server can still forward a request if configured to do so. Never point it at a general gateway.

Run in a private working directory. The following example uses a [llama.cpp server](https://github.com/ggml-org/llama.cpp/tree/master/tools/server) on port 8080 with the alias `tiny` and two parallel slots. Substitute the paths to your checkout and executable.

```sh
set -eu
umask 077
python3 -B examples/local_inference.py --runtime llama_cpp --port 8080 --model tiny \
  --requests 24 --tokens 8 --parallelism 2 --idle-seconds 5 --allocated-gpus 0 \
  --samples sample-runs > trial.json
agent-usage-exporter energy --measurements trial.json
```

The runner issues one unmeasured warmup, waits through the idle interval, then runs the same number of requests serially and at the requested concurrency limit. The example issues 49 local requests. The limit is client-side concurrency. Server queueing and actual execution overlap can differ. Each batch uses wall time including client overhead. The idle measurement includes the loaded model. The runner does not clear caches.

The `ollama` setting uses [Ollama generate](https://docs.ollama.com/api/generate). Other choices use non-streaming Chat Completions on `/v1/chat/completions` with one choice and usage fields. The `vllm`, `lm_studio`, `localai` and `other` settings describe compatible servers. Only llama.cpp has been exercised with a real model here. The Ollama format has a loopback fixture. Missing input counts stay null. A failed or unmetered generation invalidates the trial.

The optional `--samples` directory must be new. `serial.jsonl` and `concurrent.jsonl` contain individual duration and usage observations for an offline execution comparison. No text, model argument or URL is stored. Timing a non-streaming response cannot establish time to first token.

## Choose one measurement boundary

- Without a meter the report retains throughput. Joules, electricity and break-even remain unknown. Supply `--allocated-gpus 0` for a known CPU-only run. Missing device allocation stays unknown.
- `--rapl 0` selects one readable Linux [powercap](https://docs.kernel.org/power/powercap/powercap.html) CPU package counter. Choose the correct package index. Leave existing permissions unchanged. Do not combine overlapping subdomains. Keep the test shorter than the counter wrap period.
- `--nvidia 0` selects a single allocated NVIDIA GPU and requires the optional [NVML Python bindings](https://pypi.org/project/nvidia-ml-py/13.620.70/) and a supported device. Install `nvidia-ml-py==13.620.70` in a separate environment. The script converts the [cumulative energy counter](https://docs.nvidia.com/deploy/nvml-api/620/api/group__nvmlDeviceQueries.html) from millijoules and samples utilization about every 250 ms. Select a model pinned to that GPU. The index selects the meter and cannot pin the model. Short runs can have no utilization sample. Device and CPU counters need hardware qualification.
- For whole-system economics use a synchronized external wall meter and the JSON format below. Record the idle baseline, elapsed time, energy delta and covered time over each exact interval. Never add device energy to a whole-system measurement.

Pass `--exclusive` only when the measured work is isolated within the chosen boundary. Other jobs on that meter invalidate attribution. Counter resets or indistinguishable endpoint readings leave energy unavailable. An undetected wrap or reset can still bias an endpoint difference. With partial coverage or shared equipment, compare throughput and inspect the boundary separately. The report withholds attributed energy, efficiency and electricity costs. Allocated GPU-hours reflect device count times elapsed time, independent of utilization.

## Check the arithmetic

Save this invented example as an owner-only `example.json`. Files are limited to 256 KiB and 128 batches. Fields ending in `_us` are microseconds. Fields ending in `_uj` are microjoules. Supply energy and covered time together or omit both. Optional GPU utilization and sample count must appear together.

```json
{
  "version": 1, "runtime": "llama_cpp", "meter": "whole_system",
  "exclusive": true, "allocated_gpus": 2,
  "idle": {"elapsed_us": 10000000, "energy_uj": 500000000, "covered_us": 10000000},
  "runs": [{
    "parallelism": 2, "requests": 20, "input_tokens": 1000, "output_tokens": 2000,
    "window": {"elapsed_us": 100000000, "energy_uj": 20000000000, "covered_us": 100000000,
               "gpu_utilization_percent": 65, "gpu_samples": 50}
  }]
}
```

```sh
agent-usage-exporter energy --measurements example.json \
  --tariff-nano-usd-per-kwh 180000000 --input-nano-usd 1000 --output-nano-usd 4000 \
  --hardware-usd 270 --utilization-percent 50
```

These are hypothetical prices of $0.18/kWh, $1 per million input tokens and $4 per million output tokens. The report uses whole nano-USD for estimated amounts and rounds electricity to the nearest nano-USD. Expect 50 W idle, 200 W active, 20 output tokens/s, 0.1 output tokens per joule and about 2.78 kWh per million output tokens. Tokens per joule equal tokens/s divided by watts. Gross energy is 20,000 J and the excess over idle is 15,000 J. Electricity costs $0.001 for the batch. Equivalent hosted usage costs $0.009 under this rate assumption.

For break-even, 50% daily utilization means 12 active hours and 12 powered idle hours. That gives 432 batches/day and 3 kWh/day. Dividing $270 by the modeled daily saving of $3.348 gives about 80.65 days. This assumes comparable output quality, sustained throughput and fixed prices. It excludes maintenance, residual value, cooling outside the meter and subscription allowances. Break-even requires complete, exclusive whole-system readings and positive savings. A loaded meter below idle cannot establish savings.

## CPU trial

Five pairs on Linux x86-64 used [llama.cpp b13633](https://github.com/ggml-org/llama.cpp/releases/tag/b13633), two CPU threads, two slots and [SmolLM2-135M-Instruct Q4_K_M](https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/tree/09816acd5d99df7be770d85ea30822623dab342c) inside an isolated network namespace. Each pair had a warmup, two seconds idle, then serial and concurrent batches of 24 requests capped at eight output tokens each. All ten batches reported 1,104 input and 192 output tokens.

| Client concurrency | Median batch output tokens/s | Request p50 | Request p95 |
| --- | ---: | ---: | ---: |
| 1 | 275.06 | 28 ms | 30 ms |
| 2 | 362.94 | 43 ms | 45 ms |

The latency columns use nearest rank over 120 requests per mode. An earlier, longer generation limit gave different token counts and was excluded from the matched comparison. This short repeated prompt favors cache reuse and always ran serial first. These numbers describe that fixture alone. No power meter was exposed. No physical energy or price result is claimed.

Run `python3 -B examples/check-local-inference.py target/debug/agent-usage-exporter` to test both wire formats, missing counts, rejected redirects, redaction and meter reset behavior without installing a model.
