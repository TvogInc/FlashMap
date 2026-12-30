# FlashMap

**FlashMap** is a sub-second, cross-platform AST and dependency-graph engine for coding agents. FlashMap MCP gives agents compressed repository context, symbol blast-radius analysis, architectural path tracing, and recent hotspot scoring.

[View FlashMap on Glama](https://glama.ai/mcp/servers/TvogInc/FlashMap).

![10-second FlashMap demo: benchmark a synthetic repository and view live agent telemetry](assets/flashmap-demo.gif)

Explore the [FlashMap product website](https://flashmap.pages.dev/) for feature highlights, measured performance, and guided installation steps. The [website documentation](https://flashmap.pages.dev/docs.html) covers MCP tools, result coverage, paging, confidence, and troubleshooting.

## Quickstart

### Install a prebuilt CLI

Download a binary for macOS (Apple Silicon), Linux x86_64, or Windows x64 from the [latest GitHub release](https://github.com/TvogInc/FlashMap/releases/latest). macOS and Linux users can install with Homebrew:

```bash
brew install flashmap
```

The CLI binaries and macOS app Cask require no Rust toolchain. The Linux and Windows desktop app installers below build the app from source.

On Apple Silicon Macs running macOS 14 or later, install the desktop app into `/Applications` with the Homebrew Cask:

```bash
brew install --cask flashmap
```

### Run the MCP server in Docker

The image serves MCP over standard input/output and analyzes the mounted repository:

```bash
docker build -t flashmap-mcp .
docker run --rm -i -v "$PWD:/workspace:ro" flashmap-mcp
```

### Build from source

From the FlashMap checkout root, with Rust/Cargo installed:

```bash
cargo build --release -p flashmap-cli
./target/release/flashmap context --tokens 8000
./target/release/flashmap install --agent vscode
```

In PowerShell, use `.\target\release\flashmap.exe` in place of `./target/release/flashmap`. The final command configures the current repository for VS Code and adds FlashMap guidance to `AGENTS.md`.

### Install the desktop app from GitHub

The installers download the latest source from `TvogInc/FlashMap`, build it locally, and install the app for your current user. If prerequisites are missing, the installer asks before attempting to install them.

**macOS and Linux:**

```bash
curl --proto '=https' --tlsv1.2 -sSf https://raw.githubusercontent.com/TvogInc/FlashMap/main/install.sh | bash
```

**Windows PowerShell:**

```powershell
irm https://raw.githubusercontent.com/TvogInc/FlashMap/main/install.ps1 | iex
```

To build from a checkout instead, run `./install.sh` on macOS/Linux or `.\install.ps1` in PowerShell from the project root. Both installers detect a checkout and use its source.

Try a real source-backed Go request-flow trace:

```bash
python3 examples/run-trace-demo.py
```

The demo builds the CLI if needed and calls FlashMap’s MCP tool against a small Go route → handler → storage example. The release workflow packages CLI binaries and a prebuilt macOS app bundle. Linux and Windows desktop apps are installed from source with the OS-specific installer scripts below.

Example output:

```text
Trace status: source_relationships_found
route_registration: flow.go::Register -> flow.go::createWidget
  evidence: flow.go:12  router.Handle("/widgets", createWidget)
call: flow.go::createWidget -> flow.go::Store.Create
  evidence: flow.go:16  store.Create()
```

## Verified benchmark

Measured locally on an Apple M5, arm64, macOS 27.3:

| Workload | Result | Measurement |
|:---|---:|:---|
| 50,000 synthetic source files | 622.099 ms | Latest cold index-only `flashmap bench` run; file generation is outside the timer |
| This 576-file checkout | 0.35 s | Cold `flashmap context --tokens 8000`, end-to-end wall time |
| This checkout, MCP process | 0.186 s | Process start through index construction and first ping |

The release benchmark fails if the synthetic cold index exceeds 800 ms. These are local FlashMap measurements, not head-to-head competitor results.

```bash
cargo build --release -p flashmap-cli
target/release/flashmap bench --synthetic-files 50000
/usr/bin/time -p target/release/flashmap context --tokens 8000 >/dev/null
python3 scripts/bench-mcp-latency.py --samples 100
```

For reproducible source-graph scaling and peak-memory measurements, run the harness after building the release CLI:

```bash
python3 scripts/bench-scale.py --sizes 1000,10000,50000 --current-checkout
```

Each case runs three independent processes by default, reports median wall time and the maximum observed peak RSS, and waits for lazy source-graph construction to finish or report a resource-limited partial status. Synthetic graph fixtures contain exported/direct function declarations in Go, Rust, Python, and TypeScript. Peak RSS comes from the child process's `getrusage(RUSAGE_CHILDREN)` high-water mark; it is available on macOS and Linux (converted to bytes) and is reported as unavailable on other platforms. Wall time is available everywhere Python can run. Results depend on hardware, repository contents, and configured graph limits; these measurements do not establish performance for every large monorepo.

Repeated source-graph measurements on the same Apple M5 checkout (three independent processes; index and source-graph medians are separate, process wall time includes startup, and RSS is the maximum observed):

| Workload | Median index | Median source graph | Median process wall / max peak RSS | Coverage |
|:---|---:|---:|---:|:---|
| Synthetic 1,000 files | 16.234 ms | 12.546 ms | 0.248 s / 39.8 MiB | 1,000 / 1,000, complete |
| Synthetic 10,000 files | 129.660 ms | 61.859 ms | 1.840 s / 90.4 MiB | 10,000 / 10,000, complete |
| Synthetic 50,000 files | 626.917 ms | 300.214 ms | 8.152 s / 308.7 MiB | 50,000 / 50,000, complete |
| Current checkout | 208.627 ms | 48.109 ms | 0.305 s / 71.2 MiB | 49 / 49 supported source files, complete |
| [Kubernetes master `6554a3a`](https://github.com/kubernetes/kubernetes/tree/6554a3ac262b52ce0a369cb8174d03077ce36c17) | 1,294.408 ms | — | 1.961 s / 566.0 MiB | 18,399 indexed files; index-only |

<details>
<summary>Large-repository benchmark caveats</summary>

The Kubernetes index run used a temporary source snapshot of the recorded public commit; no source was added to this repository. A full source-graph attempt on that snapshot was stopped before completion after resident memory reached approximately 1.9 GiB, so it has no verified graph timing or coverage result. `--index-only` skips lazy source-graph construction, which can be substantially more expensive on large repositories. The source-graph fixture contains functions and is distinct from the legacy 800 ms index-only SLA workload above. Synthetic results do not substitute for benchmarks on representative large monorepositories.

</details>

Warm MCP latency on this checkout (one warm-up request, then 100 sequential requests per tool over local stdio):

| Tool | p50 | p95 | p99 |
|---|---:|---:|---:|
| `get_repo_architecture` | 2.363 ms | 3.490 ms | 4.109 ms |
| `get_symbol_blast_radius` | 2.149 ms | 3.119 ms | 4.213 ms |
| `inspect_compressed_files` | 2.130 ms | 3.239 ms | 6.086 ms |
| `find_architectural_path` | 1.061 ms | 1.581 ms | 2.902 ms |
| `get_recent_hotspots` | 0.066 ms | 0.122 ms | 0.205 ms |

Percentiles use the nearest-rank method. Results depend on repository, hardware, and history; the sample is a local baseline, not a latency guarantee.

## Why FlashMap?

FlashMap is a local Rust MCP server that builds an AST-backed dependency graph, ranks files for architecture context, and returns bounded results without sending source to a summarization API. The comparison below is about documented design and measured FlashMap behavior; **the other projects were not run in an equivalent benchmark**, so no competitor speed ranking is implied. The `code-summarizer` example is the specific [talmadhoun/codebase_summarizer](https://github.com/talmadhoun/codebase_summarizer) project; similarly named repositories may differ.

| Dimension | FlashMap | Compared projects |
|---|---|---|
| **Cold indexing: 50k files** | 622.099 ms on the index-only synthetic benchmark above. | The [codebase-memory-mcp upstream](https://github.com/DeusData/codebase-memory-mcp) reports indexing the 75k-file, 28M-LOC Linux kernel in 3 minutes; the [C/SQLite community fork](https://github.com/win4r/codebase-memory-mcp-pro) says its first build compiles 158 vendored Tree-sitter grammars in a few minutes. These are project-reported figures, not independently reproduced here, and neither is the same workload as FlashMap's synthetic benchmark. The [Python mcp-server-tree-sitter](https://github.com/wrale/mcp-server-tree-sitter) is archived; [tree-sitter-mcp](https://github.com/nendotools/tree-sitter-mcp), [RepoMapper](https://github.com/pdavis68/RepoMapper), [Repomix](https://github.com/yamadashy/repomix), and [Gitingest](https://github.com/coderamp-labs/gitingest) were not run on a matching 50k-file dataset. |
| **Warm query latency** | The highest per-tool p99 in this 100-request sample was 6.086 ms; per-tool results are above. | The codebase-memory-mcp upstream reports structural queries under 1 ms, while tree-sitter-mcp advertises sub-100-ms searches; neither claim was reproduced with FlashMap's workload or method. The OpenAI-backed [codebase_summarizer](https://github.com/talmadhoun/codebase_summarizer) depends on external API latency. [Repomix](https://github.com/yamadashy/repomix) and [Gitingest](https://github.com/coderamp-labs/gitingest) produce repository text bundles rather than answering from this same in-memory graph query. |
| **Offline use and API costs** | Indexing and MCP queries require no hosted LLM API key and keep source processing local. Calling a separate hosted model with the returned context may still incur that model's normal costs. | The linked `codebase_summarizer` project explicitly requires an OpenAI API key. The other tools have different local/server workflows; this README makes no blanket network or cost claim for them. |
| **Architectural ranking and token budgets** | Ranks files using dependency-graph PageRank and recent churn; `flashmap context --tokens 8000` packs output to a chosen token budget. | [RepoMapper](https://github.com/pdavis68/RepoMapper) is also based on Aider's ranked RepoMap, so ranking itself is not unique to FlashMap. The Tree-sitter MCPs expose syntax structure; Repomix and Gitingest focus on consolidated repository text. |
| **Live file watching** | MCP stdio and daemon servers debounce source/manifest changes and rebuild an immutable index snapshot. The watcher status and refresh count are visible through telemetry. No under-5-ms update claim is made. | No cross-project file-save latency comparison was run. |
| **Agent setup** | `flashmap install --all` configures the supported agent MCP entries and adds FlashMap routing guidance to `AGENTS.md`. | Integrations and setup flows vary by project; they were not independently tested side by side. |
| **Terminal HUD / usage telemetry** | The daemon exposes active/total tool calls, average/last call latency, watcher status, and index refreshes. Inspection token savings compare exact `cl100k_base` tokens in selected raw files with the serialized inspection JSON; other tool calls are excluded. | The savings metric is a tokenizer-based comparison, not the actual token count used by a downstream model. |

## MCP tools

| Tool | What it does |
|---|---|
| `get_source_graph_status` | Check source-graph progress, file coverage, and build errors. |
| `get_repo_architecture` | Get repository structure, ranked files, and compact context. |
| `inspect_compressed_files` | Inspect selected files or symbol bodies within a token budget. |
| `get_symbol_blast_radius` | Find callers, dependents, and candidate implementers. |
| `find_architectural_path` | Trace source-backed paths between symbols. |
| `find_request_entrypoints` | Locate supported Go routes and their handlers. |
| `trace_request_flow` | Trace a request path with optional impact and hotspot summaries. |
| `get_recent_hotspots` | Rank files by recent Git churn and graph importance. |

Results include source evidence and confidence where applicable. Large results are paged; incomplete source-graph snapshots report their status and coverage. `flashmap top` displays live daemon activity, watcher state, index refreshes, latency, and selected inspection token comparisons.

<details>
<summary>Coverage, paging, and resource limits</summary>

Architecture results include language and file-role counts, top-ranked files with PageRank score components, index freshness, and a compact summary. Ranking can omit test, generated, or vendored files while retaining the default all-role view. File inspection accepts repository-relative or absolute paths. Blast-radius results separate source-resolved callers, candidate implementers, reverse-import dependents, and low-confidence lexical-only matches. Hotspot reports explain when ranking is unavailable and can be scoped to paths, symbols, or a request trace.

Query outputs include index time and Git revision/status when available. `get_repo_architecture` accepts `focus_path`, a `token_budget` (default 8000, maximum 32000), and `include_tests`, `include_generated`, and `include_vendored` filters (all true by default); it counts tokens over the exact serialized JSON with `cl100k_base`. A scope outside the indexed repository is an explicit `scope_outside_root` error with the indexed root and a valid-path hint. Module details are opt-in pages (`module_offset`/`module_limit`); ranked files also have offsets and limits. Continuation offsets and truncation status are returned explicitly. `inspect_compressed_files` enforces the exact serialized token budget and a 16 KB response cap, and returns `next_offset` for file paging. Requested bodies are individually pageable: pass one symbol in `include_bodies_for`, then use `body_char_offset` and `body_char_limit` (maximum 4000) with the returned `next_body_char_offset`. Missing paths include repository-relative suffix suggestions, and unmatched body requests list available declarations. Preflight warnings flag requests likely to need narrowing or paging; any output trimming is marked with `truncated` and a budget status.

`find_architectural_path` and `trace_request_flow` return ordered, source-located edges with confidence labels. Go extraction covers calls, registrations, wrappers, and uniquely inferred concrete local receivers, including common pointer/composite-literal and `new(Type)` initializers; literal RESTful `Route(verb(...).To(handler))` chains are recognized. Interface dispatch that cannot be statically selected remains an explicit boundary. Rust, Python, TypeScript, and JavaScript resolve unique same-file direct calls and selected cross-file direct calls reached through unambiguous explicit imports; ambiguous imports remain unresolved, and method dispatch stays an explicit boundary. Cross-file dynamic dispatch is not inferred. Import-graph paths are returned only in separate fallback fields and never represented as calls. Path responses cap unresolved boundaries at 25 and candidates per boundary at 10, with explicit truncation flags. The first graph-backed query starts source-graph construction on a background worker. It continues automatically across checkpoint slices and publishes immutable declaration snapshots during parsing, followed by relationship snapshots as resolution proceeds; every in-progress snapshot is explicitly incomplete, so missing edges are not evidence of absence. Poll `get_source_graph_status` and retry queries as useful snapshots become available or after status reaches `complete`. `FLASHMAP_SOURCE_GRAPH_BUDGET_MS` (default 30,000) and `FLASHMAP_SOURCE_GRAPH_MAX_FILES` (default 50,000) control checkpoint cadence, not total build caps. The worker has absolute safety ceilings of 300,000 ms and 200,000 supported source files; parsing is limited to half the time ceiling to reserve time for relationship resolution. Checks happen between batches, so these are best-effort resource ceilings rather than hard cancellation. If a hard ceiling is reached, the graph remains explicitly partial and does not continue past that ceiling; diagnostics report indexed/total files by language, the hard limit, whether missing edges may change the result, and that retrying the same scope is unlikely to improve coverage. Narrow the indexed repository to improve coverage. Invalid environment values are reported in `configuration_warning`. `trace_request_flow` can combine its ordered trace with compact endpoint blast-radius summaries (`include_impact`) and trace-scoped hotspots (`include_hotspots`) in one bounded call. The Kubernetes Pod `CREATE` flow was not available in this FlashMap checkout, so its end-to-end route/admission/backend acceptance path must be validated against a Kubernetes source checkout.

`find_request_entrypoints` locates Go route registrations, optionally filtered by HTTP method. It recognizes common path-bearing calls such as `Handle`, `HandleFunc`, `GET`/`Get`, and `POST`/`Post`, then matches literal paths and common `{param}`, `:param`, and trailing wildcard templates against concrete paths. Results include the original registration evidence and resolved handlers. Multiple matches and unresolved handlers are explicit; route registrations remain evidence, not call edges. Runtime-composed paths, nested route-group prefixes, and framework-generated routes are not inferred.

`get_symbol_blast_radius` reports Go-resolved callers and unique same-file or explicitly imported cross-file direct calls in Rust, Python, TypeScript, and JavaScript separately from unverified interface implementer candidates, reverse-import dependents, and low-confidence lexical-only matches. Generated and vendored files are excluded from default lists and remain visible in category counts. `get_recent_hotspots` accepts file/directory `paths` and/or `symbols` (combined as a union), excludes generated and vendored files by default, and supports explicit inclusion flags. Both impact and hotspot results have page offsets and continuation fields. Hotspot reports return at most 25 files per page. MCP tool content has a 64,000-byte safety limit; over-limit calls return a recoverable error directing clients to narrow or page the request. Hotspots report `no_git_history`, `history_unavailable`, `no_commits_in_window`, `no_qualifying_files`, or ranked files; include analyzed commit count, base/head revisions, scope resolution, score components, sparse-history confidence (fewer than 10 commits), and a clear dirty-index confidence note. MCP queries use immutable index snapshots; refresh builds a replacement before swapping it in, so readers can finish against the previous snapshot.

`flashmap top` reads live telemetry from the local HTTP daemon (`flashmap daemon --port 7432`): active/total tool calls, last/average latency, watcher state, successful index refreshes, and cumulative inspection token comparisons. Savings are the non-negative difference between the exact `cl100k_base` token counts for the selected raw source files and the serialized inspection JSON; the HUD reports the compared source/response totals and number of inspections. This is a tokenizer-based estimate, not a downstream model's actual billed or consumed tokens; non-inspection tools are not included. Before any successful inspection, savings remain unavailable. The watcher debounces source-file and dependency-manifest changes, builds a replacement `RepositoryIndex` off the request path, and swaps the immutable snapshot after a successful build. Watcher or refresh failures are reported in telemetry and stderr.

</details>

Resources:

- `flashmap://architecture/overview`
- `flashmap://stats/telemetry`

The daemon also serves the same live telemetry at `http://127.0.0.1:7432/telemetry` for the terminal HUD.

## Run

Run the MCP server or CLI tools from a repository checkout:

```bash
flashmap mcp
flashmap daemon --port 7432
flashmap context --tokens 8000
flashmap top
```

You can also open the installed desktop app. On macOS, this starts FlashMap in the menu bar; on Linux and Windows it starts the system-tray app:

```bash
# macOS
open -a "$HOME/Applications/FlashMap.app"

# Linux
"$HOME/.local/opt/FlashMap/FlashMap" app
```

In PowerShell on Windows:

```powershell
& "$env:LOCALAPPDATA\Programs\FlashMap\FlashMap.exe" app
```

## Install for coding agents

```bash
flashmap install --all
flashmap install --agent vscode
flashmap install --agent claude
flashmap install --agent cursor
```

For VS Code, run `flashmap install --agent vscode` from the repository root. It installs a workspace-scoped stdio MCP server that launches with that repository as its working directory; this does not depend on the optional HTTP daemon at `127.0.0.1:7432`.

Supported ecosystems include VS Code/Copilot, Claude Code/Desktop, Cursor, Windsurf, Codex, OpenCode, Cline, Roo, Zed, JetBrains/Junie, Goose, Aider, and generic CLI agents.

## Desktop app

FlashMap has a native tray app for macOS, Windows, and Linux. It lets you choose the repository and start, restart, or stop its daemon. The installer detects the operating system and installs the app for the current user:

| Operating system | Install command | App location |
|---|---|---|
| macOS | `./install.sh` | `~/Applications/FlashMap.app` |
| Linux | `./install.sh` | `~/.local/opt/FlashMap` with an application-menu launcher |
| Windows | `.\install.ps1` in PowerShell | `%LOCALAPPDATA%\Programs\FlashMap` with a Start menu shortcut |

The macOS installer builds the native SwiftUI menu bar app. Windows and Linux build the Rust tray app. You can also install a built app with `flashmap install --app`.

### Install the desktop app

Run the GitHub bootstrap commands above to download and build the latest source, or run the platform installer from a FlashMap checkout root. The installer puts the app in the per-user app location listed above.
If it detects missing prerequisites, it asks before attempting to install them. Answer `Y` to proceed or `N` to cancel and install them manually.

**macOS** — requires Xcode Command Line Tools:

```bash
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
# Open a new terminal after rustup finishes, then:
./install.sh
```

On macOS, the installer offers to open the Xcode Command Line Tools installer if Swift is missing. Complete that system installation and rerun `./install.sh`. Rust is installed through rustup only after you confirm.

**Linux (Debian/Ubuntu)** — install the tray/windowing libraries, then run the installer:

```bash
sudo apt update
sudo apt install -y pkg-config libgtk-3-dev libappindicator3-dev libx11-dev libxkbcommon-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
# Open a new terminal after rustup finishes, then:
./install.sh
```

The installer checks for GTK, AppIndicator, X11, xkbcommon, curl, and Cargo. On apt-based systems it asks before installing missing system packages or Rust. Other Linux distributions must install the build libraries manually.

**Windows** — requires Rust/Cargo and the Visual Studio C++ Build Tools (MSVC). If installing prerequisites manually, use PowerShell and restart it so Rust is on `PATH` before running the installer from the checkout root:

```powershell
winget install --id Rustlang.Rustup -e
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
# Open a new PowerShell window after installation, then:
.\install.ps1
```

The Windows installer checks for Rust/Cargo and the MSVC C++ workload, then asks before installing missing components with winget. It initializes the Visual Studio build environment for the current PowerShell session.

The shared app icon uses rounded corners, layered glass reflections, and a refractive green lightning bolt.

## License

FlashMap is licensed under the [MIT License](LICENSE).
