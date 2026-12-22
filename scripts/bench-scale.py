#!/usr/bin/env python3
import argparse
import json
import os
import statistics
import subprocess
import sys
import time
from pathlib import Path


def measure_child(command):
    try:
        import resource
    except ImportError:
        resource = None

    started = time.perf_counter()
    process = subprocess.run(command, capture_output=True, text=True, check=False)
    elapsed_seconds = time.perf_counter() - started
    peak_rss_bytes = None
    if resource is not None and os.name == "posix":
        peak_rss = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
        if sys.platform == "darwin":
            peak_rss_bytes = peak_rss
        elif sys.platform.startswith("linux"):
            peak_rss_bytes = peak_rss * 1024

    print(
        json.dumps(
            {
                "command": command,
                "elapsed_seconds": elapsed_seconds,
                "peak_rss_bytes": peak_rss_bytes,
                "returncode": process.returncode,
                "stdout": process.stdout,
                "stderr": process.stderr,
            }
        )
    )
    return 0


def main():
    if len(sys.argv) > 1 and sys.argv[1] == "--measure-child":
        command = sys.argv[2:]
        if command and command[0] == "--":
            command = command[1:]
        return measure_child(command)

    parser = argparse.ArgumentParser(
        description="Benchmark synthetic source-graph sizes and optionally this checkout."
    )
    parser.add_argument(
        "--binary",
        type=Path,
        default=Path("target/release/flashmap"),
        help="Path to a built FlashMap CLI binary.",
    )
    parser.add_argument(
        "--sizes",
        default="1000,10000,50000",
        help="Comma-separated synthetic file counts.",
    )
    parser.add_argument(
        "--current-checkout",
        action="store_true",
        help="Also measure index construction and, unless --index-only, the current directory graph.",
    )
    parser.add_argument(
        "--index-only",
        action="store_true",
        help="Skip lazy source-graph construction; useful for very large repositories.",
    )
    parser.add_argument(
        "--repeat",
        type=int,
        default=3,
        help="Independent process runs per case; reports median wall time and maximum peak RSS.",
    )
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be at least 1")

    binary = args.binary.resolve()
    sizes = [int(size) for size in args.sizes.split(",") if size]
    graph_args = [] if args.index_only else ["--source-graph"]
    cases = [
        (
            f"synthetic {size} files",
            [str(binary), "bench", "--synthetic-files", str(size), *graph_args],
        )
        for size in sizes
    ]
    if args.current_checkout:
        cases.append(
            (
                "current checkout",
                [str(binary), "bench", "--current-checkout", *graph_args],
            )
        )

    failed = False
    script = Path(__file__).resolve()
    for label, command in cases:
        results = []
        print(f"{label}: running {args.repeat} independent process(es)", flush=True)
        for _ in range(args.repeat):
            measured = subprocess.run(
                [sys.executable, str(script), "--measure-child", "--", *command],
                capture_output=True,
                text=True,
                check=False,
            )
            if measured.returncode != 0:
                print(measured.stderr, file=sys.stderr, end="")
                return measured.returncode
            result = json.loads(measured.stdout)
            results.append(result)
            print(
                f"  Run {len(results)}: wall={result['elapsed_seconds']:.3f} s",
                flush=True,
            )
            print(result["stdout"], end="", flush=True)
            if result["stderr"]:
                print(result["stderr"], file=sys.stderr, end="", flush=True)
            failed |= result["returncode"] != 0

        wall_times = sorted(result["elapsed_seconds"] for result in results)
        median_wall = statistics.median(wall_times)
        peak_values = [
            result["peak_rss_bytes"]
            for result in results
            if result["peak_rss_bytes"] is not None
        ]
        peak = max(peak_values) if peak_values else None
        peak_text = f"{peak / (1024 * 1024):.1f} MiB" if peak is not None else "unavailable"
        print(
            f"{label}: median wall={median_wall:.3f} s, "
            f"max peak RSS={peak_text} (n={len(results)})",
            flush=True,
        )

    if not cases:
        parser.error("provide at least one --sizes value or --current-checkout")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
