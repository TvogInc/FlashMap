use crate::dependencies::DependencyIndex;
use crate::skeletonizer::Language;
use crate::walker::{SourceFile, normalize_path};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tree_sitter::{Node, Parser};

const SOURCE_GRAPH_BATCH_SIZE: usize = 256;
const SOURCE_GRAPH_MIN_SNAPSHOT_INTERVAL: usize = 4_096;
const SOURCE_GRAPH_MAX_SNAPSHOTS: usize = 8;
pub const DEFAULT_SOURCE_GRAPH_BUDGET_MS: u64 = 30_000;
pub const DEFAULT_SOURCE_GRAPH_BUDGET: Duration =
    Duration::from_millis(DEFAULT_SOURCE_GRAPH_BUDGET_MS);
pub const DEFAULT_SOURCE_GRAPH_MAX_FILES: usize = 50_000;
pub const MAX_SOURCE_GRAPH_BUDGET_MS: u64 = 300_000;
pub const MAX_SOURCE_GRAPH_MAX_FILES: usize = 200_000;

#[derive(Debug, Clone, Serialize)]
pub struct SourceFunction {
    pub id: String,
    pub path: String,
    pub language: String,
    pub package: String,
    pub name: String,
    pub receiver: Option<String>,
    pub signature: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceRelationship {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
    pub source: String,
    pub confidence: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteRegistration {
    pub method: Option<String>,
    pub route_path: String,
    pub handler: Option<String>,
    pub handler_expression: String,
    pub registration_function: String,
    pub path: String,
    pub line: usize,
    pub source: String,
    pub confidence: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnresolvedBoundary {
    pub from: String,
    pub callee: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
    pub source: String,
    pub reason: String,
    pub confidence: String,
    pub candidates: Vec<String>,
    pub candidate_count: usize,
    pub candidates_truncated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SourceGraph {
    pub functions: BTreeMap<String, SourceFunction>,
    pub relationships: Vec<SourceRelationship>,
    pub route_registrations: Vec<RouteRegistration>,
    pub boundaries: Vec<UnresolvedBoundary>,
    pub build_status: String,
    pub indexed_go_files: usize,
    pub total_go_files: usize,
    pub indexed_source_files: usize,
    pub total_source_files: usize,
    pub indexed_files_by_language: BTreeMap<String, usize>,
    pub total_files_by_language: BTreeMap<String, usize>,
    pub elapsed_ms: u128,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SourceGraphProgressSnapshot {
    pub phase: String,
    pub status: String,
    pub indexed_go_files: usize,
    pub total_go_files: usize,
    pub indexed_source_files: usize,
    pub total_source_files: usize,
    pub indexed_files_by_language: BTreeMap<String, usize>,
    pub total_files_by_language: BTreeMap<String, usize>,
    pub elapsed_ms: u128,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct SourceGraphProgress {
    snapshot: Mutex<SourceGraphProgressSnapshot>,
    graph: std::sync::RwLock<std::sync::Arc<SourceGraph>>,
}

impl SourceGraphProgress {
    pub fn snapshot(&self) -> SourceGraphProgressSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn publish(&self, graph: &SourceGraph, phase: &str) {
        self.publish_progress(graph, phase);
    }

    pub(crate) fn publish_progress(&self, graph: &SourceGraph, phase: &str) {
        let snapshot = SourceGraphProgressSnapshot {
            phase: phase.to_owned(),
            status: phase.to_owned(),
            indexed_go_files: graph.indexed_go_files,
            total_go_files: graph.total_go_files,
            indexed_source_files: graph.indexed_source_files,
            total_source_files: graph.total_source_files,
            indexed_files_by_language: graph.indexed_files_by_language.clone(),
            total_files_by_language: graph.total_files_by_language.clone(),
            elapsed_ms: graph.elapsed_ms,
            error: None,
        };
        *self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = snapshot;
    }

    pub(crate) fn publish_graph(&self, graph: &SourceGraph, phase: &str) {
        let mut graph_snapshot = graph.clone();
        if matches!(phase, "building" | "resolving") {
            graph_snapshot.build_status = phase.to_owned();
        }
        *self
            .graph
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            std::sync::Arc::new(graph_snapshot);
        self.publish_progress(graph, phase);
    }

    pub(crate) fn graph_snapshot(&self) -> std::sync::Arc<SourceGraph> {
        self.graph
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn finish(&self, graph: &SourceGraph) {
        let phase = if graph.build_status == "complete" {
            "complete"
        } else {
            "partial"
        };
        self.publish_graph(graph, phase);
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .status = graph.build_status.clone();
    }

    pub(crate) fn fail(&self, error: String) {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        snapshot.phase = "failed".to_owned();
        snapshot.status = "worker_start_failed".to_owned();
        snapshot.error = Some(error);
    }
}

#[derive(Clone)]
struct FunctionInfo {
    function: SourceFunction,
    language: Language,
    directory: String,
    parameter_types: BTreeMap<String, String>,
}

#[derive(Clone)]
struct ImportInfo {
    alias: String,
    directories: Vec<String>,
}

#[derive(Clone)]
struct FunctionReference {
    name: String,
    qualifier: Option<String>,
}

#[derive(Clone)]
struct CallSite {
    caller: String,
    path: String,
    directory: String,
    package: String,
    line: usize,
    source: String,
    name: String,
    qualifier: Option<String>,
    receiver: Option<String>,
    arguments: Vec<FunctionReference>,
    wrapped_arguments: Vec<(FunctionReference, FunctionReference)>,
    string_arguments: Vec<String>,
    receiver_route: Option<(Option<String>, String)>,
    route_builder_call: bool,
    imports: Vec<ImportInfo>,
    parameter_types: BTreeMap<String, String>,
}

#[derive(Clone)]
struct DirectCallSite {
    caller: String,
    path: String,
    language: Language,
    line: usize,
    source: String,
    name: String,
    receiver: Option<String>,
    imports: Vec<DirectImport>,
}

#[derive(Clone)]
struct DirectImport {
    alias: String,
    imported_name: String,
    paths: Vec<String>,
    namespace: bool,
}

struct GoFileContext<'a> {
    path: &'a str,
    directory: &'a str,
    package: &'a str,
    source: &'a str,
    imports: &'a [ImportInfo],
}

struct DirectFileContext<'a> {
    path: &'a str,
    directory: &'a str,
    language: Language,
    source: &'a str,
    imports: &'a [DirectImport],
}

#[derive(Clone)]
struct InterfaceMethod {
    directory: String,
    name: String,
}

impl SourceGraph {
    pub fn build(
        root: &Path,
        files: &BTreeMap<String, SourceFile>,
        dependency_index: &DependencyIndex,
    ) -> Self {
        Self::build_with_budget(
            root,
            files,
            dependency_index,
            DEFAULT_SOURCE_GRAPH_BUDGET,
            DEFAULT_SOURCE_GRAPH_MAX_FILES,
        )
    }

    pub(crate) fn build_with_budget(
        root: &Path,
        files: &BTreeMap<String, SourceFile>,
        dependency_index: &DependencyIndex,
        budget: Duration,
        max_files: usize,
    ) -> Self {
        Self::build_internal(root, files, dependency_index, budget, max_files, None)
    }

    pub(crate) fn build_with_budget_and_progress(
        root: &Path,
        files: &BTreeMap<String, SourceFile>,
        dependency_index: &DependencyIndex,
        budget: Duration,
        max_files: usize,
        progress: &SourceGraphProgress,
    ) -> Self {
        Self::build_internal(
            root,
            files,
            dependency_index,
            budget,
            max_files,
            Some(progress),
        )
    }

    fn build_internal(
        root: &Path,
        files: &BTreeMap<String, SourceFile>,
        dependency_index: &DependencyIndex,
        budget: Duration,
        max_files: usize,
        progress: Option<&SourceGraphProgress>,
    ) -> Self {
        let started = Instant::now();
        let mut graph = Self::default();
        let mut functions = Vec::new();
        let mut calls = Vec::new();
        let mut direct_calls = Vec::new();
        let mut interface_methods = Vec::new();
        let parse_hard_limit = Duration::from_millis(MAX_SOURCE_GRAPH_BUDGET_MS / 2);
        graph.total_go_files = files
            .values()
            .filter(|file| file.language == Some(Language::Go))
            .count();
        let source_files: Vec<_> = files
            .iter()
            .filter(|(_, file)| {
                file.language
                    .is_some_and(is_supported_source_graph_language)
            })
            .take(MAX_SOURCE_GRAPH_MAX_FILES)
            .collect();
        graph.total_source_files = files
            .values()
            .filter(|file| {
                file.language
                    .is_some_and(is_supported_source_graph_language)
            })
            .count();
        for file in files.values().filter(|file| {
            file.language
                .is_some_and(is_supported_source_graph_language)
        }) {
            if let Some(language) = file.language {
                *graph
                    .total_files_by_language
                    .entry(format!("{language:?}"))
                    .or_default() += 1;
            }
        }
        if let Some(progress) = progress {
            progress.publish(&graph, "building");
        }
        let mut slice_started = Instant::now();
        let mut slice_indexed_files = 0;
        let mut last_snapshot_file_count = 0;
        let parse_snapshot_interval = graph
            .total_source_files
            .div_ceil(SOURCE_GRAPH_MAX_SNAPSHOTS)
            .max(SOURCE_GRAPH_MIN_SNAPSHOT_INTERVAL);
        for batch in source_files.chunks(SOURCE_GRAPH_BATCH_SIZE) {
            if started.elapsed() >= parse_hard_limit {
                graph.build_status = "parse_budget_exceeded".to_owned();
                break;
            }
            let parsed: Vec<_> = batch
                .par_iter()
                .filter_map(|(path, file)| match file.language {
                    Some(Language::Go) => parse_go_file(root, path, file, dependency_index),
                    Some(language) => {
                        parse_direct_file(root, path, file, language, dependency_index)
                    }
                    None => None,
                })
                .collect();
            graph.indexed_source_files += batch.len();
            for (_, file) in batch {
                if let Some(language) = file.language {
                    let language_name = format!("{language:?}");
                    *graph
                        .indexed_files_by_language
                        .entry(language_name)
                        .or_default() += 1;
                    if language == Language::Go {
                        graph.indexed_go_files += 1;
                    }
                }
            }
            for parsed_file in parsed {
                interface_methods.extend(parsed_file.interface_methods);
                calls.extend(parsed_file.calls);
                direct_calls.extend(parsed_file.direct_calls);
                for function in parsed_file.functions {
                    graph
                        .functions
                        .insert(function.function.id.clone(), function.function.clone());
                    functions.push(function);
                }
            }
            if let Some(progress) = progress {
                graph.elapsed_ms = started.elapsed().as_millis();
                progress.publish_progress(&graph, "building");
                if graph.indexed_source_files - last_snapshot_file_count >= parse_snapshot_interval
                {
                    progress.publish_graph(&graph, "building");
                    last_snapshot_file_count = graph.indexed_source_files;
                }
            }
            slice_indexed_files += batch.len();
            if slice_started.elapsed() >= budget || slice_indexed_files >= max_files {
                slice_started = Instant::now();
                slice_indexed_files = 0;
                std::thread::yield_now();
            }
        }
        if graph.build_status.is_empty()
            && graph.indexed_source_files < graph.total_source_files
            && graph.indexed_source_files >= MAX_SOURCE_GRAPH_MAX_FILES
        {
            graph.build_status = "file_limit_exceeded".to_owned();
        }
        let resolution_work_estimate = functions
            .len()
            .saturating_mul(2)
            .saturating_add(direct_calls.len())
            .saturating_add(calls.len());
        let resolution_snapshot_interval = resolution_work_estimate
            .div_ceil(SOURCE_GRAPH_MAX_SNAPSHOTS)
            .max(SOURCE_GRAPH_MIN_SNAPSHOT_INTERVAL);
        let mut last_snapshot_resolution_count = 0;
        macro_rules! enforce_time_budget {
            () => {
                if started.elapsed() >= Duration::from_millis(MAX_SOURCE_GRAPH_BUDGET_MS) {
                    graph.build_status = "time_budget_exceeded".to_owned();
                    graph.elapsed_ms = started.elapsed().as_millis();
                    return graph;
                }
                if let Some(progress) = progress {
                    graph.elapsed_ms = started.elapsed().as_millis();
                    progress.publish_progress(&graph, "resolving");
                    let resolved_count = graph.relationships.len()
                        + graph.route_registrations.len()
                        + graph.boundaries.len();
                    if resolved_count.saturating_sub(last_snapshot_resolution_count)
                        >= resolution_snapshot_interval
                    {
                        progress.publish_graph(&graph, "resolving");
                        last_snapshot_resolution_count = resolved_count;
                    }
                }
            };
        }

        if graph.build_status.is_empty() && graph.indexed_source_files < graph.total_source_files {
            graph.build_status = if graph.indexed_source_files >= MAX_SOURCE_GRAPH_MAX_FILES {
                "file_limit_exceeded"
            } else {
                "parse_budget_exceeded"
            }
            .to_owned();
        }
        if let Some(progress) = progress {
            graph.elapsed_ms = started.elapsed().as_millis();
            progress.publish_graph(&graph, "resolving");
        }

        let mut function_names: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
        let mut methods_by_type: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
        enforce_time_budget!();
        for (index, function) in functions.iter().enumerate() {
            if index % SOURCE_GRAPH_BATCH_SIZE == 0 {
                enforce_time_budget!();
            }
            if function.language != Language::Go {
                continue;
            }
            let symbol = &function.function;
            function_names
                .entry((
                    function.directory.clone(),
                    symbol.package.clone(),
                    symbol.name.clone(),
                ))
                .or_default()
                .push(symbol.id.clone());
            if let Some(receiver) = symbol.receiver.as_deref() {
                methods_by_type
                    .entry((function.directory.clone(), normalize_type(receiver)))
                    .or_default()
                    .push(symbol.id.clone());
            }
        }

        let mut direct_functions_by_file_and_name: BTreeMap<(String, String), Vec<String>> =
            BTreeMap::new();
        let mut exported_direct_functions = BTreeSet::new();
        let mut direct_function_languages = BTreeMap::new();
        for (index, function) in functions.iter().enumerate() {
            if index % SOURCE_GRAPH_BATCH_SIZE == 0 {
                enforce_time_budget!();
            }
            if function.language != Language::Go && function.function.receiver.is_none() {
                direct_functions_by_file_and_name
                    .entry((
                        function.function.path.clone(),
                        function.function.name.clone(),
                    ))
                    .or_default()
                    .push(function.function.id.clone());
                direct_function_languages.insert(function.function.id.clone(), function.language);
                if is_directly_importable(function) {
                    exported_direct_functions.insert(function.function.id.clone());
                }
            }
        }
        for (index, call) in direct_calls.into_iter().enumerate() {
            if index % SOURCE_GRAPH_BATCH_SIZE == 0 {
                enforce_time_budget!();
            }
            if let Some(receiver) = call.receiver.as_deref() {
                let imported_targets = direct_import_targets(
                    &call,
                    &direct_functions_by_file_and_name,
                    &exported_direct_functions,
                    &direct_function_languages,
                    true,
                );
                if imported_targets.len() == 1 {
                    graph.relationships.push(SourceRelationship {
                        from: call.caller,
                        to: imported_targets[0].clone(),
                        kind: "call".to_owned(),
                        path: call.path,
                        line: call.line,
                        source: call.source,
                        confidence: "resolved_imported_module_call".to_owned(),
                        resolved: true,
                    });
                    continue;
                }
                if imported_targets.len() > 1 {
                    graph.boundaries.push(UnresolvedBoundary {
                        from: call.caller,
                        callee: format!("{receiver}.{}", call.name),
                        kind: "call".to_owned(),
                        path: call.path,
                        line: call.line,
                        source: call.source,
                        reason: "Multiple imported module declarations match this call; no call edge was inferred.".to_owned(),
                        confidence: "ambiguous_imported_declaration".to_owned(),
                        candidate_count: imported_targets.len(),
                        candidates_truncated: imported_targets.len() > 8,
                        candidates: imported_targets.into_iter().take(8).collect(),
                    });
                    continue;
                }
                let candidates: Vec<String> = functions
                    .iter()
                    .filter(|function| {
                        function.language != Language::Go
                            && function.function.path == call.path
                            && function.function.name == call.name
                            && function.function.receiver.is_some()
                    })
                    .map(|function| function.function.id.clone())
                    .take(8)
                    .collect();
                graph.boundaries.push(UnresolvedBoundary {
                    from: call.caller,
                    callee: format!("{receiver}.{}", call.name),
                    kind: "dynamic_dispatch".to_owned(),
                    path: call.path,
                    line: call.line,
                    source: call.source,
                    reason: "The receiver method is source-located, but its concrete type and selected implementation were not resolved. Same-file method declarations are candidates only.".to_owned(),
                    confidence: "method_receiver_type_unresolved".to_owned(),
                    candidate_count: candidates.len(),
                    candidates_truncated: candidates.len() == 8,
                    candidates,
                });
                continue;
            }
            let same_file_targets =
                direct_functions_by_file_and_name.get(&(call.path.clone(), call.name.clone()));
            if let Some(targets) = same_file_targets
                && targets.len() == 1
            {
                graph.relationships.push(SourceRelationship {
                    from: call.caller,
                    to: targets[0].clone(),
                    kind: "call".to_owned(),
                    path: call.path,
                    line: call.line,
                    source: call.source,
                    confidence: "same_file_unique_declaration".to_owned(),
                    resolved: true,
                });
            } else if let Some(targets) = same_file_targets {
                graph.boundaries.push(UnresolvedBoundary {
                    from: call.caller,
                    callee: call.name,
                    kind: "call".to_owned(),
                    path: call.path,
                    line: call.line,
                    source: call.source,
                    reason: "Multiple same-file declarations match this call; no call edge was inferred.".to_owned(),
                    confidence: "ambiguous_same_file_declaration".to_owned(),
                    candidates: targets.iter().take(8).cloned().collect(),
                    candidate_count: targets.len(),
                    candidates_truncated: targets.len() > 8,
                });
            } else {
                let imported_targets = direct_import_targets(
                    &call,
                    &direct_functions_by_file_and_name,
                    &exported_direct_functions,
                    &direct_function_languages,
                    false,
                );
                if imported_targets.len() == 1 {
                    graph.relationships.push(SourceRelationship {
                        from: call.caller,
                        to: imported_targets[0].clone(),
                        kind: "call".to_owned(),
                        path: call.path,
                        line: call.line,
                        source: call.source,
                        confidence: "resolved_imported_file_symbol".to_owned(),
                        resolved: true,
                    });
                } else if imported_targets.len() > 1 {
                    graph.boundaries.push(UnresolvedBoundary {
                        from: call.caller,
                        callee: call.name,
                        kind: "call".to_owned(),
                        path: call.path,
                        line: call.line,
                        source: call.source,
                        reason: "Multiple imported declarations match this call; no call edge was inferred.".to_owned(),
                        confidence: "ambiguous_imported_declaration".to_owned(),
                        candidate_count: imported_targets.len(),
                        candidates_truncated: imported_targets.len() > 8,
                        candidates: imported_targets.into_iter().take(8).collect(),
                    });
                }
            }
        }

        for (index, call) in calls.into_iter().enumerate() {
            if index % SOURCE_GRAPH_BATCH_SIZE == 0 {
                enforce_time_budget!();
            }
            let resolved_target = resolve_call(
                &call,
                &functions,
                &function_names,
                &methods_by_type,
                &interface_methods,
            );
            if let Some((target, confidence)) = resolved_target {
                graph.relationships.push(SourceRelationship {
                    from: call.caller.clone(),
                    to: target.clone(),
                    kind: "call".to_owned(),
                    path: call.path.clone(),
                    line: call.line,
                    source: call.source.clone(),
                    confidence,
                    resolved: true,
                });
            } else if call.receiver.is_some() && !is_registration_call(&call.name) {
                let receiver_type = call
                    .receiver
                    .as_deref()
                    .and_then(|name| call.parameter_types.get(name))
                    .map(|value| normalize_type(value));
                let interface_type = receiver_type.as_deref().and_then(|receiver| {
                    let (alias, name) = receiver
                        .split_once('.')
                        .map(|(alias, name)| (Some(alias), name))
                        .unwrap_or((None, receiver));
                    interface_methods
                        .iter()
                        .any(|method| {
                            method.name == format!("{name}::{}", call.name)
                                && alias.is_none_or(|alias| {
                                    call.imports.iter().any(|import| {
                                        import.alias == alias
                                            && import.directories.contains(&method.directory)
                                    })
                                })
                        })
                        .then_some(name)
                });
                let candidates: Vec<String> = interface_type
                    .map(|_| {
                        functions
                            .iter()
                            .filter(|function| {
                                function.language == Language::Go
                                    && function.function.name == call.name
                                    && function.function.receiver.is_some()
                            })
                            .map(|function| function.function.id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                graph.boundaries.push(UnresolvedBoundary {
                    from: call.caller.clone(),
                    callee: call.name.clone(),
                    kind: "interface_dispatch".to_owned(),
                    path: call.path.clone(),
                    line: call.line,
                    source: call.source.clone(),
                    reason: if interface_type.is_some() {
                        "The receiver is a declared interface. Matching concrete methods are listed as candidates only; Go type implementation and runtime selection are not verified.".to_owned()
                    } else if receiver_type.is_some() {
                        "A receiver type was inferred, but the call target could not be uniquely proven. Candidate methods are not treated as call edges.".to_owned()
                    } else {
                        "The selector receiver type could not be inferred, so interface or concrete dispatch cannot be resolved.".to_owned()
                    },
                    confidence: if interface_type.is_some() {
                        "interface_type_known_implementation_unverified".to_owned()
                    } else {
                        "receiver_type_unresolved".to_owned()
                    },
                    candidate_count: candidates.len(),
                    candidates_truncated: false,
                    candidates,
                });
            }

            if is_registration_call(&call.name) {
                let route = if call.route_builder_call && is_http_method(&call.name) {
                    None
                } else {
                    route_descriptor(&call)
                };
                let mut registered_handler = false;
                for reference in &call.arguments {
                    let target = resolve_reference(reference, &call, &function_names, &functions);
                    if let Some((method, route_path)) = route.as_ref() {
                        graph.route_registrations.push(RouteRegistration {
                            method: method.clone(),
                            route_path: route_path.clone(),
                            handler: target.clone(),
                            handler_expression: function_reference_text(reference),
                            registration_function: call.caller.clone(),
                            path: call.path.clone(),
                            line: call.line,
                            source: call.source.clone(),
                            confidence: if target.is_some() {
                                "registration_call_and_unique_handler".to_owned()
                            } else {
                                "registration_call_handler_unresolved".to_owned()
                            },
                        });
                        registered_handler = true;
                    }
                    if let Some(target) = target {
                        graph.relationships.push(SourceRelationship {
                            from: call.caller.clone(),
                            to: target,
                            kind: "route_registration".to_owned(),
                            path: call.path.clone(),
                            line: call.line,
                            source: call.source.clone(),
                            confidence: "registration_method_name_and_function_value".to_owned(),
                            resolved: true,
                        });
                    }
                }
                for (adapter, _) in &call.wrapped_arguments {
                    let target = resolve_reference(adapter, &call, &function_names, &functions);
                    if let (Some((method, route_path)), Some(handler)) =
                        (route.as_ref(), target.as_ref())
                    {
                        graph.route_registrations.push(RouteRegistration {
                            method: method.clone(),
                            route_path: route_path.clone(),
                            handler: Some(handler.clone()),
                            handler_expression: function_reference_text(adapter),
                            registration_function: call.caller.clone(),
                            path: call.path.clone(),
                            line: call.line,
                            source: call.source.clone(),
                            confidence: "registration_call_adapter_result".to_owned(),
                        });
                        registered_handler = true;
                    }
                    if let Some(target) = target {
                        graph.relationships.push(SourceRelationship {
                            from: call.caller.clone(),
                            to: target,
                            kind: "route_registration".to_owned(),
                            path: call.path.clone(),
                            line: call.line,
                            source: call.source.clone(),
                            confidence: "registration_call_adapter_result".to_owned(),
                            resolved: true,
                        });
                    }
                }
                if !registered_handler && let Some((method, route_path)) = route {
                    graph.route_registrations.push(RouteRegistration {
                        method,
                        route_path,
                        handler: None,
                        handler_expression: "<unresolved handler expression>".to_owned(),
                        registration_function: call.caller.clone(),
                        path: call.path.clone(),
                        line: call.line,
                        source: call.source.clone(),
                        confidence: "registration_call_without_resolved_handler".to_owned(),
                    });
                }
            }

            for (wrapper, callback) in &call.wrapped_arguments {
                let Some(wrapper_id) =
                    resolve_reference(wrapper, &call, &function_names, &functions)
                else {
                    continue;
                };
                let Some(callback_id) =
                    resolve_reference(callback, &call, &function_names, &functions)
                else {
                    continue;
                };
                graph.relationships.push(SourceRelationship {
                    from: wrapper_id.clone(),
                    to: callback_id.clone(),
                    kind: "wrapper".to_owned(),
                    path: call.path.clone(),
                    line: call.line,
                    source: call.source.clone(),
                    confidence: "function_argument_only_invocation_unverified".to_owned(),
                    resolved: false,
                });
                graph.boundaries.push(UnresolvedBoundary {
                    from: wrapper_id,
                    callee: callback_id.clone(),
                    kind: "wrapper".to_owned(),
                    path: call.path.clone(),
                    line: call.line,
                    source: call.source.clone(),
                    reason: "The function is passed as an argument; the wrapper body was not proven to invoke it.".to_owned(),
                    confidence: "function_argument_only_call_not_verified".to_owned(),
                    candidates: vec![callback_id],
                    candidate_count: 1,
                    candidates_truncated: false,
                });
            }
        }

        if started.elapsed() >= Duration::from_millis(MAX_SOURCE_GRAPH_BUDGET_MS) {
            graph.build_status = "time_budget_exceeded".to_owned();
            graph.elapsed_ms = started.elapsed().as_millis();
            return graph;
        }
        graph.relationships.sort_by(|left, right| {
            let priority = |kind: &str| match kind {
                "route_registration" => 0,
                "call" => 1,
                "wrapper" => 2,
                _ => 3,
            };
            (
                &left.from,
                priority(&left.kind),
                &left.to,
                &left.path,
                left.line,
            )
                .cmp(&(
                    &right.from,
                    priority(&right.kind),
                    &right.to,
                    &right.path,
                    right.line,
                ))
        });
        graph.relationships.dedup_by(|left, right| {
            left.from == right.from
                && left.to == right.to
                && left.kind == right.kind
                && left.path == right.path
                && left.line == right.line
        });
        graph.boundaries.sort_by(|left, right| {
            (&left.from, &left.callee, &left.path, left.line).cmp(&(
                &right.from,
                &right.callee,
                &right.path,
                right.line,
            ))
        });
        graph.boundaries.dedup_by(|left, right| {
            left.from == right.from
                && left.callee == right.callee
                && left.path == right.path
                && left.line == right.line
        });
        graph.route_registrations.sort_by(|left, right| {
            (
                &left.route_path,
                &left.method,
                &left.path,
                left.line,
                &left.handler_expression,
            )
                .cmp(&(
                    &right.route_path,
                    &right.method,
                    &right.path,
                    right.line,
                    &right.handler_expression,
                ))
        });
        graph.route_registrations.dedup_by(|left, right| {
            left.route_path == right.route_path
                && left.method == right.method
                && left.handler == right.handler
                && left.path == right.path
                && left.line == right.line
        });
        if graph.build_status.is_empty() {
            graph.build_status =
                if started.elapsed() >= Duration::from_millis(MAX_SOURCE_GRAPH_BUDGET_MS) {
                    "time_budget_exceeded"
                } else {
                    "complete"
                }
                .to_owned();
        }
        graph.elapsed_ms = started.elapsed().as_millis();
        graph
    }

    pub fn functions_for(&self, path: &str, name: &str) -> Vec<String> {
        self.functions
            .values()
            .filter(|function| {
                function.path == path
                    && (function.name == name
                        || function.receiver.as_ref().is_some_and(|receiver| {
                            format!("{receiver}.{}", function.name) == name
                        }))
            })
            .map(|function| function.id.clone())
            .collect()
    }
}

struct ParsedGoFile {
    functions: Vec<FunctionInfo>,
    calls: Vec<CallSite>,
    direct_calls: Vec<DirectCallSite>,
    interface_methods: Vec<InterfaceMethod>,
}

fn parse_go_file(
    root: &Path,
    path: &str,
    file: &SourceFile,
    dependency_index: &DependencyIndex,
) -> Option<ParsedGoFile> {
    let directory = Path::new(path).parent().map(normalize_path)?;
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_go::language()).ok()?;
    let tree = parser.parse(&file.source, None)?;
    let root_node = tree.root_node();
    let package =
        package_name(root_node, file.source.as_bytes()).unwrap_or_else(|| "<unknown>".to_owned());
    let imports = collect_imports(
        root,
        path,
        &directory,
        root_node,
        &file.source,
        dependency_index,
    );
    let mut interface_methods = Vec::new();
    collect_interface_methods(
        root_node,
        file.source.as_bytes(),
        &directory,
        &mut interface_methods,
    );
    let mut functions = BTreeMap::new();
    let mut calls = Vec::new();
    let context = GoFileContext {
        path,
        directory: &directory,
        package: &package,
        source: &file.source,
        imports: &imports,
    };
    collect_go_facts(root_node, None, &context, &mut functions, &mut calls);
    Some(ParsedGoFile {
        functions: functions.into_values().collect(),
        calls,
        direct_calls: Vec::new(),
        interface_methods,
    })
}

fn is_supported_source_graph_language(language: Language) -> bool {
    matches!(
        language,
        Language::Go
            | Language::Rust
            | Language::TypeScript
            | Language::JavaScript
            | Language::Python
    )
}

fn parse_direct_file(
    root: &Path,
    path: &str,
    file: &SourceFile,
    language: Language,
    dependency_index: &DependencyIndex,
) -> Option<ParsedGoFile> {
    let grammar = match language {
        Language::Rust => tree_sitter_rust::language(),
        Language::TypeScript | Language::JavaScript => {
            tree_sitter_typescript::language_typescript()
        }
        Language::Python => tree_sitter_python::language(),
        _ => return None,
    };
    let directory = Path::new(path).parent().map(normalize_path)?;
    let mut parser = Parser::new();
    parser.set_language(&grammar).ok()?;
    let tree = parser.parse(&file.source, None)?;
    let mut functions = BTreeMap::new();
    let mut calls = Vec::new();
    let imports = collect_direct_imports(root, path, language, &file.source, dependency_index);
    let context = DirectFileContext {
        path,
        directory: &directory,
        language,
        source: &file.source,
        imports: &imports,
    };
    collect_direct_facts(tree.root_node(), None, &context, &mut functions, &mut calls);
    Some(ParsedGoFile {
        functions: functions.into_values().collect(),
        calls: Vec::new(),
        direct_calls: calls,
        interface_methods: Vec::new(),
    })
}

fn collect_direct_imports(
    root: &Path,
    path: &str,
    language: Language,
    source: &str,
    dependency_index: &DependencyIndex,
) -> Vec<DirectImport> {
    let mut imports = Vec::new();
    for line in source.lines().map(str::trim) {
        match language {
            Language::Rust => {
                let Some(statement) = line
                    .strip_prefix("pub use ")
                    .or_else(|| line.strip_prefix("use "))
                else {
                    continue;
                };
                let statement = statement.trim_end_matches(';').trim();
                if statement.contains('{') {
                    continue;
                }
                let (import_path, alias) = statement
                    .split_once(" as ")
                    .map(|(path, alias)| (path.trim(), Some(alias.trim())))
                    .unwrap_or((statement, None));
                let Some((module_path, imported_name)) = import_path.rsplit_once("::") else {
                    continue;
                };
                let paths = dependency_index.resolve(root, path, Some(language), module_path);
                if !paths.is_empty() {
                    imports.push(DirectImport {
                        alias: alias.unwrap_or(imported_name).to_owned(),
                        imported_name: imported_name.to_owned(),
                        paths,
                        namespace: false,
                    });
                }
            }
            Language::Python => {
                let Some((module, names)) = line
                    .strip_prefix("from ")
                    .and_then(|statement| statement.split_once(" import "))
                else {
                    continue;
                };
                let module = module.trim();
                let normalized_module = if module.starts_with('.') {
                    resolve_relative_python_module(path, module)
                } else {
                    module.replace('.', "/")
                };
                let paths =
                    dependency_index.resolve(root, path, Some(language), &normalized_module);
                if paths.is_empty() {
                    continue;
                }
                for name in names.trim().trim_matches(['(', ')']).split(',') {
                    let (imported_name, alias) = name
                        .trim()
                        .split_once(" as ")
                        .map(|(name, alias)| (name.trim(), alias.trim()))
                        .unwrap_or((name.trim(), name.trim()));
                    if imported_name.is_empty() || imported_name == "*" {
                        continue;
                    }
                    imports.push(DirectImport {
                        alias: alias.to_owned(),
                        imported_name: imported_name.to_owned(),
                        paths: paths.clone(),
                        namespace: false,
                    });
                }
            }
            Language::TypeScript | Language::JavaScript => {
                let Some((bindings, module)) = line
                    .strip_prefix("import ")
                    .and_then(|statement| statement.split_once(" from "))
                else {
                    continue;
                };
                let Some(module) = quoted_module(module) else {
                    continue;
                };
                let mut paths = dependency_index.resolve(root, path, Some(language), &module);
                if module.starts_with("./") || module.starts_with("../") {
                    let Some(relative_from) = Path::new(path).strip_prefix(root).ok() else {
                        continue;
                    };
                    let base = relative_from.parent().unwrap_or(Path::new(""));
                    let joined = normalize_path(&root.join(base).join(&module));
                    let target_path = Path::new(&joined);
                    let target_directory = target_path.parent().map(normalize_path);
                    let target_stem = target_path.file_stem();
                    paths.retain(|candidate| {
                        let candidate = Path::new(candidate);
                        candidate.file_stem() == target_stem
                            && candidate.parent().map(normalize_path) == target_directory
                    });
                }
                if paths.is_empty() {
                    continue;
                }
                let bindings = bindings.trim();
                if let Some((_, named_bindings)) = bindings.split_once('{')
                    && let Some(named_bindings) = named_bindings.split('}').next()
                {
                    for binding in named_bindings.split(',') {
                        let (imported_name, alias) = binding
                            .trim()
                            .split_once(" as ")
                            .map(|(name, alias)| (name.trim(), alias.trim()))
                            .unwrap_or((binding.trim(), binding.trim()));
                        if !imported_name.is_empty() {
                            imports.push(DirectImport {
                                alias: alias.to_owned(),
                                imported_name: imported_name.to_owned(),
                                paths: paths.clone(),
                                namespace: false,
                            });
                        }
                    }
                }
                if let Some((_, alias)) = bindings.split_once("* as ") {
                    imports.push(DirectImport {
                        alias: alias.trim().to_owned(),
                        imported_name: String::new(),
                        paths,
                        namespace: true,
                    });
                }
            }
            _ => {}
        }
    }
    imports
}

fn resolve_relative_python_module(path: &str, module: &str) -> String {
    let dots = module
        .chars()
        .take_while(|character| *character == '.')
        .count();
    let mut base = Path::new(path).parent().unwrap_or(Path::new(""));
    for _ in 1..dots {
        base = base.parent().unwrap_or(Path::new(""));
    }
    let module = module.trim_start_matches('.').replace('.', "/");
    normalize_path(&base.join(module))
}

fn quoted_module(value: &str) -> Option<String> {
    let start = value.find(['\'', '"'])?;
    let quote = value.as_bytes()[start] as char;
    let remainder = &value[start + 1..];
    let end = remainder.find(quote)?;
    Some(remainder[..end].to_owned())
}

fn collect_direct_facts(
    node: Node<'_>,
    caller: Option<FunctionInfo>,
    context: &DirectFileContext<'_>,
    functions: &mut BTreeMap<usize, FunctionInfo>,
    calls: &mut Vec<DirectCallSite>,
) {
    let mut pending = vec![(node, caller)];
    while let Some((node, inherited_caller)) = pending.pop() {
        let mut current_caller = inherited_caller;
        if let Some((name_node, body_node)) = direct_function_nodes(node, context.language)
            && let Ok(name) = name_node.utf8_text(context.source.as_bytes())
        {
            let declaration_start = node
                .parent()
                .filter(|parent| parent.kind() == "export_statement")
                .map_or(node.start_byte(), |parent| parent.start_byte());
            let declaration_prefix = context
                .source
                .as_bytes()
                .get(declaration_start..body_node.start_byte())
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .unwrap_or("")
                .trim()
                .to_owned();
            let is_method = node.kind() == "method_definition"
                || (matches!(context.language, Language::Rust | Language::Python)
                    && has_self_parameter(node, context.language, context.source.as_bytes()));
            let receiver = is_method.then(|| {
                if node.kind() == "method_definition" {
                    "this".to_owned()
                } else {
                    "self".to_owned()
                }
            });
            let id = format!(
                "{}::{name}@{}:{}",
                context.path,
                node.start_position().row + 1,
                node.start_byte()
            );
            let info = FunctionInfo {
                function: SourceFunction {
                    id,
                    path: context.path.to_owned(),
                    language: format!("{:?}", context.language),
                    package: context.directory.to_owned(),
                    name: name.to_owned(),
                    receiver,
                    signature: declaration_prefix,
                    line: node.start_position().row + 1,
                },
                language: context.language,
                directory: context.directory.to_owned(),
                parameter_types: BTreeMap::new(),
            };
            functions.insert(node.start_byte(), info.clone());
            current_caller = Some(info);
        }

        if let Some(caller_info) = current_caller.as_ref()
            && let Some((name, receiver)) =
                direct_call_name(node, context.language, context.source.as_bytes())
        {
            calls.push(DirectCallSite {
                caller: caller_info.function.id.clone(),
                path: context.path.to_owned(),
                language: context.language,
                line: node.start_position().row + 1,
                source: context
                    .source
                    .lines()
                    .nth(node.start_position().row)
                    .unwrap_or("")
                    .trim()
                    .to_owned(),
                name,
                receiver,
                imports: context.imports.to_vec(),
            });
        }

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            pending.push((child, current_caller.clone()));
        }
    }
}

fn direct_function_nodes<'tree>(
    node: Node<'tree>,
    language: Language,
) -> Option<(Node<'tree>, Node<'tree>)> {
    let valid_kind = match language {
        Language::Rust => node.kind() == "function_item",
        Language::TypeScript | Language::JavaScript => {
            matches!(
                node.kind(),
                "function_declaration" | "generator_function_declaration" | "method_definition"
            )
        }
        Language::Python => node.kind() == "function_definition",
        _ => false,
    };
    if !valid_kind {
        return None;
    }
    Some((
        node.child_by_field_name("name")?,
        node.child_by_field_name("body")?,
    ))
}

fn has_self_parameter(node: Node<'_>, language: Language, source: &[u8]) -> bool {
    if !matches!(language, Language::Rust | Language::Python) {
        return false;
    }
    node.child_by_field_name("parameters")
        .is_some_and(|parameters| {
            let mut cursor = parameters.walk();
            parameters
                .named_children(&mut cursor)
                .next()
                .and_then(|parameter| parameter.utf8_text(source).ok())
                .is_some_and(|text| {
                    if language == Language::Rust {
                        text.contains("self")
                    } else {
                        matches!(text, "self" | "cls")
                    }
                })
        })
}

fn direct_call_name(
    node: Node<'_>,
    language: Language,
    source: &[u8],
) -> Option<(String, Option<String>)> {
    let method_call = match language {
        Language::Rust => {
            node.kind() == "method_call_expression"
                || (node.kind() == "call_expression"
                    && node
                        .child_by_field_name("function")
                        .is_some_and(|function| function.kind() == "field_expression"))
        }
        Language::Python => {
            node.kind() == "call"
                && node
                    .child_by_field_name("function")
                    .is_some_and(|function| function.kind() == "attribute")
        }
        Language::TypeScript | Language::JavaScript => {
            node.kind() == "call_expression"
                && node
                    .child_by_field_name("function")
                    .is_some_and(|function| function.kind() == "member_expression")
        }
        _ => false,
    };
    if method_call {
        let (receiver, name_node) = match language {
            Language::Rust if node.kind() == "method_call_expression" => (
                node.child_by_field_name("receiver")?,
                node.child_by_field_name("name")?,
            ),
            Language::Rust => {
                let function = node.child_by_field_name("function")?;
                (
                    function.child_by_field_name("value")?,
                    function.child_by_field_name("field")?,
                )
            }
            Language::Python => {
                let function = node.child_by_field_name("function")?;
                (
                    function.child_by_field_name("object")?,
                    function.child_by_field_name("attribute")?,
                )
            }
            Language::TypeScript | Language::JavaScript => {
                let function = node.child_by_field_name("function")?;
                (
                    function.child_by_field_name("object")?,
                    function.child_by_field_name("property")?,
                )
            }
            _ => return None,
        };
        return Some((
            name_node.utf8_text(source).ok()?.to_owned(),
            Some(receiver.utf8_text(source).ok()?.to_owned()),
        ));
    }

    let call_kind = match language {
        Language::Rust | Language::TypeScript | Language::JavaScript => {
            node.kind() == "call_expression"
        }
        Language::Python => node.kind() == "call",
        _ => false,
    };
    if !call_kind {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    (function.kind() == "identifier")
        .then(|| {
            function
                .utf8_text(source)
                .ok()
                .map(|name| (name.to_owned(), None))
        })
        .flatten()
}

fn collect_go_facts(
    node: Node<'_>,
    caller: Option<FunctionInfo>,
    context: &GoFileContext<'_>,
    functions: &mut BTreeMap<usize, FunctionInfo>,
    calls: &mut Vec<CallSite>,
) {
    let mut pending = vec![(node, caller)];
    while let Some((node, inherited_caller)) = pending.pop() {
        let mut current_caller = inherited_caller;
        if matches!(node.kind(), "function_declaration" | "method_declaration")
            && let Some(name_node) = node.child_by_field_name("name")
            && let Ok(name) = name_node.utf8_text(context.source.as_bytes())
        {
            let receiver = node
                .child_by_field_name("receiver")
                .and_then(|node| node.utf8_text(context.source.as_bytes()).ok())
                .and_then(receiver_type);
            let qualified_name = receiver
                .as_ref()
                .map(|receiver| format!("{receiver}.{name}"))
                .unwrap_or_else(|| name.to_owned());
            let id = format!("{}::{qualified_name}", context.path);
            let body = node.child_by_field_name("body");
            let signature_end = body.map_or(node.end_byte(), |body| body.start_byte());
            let signature = context
                .source
                .as_bytes()
                .get(node.start_byte()..signature_end)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .unwrap_or("")
                .trim()
                .to_owned();
            let info = FunctionInfo {
                function: SourceFunction {
                    id: id.clone(),
                    path: context.path.to_owned(),
                    language: "Go".to_owned(),
                    package: context.package.to_owned(),
                    name: name.to_owned(),
                    receiver,
                    signature,
                    line: node.start_position().row + 1,
                },
                language: Language::Go,
                directory: context.directory.to_owned(),
                parameter_types: collect_parameter_types(node, context.source),
            };
            functions.insert(node.start_byte(), info.clone());
            current_caller = Some(info);
        }

        if node.kind() == "call_expression"
            && let Some(caller_info) = current_caller.as_ref()
            && let Some(function_node) = node.child_by_field_name("function")
            && let Some((name, qualifier, receiver)) =
                call_target(function_node, context.source.as_bytes())
        {
            let (arguments, wrapped_arguments) = node
                .child_by_field_name("arguments")
                .map(|arguments| function_arguments(arguments, context.source.as_bytes()))
                .unwrap_or_default();
            calls.push(CallSite {
                caller: caller_info.function.id.clone(),
                path: context.path.to_owned(),
                directory: context.directory.to_owned(),
                package: context.package.to_owned(),
                line: node.start_position().row + 1,
                source: context
                    .source
                    .lines()
                    .nth(node.start_position().row)
                    .unwrap_or("")
                    .trim()
                    .to_owned(),
                name,
                qualifier,
                receiver,
                arguments,
                wrapped_arguments,
                string_arguments: node
                    .child_by_field_name("arguments")
                    .map(|arguments| string_arguments(arguments, context.source.as_bytes()))
                    .unwrap_or_default(),
                receiver_route: function_node
                    .child_by_field_name("operand")
                    .and_then(|receiver| {
                        route_descriptor_in_expression(receiver, context.source.as_bytes())
                    }),
                route_builder_call: nested_in_route_to(node, context.source.as_bytes()),
                imports: context.imports.to_vec(),
                parameter_types: caller_info.parameter_types.clone(),
            });
        }

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            pending.push((child, current_caller.clone()));
        }
    }
}

fn string_arguments(arguments: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut cursor = arguments.walk();
    arguments
        .named_children(&mut cursor)
        .filter(|argument| {
            matches!(
                argument.kind(),
                "interpreted_string_literal" | "raw_string_literal"
            )
        })
        .filter_map(|argument| argument.utf8_text(source).ok())
        .map(|value| {
            value
                .strip_prefix('`')
                .and_then(|value| value.strip_suffix('`'))
                .or_else(|| {
                    value
                        .strip_prefix('"')
                        .and_then(|value| value.strip_suffix('"'))
                })
                .unwrap_or(value)
                .to_owned()
        })
        .collect()
}

fn route_descriptor(call: &CallSite) -> Option<(Option<String>, String)> {
    route_descriptor_from_strings(&call.name, &call.string_arguments)
        .or_else(|| call.receiver_route.clone())
}

fn route_descriptor_from_strings(
    name: &str,
    string_arguments: &[String],
) -> Option<(Option<String>, String)> {
    let name = name.to_ascii_uppercase();
    let method_name = is_http_method(&name).then_some(name);
    for argument in string_arguments {
        if let Some((method, path)) = argument.split_once(' ')
            && is_http_method(method)
            && path.starts_with('/')
        {
            return Some((Some(method.to_ascii_uppercase()), path.to_owned()));
        }
        if argument.starts_with('/') {
            return Some((method_name.clone(), argument.clone()));
        }
    }
    None
}

fn is_http_method(method: &str) -> bool {
    matches!(
        method.to_ascii_uppercase().as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" | "HEAD"
    )
}

fn route_descriptor_in_expression(
    root: Node<'_>,
    source: &[u8],
) -> Option<(Option<String>, String)> {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.kind() == "call_expression"
            && let Some(function) = node.child_by_field_name("function")
            && let Some((name, _, _)) = call_target(function, source)
            && let Some(arguments) = node.child_by_field_name("arguments")
            && let Some(route) =
                route_descriptor_from_strings(&name, &string_arguments(arguments, source))
        {
            return Some(route);
        }
        let mut cursor = node.walk();
        pending.extend(node.children(&mut cursor));
    }
    None
}

fn nested_in_route_to(node: Node<'_>, source: &[u8]) -> bool {
    let mut ancestor = node.parent();
    while let Some(node) = ancestor {
        if node.kind() == "call_expression"
            && node
                .child_by_field_name("function")
                .and_then(|function| call_target(function, source))
                .is_some_and(|(name, _, _)| name == "To")
        {
            return true;
        }
        ancestor = node.parent();
    }
    false
}

fn function_reference_text(reference: &FunctionReference) -> String {
    reference
        .qualifier
        .as_ref()
        .map(|qualifier| format!("{qualifier}.{}", reference.name))
        .unwrap_or_else(|| reference.name.clone())
}

fn package_name(root: Node<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = root.walk();
    root.children(&mut cursor)
        .find(|node| node.kind() == "package_clause")
        .and_then(|node| {
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .find(|child| child.kind() == "package_identifier")
                .and_then(|child| child.utf8_text(source).ok())
                .map(ToOwned::to_owned)
        })
}

fn collect_imports(
    root: &Path,
    path: &str,
    _directory: &str,
    root_node: Node<'_>,
    source: &str,
    dependency_index: &DependencyIndex,
) -> Vec<ImportInfo> {
    let mut imports = Vec::new();
    walk_nodes(root_node, &mut |node| {
        if node.kind() != "import_spec" {
            return;
        }
        let Some(import_path) = node
            .child_by_field_name("path")
            .and_then(|node| node.utf8_text(source.as_bytes()).ok())
            .map(|text| text.trim_matches('"').trim_matches('\'').to_owned())
        else {
            return;
        };
        let directories: BTreeSet<String> = dependency_index
            .resolve(root, path, Some(Language::Go), &import_path)
            .into_iter()
            .filter_map(|candidate| Path::new(&candidate).parent().map(normalize_path))
            .collect();
        if directories.is_empty() {
            return;
        }
        let alias = node
            .child_by_field_name("name")
            .and_then(|node| node.utf8_text(source.as_bytes()).ok())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                import_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&import_path)
                    .to_owned()
            });
        imports.push(ImportInfo {
            alias,
            directories: directories.into_iter().collect(),
        });
    });
    imports
}

fn collect_interface_methods(
    root: Node<'_>,
    source: &[u8],
    directory: &str,
    methods: &mut Vec<InterfaceMethod>,
) {
    walk_nodes(root, &mut |node| {
        if node.kind() != "type_spec" {
            return;
        }
        let mut children = node.walk();
        let Some(interface_name) = node
            .named_children(&mut children)
            .find(|child| matches!(child.kind(), "type_identifier" | "identifier"))
            .and_then(|child| child.utf8_text(source).ok())
        else {
            return;
        };
        let Some(interface_type) = find_descendant(node, "interface_type") else {
            return;
        };
        walk_nodes(interface_type, &mut |method| {
            let mut children = method.walk();
            if method.kind() == "method_elem"
                && let Some(name) = method
                    .named_children(&mut children)
                    .find(|child| matches!(child.kind(), "identifier" | "field_identifier"))
                    .and_then(|child| child.utf8_text(source).ok())
            {
                methods.push(InterfaceMethod {
                    directory: directory.to_owned(),
                    name: format!("{interface_name}::{name}"),
                });
            }
        });
    });
}

fn find_descendant<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        if node.kind() == kind {
            return Some(node);
        }
        let mut cursor = node.walk();
        pending.extend(node.children(&mut cursor));
    }
    None
}

