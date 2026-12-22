#!/usr/bin/env python3

import argparse
import json
import math
import os
import statistics
import subprocess
import time
from pathlib import Path


def main() -> None:
    parser = argparse.ArgumentParser(description="Measure local FlashMap MCP query latency.")
    parser.add_argument("--samples", type=int, default=100)
    args = parser.parse_args()
    if args.samples < 2:
        parser.error("--samples must be at least 2")

    root = Path.cwd()
    binary_name = "flashmap.exe" if os.name == "nt" else "flashmap"
    binary = Path(os.environ.get("FLASHMAP_BIN", root / "target" / "release" / binary_name))
    if not binary.is_file():
        parser.error(f"release binary not found: {binary}")

    server_started = time.perf_counter()
    process = subprocess.Popen(
        [str(binary), "mcp"],
        cwd=root,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    request_id = 0

    def call(method: str, params: dict) -> float:
        nonlocal request_id
        request_id += 1
        started = time.perf_counter_ns()
        request = {
            "jsonrpc": "2.0",
            "id": request_id,
            "method": method,
            "params": params,
        }
        if process.stdin is None or process.stdout is None:
            raise RuntimeError("could not open FlashMap MCP stdio")
        process.stdin.write(json.dumps(request) + "\n")
        process.stdin.flush()
        line = process.stdout.readline()
        if not line:
            stderr = (
                process.stderr.read()
                if process.stderr is not None and process.poll() is not None
                else ""
            )
            raise RuntimeError(f"FlashMap MCP exited before responding: {stderr}")
        response = json.loads(line)
        if "error" in response or response.get("result", {}).get("isError"):
            raise RuntimeError(f"FlashMap MCP request failed: {response}")
        return (time.perf_counter_ns() - started) / 1_000_000

    try:
        call("ping", {})
        print(f"Server start, index, and ping: {time.perf_counter() - server_started:.3f} s")
        tools = {
            "get_repo_architecture": {
                "name": "get_repo_architecture",
                "arguments": {"focus_path": "crates/flashmap-core/src"},
            },
            "get_symbol_blast_radius": {
                "name": "get_symbol_blast_radius",
                "arguments": {"symbol": "RepositoryIndex::build"},
            },
            "inspect_compressed_files": {
                "name": "inspect_compressed_files",
                "arguments": {
                    "paths": ["crates/flashmap-cli/src/main.rs"],
                    "include_bodies_for": ["main"],
                },
            },
            "find_architectural_path": {
                "name": "find_architectural_path",
                "arguments": {
                    "from_symbol": "RepositoryIndex::build",
                    "to_symbol": "McpServer::new",
                },
            },
            "get_recent_hotspots": {"name": "get_recent_hotspots", "arguments": {}},
        }
        for name, params in tools.items():
            call("tools/call", params)
            samples = [call("tools/call", params) for _ in range(args.samples)]
            samples.sort()
            p95 = samples[math.ceil(0.95 * len(samples)) - 1]
            p99 = samples[math.ceil(0.99 * len(samples)) - 1]
            print(
                f"{name}: n={len(samples)} "
                f"p50={statistics.median(samples):.3f} ms "
                f"p95={p95:.3f} ms p99={p99:.3f} ms"
            )
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == "__main__":
    main()
