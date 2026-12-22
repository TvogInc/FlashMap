pub mod http;
pub mod ipc;
pub mod stdio;

use flashmap_core::LiveWatcher;
use flashmap_core::{
    ArchitectureFileFilter, ArchitecturePageRequest, BodyRange, ContextPacker, RepositoryIndex,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

const MAX_TOOL_RESPONSE_BYTES: usize = 64_000;

#[derive(Clone)]
pub struct McpServer {
    index: Arc<RwLock<Arc<RepositoryIndex>>>,
    telemetry: Arc<ipc::Telemetry>,
    watcher: Arc<WatcherControl>,
}

#[derive(Default)]
struct WatcherControl {
    started: AtomicBool,
    stop: AtomicBool,
}

impl McpServer {
    pub fn new(root: &Path) -> Self {
        Self::with_index(RepositoryIndex::build(root))
    }

    pub fn with_index(index: RepositoryIndex) -> Self {
        Self {
            index: Arc::new(RwLock::new(Arc::new(index))),
            telemetry: Arc::new(ipc::Telemetry::default()),
            watcher: Arc::new(WatcherControl::default()),
        }
    }

    pub fn refresh(&self, root: &Path) -> Result<(), String> {
        let replacement = Arc::new(RepositoryIndex::build(root));
        let mut current = self
            .index
            .write()
            .map_err(|_| "FlashMap index snapshot lock failed".to_owned())?;
        *current = replacement;
        self.telemetry.record_refresh();
        Ok(())
    }

    pub fn telemetry_handle(&self) -> Arc<ipc::Telemetry> {
        Arc::clone(&self.telemetry)
    }

    pub fn start_watching(&self, root: &Path) -> Result<(), String> {
        if self
            .watcher
            .started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(());
        }
        self.watcher.stop.store(false, Ordering::Release);
        self.telemetry.set_watcher_status("starting", None);
        let watcher = match LiveWatcher::start(root) {
            Ok(watcher) => watcher,
            Err(error) => {
                self.watcher.started.store(false, Ordering::Release);
                self.telemetry
                    .set_watcher_status("error", Some(error.to_string()));
                return Err(format!("could not watch repository: {error}"));
            }
        };
        let server = self.clone();
        let root = root.to_owned();
        let control = Arc::clone(&self.watcher);
        if let Err(error) = thread::Builder::new()
            .name("flashmap-repository-watcher".to_owned())
            .spawn(move || {
                server.telemetry.set_watcher_status("watching", None);
                while !control.stop.load(Ordering::Acquire) {
                    let paths = match watcher.recv_timeout(Duration::from_millis(200)) {
                        Ok(paths) => paths,
                        Err(flashmap_core::watcher::WatcherError::TimedOut) => continue,
                        Err(error) => {
                            server
                                .telemetry
                                .set_watcher_status("error", Some(error.to_string()));
                            eprintln!("FlashMap file watcher stopped: {error}");
                            break;
                        }
                    };
                    let mut changed_paths = BTreeSet::new();
                    for path in paths {
                        if should_refresh_for_path(&root, &path) {
                            changed_paths.insert(path);
                        }
                    }
                    loop {
                        if control.stop.load(Ordering::Acquire) {
                            break;
                        }
                        match watcher.recv_timeout(Duration::from_millis(150)) {
                            Ok(paths) => {
                                for path in paths {
                                    if should_refresh_for_path(&root, &path) {
                                        changed_paths.insert(path);
                                    }
                                }
                            }
                            Err(flashmap_core::watcher::WatcherError::TimedOut) => break,
                            Err(error) => {
                                server
                                    .telemetry
                                    .set_watcher_status("error", Some(error.to_string()));
                                eprintln!("FlashMap file watcher stopped: {error}");
                                control.started.store(false, Ordering::Release);
                                return;
                            }
                        }
                    }
                    if changed_paths.is_empty() || control.stop.load(Ordering::Acquire) {
                        continue;
                    }
                    server.telemetry.set_watcher_status("refreshing", None);
                    match server.refresh(&root) {
                        Ok(()) => server.telemetry.set_watcher_status("watching", None),
                        Err(error) => {
                            server
                                .telemetry
                                .set_watcher_status("error", Some(error.clone()));
                            eprintln!("FlashMap index refresh failed: {error}");
                        }
                    }
                }
                if control.stop.load(Ordering::Acquire) {
                    server.telemetry.set_watcher_status("stopped", None);
                }
                control.started.store(false, Ordering::Release);
            })
        {
            self.watcher.started.store(false, Ordering::Release);
            self.telemetry
                .set_watcher_status("error", Some(error.to_string()));
            return Err(format!(
                "could not start repository watcher thread: {error}"
            ));
        }
        Ok(())
    }

    pub fn stop_watching(&self) {
        self.watcher.stop.store(true, Ordering::Release);
    }

    fn snapshot(&self) -> Result<Arc<RepositoryIndex>, String> {
        self.index
            .read()
            .map(|current| Arc::clone(&current))
            .map_err(|_| "FlashMap index snapshot lock failed".to_owned())
    }

    pub fn handle(&self, request: &Value) -> Option<Value> {
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(Value::as_str);

        let result = match method {
            Some("initialize") => json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {
                    "tools": {"listChanged": false},
                    "resources": {"subscribe": false, "listChanged": false}
                },
                "serverInfo": {"name": "FlashMap MCP", "version": "0.1.0"}
            }),
            Some("notifications/initialized") => return None,
            Some("ping") => json!({}),
            Some("tools/list") => json!({"tools": tool_definitions()}),
            Some("resources/list") => json!({"resources": [
                {"uri": "flashmap://architecture/overview", "name": "Repository architecture", "mimeType": "application/json"},
                {"uri": "flashmap://stats/telemetry", "name": "FlashMap telemetry", "mimeType": "application/json"}
            ]}),
            Some("resources/read") => self.read_resource(request),
            Some("tools/call") => self.call_tool(request),
            _ => return id.map(|id| json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})),
        };

        id.map(|id| json!({"jsonrpc":"2.0","id":id,"result":result}))
    }

    fn call_tool(&self, request: &Value) -> Value {
        let _call = self.telemetry.begin_call();
        let params = request.get("params").unwrap_or(&Value::Null);
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
        let index = match self.snapshot() {
            Ok(index) => index,
            Err(error) => return tool_error(&error),
        };

        let mut source_token_baseline: Option<Result<u64, String>> = None;
        let payload = match name {
            "get_source_graph_status" => serde_json::to_value(index.get_source_graph_status()),
            "get_repo_architecture" => {
                let focus = match arguments.get("focus_path") {
                    None => None,
                    Some(value) => match value.as_str() {
                        Some(focus) => Some(focus),
                        None => return tool_error("`focus_path` must be a string"),
                    },
                };
                let token_budget = match arguments.get("token_budget") {
                    None => 8000,
                    Some(value) => match value.as_u64().map(usize::try_from).transpose() {
                        Ok(Some(value)) if (64..=32_000).contains(&value) => value,
                        _ => {
                            return tool_error(
                                "token_budget must be an integer from 64 through 32000",
                            );
                        }
                    },
                };
                let module_offset =
                    match bounded_usize_argument(&arguments, "module_offset", 0, usize::MAX) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let module_limit = match bounded_usize_argument(&arguments, "module_limit", 0, 50) {
                    Ok(value) => value,
                    Err(error) => return tool_error(&error),
                };
                let ranked_file_offset =
                    match bounded_usize_argument(&arguments, "ranked_file_offset", 0, usize::MAX) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let ranked_file_limit =
                    match bounded_usize_argument(&arguments, "ranked_file_limit", 25, 100) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let include_tests =
                    match optional_bool_argument_default(&arguments, "include_tests", true) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let include_generated =
                    match optional_bool_argument_default(&arguments, "include_generated", true) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let include_vendored =
                    match optional_bool_argument_default(&arguments, "include_vendored", true) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                match index.get_repo_architecture_page(ArchitecturePageRequest {
                    focus_path: focus,
                    token_budget,
                    module_offset,
                    module_limit,
                    ranked_file_offset,
                    ranked_file_limit,
                    file_filter: ArchitectureFileFilter {
                        include_tests,
                        include_generated,
                        include_vendored,
                    },
                }) {
                    Ok(architecture) => {
                        if let Some(error) = architecture.scope_error.as_deref() {
                            return tool_error(error);
                        }
                        serde_json::to_value(architecture)
                    }
                    Err(error) => Err(error),
                }
            }
            "get_symbol_blast_radius" => {
                let symbol = match required_string_argument(&arguments, "symbol") {
                    Ok(symbol) => symbol,
                    Err(error) => return tool_error(&error),
                };
                let page_offset =
                    match bounded_usize_argument(&arguments, "page_offset", 0, usize::MAX) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let page_limit = match bounded_usize_argument(&arguments, "page_limit", 10, 25) {
                    Ok(value) if value > 0 => value,
                    _ => return tool_error("`page_limit` must be between 1 and 25"),
                };
                serde_json::to_value(index.get_symbol_blast_radius_page(
                    symbol,
                    page_offset,
                    page_limit,
                ))
            }
            "inspect_compressed_files" => {
                let paths = match string_array_argument(&arguments, "paths", true) {
                    Ok(paths) => paths,
                    Err(error) => return tool_error(&error),
                };
                let include = match string_array_argument(&arguments, "include_bodies_for", false) {
                    Ok(include) => include,
                    Err(error) => return tool_error(&error),
                };
                let file_offset =
                    match bounded_usize_argument(&arguments, "file_offset", 0, usize::MAX) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let file_limit = match bounded_usize_argument(&arguments, "file_limit", 40, 40) {
                    Ok(value) => value,
                    Err(error) => return tool_error(&error),
                };
                let token_budget =
                    match bounded_usize_argument(&arguments, "token_budget", 8000, 32_000) {
                        Ok(value) if value >= 64 => value,
                        _ => return tool_error("`token_budget` must be between 64 and 32000"),
                    };
                let body_char_offset =
                    match bounded_usize_argument(&arguments, "body_char_offset", 0, usize::MAX) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let body_char_limit =
                    match bounded_usize_argument(&arguments, "body_char_limit", 4000, 4000) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let inspection = index.inspect_compressed_files_page_with_body_range(
                    &paths,
                    &include,
                    file_offset,
                    file_limit,
                    token_budget,
                    BodyRange {
                        char_offset: body_char_offset,
                        char_limit: body_char_limit,
                    },
                );
                let inspected_paths: Vec<String> = inspection
                    .files
                    .iter()
                    .map(|file| file.path.clone())
                    .collect();
                source_token_baseline = Some(
                    index
                        .raw_source_token_count(&inspected_paths)
                        .and_then(|tokens| {
                            u64::try_from(tokens)
                                .map_err(|_| "Raw source token count exceeded u64".to_owned())
                        }),
                );
                serde_json::to_value(inspection)
            }
            "find_architectural_path" => {
                let from = match required_string_argument(&arguments, "from_symbol") {
                    Ok(from) => from,
                    Err(error) => return tool_error(&error),
                };
                let to = match required_string_argument(&arguments, "to_symbol") {
                    Ok(to) => to,
                    Err(error) => return tool_error(&error),
                };
                serde_json::to_value(index.find_architectural_path(from, to))
            }
            "find_request_entrypoints" => {
                let route_path = match required_string_argument(&arguments, "route_path") {
                    Ok(route_path) if route_path.starts_with('/') => route_path,
                    Ok(_) => return tool_error("`route_path` must start with `/`"),
                    Err(error) => return tool_error(&error),
                };
                let http_method = match arguments.get("http_method") {
                    None => None,
                    Some(value) => match value.as_str() {
                        Some(method)
                            if matches!(
                                method.to_ascii_uppercase().as_str(),
                                "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" | "HEAD"
                            ) =>
                        {
                            Some(method)
                        }
                        _ => {
                            return tool_error(
                                "`http_method` must be GET, POST, PUT, PATCH, DELETE, OPTIONS, or HEAD",
                            );
                        }
                    },
                };
                let page_offset =
                    match bounded_usize_argument(&arguments, "page_offset", 0, usize::MAX) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let page_limit = match bounded_usize_argument(&arguments, "page_limit", 10, 25) {
                    Ok(value) => value,
                    Err(error) => return tool_error(&error),
                };
                serde_json::to_value(index.find_request_entrypoints(
                    http_method,
                    route_path,
                    page_offset,
                    page_limit,
                ))
            }
            "trace_request_flow" => {
                let symbols = match string_array_argument(&arguments, "symbols", true) {
                    Ok(symbols) => symbols,
                    Err(error) => return tool_error(&error),
                };
                if !(2..=12).contains(&symbols.len()) {
                    return tool_error("`symbols` must contain between 2 and 12 ordered anchors");
                }
                let include_impact = match optional_bool_argument(&arguments, "include_impact") {
                    Ok(value) => value,
                    Err(error) => return tool_error(&error),
                };
                let include_hotspots = match optional_bool_argument(&arguments, "include_hotspots")
                {
                    Ok(value) => value,
                    Err(error) => return tool_error(&error),
                };
                let started = Instant::now();
                let segments: Vec<_> = symbols
                    .windows(2)
                    .map(|pair| index.find_architectural_path(&pair[0], &pair[1]))
                    .collect();
                let all_segments_found = segments.iter().all(|segment| segment.status == "found");
                let source_graph_incomplete = segments
                    .iter()
                    .any(|segment| segment.diagnostics.status != "complete");
                let has_partial = segments
                    .iter()
                    .any(|segment| segment.path_kind == "partial_source_relationships");
                let mut trace_paths = BTreeSet::new();
                for segment in &segments {
                    trace_paths.extend(segment.files.iter().cloned());
                    trace_paths.extend(
                        segment
                            .steps
                            .iter()
                            .flat_map(|step| [step.from_file.clone(), step.to_file.clone()]),
                    );
                    trace_paths.extend(
                        segment
                            .from_resolution
                            .matches
                            .iter()
                            .chain(segment.to_resolution.matches.iter())
                            .map(|declaration| declaration.path.clone()),
                    );
                }
                let last_resolved_edge = segments
                    .iter()
                    .rev()
                    .find_map(|segment| segment.diagnostics.last_resolved_edge.clone());
                let impact = if include_impact {
                    let mut impact_symbols = vec![symbols[0].clone()];
                    if symbols.last() != impact_symbols.first() {
                        impact_symbols.push(symbols.last().cloned().unwrap_or_default());
                    }
                    impact_symbols
                        .into_iter()
                        .map(|symbol| {
                            let report = index.get_symbol_blast_radius(&symbol);
                            json!({
                                "symbol": report.symbol,
                                "impact_status": report.impact_status,
                                "resolution_status": report.resolution_status,
                                "category_completeness": report.category_completeness,
                                "resolved_caller_count": report.resolved_caller_count,
                                "implementer_count": report.implementer_count,
                                "reverse_import_dependent_count": report.reverse_import_dependent_count,
                                "lexical_only_match_count": report.lexical_only_match_count,
                                "impact_breakdown": report.impact_breakdown,
                                "representative_paths": report.representative_paths,
                                "diagnostics": report.diagnostics
                            })
                        })
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                let hotspots = if include_hotspots {
                    Some(index.get_recent_hotspots_scoped(
                        &trace_paths.into_iter().collect::<Vec<_>>(),
                        &[],
                        false,
                        false,
                    ))
                } else {
                    None
                };
                let retry_appropriate = segments
                    .iter()
                    .any(|segment| segment.diagnostics.retry_appropriate);
                let retry_guidance = if source_graph_incomplete && retry_appropriate {
                    "Source-graph construction is still running. Poll get_source_graph_status, then retry the trace after a new snapshot is published or construction completes.".to_owned()
                } else if source_graph_incomplete {
                    "One or more segments are incomplete and will not continue automatically. Review each segment's diagnostics; narrow the indexed repository if a hard safety ceiling was reached.".to_owned()
                } else {
                    "The indexed source graph completed; retrying the same trace is unlikely to change the result.".to_owned()
                };
                Ok(json!({
                    "status": if source_graph_incomplete {
                        "partial_source_graph"
                    } else if all_segments_found {
                        "source_relationships_found"
                    } else if has_partial {
                        "unresolved_source_boundary"
                    } else {
                        "no_source_path"
                    },
                    "ordered_anchors": symbols,
                    "segments": segments,
                    "elapsed_ms": started.elapsed().as_millis(),
                    "retry_appropriate": retry_appropriate,
                    "retry_guidance": retry_guidance,
                    "last_resolved_edge": last_resolved_edge,
                    "impact": if include_impact { Some(impact) } else { None },
                    "hotspots": hotspots,
                    "trace_scope": "Anchors are supplied by the caller and evaluated in order. Go call and callback-registration edges are source-backed and include evidence/confidence. Unresolved interface dispatch and wrapper arguments are explicit boundaries. Import paths are separate fallback data, never call transitions.",
                    "evidence": index.evidence("indexed_source_files".to_owned())
                }))
            }
            "get_recent_hotspots" => {
                let paths = match string_array_argument(&arguments, "paths", false) {
                    Ok(paths) if paths.len() <= 50 => paths,
                    Ok(_) => return tool_error("`paths` must contain no more than 50 entries"),
                    Err(error) => return tool_error(&error),
                };
                let symbols = match string_array_argument(&arguments, "symbols", false) {
                    Ok(symbols) if symbols.len() <= 12 => symbols,
                    Ok(_) => return tool_error("`symbols` must contain no more than 12 entries"),
                    Err(error) => return tool_error(&error),
                };
                let include_generated =
                    match optional_bool_argument(&arguments, "include_generated") {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let include_vendored = match optional_bool_argument(&arguments, "include_vendored")
                {
                    Ok(value) => value,
                    Err(error) => return tool_error(&error),
                };
                let page_offset =
                    match bounded_usize_argument(&arguments, "page_offset", 0, usize::MAX) {
                        Ok(value) => value,
                        Err(error) => return tool_error(&error),
                    };
                let page_limit = match bounded_usize_argument(&arguments, "page_limit", 25, 25) {
                    Ok(value) if value > 0 => value,
                    _ => return tool_error("`page_limit` must be between 1 and 25"),
                };
                serde_json::to_value(index.get_recent_hotspots_scoped_page(
                    &paths,
                    &symbols,
                    include_generated,
                    include_vendored,
                    page_offset,
                    page_limit,
                ))
            }
            _ => Ok(json!({"error": "Unknown FlashMap tool"})),
        };

        match payload {
            Ok(payload) => {
                let text = payload.to_string();
                let response = json!({
                    "content": [{"type":"text","text":text}],
                    "isError": false
                });
                if response.to_string().len() > MAX_TOOL_RESPONSE_BYTES {
                    return tool_error(
                        "Tool response exceeded the 64000-byte output limit. Narrow the scope, reduce page_limit, use fewer trace anchors, or disable optional impact/hotspot sections.",
                    );
                }
                if name == "inspect_compressed_files" {
                    let source_tokens = source_token_baseline.unwrap_or_else(|| {
                        Err("Inspection source token baseline was not computed".to_owned())
                    });
                    match (source_tokens, ContextPacker::exact_tokens(&text)) {
                        (Ok(source_tokens), Ok(response_tokens)) => {
                            match u64::try_from(response_tokens) {
                                Ok(response_tokens) => self
                                    .telemetry
                                    .record_token_comparison(source_tokens, response_tokens),
                                Err(_) => self.telemetry.record_token_savings_error(
                                    "Inspection response token count exceeded u64".to_owned(),
                                ),
                            }
                        }
                        (Err(error), _) | (_, Err(error)) => {
                            self.telemetry.record_token_savings_error(error);
                        }
                    }
                }
                response
            }
            Err(error) => json!({
                "content": [{"type":"text","text":error.to_string()}],
                "isError": true
            }),
        }
    }

    fn read_resource(&self, request: &Value) -> Value {
        let uri = request
            .pointer("/params/uri")
            .and_then(Value::as_str)
            .unwrap_or("");
        let (name, text) = match uri {
            "flashmap://architecture/overview" => {
                let index = match self.snapshot() {
                    Ok(index) => index,
                    Err(error) => return json!({"contents":[],"error":error}),
                };
                match index
                    .get_repo_architecture(None, 8000)
                    .and_then(serde_json::to_value)
                {
                    Ok(architecture) => ("FlashMap architecture", architecture.to_string()),
                    Err(error) => {
                        return json!({
                            "contents": [],
                            "error": format!("could not serialize architecture: {error}")
                        });
                    }
                }
            }
            "flashmap://stats/telemetry" => match serde_json::to_string(&self.telemetry.snapshot())
            {
                Ok(text) => ("FlashMap telemetry", text),
                Err(error) => {
                    return json!({
                        "contents": [],
                        "error": format!("could not serialize telemetry: {error}")
                    });
                }
            },
            _ => (
                "Unknown resource",
                json!({"error":"Unknown FlashMap resource"}).to_string(),
            ),
        };
        json!({"contents":[{"uri":uri,"name":name,"text":text,"mimeType":"application/json"}]})
    }
}

fn should_refresh_for_path(root: &Path, path: &Path) -> bool {
    let normalized_root = normalize_event_path(root);
    let normalized_path = normalize_event_path(path);
    let relative = normalized_path
        .strip_prefix(&normalized_root)
        .or_else(|_| path.strip_prefix(root));
    let Ok(relative) = relative else {
        return false;
    };
    if relative.components().any(|component| {
        let name = component.as_os_str().to_string_lossy();
        matches!(
            name.as_ref(),
            ".git"
                | "target"
                | "node_modules"
                | "vendor"
                | ".venv"
                | "dist"
                | "build"
                | ".cache"
                | "DerivedData"
        )
    }) {
        return false;
    }
    if path.is_dir() || relative.as_os_str().is_empty() {
        return true;
    }
    if flashmap_core::walker::language_for_path(&normalized_path).is_some() {
        return true;
    }
    matches!(
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default(),
        "go.mod"
            | "go.sum"
            | "Cargo.toml"
            | "Cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "pyproject.toml"
            | "requirements.txt"
    )
}

fn normalize_event_path(path: &Path) -> PathBuf {
    if let Ok(normalized) = std::fs::canonicalize(path) {
        return normalized;
    }
    let mut ancestor = path;
    let mut missing_components = Vec::new();
    while !ancestor.exists() {
        if let Some(name) = ancestor.file_name() {
            missing_components.push(name.to_os_string());
        }
        let Some(parent) = ancestor.parent() else {
            return path.to_owned();
        };
        ancestor = parent;
    }
    let mut normalized = std::fs::canonicalize(ancestor).unwrap_or_else(|_| ancestor.to_owned());
    for component in missing_components.into_iter().rev() {
        normalized.push(component);
    }
    normalized
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({"name":"get_source_graph_status","description":"Return the background source-graph build phase, progress, indexed/total file coverage, elapsed time, and any worker error. Start a build by running a graph-backed query, then poll this tool until status is complete or a resource-limited partial result is reported.","inputSchema":{"type":"object","properties":{}}}),
        json!({"name":"get_repo_architecture","description":"Return a compact architecture summary with top-ranked files, file-role labels/counts, and PageRank score components. The default ranking includes production, test, generated, and vendored files; filters can omit non-production roles. Module details are paged explicitly; offsets/limits are reported with continuation offsets. token_budget is enforced against the exact serialized JSON token count (64-32000, default 8000). Includes index timestamp and Git revision freshness. A focus_path outside the indexed repository is an explicit scope_outside_root error.","inputSchema":{"type":"object","properties":{"token_budget":{"type":"integer","minimum":64,"maximum":32000,"default":8000},"focus_path":{"type":"string"},"module_offset":{"type":"integer","minimum":0,"default":0},"module_limit":{"type":"integer","minimum":0,"maximum":50,"default":0},"ranked_file_offset":{"type":"integer","minimum":0,"default":0},"ranked_file_limit":{"type":"integer","minimum":0,"maximum":100,"default":25},"include_tests":{"type":"boolean","default":true},"include_generated":{"type":"boolean","default":true},"include_vendored":{"type":"boolean","default":true}}}}),
        json!({"name":"get_symbol_blast_radius","description":"Return a bounded, PageRank-ordered blast radius with paged results. Distinguishes complete zeros from not-found symbols and incomplete source graphs; AST callers/candidate implementers include per-category completeness. Reverse imports and lexical-only results remain separate. Use page_offset from next_offset to continue; qualify ambiguous symbols as path/to/file::Symbol.","inputSchema":{"type":"object","properties":{"symbol":{"type":"string","description":"Symbol name, optionally qualified as path/to/file::Symbol."},"page_offset":{"type":"integer","minimum":0,"default":0},"page_limit":{"type":"integer","minimum":1,"maximum":25,"default":10}},"required":["symbol"]}}),
        json!({"name":"inspect_compressed_files","description":"Return bounded AST signatures and opt-in function bodies. Exact serialized token count and a 16 KB response-size cap are enforced; preflight warnings identify likely oversized requests. Missing paths include repository-aware suffix suggestions. Body text is pageable per symbol with body_char_offset/body_char_limit and next_body_char_offset; unmatched names list available declarations.","inputSchema":{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"maxItems":500},"include_bodies_for":{"type":"array","items":{"type":"string"},"maxItems":8},"file_offset":{"type":"integer","minimum":0,"default":0},"file_limit":{"type":"integer","minimum":0,"maximum":40,"default":40},"body_char_offset":{"type":"integer","minimum":0,"default":0},"body_char_limit":{"type":"integer","minimum":0,"maximum":4000,"default":4000},"token_budget":{"type":"integer","minimum":64,"maximum":32000,"default":8000}},"required":["paths"]}}),
        json!({"name":"find_architectural_path","description":"Return an ordered source-backed path. Go edges cover calls and registration evidence. Rust, Python, TypeScript, and JavaScript resolve unique same-file direct calls and selected cross-file direct calls through unambiguous explicit imports; dynamic method dispatch remains unresolved. Edge kinds, evidence, confidence, and unresolved boundaries are explicit. Import-graph paths are returned only in separate import_fallback fields and never presented as calls. Qualify ambiguous symbols as path/to/file::Symbol.","inputSchema":{"type":"object","properties":{"from_symbol":{"type":"string","description":"Symbol name, optionally qualified as path/to/file::Symbol."},"to_symbol":{"type":"string","description":"Symbol name, optionally qualified as path/to/file::Symbol."}},"required":["from_symbol","to_symbol"]}}),
        json!({"name":"find_request_entrypoints","description":"Find Go handler registrations for an exact route path, optionally filtered by HTTP method. Returns source-located registration evidence, resolved handler declarations where available, ambiguity/unresolved status, graph completeness, and paging. Route strings are not treated as calls; use find_architectural_path to trace resolved edges from a discovered handler.","inputSchema":{"type":"object","properties":{"route_path":{"type":"string","description":"Exact route string, including dynamic segments, starting with /."},"http_method":{"type":"string","enum":["GET","POST","PUT","PATCH","DELETE","OPTIONS","HEAD"]},"page_offset":{"type":"integer","minimum":0,"default":0},"page_limit":{"type":"integer","minimum":1,"maximum":25,"default":10}},"required":["route_path"]}}),
        json!({"name":"trace_request_flow","description":"Trace caller-supplied ordered symbols with bounded partial-result diagnostics (elapsed time, last resolved edge, source-graph completeness, and retry guidance). Optionally include compact blast-radius summaries for the endpoint symbols and hotspots scoped to the returned trace paths.","inputSchema":{"type":"object","properties":{"symbols":{"type":"array","items":{"type":"string"},"minItems":2,"maxItems":12,"description":"File-qualified symbols in the exact request-flow order to inspect."},"include_impact":{"type":"boolean","default":false},"include_hotspots":{"type":"boolean","default":false}},"required":["symbols"]}}),
        json!({"name":"get_recent_hotspots","description":"Report PageRank-ordered hotspot rankings, optionally scoped to directories/files or symbols. Returns at most 25 files per page with total_files and next_offset. Generated and vendored files are excluded by default. Includes analyzed commit count, sparse-history status, scope resolution, dirty-index confidence, and score components.","inputSchema":{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"maxItems":50,"description":"File or directory prefixes; used as a union with symbol scope."},"symbols":{"type":"array","items":{"type":"string"},"maxItems":12,"description":"Symbols; scope includes declarations and one-hop source relationships."},"include_generated":{"type":"boolean","default":false},"include_vendored":{"type":"boolean","default":false},"page_offset":{"type":"integer","minimum":0,"default":0},"page_limit":{"type":"integer","minimum":1,"maximum":25,"default":25}}}}),
    ]
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type":"text","text":message}],
        "isError": true
    })
}