fn collect_parameter_types(node: Node<'_>, source: &str) -> BTreeMap<String, String> {
    let mut types = BTreeMap::new();
    walk_nodes(node, &mut |parameter| {
        if !matches!(
            parameter.kind(),
            "parameter_declaration" | "variadic_parameter_declaration"
        ) {
            return;
        }
        let Ok(text) = parameter.utf8_text(source.as_bytes()) else {
            return;
        };
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.len() < 2 {
            return;
        }
        let ty = words.last().unwrap_or(&"").trim_matches(',');
        for name in words[..words.len() - 1]
            .iter()
            .flat_map(|word| word.split(','))
            .map(|word| word.trim_matches(','))
            .filter(|word| is_identifier(word))
        {
            types.insert(name.to_owned(), ty.to_owned());
        }
    });
    if let Some(body) = node.child_by_field_name("body") {
        let mut local_types: BTreeMap<String, Option<String>> = BTreeMap::new();
        walk_nodes(body, &mut |declaration| {
            if declaration.kind() != "short_var_declaration" {
                return;
            }
            let (Some(left), Some(right)) = (
                declaration.child_by_field_name("left"),
                declaration.child_by_field_name("right"),
            ) else {
                return;
            };
            let Some(name) = single_named_child(left)
                .and_then(|node| node.utf8_text(source.as_bytes()).ok())
                .filter(|name| is_identifier(name))
            else {
                return;
            };
            let Some(expression) = single_named_child(right) else {
                return;
            };
            let Some(ty) = concrete_expression_type(expression, source.as_bytes()) else {
                return;
            };
            local_types
                .entry(name.to_owned())
                .and_modify(|existing| {
                    if existing.as_deref() != Some(ty.as_str()) {
                        *existing = None;
                    }
                })
                .or_insert(Some(ty));
        });
        for (name, ty) in local_types {
            if let Some(ty) = ty {
                match types.get(&name) {
                    Some(parameter_type) if parameter_type != &ty => {
                        types.remove(&name);
                    }
                    _ => {
                        types.insert(name, ty);
                    }
                }
            } else {
                types.remove(&name);
            }
        }
    }
    types
}

