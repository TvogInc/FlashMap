<!-- FLASHMAP-MCP:START -->
## Codebase Navigation & Context Rules (FlashMap MCP)

You have access to **FlashMap MCP**, a sub-10ms AST and dependency-graph engine for this repository. **Always prefer FlashMap MCP tools over raw `grep`, `find`, `list_dir`, or full-file reads** when exploring, tracing dependencies, or planning edits.

### Mandatory Tool-Routing Workflow

1. **Orient First (`get_repo_architecture`)**
   - Before searching or opening files in an unfamiliar directory or starting a multi-file task, call `get_repo_architecture` (e.g., `token_budget: 8000`, optionally scoped with `focus_path`).
   - Do **not** run recursive directory listings or blind `grep` queries until you have inspected the architectural skeleton.

2. **Read Skeletons Before Full Files (`inspect_compressed_files`)**
   - When you need to understand multiple files at once, call `inspect_compressed_files` first to get stripped AST signatures, types, and imports without implementation noise.
   - Pass `include_bodies_for: ["symbol_name"]` *only* for the exact functions you intend to edit or debug.

3. **Check Blast Radius Before Refactoring (`get_symbol_blast_radius`)**
   - Before modifying, renaming, or changing the signature of any shared function, struct, class, interface, or module, **you must call `get_symbol_blast_radius`** to identify all downstream callers and transitive dependents.

4. **Trace Cross-Module Flows (`find_architectural_path`)**
   - To understand how two distant components interact, call `find_architectural_path(from_symbol, to_symbol)` instead of manually hopping through import chains.

5. **Identify High-Risk Files (`get_recent_hotspots`)**
   - When debugging regressions or assessing architectural risk, call `get_recent_hotspots` to see high-centrality files with frequent recent churn.

### CLI Fallback (If MCP Tools Are Unavailable)
If you are running in an environment without active MCP tool bindings, run `flashmap context --tokens 8000` via your terminal tool before reading files manually.
<!-- FLASHMAP-MCP:END -->
