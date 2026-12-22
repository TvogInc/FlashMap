#!/usr/bin/env python3
import json
import os
import subprocess
from pathlib import Path


repository_root = Path(__file__).resolve().parents[1]
demo_root = repository_root / "examples" / "go-request-flow"
binary_name = "flashmap.exe" if os.name == "nt" else "flashmap"
flashmap = repository_root / "target" / "release" / binary_name

if not flashmap.is_file():
    subprocess.run(
        ["cargo", "build", "--release", "-p", "flashmap-cli"],
        cwd=repository_root,
        check=True,
    )

request = {
    "jsonrpc": "2.0",
    "id": 1,
    "method": "tools/call",
    "params": {
        "name": "trace_request_flow",
        "arguments": {
            "symbols": ["flow.go::Register", "flow.go::Store.Create"],
        },
    },
}
response = subprocess.run(
    [str(flashmap), "mcp"],
    cwd=demo_root,
    input=json.dumps(request) + "\n",
    capture_output=True,
    check=True,
    text=True,
)
rpc_result = json.loads(response.stdout)
if "error" in rpc_result:
    raise RuntimeError(rpc_result["error"]["message"])

tool_result = rpc_result["result"]
if tool_result.get("isError"):
    raise RuntimeError(tool_result["content"][0]["text"])
trace = json.loads(tool_result["content"][0]["text"])
print(f"Trace status: {trace['status']}")


def display_symbol(symbol):
    path, separator, name = symbol.rpartition("::")
    if not separator:
        return symbol
    try:
        relative_path = Path(path).relative_to(demo_root).as_posix()
    except ValueError:
        relative_path = path
    return f"{relative_path}::{name}"


for segment in trace["segments"]:
    for step in segment["steps"]:
        source = display_symbol(step["from_symbol"])
        target = display_symbol(step["to_symbol"])
        print(f"{step['edge_type']}: {source} -> {target}")
        location = step.get("evidence_path") or step["from_file"]
        line = step.get("evidence_line")
        suffix = f":{line}" if line else ""
        print(f"  evidence: {Path(location).name}{suffix}  {step.get('evidence_text') or ''}")

if trace["status"] != "source_relationships_found":
    raise RuntimeError("The demo flow did not resolve as a complete source-backed trace.")