fn single_named_child(node: Node<'_>) -> Option<Node<'_>> {
    if !matches!(
        node.kind(),
        "expression_list" | "argument_list" | "parenthesized_expression"
    ) {
        return Some(node);
    }
    let mut cursor = node.walk();
    let mut children = node.named_children(&mut cursor);
    let child = children.next()?;
    children.next().is_none().then_some(child)
}

fn concrete_expression_type(mut node: Node<'_>, source: &[u8]) -> Option<String> {
    loop {
        match node.kind() {
            "composite_literal" => {
                return node
                    .child_by_field_name("type")
                    .and_then(|ty| ty.utf8_text(source).ok())
                    .map(normalize_type);
            }
            "unary_expression" => {
                let operand = node.child_by_field_name("operand")?;
                if !source
                    .get(node.start_byte()..operand.start_byte())
                    .and_then(|prefix| std::str::from_utf8(prefix).ok())
                    .is_some_and(|operator| operator.trim() == "&")
                {
                    return None;
                }
                node = operand;
            }
            "call_expression" => {
                let function = node.child_by_field_name("function")?;
                return (function.kind() == "identifier"
                    && function.utf8_text(source).ok() == Some("new"))
                .then(|| node.child_by_field_name("arguments"))
                .flatten()
                .and_then(single_named_child)
                .and_then(|ty| ty.utf8_text(source).ok())
                .map(normalize_type);
            }
            "parenthesized_expression" => {
                node = single_named_child(node)?;
            }
            _ => return None,
        }
    }
}

fn function_arguments(
    arguments: Node<'_>,
    source: &[u8],
) -> (
    Vec<FunctionReference>,
    Vec<(FunctionReference, FunctionReference)>,
) {
    let mut references = Vec::new();
    let mut wrapped = Vec::new();
    let mut cursor = arguments.walk();
    for argument in arguments.named_children(&mut cursor) {
        if argument.kind() == "call_expression" {
            if let Some(reference) = callable_reference(argument, source)
                && let Some(inner_arguments) = argument.child_by_field_name("arguments")
            {
                let mut inner_cursor = inner_arguments.walk();
                for inner in inner_arguments.named_children(&mut inner_cursor) {
                    if let Some(callback) = callable_reference(inner, source) {
                        wrapped.push((reference.clone(), callback));
                    }
                }
            }
        } else if let Some(reference) = callable_reference(argument, source) {
            references.push(reference.clone());
        }
    }
    (references, wrapped)
}

fn callable_reference(node: Node<'_>, source: &[u8]) -> Option<FunctionReference> {
    let target = if node.kind() == "call_expression" {
        node.child_by_field_name("function")?
    } else {
        node
    };
    match target.kind() {
        "identifier" => Some(FunctionReference {
            name: target.utf8_text(source).ok()?.to_owned(),
            qualifier: None,
        }),
        "selector_expression" => {
            let name = target
                .child_by_field_name("field")?
                .utf8_text(source)
                .ok()?
                .to_owned();
            let qualifier = target
                .child_by_field_name("operand")
                .and_then(|node| node.utf8_text(source).ok())
                .map(ToOwned::to_owned);
            Some(FunctionReference { name, qualifier })
        }
        _ => None,
    }
}

fn is_directly_importable(function: &FunctionInfo) -> bool {
    let signature = function.function.signature.trim_start();
    match function.language {
        Language::Rust => signature.starts_with("pub ") || signature.starts_with("pub("),
        Language::TypeScript | Language::JavaScript => signature.starts_with("export "),
        Language::Python => true,
        _ => false,
    }
}

fn direct_import_targets(
    call: &DirectCallSite,
    functions_by_file_and_name: &BTreeMap<(String, String), Vec<String>>,
    importable_functions: &BTreeSet<String>,
    function_languages: &BTreeMap<String, Language>,
    namespace_call: bool,
) -> Vec<String> {
    let mut targets = BTreeSet::new();
    for import in call.imports.iter().filter(|import| {
        import.namespace == namespace_call
            && if namespace_call {
                call.receiver.as_deref() == Some(import.alias.as_str())
            } else {
                import.alias == call.name
            }
    }) {
        let imported_name = if namespace_call {
            call.name.as_str()
        } else {
            import.imported_name.as_str()
        };
        for path in &import.paths {
            if let Some(matches) =
                functions_by_file_and_name.get(&(path.clone(), imported_name.to_owned()))
            {
                targets.extend(
                    matches
                        .iter()
                        .filter(|target| {
                            importable_functions.contains(*target)
                                && function_languages.get(*target) == Some(&call.language)
                        })
                        .cloned(),
                );
            }
        }
    }
    targets.into_iter().collect()
}

fn call_target(node: Node<'_>, source: &[u8]) -> Option<(String, Option<String>, Option<String>)> {
    match node.kind() {
        "identifier" => Some((node.utf8_text(source).ok()?.to_owned(), None, None)),
        "selector_expression" => {
            let name = node
                .child_by_field_name("field")?
                .utf8_text(source)
                .ok()?
                .to_owned();
            let receiver = node
                .child_by_field_name("operand")?
                .utf8_text(source)
                .ok()?
                .to_owned();
            Some((name, Some(receiver.clone()), Some(receiver)))
        }
        _ => None,
    }
}

fn resolve_call(
    call: &CallSite,
    functions: &[FunctionInfo],
    function_names: &BTreeMap<(String, String, String), Vec<String>>,
    methods_by_type: &BTreeMap<(String, String), Vec<String>>,
    interface_methods: &[InterfaceMethod],
) -> Option<(String, String)> {
    let Some(qualifier) = call.qualifier.as_deref() else {
        return function_names
            .get(&(
                call.directory.clone(),
                call.package.clone(),
                call.name.clone(),
            ))
            .filter(|matches| matches.len() == 1)
            .and_then(|matches| matches.first())
            .cloned()
            .map(|target| (target, "same_package_symbol".to_owned()));
    };
    if !call.parameter_types.contains_key(qualifier)
        && let Some(import) = call.imports.iter().find(|import| import.alias == qualifier)
    {
        let matches: Vec<String> = import
            .directories
            .iter()
            .flat_map(|directory| {
                functions
                    .iter()
                    .filter(move |function| {
                        function.language == Language::Go
                            && function.directory == *directory
                            && function.function.receiver.is_none()
                            && function.function.name == call.name
                    })
                    .map(|function| function.function.id.clone())
            })
            .collect();
        if matches.len() == 1 {
            return matches
                .into_iter()
                .next()
                .map(|target| (target, "resolved_imported_package_symbol".to_owned()));
        }
        return None;
    }
    let receiver_type = call
        .receiver
        .as_deref()
        .and_then(|receiver| call.parameter_types.get(receiver))
        .map(|ty| normalize_type(ty));
    let receiver_type = receiver_type?;
    let (type_alias, type_name) = receiver_type
        .split_once('.')
        .map(|(alias, name)| (Some(alias), name))
        .unwrap_or((None, receiver_type.as_str()));
    if interface_methods.iter().any(|method| {
        method.name == format!("{type_name}::{}", call.name)
            && (type_alias.is_none_or(|alias| {
                call.imports.iter().any(|import| {
                    import.alias == alias && import.directories.contains(&method.directory)
                })
            }))
    }) {
        return None;
    }
    let directories: Vec<String> = if let Some(alias) = type_alias {
        call.imports
            .iter()
            .find(|import| import.alias == alias)
            .map(|import| import.directories.clone())
            .unwrap_or_default()
    } else {
        vec![call.directory.clone()]
    };
    let matches: Vec<String> = directories
        .iter()
        .flat_map(|directory| {
            methods_by_type
                .get(&(directory.clone(), type_name.to_owned()))
                .into_iter()
                .flatten()
                .filter(|id| id.ends_with(&format!("::{}.{}", type_name, call.name)))
                .cloned()
        })
        .collect();
    (matches.len() == 1).then(|| (matches[0].clone(), "static_receiver_type".to_owned()))
}

fn resolve_reference(
    reference: &FunctionReference,
    call: &CallSite,
    function_names: &BTreeMap<(String, String, String), Vec<String>>,
    functions: &[FunctionInfo],
) -> Option<String> {
    if let Some(qualifier) = reference.qualifier.as_deref() {
        let import = call
            .imports
            .iter()
            .find(|import| import.alias == qualifier)?;
        let matches: Vec<String> = import
            .directories
            .iter()
            .flat_map(|directory| {
                functions
                    .iter()
                    .filter(move |function| {
                        function.language == Language::Go
                            && function.directory == *directory
                            && function.function.name == reference.name
                            && function.function.receiver.is_none()
                    })
                    .map(|function| function.function.id.clone())
            })
            .collect();
        return (matches.len() == 1).then(|| matches[0].clone());
    }
    function_names
        .get(&(
            call.directory.clone(),
            call.package.clone(),
            reference.name.clone(),
        ))
        .filter(|matches| matches.len() == 1)
        .and_then(|matches| matches.first())
        .cloned()
}

fn is_registration_call(name: &str) -> bool {
    matches!(
        name,
        "To" | "Handle"
            | "HandleFunc"
            | "Route"
            | "RouteFunc"
            | "GET"
            | "POST"
            | "PUT"
            | "PATCH"
            | "DELETE"
            | "OPTIONS"
            | "HEAD"
            | "AddRoute"
            | "Get"
            | "Post"
            | "Put"
            | "Patch"
            | "Delete"
            | "Options"
            | "Head"
    )
}

fn receiver_type(receiver: &str) -> Option<String> {
    receiver.split_whitespace().last().map(normalize_type)
}

fn normalize_type(value: &str) -> String {
    value
        .trim()
        .trim_start_matches('*')
        .trim_start_matches("...")
        .trim_matches('(')
        .trim_matches(')')
        .to_owned()
}

fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn walk_nodes(node: Node<'_>, visitor: &mut impl FnMut(Node<'_>)) {
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        visitor(node);
        let mut cursor = node.walk();
        pending.extend(node.children(&mut cursor));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_graph_time_budget_is_a_checkpoint_not_a_total_cap() {
        let root = Path::new(".");
        let files = BTreeMap::from([(
            "src/example.go".to_owned(),
            SourceFile {
                path: "src/example.go".to_owned(),
                language: Some(Language::Go),
                source: "package example\nfunc Run() {}".to_owned(),
            },
        )]);
        let dependencies = DependencyIndex::new(root, &files);

        let graph =
            SourceGraph::build_with_budget(root, &files, &dependencies, Duration::ZERO, usize::MAX);

        assert_eq!(graph.build_status, "complete");
        assert_eq!(graph.indexed_go_files, 1);
        assert_eq!(graph.total_go_files, 1);
    }

    #[test]
    fn source_graph_file_limit_is_a_checkpoint_not_a_total_cap() {
        let root = Path::new(".");
        let files: BTreeMap<String, SourceFile> = (0..3)
            .map(|index| {
                let path = format!("src/file_{index}.go");
                (
                    path.clone(),
                    SourceFile {
                        path,
                        language: Some(Language::Go),
                        source: format!("package sample\nfunc Run{index}() {{}}"),
                    },
                )
            })
            .collect();
        let dependencies = DependencyIndex::new(root, &files);

        let graph = SourceGraph::build_with_budget(root, &files, &dependencies, Duration::MAX, 2);

        assert_eq!(graph.build_status, "complete");
        assert_eq!(graph.indexed_source_files, 3);
        assert_eq!(graph.total_source_files, 3);
        assert_eq!(graph.indexed_go_files, 3);
        assert_eq!(graph.total_go_files, 3);
    }

    #[test]
    fn source_graph_progress_exposes_immutable_incomplete_snapshots() {
        let progress = SourceGraphProgress::default();
        let mut first = SourceGraph {
            functions: BTreeMap::from([(
                "Run".to_owned(),
                SourceFunction {
                    id: "Run".to_owned(),
                    path: "src/example.go".to_owned(),
                    language: "Go".to_owned(),
                    package: "example".to_owned(),
                    name: "Run".to_owned(),
                    receiver: None,
                    signature: "func Run()".to_owned(),
                    line: 1,
                },
            )]),
            ..SourceGraph::default()
        };
        progress.publish_graph(&first, "building");
        let published = progress.graph_snapshot();
        assert_eq!(published.build_status, "building");
        assert_eq!(published.functions.len(), 1);

        first.functions.clear();
        assert_eq!(published.functions.len(), 1);
        progress.publish_graph(&first, "resolving");
        assert!(progress.graph_snapshot().functions.is_empty());
    }

    #[test]
    fn production_source_graph_builds_beyond_the_previous_file_cap() {
        let root = Path::new(".");
        let files: BTreeMap<String, SourceFile> = (0..20_001)
            .map(|index| {
                let path = format!("src/file_{index}.go");
                (
                    path.clone(),
                    SourceFile {
                        path,
                        language: Some(Language::Go),
                        source: "package sample\n".to_owned(),
                    },
                )
            })
            .collect();
        let dependencies = DependencyIndex::new(root, &files);

        let graph = SourceGraph::build(root, &files, &dependencies);

        assert_eq!(graph.build_status, "complete");
        assert_eq!(graph.indexed_go_files, 20_001);
        assert_eq!(graph.total_go_files, 20_001);
    }

    #[test]
    fn direct_call_edges_are_source_backed_for_supported_non_go_languages() {
        let fixtures = [
            (
                "src/main.rs",
                Language::Rust,
                "fn helper() {}\nfn run() { helper(); }\n",
            ),
            (
                "src/main.py",
                Language::Python,
                "def helper():\n    return 1\n\ndef run():\n    return helper()\n",
            ),
            (
                "src/main.ts",
                Language::TypeScript,
                "function helper() {}\nfunction run() { helper(); }\n",
            ),
            (
                "src/main.js",
                Language::JavaScript,
                "function helper() {}\nfunction run() { helper(); }\n",
            ),
        ];
        let files: BTreeMap<String, SourceFile> = fixtures
            .into_iter()
            .map(|(path, language, source)| {
                (
                    path.to_owned(),
                    SourceFile {
                        path: path.to_owned(),
                        language: Some(language),
                        source: source.to_owned(),
                    },
                )
            })
            .collect();
        let dependencies = DependencyIndex::new(Path::new("."), &files);

        let graph = SourceGraph::build(Path::new("."), &files, &dependencies);

        for path in ["src/main.rs", "src/main.py", "src/main.ts", "src/main.js"] {
            let run = graph
                .functions
                .values()
                .find(|function| function.path == path && function.name == "run")
                .expect("run declaration should be indexed");
            let helper = graph
                .functions
                .values()
                .find(|function| function.path == path && function.name == "helper")
                .expect("helper declaration should be indexed");
            assert!(graph.relationships.iter().any(|relationship| {
                relationship.from == run.id
                    && relationship.to == helper.id
                    && relationship.kind == "call"
                    && relationship.confidence == "same_file_unique_declaration"
            }));
        }
        assert_eq!(graph.indexed_source_files, 4);
        assert_eq!(graph.total_source_files, 4);
        assert_eq!(graph.build_status, "complete");
    }

    #[test]
    fn non_go_call_resolution_does_not_bridge_to_another_file() {
        let files = BTreeMap::from([
            (
                "src/main.rs".to_owned(),
                SourceFile {
                    path: "src/main.rs".to_owned(),
                    language: Some(Language::Rust),
                    source: "fn run() { helper(); }\n".to_owned(),
                },
            ),
            (
                "src/helper.rs".to_owned(),
                SourceFile {
                    path: "src/helper.rs".to_owned(),
                    language: Some(Language::Rust),
                    source: "fn helper() {}\n".to_owned(),
                },
            ),
        ]);
        let dependencies = DependencyIndex::new(Path::new("."), &files);

        let graph = SourceGraph::build(Path::new("."), &files, &dependencies);

        assert!(graph.relationships.is_empty());
    }

    #[test]
    fn resolves_unique_imported_direct_calls_across_supported_languages() {
        let files = BTreeMap::from([
            (
                "src/rust/main.rs".to_owned(),
                SourceFile {
                    path: "src/rust/main.rs".to_owned(),
                    language: Some(Language::Rust),
                    source: "use crate::rust::helpers::finish;\nfn run() { finish(); }\n".to_owned(),
                },
            ),
            (
                "src/rust/helpers.rs".to_owned(),
                SourceFile {
                    path: "src/rust/helpers.rs".to_owned(),
                    language: Some(Language::Rust),
                    source: "pub fn finish() {}\n".to_owned(),
                },
            ),
            (
                "src/python/main.py".to_owned(),
                SourceFile {
                    path: "src/python/main.py".to_owned(),
                    language: Some(Language::Python),
                    source: "from .helpers import finish as done\ndef run():\n    done()\n"
                        .to_owned(),
                },
            ),
            (
                "src/python/helpers.py".to_owned(),
                SourceFile {
                    path: "src/python/helpers.py".to_owned(),
                    language: Some(Language::Python),
                    source: "def finish():\n    pass\n".to_owned(),
                },
            ),
            (
                "src/typescript/main.ts".to_owned(),
                SourceFile {
                    path: "src/typescript/main.ts".to_owned(),
                    language: Some(Language::TypeScript),
                    source: "import { finish as done } from \"./helpers\";\nexport function run() { done(); }\n"
                        .to_owned(),
                },
            ),
            (
                "src/typescript/helpers.ts".to_owned(),
                SourceFile {
                    path: "src/typescript/helpers.ts".to_owned(),
                    language: Some(Language::TypeScript),
                    source: "export function finish() {}\n".to_owned(),
                },
            ),
            (
                "src/javascript/main.js".to_owned(),
                SourceFile {
                    path: "src/javascript/main.js".to_owned(),
                    language: Some(Language::JavaScript),
                    source: "import * as helpers from \"./helpers.js\";\nexport function run() { helpers.finish(); }\n"
                        .to_owned(),
                },
            ),
            (
                "src/javascript/helpers.js".to_owned(),
                SourceFile {
                    path: "src/javascript/helpers.js".to_owned(),
                    language: Some(Language::JavaScript),
                    source: "export function finish() {}\n".to_owned(),
                },
            ),
        ]);
        let root = Path::new("src");
        let dependencies = DependencyIndex::new(root, &files);
        let graph = SourceGraph::build(root, &files, &dependencies);

        for (from_path, to_path, confidence) in [
            (
                "src/rust/main.rs",
                "src/rust/helpers.rs",
                "resolved_imported_file_symbol",
            ),
            (
                "src/python/main.py",
                "src/python/helpers.py",
                "resolved_imported_file_symbol",
            ),
            (
                "src/typescript/main.ts",
                "src/typescript/helpers.ts",
                "resolved_imported_file_symbol",
            ),
            (
                "src/javascript/main.js",
                "src/javascript/helpers.js",
                "resolved_imported_module_call",
            ),
        ] {
            assert!(
                graph.relationships.iter().any(|edge| {
                    edge.kind == "call"
                        && edge.resolved
                        && edge.confidence == confidence
                        && graph.functions.get(&edge.from).is_some_and(|function| {
                            function.path.ends_with(from_path) && function.name == "run"
                        })
                        && graph.functions.get(&edge.to).is_some_and(|function| {
                            function.path.ends_with(to_path) && function.name == "finish"
                        })
                }),
                "{from_path} -> {to_path}, edges: {:?}",
                graph.relationships
            );
        }
    }

    #[test]
    fn ambiguous_same_file_names_remain_unresolved() {
        let files = BTreeMap::from([(
            "src/main.py".to_owned(),
            SourceFile {
                path: "src/main.py".to_owned(),
                language: Some(Language::Python),
                source:
                    "def helper():\n    pass\ndef helper():\n    pass\ndef run():\n    helper()\n"
                        .to_owned(),
            },
        )]);
        let dependencies = DependencyIndex::new(Path::new("."), &files);

        let graph = SourceGraph::build(Path::new("."), &files, &dependencies);

        assert!(graph.relationships.is_empty());
        assert!(graph.boundaries.iter().any(|boundary| {
            boundary.callee == "helper"
                && boundary.kind == "call"
                && boundary.confidence == "ambiguous_same_file_declaration"
                && boundary.candidate_count == 2
        }));
    }

    #[test]
    fn non_go_method_calls_are_reported_as_unresolved_dispatch() {
        let files = BTreeMap::from([(
            "src/worker.rs".to_owned(),
            SourceFile {
                path: "src/worker.rs".to_owned(),
                language: Some(Language::Rust),
                source: "trait Worker { fn execute(&self); }\nstruct Service;\nimpl Worker for Service { fn execute(&self) {} }\nfn dispatch(worker: &dyn Worker) { worker.execute(); }\n"
                    .to_owned(),
            },
        )]);
        let dependencies = DependencyIndex::new(Path::new("."), &files);

        let graph = SourceGraph::build(Path::new("."), &files, &dependencies);

        assert!(graph.relationships.is_empty());
        assert!(
            graph.boundaries.iter().any(|boundary| {
                boundary.kind == "dynamic_dispatch"
                    && boundary.callee == "worker.execute"
                    && boundary.reason.contains("concrete type")
                    && boundary
                        .candidates
                        .iter()
                        .any(|candidate| candidate.contains("execute"))
            }),
            "{:?}",
            graph.boundaries
        );
    }

    #[test]
    fn resolves_go_method_calls_on_inferred_local_concrete_receivers() {
        let files = BTreeMap::from([(
            "src/storage.go".to_owned(),
            SourceFile {
                path: "src/storage.go".to_owned(),
                language: Some(Language::Go),
                source: "package storage\ntype Store struct{}\nfunc (s *Store) Create() {}\nfunc Run() { store := &Store{}; store.Create() }\nfunc RunParenthesized() { store := (&Store{}); store.Create() }\nfunc RunNew() { store := new(Store); store.Create() }\n"
                    .to_owned(),
            },
        )]);
        let dependencies = DependencyIndex::new(Path::new("."), &files);
        let graph = SourceGraph::build(Path::new("."), &files, &dependencies);
        let target = graph
            .functions
            .values()
            .find(|function| function.name == "Create")
            .expect("Store.Create should be indexed");

        for caller_name in ["Run", "RunParenthesized", "RunNew"] {
            let caller = graph
                .functions
                .values()
                .find(|function| function.name == caller_name)
                .unwrap_or_else(|| panic!("{caller_name} should be indexed"));

            assert!(
                graph.relationships.iter().any(|edge| {
                    edge.from == caller.id
                        && edge.to == target.id
                        && edge.confidence == "static_receiver_type"
                }),
                "{caller_name} should resolve to Store.Create"
            );
            assert!(
                !graph
                    .boundaries
                    .iter()
                    .any(|boundary| { boundary.from == caller.id && boundary.callee == "Create" }),
                "{caller_name} should not have an unresolved Create boundary"
            );
        }
    }

    #[test]
    fn source_graph_handles_deeply_nested_go_syntax_without_recursive_walks() {
        let depth = 4096;
        let mut source = String::from("package nested\nfunc Run() {");
        for _ in 0..depth {
            source.push_str("if true {");
        }
        source.push_str("Target()");
        for _ in 0..depth {
            source.push('}');
        }
        source.push_str("}\nfunc Target() {}\n");
        let files = BTreeMap::from([(
            "src/nested.go".to_owned(),
            SourceFile {
                path: "src/nested.go".to_owned(),
                language: Some(Language::Go),
                source,
            },
        )]);
        let dependencies = DependencyIndex::new(Path::new("."), &files);
        let graph = SourceGraph::build(Path::new("."), &files, &dependencies);

        assert_eq!(graph.build_status, "complete");
        assert!(graph.relationships.iter().any(|edge| {
            edge.kind == "call"
                && edge.confidence == "same_package_symbol"
                && graph
                    .functions
                    .get(&edge.from)
                    .is_some_and(|function| function.name == "Run")
                && graph
                    .functions
                    .get(&edge.to)
                    .is_some_and(|function| function.name == "Target")
        }));
    }
}
