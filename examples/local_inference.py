"""Benchmark a preloaded, local-only model with an invented prompt."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
import http.client
import json
import os
from pathlib import Path
import re
import sys
from threading import Event, Thread
import time
import uuid

PROMPT = "Count from one to fifty in English, separated by commas. Begin with one."
MAX_BODY = 1024 * 1024


def generate(args):
    native = args.runtime == "ollama"
    if native:
        endpoint = "/api/generate"
        body = dict(model=args.model, prompt=PROMPT, stream=False,
                    options=dict(num_predict=args.tokens, temperature=0))
    else:
        endpoint = "/v1/chat/completions"
        body = dict(model=args.model, messages=[dict(role="user", content=PROMPT)],
                    max_tokens=args.tokens, temperature=0, stream=False)
    start = time.monotonic_ns()
    # No redirects, environment proxies, user headers, prompts or credential stores.
    with closing(http.client.HTTPConnection("127.0.0.1", args.port, timeout=60)) as connection:
        connection.request("POST", endpoint, json.dumps(body), {"Content-Type": "application/json"})
        response = connection.getresponse()
        if response.status != 200:
            raise ValueError
        data = response.read(MAX_BODY + 1)
    end = time.monotonic_ns()
    if len(data) > MAX_BODY:
        raise ValueError
    obj = json.loads(data)
    if obj.get("error") is not None:
        raise ValueError
    if native:
        if obj.get("done") is not True:
            raise ValueError
        inputs, outputs = obj.get("prompt_eval_count"), obj["eval_count"]
    else:
        if len(obj["choices"]) != 1 or obj["choices"][0]["finish_reason"] not in ("stop", "length"):
            raise ValueError
        inputs = obj["usage"].get("prompt_tokens")
        outputs = obj["usage"]["completion_tokens"]
    if (type(outputs) is not int or not 0 < outputs <= args.tokens or
            (inputs is not None and (type(inputs) is not int or not 0 <= inputs <= 2**32-1))):
        raise ValueError
    return dict(id=uuid.uuid4().hex, agent="local", outcome="success", workload="tests",
                duration_ms=(end-start)//1_000_000, input_tokens=inputs, output_tokens=outputs)


@contextmanager
def meter(args):
    if args.nvidia is not None:
        import pynvml as nv
        try:
            nv.nvmlInit()
            try:
                gpu = nv.nvmlDeviceGetHandleByIndex(args.nvidia)
                yield "gpu", lambda: nv.nvmlDeviceGetTotalEnergyConsumption(gpu) * 1000, \
                    lambda: nv.nvmlDeviceGetUtilizationRates(gpu).gpu
            finally:
                nv.nvmlShutdown()
        except nv.NVMLError:
            raise ValueError from None
    elif args.rapl is not None:
        zone = Path("/sys/class/powercap") / f"intel-rapl:{args.rapl}"
        if not zone.joinpath("name").read_text().strip().startswith("package-"):
            raise ValueError
        yield "cpu_package", lambda: int(zone.joinpath("energy_uj").read_text()), None
    else:
        yield "unavailable", None, None


def measure(action, energy=None, utilization=None):
    samples = []
    failed = Event()
    stop = Event()

    def poll():
        try:
            while not stop.wait(0.25):
                samples.append(utilization())
        except Exception:
            failed.set()

    worker = Thread(target=poll) if utilization else None
    start_uj = energy() if energy else None
    start = time.monotonic_ns()
    if worker:
        worker.start()
    try:
        rows = action()
    finally:
        stop.set()
        if worker:
            worker.join()
    elapsed = (time.monotonic_ns()-start)//1000
    window = dict(elapsed_us=elapsed)
    if energy:
        end_uj = energy()
        # A reset, wrap or counter below the meter's resolution is inconclusive.
        if end_uj > start_uj >= 0:
            window.update(energy_uj=end_uj-start_uj, covered_us=elapsed)
    if samples and not failed.is_set():
        window.update(gpu_samples=len(samples), gpu_utilization_percent=round(sum(samples)/len(samples)))
    return window, rows


def trial(args):
    observations = []
    with meter(args) as (boundary, energy, utilization):
        generate(args)  # Untimed warmup. Never counted as benchmark work.
        idle, _ = measure(lambda: time.sleep(args.idle_seconds), energy, utilization)
        runs = []
        for parallelism in (1, args.parallelism):
            with ThreadPoolExecutor(max_workers=parallelism) as pool:
                window, rows = measure(lambda: list(pool.map(generate, [args] * args.requests)),
                                       energy, utilization)
            inputs = [r["input_tokens"] for r in rows]
            input_total = None if None in inputs else sum(inputs)
            if input_total is not None and input_total > 2**32-1:
                raise ValueError
            runs.append(dict(window=window, requests=len(rows), parallelism=parallelism,
                             input_tokens=input_total, output_tokens=sum(r["output_tokens"] for r in rows)))
            observations.append(rows)
        return dict(version=1, runtime=args.runtime, meter=boundary, exclusive=args.exclusive,
                    allocated_gpus=1 if args.nvidia is not None else args.allocated_gpus,
                    idle=idle, runs=runs), observations


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--runtime", choices=["llama_cpp", "ollama", "vllm", "lm_studio", "localai", "other"],
                        required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--model", required=True, help="Installed local model alias")
    parser.add_argument("--requests", type=int, default=6, help="Per batch, plus one separate warmup")
    parser.add_argument("--tokens", type=int, default=32)
    parser.add_argument("--parallelism", type=int, default=2)
    parser.add_argument("--idle-seconds", type=int, default=5)
    parser.add_argument("--exclusive", action="store_true", help="No unrelated load inside the meter boundary")
    tools = parser.add_mutually_exclusive_group()
    tools.add_argument("--rapl", type=int, help="Read one Linux CPU package by index")
    tools.add_argument("--nvidia", type=int, help="Read one dedicated GPU using nvidia-ml-py")
    parser.add_argument("--allocated-gpus", type=int, help="Explicit device allocation, zero for CPU-only")
    parser.add_argument("--samples", type=Path, help="New private directory for per-batch execution observations")
    args = parser.parse_args()
    if not (1 <= args.port <= 65535 and 2 <= args.parallelism <= min(16, args.requests)
            and args.requests <= 128 and 1 <= args.tokens <= 1024 and 1 <= args.idle_seconds <= 300
            and all(v is None or 0 <= v <= 255 for v in (args.allocated_gpus, args.nvidia, args.rapl))
            and (args.nvidia is None or args.allocated_gpus is None)
            and re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.:/-]{0,127}", args.model)):
        parser.error("Check the local model alias, port, sample limits and GPU allocation.")
    os.umask(0o077)
    try:
        if args.samples:
            args.samples.mkdir(mode=0o700)
        report, observations = trial(args)
        if args.samples:
            for name, rows in zip(("serial", "concurrent"), observations, strict=True):
                with (args.samples / f"{name}.jsonl").open("x", encoding="utf8") as f:
                    for row in rows:
                        print(json.dumps(row), file=f)
        print(json.dumps(report))
    except (KeyError, TypeError, ValueError, OverflowError, OSError, ImportError,
            http.client.HTTPException, RecursionError, AttributeError, IndexError):
        sys.exit("Trial unavailable. Check local runtime, permissions, usage fields and selected meter.")


if __name__ == "__main__":
    main()