fn string_array_argument(
    arguments: &Value,
    name: &str,
    required: bool,
) -> Result<Vec<String>, String> {
    let Some(value) = arguments.get(name) else {
        return if required {
            Err(format!("missing required `{name}` array"))
        } else {
            Ok(Vec::new())
        };
    };
    let Some(values) = value.as_array() else {
        return Err(format!("`{name}` must be an array of strings"));
    };
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| format!("`{name}` must contain only strings"))
        })
        .collect()
}

fn required_string_argument<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing or invalid required `{name}` string"))
}

fn bounded_usize_argument(
    arguments: &Value,
    name: &str,
    default: usize,
    maximum: usize,
) -> Result<usize, String> {
    let Some(value) = arguments.get(name) else {
        return Ok(default);
    };
    let parsed = value
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| format!("`{name}` must be a non-negative integer"))?;
    if parsed > maximum {
        return Err(format!("`{name}` must not exceed {maximum}"));
    }
    Ok(parsed)
}

fn optional_bool_argument(arguments: &Value, name: &str) -> Result<bool, String> {
    optional_bool_argument_default(arguments, name, false)
}

fn optional_bool_argument_default(
    arguments: &Value,
    name: &str,
    default: bool,
) -> Result<bool, String> {
    match arguments.get(name) {
        None => Ok(default),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("`{name}` must be a boolean")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn wait_for_source_graph(server: &McpServer) -> Result<(), Box<dyn std::error::Error>> {
        let index = server.snapshot().map_err(std::io::Error::other)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = index.get_source_graph_status();
            if !matches!(status.status.as_str(), "queued" | "building" | "resolving") {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("source-graph build timed out".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn handles_initialize_tools_and_resources() -> Result<(), std::io::Error> {
        let root = std::env::temp_dir().join(format!("flashmap-mcp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.rs"), "pub fn main() {}")?;
        let server = McpServer::new(&root);

        let initialized =
            server.handle(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}));
        assert!(initialized.is_some());

        let tools =
            server.handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
        let text = tools.map(|value| value.to_string()).unwrap_or_default();
        assert_eq!(text.matches("inputSchema").count(), 8);
        let tools: Value = serde_json::from_str(&text)?;
        let architecture = tools["result"]["tools"]
            .as_array()
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|tool| tool["name"] == "get_repo_architecture")
            })
            .ok_or_else(|| std::io::Error::other("architecture tool schema is missing"))?;
        assert_eq!(
            architecture["inputSchema"]["properties"]["include_tests"]["default"],
            true
        );
        assert_eq!(
            architecture["inputSchema"]["properties"]["include_vendored"]["type"],
            "boolean"
        );
        let impact = tools["result"]["tools"]
            .as_array()
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|tool| tool["name"] == "get_symbol_blast_radius")
            })
            .ok_or_else(|| std::io::Error::other("blast-radius tool schema is missing"))?;
        assert_eq!(
            impact["inputSchema"]["properties"]["page_offset"]["type"],
            "integer"
        );
        assert_eq!(
            impact["inputSchema"]["properties"]["page_limit"]["maximum"],
            25
        );
        let architectural_path = tools["result"]["tools"]
            .as_array()
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|tool| tool["name"] == "find_architectural_path")
            })
            .ok_or_else(|| std::io::Error::other("architectural-path tool schema is missing"))?;
        let path_description = architectural_path["description"]
            .as_str()
            .ok_or_else(|| std::io::Error::other("architectural-path description is missing"))?;
        assert!(path_description.contains("selected cross-file direct calls"));
        assert!(path_description.contains("unambiguous explicit imports"));
        let entrypoints = tools["result"]["tools"]
            .as_array()
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|tool| tool["name"] == "find_request_entrypoints")
            })
            .ok_or_else(|| std::io::Error::other("entrypoint tool schema is missing"))?;
        assert_eq!(
            entrypoints["inputSchema"]["properties"]["route_path"]["type"],
            "string"
        );
        let hotspots = tools["result"]["tools"]
            .as_array()
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|tool| tool["name"] == "get_recent_hotspots")
            })
            .ok_or_else(|| std::io::Error::other("hotspot tool schema is missing"))?;
        assert_eq!(
            hotspots["inputSchema"]["properties"]["page_offset"]["type"],
            "integer"
        );

        let resource = server.handle(&json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"flashmap://architecture/overview"}}));
        assert!(resource.is_some());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn source_graph_status_and_telemetry_are_measured() -> Result<(), Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-graph-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        fs::write(root.join("main.go"), "package main\nfunc Start() {}\n")?;
        let server = McpServer::new(&root);

        let status_request = json!({
            "jsonrpc":"2.0",
            "id":1,
            "method":"tools/call",
            "params":{"name":"get_source_graph_status","arguments":{}}
        });
        let response = server
            .handle(&status_request)
            .ok_or("graph status response missing")?;
        let report: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("graph status text missing")?,
        )?;
        assert!(report["phase"].as_str().is_some());

        wait_for_source_graph(&server)?;
        let response = server
            .handle(&status_request)
            .ok_or("completed graph status response missing")?;
        let report: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("completed graph status text missing")?,
        )?;
        assert_eq!(report["status"], "complete");
        assert_eq!(report["progress_percent"], 100);
        assert_eq!(report["indexed_source_files"], 1);
        assert!(report["scope"].as_str().is_some_and(|scope| {
            scope.contains("selected cross-file direct calls through unambiguous explicit imports")
        }));
        let telemetry = server.telemetry_handle().snapshot();
        assert_eq!(telemetry.total_agent_calls, 2);
        assert!(telemetry.average_call_ms >= 0.0);
        assert_eq!(telemetry.tokens_saved, None);
        assert_eq!(telemetry.tokens_saved_status, "not_measured");
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn telemetry_measures_inspection_tokens_against_selected_raw_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-token-savings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src"))?;
        let source = (0..100)
            .map(|index| format!("package sample\nfunc Run{index}() {{}}\n"))
            .collect::<String>();
        fs::write(root.join("src/sample.go"), &source)?;
        let server = McpServer::with_index(RepositoryIndex::build(&root));
        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{
                    "name":"inspect_compressed_files",
                    "arguments":{"paths":["src/sample.go"]}
                }
            }))
            .ok_or("inspection response missing")?;
        let response_text = response["result"]["content"][0]["text"]
            .as_str()
            .ok_or("inspection result text missing")?;
        let source_tokens = u64::try_from(ContextPacker::exact_tokens(&source)?)?;
        let response_tokens = u64::try_from(ContextPacker::exact_tokens(response_text)?)?;

        let telemetry = server.telemetry_handle().snapshot();
        assert_eq!(telemetry.tokens_saved_measurements, 1);
        assert_eq!(telemetry.source_tokens_compared, source_tokens);
        assert_eq!(telemetry.response_tokens_compared, response_tokens);
        assert_eq!(
            telemetry.tokens_saved,
            Some(source_tokens.saturating_sub(response_tokens))
        );
        assert_eq!(telemetry.tokens_saved_status, "measured");
        assert!(telemetry.token_savings_scope.contains("selected raw files"));
        assert!(telemetry.token_savings_error.is_none());

        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn file_watcher_debounces_changes_and_refreshes_index() -> Result<(), Box<dyn std::error::Error>>
    {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-watcher-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        fs::write(root.join("initial.rs"), "pub fn initial() {}\n")?;
        let server = McpServer::new(&root);
        server
            .start_watching(&root)
            .map_err(std::io::Error::other)?;

        fs::write(root.join("new_file.rs"), "pub fn new_file() {}\n")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while server.telemetry_handle().snapshot().index_refreshes == 0 {
            if Instant::now() >= deadline {
                server.stop_watching();
                return Err("watcher did not refresh the repository index".into());
            }
            thread::sleep(Duration::from_millis(20));
        }

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{
                    "name":"get_repo_architecture",
                    "arguments":{"token_budget":256}
                }
            }))
            .ok_or("architecture response missing after watcher refresh")?;
        let report: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("architecture response text missing")?,
        )?;
        assert_eq!(report["file_count"], 2);

        fs::remove_file(root.join("new_file.rs"))?;
        let delete_deadline = Instant::now() + Duration::from_secs(5);
        while server.telemetry_handle().snapshot().index_refreshes < 2 {
            if Instant::now() >= delete_deadline {
                server.stop_watching();
                return Err("watcher did not refresh after a source deletion".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":2,
                "method":"tools/call",
                "params":{
                    "name":"get_repo_architecture",
                    "arguments":{"token_budget":256}
                }
            }))
            .ok_or("architecture response missing after source deletion")?;
        let report: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("architecture response text missing after deletion")?,
        )?;
        assert_eq!(report["file_count"], 1);

        server.stop_watching();
        let stop_deadline = Instant::now() + Duration::from_secs(2);
        while server.telemetry_handle().snapshot().watcher_status != "stopped"
            && Instant::now() < stop_deadline
        {
            thread::sleep(Duration::from_millis(20));
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn request_entrypoint_tool_returns_route_evidence() -> Result<(), Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-entrypoint-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        fs::write(
            root.join("routes.go"),
            "package routes\ntype Router struct{}\nfunc (r *Router) Handle(pattern string, handler any) {}\nfunc Create() {}\nfunc Register(r *Router) { r.Handle(\"POST /pods\", Create) }\n",
        )?;
        let server = McpServer::new(&root);
        wait_for_source_graph(&server)?;

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{
                    "name":"find_request_entrypoints",
                    "arguments":{"http_method":"POST","route_path":"/pods"}
                }
            }))
            .ok_or("entrypoint query did not return a response")?;
        let report: Value = serde_json::from_str(
            response
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .ok_or("entrypoint report text missing")?,
        )?;
        assert_eq!(report["status"], "found");
        assert_eq!(report["matches"][0]["handler"]["name"], "Create");
        assert!(
            report["matches"][0]["evidence_path"]
                .as_str()
                .is_some_and(|path| path.ends_with("routes.go"))
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn hotspot_tool_returns_confidence_components_and_pages()
    -> Result<(), Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-hotspots-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src"))?;
        let repository = git2::Repository::init(&root)?;
        let mut previous = None;
        for sequence in 0..2 {
            fs::write(
                root.join("src/a.rs"),
                format!("pub fn a() {{ let revision = {sequence}; }}\n"),
            )?;
            fs::write(
                root.join("src/b.rs"),
                format!("pub fn b() {{ let revision = {sequence}; }}\n"),
            )?;
            let mut git_index = repository.index()?;
            git_index.add_path(std::path::Path::new("src/a.rs"))?;
            git_index.add_path(std::path::Path::new("src/b.rs"))?;
            git_index.write()?;
            let tree = repository.find_tree(git_index.write_tree()?)?;
            let time = git2::Time::new(1_700_000_000 + sequence, 0);
            let signature = git2::Signature::new("FlashMap Test", "test@example.invalid", &time)?;
            let parent = previous
                .map(|oid| repository.find_commit(oid))
                .transpose()?;
            let parents = parent.iter().collect::<Vec<_>>();
            previous = Some(repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "update source fixtures",
                &tree,
                &parents,
            )?);
        }
        let server = McpServer::new(&root);

        let call = |page_offset| {
            server.handle(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{
                    "name":"get_recent_hotspots",
                    "arguments":{
                        "paths":["src"],
                        "page_offset":page_offset,
                        "page_limit":1
                    }
                }
            }))
        };
        let response = call(0).ok_or("hotspot query did not return a response")?;
        let report: Value = serde_json::from_str(
            response
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .ok_or("hotspot report text missing")?,
        )?;
        assert_eq!(report["status"], "files_found");
        assert_eq!(report["history_confidence"], "sparse");
        assert_eq!(report["ranking_confidence"], "limited");
        assert!(
            report["ranking_note"]
                .as_str()
                .is_some_and(|note| note.contains("weak signal"))
        );
        assert_eq!(
            report["index_confidence"],
            "indexed_revision_matches_checkout"
        );
        assert_eq!(report["analyzed_commits"], 2);
        assert_eq!(report["total_files"], 2);
        assert_eq!(report["next_offset"], 1);
        assert!(
            report["files"][0]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("src/a.rs"))
        );
        let hotspot = &report["files"][0];
        assert_eq!(
            hotspot["score"],
            hotspot["centrality_component"].as_f64().unwrap_or_default()
                + hotspot["changed_commit_component"]
                    .as_u64()
                    .unwrap_or_default() as f64
        );

        let second = call(1).ok_or("second hotspot page did not return a response")?;
        let second: Value = serde_json::from_str(
            second
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .ok_or("second hotspot page text missing")?,
        )?;
        assert!(
            second["files"][0]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("src/b.rs"))
        );
        assert!(second["next_offset"].is_null());
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn query_results_expose_bounded_evidence_and_unresolved_boundaries()
    -> Result<(), Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-evidence-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src"))?;
        fs::write(
            root.join("src/a.rs"),
            "use crate::b::run_b;\npub fn run_a() { run_b(); }",
        )?;
        fs::write(root.join("src/b.rs"), "pub fn run_b() { let value = 1; }")?;
        let server = McpServer::new(&root);
        wait_for_source_graph(&server)?;

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{
                    "name":"get_repo_architecture",
                    "arguments":{"focus_path":"src/a.rs","token_budget":256}
                }
            }))
            .ok_or("architecture request did not return a response")?;
        let architecture: Value = serde_json::from_str(
            response
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .ok_or("missing architecture text")?,
        )?;
        assert_eq!(architecture["scope"], "src/a.rs");
        assert_eq!(architecture["scope_resolution_status"], "matched");
        assert_eq!(architecture["file_count"], 1);
        assert!(architecture["returned_tokens"].as_u64().unwrap_or(u64::MAX) <= 256);
        assert!(
            architecture["evidence"]["indexed_at_unix_ms"]
                .as_u64()
                .is_some()
        );

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":6,
                "method":"tools/call",
                "params":{
                    "name":"get_repo_architecture",
                    "arguments":{"focus_path":root.join("../outside").to_string_lossy()}
                }
            }))
            .ok_or("out-of-root scope request did not return a response")?;
        assert_eq!(response["result"]["isError"], true);
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .is_some_and(|text| text.contains("scope_outside_root"))
        );

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":2,
                "method":"tools/call",
                "params":{
                    "name":"inspect_compressed_files",
                    "arguments":{
                        "paths":["src/a.rs","missing.rs"],
                        "include_bodies_for":["run_a","missing_function"]
                    }
                }
            }))
            .ok_or("inspection request did not return a response")?;
        let inspection: Value = serde_json::from_str(
            response
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .ok_or("missing inspection text")?,
        )?;
        assert_eq!(inspection["missing_path_count"], 1);
        assert_eq!(
            inspection["files"][0]["requested_bodies"][0]["status"],
            "included"
        );
        assert_eq!(
            inspection["files"][0]["requested_bodies"][1]["status"],
            "not_found"
        );

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":3,
                "method":"tools/call",
                "params":{
                    "name":"find_architectural_path",
                    "arguments":{
                        "from_symbol":"src/a.rs::run_a",
                        "to_symbol":"src/b.rs::run_b"
                    }
                }
            }))
            .ok_or("path request did not return a response")?;
        let path: Value = serde_json::from_str(
            response
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .ok_or("missing path text")?,
        )?;
        assert_eq!(path["status"], "found");
        assert_eq!(path["steps"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            path["steps"][0]["confidence"],
            "resolved_imported_file_symbol"
        );
        assert_eq!(path["steps"][0]["edge_type"], "call");

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":4,
                "method":"tools/call",
                "params":{
                    "name":"trace_request_flow",
                    "arguments":{
                        "symbols":["src/a.rs::run_a","src/b.rs::run_b"],
                        "include_impact":true,
                        "include_hotspots":true
                    }
                }
            }))
            .ok_or("request-flow trace did not return a response")?;
        let trace: Value = serde_json::from_str(
            response
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .ok_or("missing request-flow trace text")?,
        )?;
        assert_eq!(trace["status"], "source_relationships_found");
        assert_eq!(trace["segments"].as_array().map(Vec::len), Some(1));
        assert!(trace["elapsed_ms"].as_u64().is_some());
        assert_eq!(trace["impact"].as_array().map(Vec::len), Some(2));
        assert_eq!(trace["hotspots"]["status"], "no_git_history");
        assert_eq!(trace["segments"][0]["diagnostics"]["status"], "complete");
        assert!(
            trace["trace_scope"]
                .as_str()
                .is_some_and(|scope| scope.contains("Import paths are separate fallback"))
        );

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":7,
                "method":"tools/call",
                "params":{
                    "name":"get_recent_hotspots",
                    "arguments":{"page_offset":0,"page_limit":1}
                }
            }))
            .ok_or("paged hotspot response missing")?;
        let hotspot_page: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("hotspot page text missing")?,
        )?;
        assert_eq!(hotspot_page["page_offset"], 0);
        assert_eq!(hotspot_page["page_limit"], 1);
        assert!(hotspot_page["next_offset"].is_null());

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":5,
                "method":"tools/call",
                "params":{
                    "name":"get_repo_architecture",
                    "arguments":{"token_budget":32}
                }
            }))
            .ok_or("invalid-budget request did not return a response")?;
        assert_eq!(response["result"]["isError"], true);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn queries_use_immutable_snapshots_during_refresh() -> Result<(), Box<dyn std::error::Error>> {
        let first =
            std::env::temp_dir().join(format!("flashmap-mcp-snapshot-a-{}", std::process::id()));
        let second =
            std::env::temp_dir().join(format!("flashmap-mcp-snapshot-b-{}", std::process::id()));
        let _ = fs::remove_dir_all(&first);
        let _ = fs::remove_dir_all(&second);
        fs::create_dir_all(&first)?;
        fs::create_dir_all(&second)?;
        fs::write(first.join("a.rs"), "pub fn first() {}")?;
        fs::write(second.join("b.rs"), "pub fn second() {}")?;
        let server = McpServer::new(&first);
        let query_server = server.clone();
        let query = std::thread::spawn(move || {
            for id in 0..20 {
                let response = query_server
                    .handle(&json!({
                        "jsonrpc":"2.0",
                        "id":id,
                        "method":"tools/call",
                        "params":{"name":"get_repo_architecture","arguments":{}}
                    }))
                    .ok_or_else(|| std::io::Error::other("query response missing"))?;
                if response["result"]["isError"] == true {
                    return Err(std::io::Error::other(
                        "query failed while refreshing snapshot",
                    ));
                }
            }
            Ok::<(), std::io::Error>(())
        });
        server.refresh(&second)?;
        query
            .join()
            .map_err(|_| std::io::Error::other("query thread panicked"))??;
        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":30,
                "method":"tools/call",
                "params":{"name":"get_repo_architecture","arguments":{}}
            }))
            .ok_or("post-refresh query response missing")?;
        let architecture: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("architecture text missing")?,
        )?;
        assert_eq!(
            architecture["root"],
            second.to_string_lossy().replace('\\', "/")
        );
        fs::remove_dir_all(first)?;
        fs::remove_dir_all(second)?;
        Ok(())
    }

    #[test]
    fn incomplete_path_status_survives_mcp_serialization() -> Result<(), Box<dyn std::error::Error>>
    {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-partial-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        fs::write(
            root.join("flow.go"),
            "package api\nfunc Start() { Target() }\nfunc Target() {}\n",
        )?;
        let index = RepositoryIndex::build_with_source_graph_budget(
            &root,
            std::time::Duration::ZERO,
            usize::MAX,
        );
        let server = McpServer::with_index(index);
        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{
                    "name":"find_architectural_path",
                    "arguments":{"from_symbol":"Start","to_symbol":"Target"}
                }
            }))
            .ok_or("path response missing")?;
        let path: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("path result text missing")?,
        )?;
        assert!(matches!(
            path["status"].as_str(),
            Some("no_source_path_with_incomplete_graph" | "found")
        ));
        if path["status"] == "no_source_path_with_incomplete_graph" {
            assert_eq!(path["diagnostics"]["coverage_status"], "partial");
        }
        wait_for_source_graph(&server)?;

        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":2,
                "method":"tools/call",
                "params":{
                    "name":"get_symbol_blast_radius",
                    "arguments":{"symbol":"Target"}
                }
            }))
            .ok_or("blast-radius response missing")?;
        let impact: Value = serde_json::from_str(
            response["result"]["content"][0]["text"]
                .as_str()
                .ok_or("blast-radius result text missing")?,
        )?;
        assert_ne!(impact["impact_status"], "incomplete_source_graph");
        assert_eq!(impact["resolved_caller_count"], 1);
        assert_eq!(impact["implementer_count"], 0);

        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn oversized_tool_content_returns_actionable_error() -> Result<(), Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("flashmap-mcp-bounded-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        let server = McpServer::new(&root);
        let long_symbol = "x".repeat(70_000);
        let response = server
            .handle(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"tools/call",
                "params":{
                    "name":"find_architectural_path",
                    "arguments":{"from_symbol":long_symbol,"to_symbol":"Target"}
                }
            }))
            .ok_or("oversized query response missing")?;
        assert_eq!(response["result"]["isError"], true);
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .is_some_and(|text| text.contains("64000-byte output limit"))
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
