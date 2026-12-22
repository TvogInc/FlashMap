use self::query_symbols::declaration_matches;
use crate::dependencies::{DependencyIndex, imports};
use crate::graph::DependencyGraph;
use crate::packer::ContextPacker;
use crate::pagerank::pagerank;
use crate::relationships::{
    DEFAULT_SOURCE_GRAPH_BUDGET_MS, DEFAULT_SOURCE_GRAPH_MAX_FILES, MAX_SOURCE_GRAPH_BUDGET_MS,
    MAX_SOURCE_GRAPH_MAX_FILES, RouteRegistration, SourceFunction, SourceGraph,
    SourceGraphProgress, SourceGraphProgressSnapshot,
};
use crate::skeletonizer::{Language, Skeleton, Skeletonizer};
use crate::walker::{SourceFile, normalize_path, walk_repository};
use petgraph::visit::EdgeRef;
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_ARCHITECTURE_BUDGET: usize = 32_000;
const MAX_INSPECTED_FILES: usize = 40;
const MAX_INSPECTION_RESPONSE_BYTES: usize = 16_000;
const MAX_BODY_REQUESTS: usize = 8;
const MAX_BODY_CHARS: usize = 4_000;
const MAX_TOTAL_BODY_CHARS: usize = 16_000;
const DEFAULT_IMPACT_PAGE_SIZE: usize = 10;
const MAX_IMPACT_PAGE_SIZE: usize = 25;
const MAX_HOTSPOT_PAGE_SIZE: usize = 25;
const SOURCE_GRAPH_BUDGET_ENV: &str = "FLASHMAP_SOURCE_GRAPH_BUDGET_MS";
const SOURCE_GRAPH_MAX_FILES_ENV: &str = "FLASHMAP_SOURCE_GRAPH_MAX_FILES";

mod query_git;
pub(crate) mod query_symbols;
#[cfg(test)]
#[path = "queries/tests.rs"]
mod tests;

#[derive(Debug, Clone, Serialize)]
pub struct RepoArchitecture {
    pub root: String,
    pub file_count: usize,
    pub language_counts: BTreeMap<String, usize>,
    pub file_role_counts: BTreeMap<String, usize>,
    pub modules: Vec<ModuleSummary>,
    pub total_modules: usize,
    pub module_offset: usize,
    pub module_limit: usize,
    pub next_module_offset: Option<usize>,
    pub ranked_files: Vec<(String, f64)>,
    pub ranked_file_details: Vec<RankedFileDetail>,
    pub total_ranked_files: usize,
    pub ranked_file_offset: usize,
    pub ranked_file_limit: usize,
    pub next_ranked_file_offset: Option<usize>,
    pub scope: String,
    pub scope_resolution_status: String,
    pub scope_error: Option<String>,
    pub evidence: QueryEvidence,
    pub requested_token_budget: usize,
    pub token_budget: usize,
    pub returned_tokens: usize,
    pub budget_status: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RankedFileDetail {
    pub path: String,
    pub score: f64,
    pub file_role: String,
    pub score_components: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Copy)]
pub struct ArchitectureFileFilter {
    pub include_tests: bool,
    pub include_generated: bool,
    pub include_vendored: bool,
}

#[derive(Debug, Clone)]
pub struct ArchitecturePageRequest<'a> {
    pub focus_path: Option<&'a str>,
    pub token_budget: usize,
    pub module_offset: usize,
    pub module_limit: usize,
    pub ranked_file_offset: usize,
    pub ranked_file_limit: usize,
    pub file_filter: ArchitectureFileFilter,
}

impl Default for ArchitectureFileFilter {
    fn default() -> Self {
        Self {
            include_tests: true,
            include_generated: true,
            include_vendored: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryEvidence {
    pub indexed_at_unix_ms: u128,
    pub revision: Option<String>,
    pub revision_status: String,
    pub scope: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleSummary {
    pub path: String,
    pub file_count: usize,
    pub representative_files: Vec<String>,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompressedFile {
    pub path: String,
    pub imports: Vec<String>,
    pub exports: Vec<String>,
    pub declarations: Vec<String>,
    pub parse_status: String,
    pub parse_error: Option<String>,
    pub requested_bodies: Vec<RequestedBody>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestedBody {
    pub requested: String,
    pub status: String,
    pub declaration: Option<String>,
    pub body: Option<String>,
    pub body_char_offset: usize,
    pub total_body_chars: Option<usize>,
    pub next_body_char_offset: Option<usize>,
    pub available_declarations: Vec<String>,
    pub available_declarations_count: usize,
    pub available_declarations_truncated: bool,
    pub truncated: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileInspection {
    pub files: Vec<CompressedFile>,
    pub missing_paths: Vec<String>,
    pub missing_path_count: usize,
    pub suggested_paths: BTreeMap<String, Vec<String>>,
    pub omitted_paths: Vec<String>,
    pub omitted_path_count: usize,
    pub omitted_body_request_count: usize,
    pub total_files: usize,
    pub file_offset: usize,
    pub file_limit: usize,
    pub next_offset: Option<usize>,
    pub token_budget: usize,
    pub returned_tokens: usize,
    pub response_byte_budget: usize,
    pub returned_bytes: usize,
    pub token_count_status: String,
    pub budget_status: String,
    pub preflight_warning: Option<String>,
    pub truncated: bool,
    pub evidence: QueryEvidence,
}

#[derive(Debug, Clone, Copy)]
pub struct BodyRange {
    pub char_offset: usize,
    pub char_limit: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlastRadius {
    pub symbol: String,
    pub impact_status: String,
    pub category_completeness: BTreeMap<String, String>,
    pub declaring_files: Vec<String>,
    pub resolved_declarations: Vec<SymbolDeclaration>,
    pub declaration_count: usize,
    pub resolution_status: String,
    pub downstream_files: Vec<String>,
    pub downstream_total: Option<usize>,
    pub truncated: bool,
    pub direct_dependents: Vec<ImpactFile>,
    pub transitive_dependents: Vec<ImpactFile>,
    pub direct_total: Option<usize>,
    pub transitive_total: usize,
    pub resolved_callers: Vec<ImpactFile>,
    pub resolved_caller_count: Option<usize>,
    pub resolved_reference_count: Option<usize>,
    pub implementers: Vec<ImpactFile>,
    pub implementer_count: Option<usize>,
    pub reverse_import_dependents: Vec<ImpactFile>,
    pub reverse_import_dependent_count: usize,
    pub lexical_only_matches: Vec<ImpactFile>,
    pub lexical_only_match_count: usize,
    pub impact_breakdown: BTreeMap<String, BTreeMap<String, usize>>,
    pub excluded_generated_count: usize,
    pub excluded_vendored_count: usize,
    pub representative_paths: Vec<RepresentativePath>,
    pub graph_scope: String,
    pub diagnostics: SourceGraphDiagnostics,
    pub page_offset: usize,
    pub page_limit: usize,
    pub next_offset: Option<usize>,
    pub evidence: QueryEvidence,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImpactFile {
    pub path: String,
    pub file_kind: String,
    pub evidence: String,
    pub edge_type: Option<String>,
    pub line: Option<usize>,
    pub confidence: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepresentativePath {
    pub symbol: String,
    pub files: Vec<String>,
    pub transitions: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolDeclaration {
    pub path: String,
    pub declaration: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolResolution {
    pub query: String,
    pub status: String,
    pub matches: Vec<SymbolDeclaration>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceGraphDiagnostics {
    pub elapsed_ms: u128,
    pub build_elapsed_ms: u128,
    pub source_graph_budget_ms: Option<u64>,
    pub source_graph_max_files: usize,
    pub source_graph_hard_budget_ms: u64,
    pub source_graph_hard_max_files: usize,
    pub source_graph_budget_mode: String,
    pub configuration_warning: Option<String>,
    pub scope: String,
    pub phase: String,
    pub progress_percent: u8,
    pub status: String,
    pub coverage_status: String,
    pub indexed_go_files: usize,
    pub total_go_files: usize,
    pub indexed_source_files: usize,
    pub total_source_files: usize,
    pub indexed_files_by_language: BTreeMap<String, usize>,
    pub total_files_by_language: BTreeMap<String, usize>,
    pub partial_reason: Option<String>,
    pub missing_edges_may_change_result: bool,
    pub retry_appropriate: bool,
    pub retry_guidance: String,
    pub last_resolved_edge: Option<crate::relationships::SourceRelationship>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestEntrypoint {
    pub method: Option<String>,
    pub route_path: String,
    pub handler: Option<SourceFunction>,
    pub handler_expression: String,
    pub registration_function: Option<SourceFunction>,
    pub evidence_path: String,
    pub evidence_line: usize,
    pub evidence_source: String,
    pub confidence: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestEntrypointReport {
    pub http_method: Option<String>,
    pub route_path: String,
    pub status: String,
    pub matches: Vec<RequestEntrypoint>,
    pub total_matches: usize,
    pub page_offset: usize,
    pub page_limit: usize,
    pub next_offset: Option<usize>,
    pub truncated: bool,
    pub evidence: QueryEvidence,
    pub diagnostics: SourceGraphDiagnostics,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchitecturalPath {
    pub from_symbol: String,
    pub to_symbol: String,
    pub from_resolution: SymbolResolution,
    pub to_resolution: SymbolResolution,
    pub status: String,
    pub files: Vec<String>,
    pub steps: Vec<PathStep>,
    pub ordered_nodes: Vec<PathNode>,
    pub import_fallback_files: Vec<String>,
    pub import_fallback_steps: Vec<PathStep>,
    pub unresolved_boundaries: Vec<crate::relationships::UnresolvedBoundary>,
    pub unresolved_boundaries_truncated: bool,
    pub unresolved_transitions: Vec<String>,
    pub path_kind: String,
    pub trace_scope: String,
    pub diagnostics: SourceGraphDiagnostics,
    pub evidence: QueryEvidence,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathStep {
    pub from_file: String,
    pub to_file: String,
    pub evidence_path: Option<String>,
    pub edge_type: String,
    pub direction: String,
    pub confidence: String,
    pub resolved: bool,
    pub from_symbol: Option<String>,
    pub to_symbol: Option<String>,
    pub import_specifier: Option<String>,
    pub evidence_line: Option<usize>,
    pub evidence_text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathNode {
    pub file: String,
    pub symbol: Option<String>,
    pub role: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hotspot {
    pub path: String,
    pub pagerank: f64,
    pub recent_churn: usize,
    pub centrality_component: f64,
    pub changed_commit_component: usize,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HotspotReport {
    pub status: String,
    pub window_commits: usize,
    pub analyzed_commits: usize,
    pub window_base_revision: Option<String>,
    pub head_revision: Option<String>,
    pub index_revision_status: String,
    pub scope: String,
    pub scope_file_count: usize,
    pub scope_resolution_status: String,
    pub total_files: usize,
    pub page_offset: usize,
    pub page_limit: usize,
    pub next_offset: Option<usize>,
    pub truncated: bool,
    pub included_generated: bool,
    pub included_vendored: bool,
    pub excluded_generated_count: usize,
    pub excluded_vendored_count: usize,
    pub history_confidence: String,
    pub ranking_confidence: String,
    pub ranking_note: String,
    pub index_confidence: String,
    pub definition: String,
    pub files: Vec<Hotspot>,
    pub evidence: QueryEvidence,
}

struct ArchitectureCache {
    modules: Vec<ModuleSummary>,
}

pub struct RepositoryIndex {
    root: PathBuf,
    files: Arc<BTreeMap<String, SourceFile>>,
    skeletons: RwLock<BTreeMap<String, Skeleton>>,
    dependency_index: Arc<DependencyIndex>,
    graph: DependencyGraph,
    source_graph: OnceLock<Arc<SourceGraphRuntime>>,
    source_graph_budget: Duration,
    source_graph_max_files: usize,
    source_graph_configuration_warning: Option<String>,
    architecture_cache: OnceLock<ArchitectureCache>,
    rank_cache: OnceLock<Vec<(String, f64)>>,
    indexed_at_unix_ms: u128,
    revision: Option<String>,
    revision_status: String,
}

struct SourceGraphRuntime {
    progress: Arc<SourceGraphProgress>,
}

fn configured_source_graph_limit(
    name: &str,
    default: u64,
    maximum: u64,
    warnings: &mut Vec<String>,
) -> u64 {
    match std::env::var(name) {
        Ok(value) => parse_source_graph_limit(name, &value, default, maximum, warnings),
        Err(std::env::VarError::NotPresent) => default,
        Err(std::env::VarError::NotUnicode(_)) => {
            warnings.push(format!(
                "{name} is not valid Unicode; using the default of {default}."
            ));
            default
        }
    }
}

fn parse_source_graph_limit(
    name: &str,
    value: &str,
    default: u64,
    maximum: u64,
    warnings: &mut Vec<String>,
) -> u64 {
    match value.parse::<u64>() {
        Ok(0) => {
            warnings.push(format!(
                "{name} must be greater than zero; using the default of {default}."
            ));
            default
        }
        Ok(value) if value > maximum => {
            warnings.push(format!(
                "{name} exceeds the supported maximum of {maximum}; using that maximum."
            ));
            maximum
        }
        Ok(value) => value,
        Err(_) => {
            warnings.push(format!(
                "{name} must be a positive integer; using the default of {default}."
            ));
            default
        }
    }
}

impl RepositoryIndex {
    pub fn build(root: &Path) -> Self {
        let mut warnings = Vec::new();
        let budget_ms = configured_source_graph_limit(
            SOURCE_GRAPH_BUDGET_ENV,
            DEFAULT_SOURCE_GRAPH_BUDGET_MS,
            MAX_SOURCE_GRAPH_BUDGET_MS,
            &mut warnings,
        );
        let max_files = configured_source_graph_limit(
            SOURCE_GRAPH_MAX_FILES_ENV,
            DEFAULT_SOURCE_GRAPH_MAX_FILES as u64,
            MAX_SOURCE_GRAPH_MAX_FILES as u64,
            &mut warnings,
        ) as usize;
        Self::build_with_graph_limits(
            root,
            Duration::from_millis(budget_ms),
            max_files,
            (!warnings.is_empty()).then(|| warnings.join(" ")),
        )
    }

    pub fn build_with_source_graph_budget(root: &Path, budget: Duration, max_files: usize) -> Self {
        Self::build_with_graph_limits(root, budget, max_files, None)
    }

    fn build_with_graph_limits(
        root: &Path,
        budget: Duration,
        max_files: usize,
        configuration_warning: Option<String>,
    ) -> Self {
        let indexed_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default();
        let (revision, revision_status) = repository_revision(root);
        let mut index = Self {
            root: root.to_owned(),
            files: Arc::new(BTreeMap::new()),
            skeletons: RwLock::new(BTreeMap::new()),
            dependency_index: Arc::new(DependencyIndex::new(root, &BTreeMap::new())),
            graph: DependencyGraph::new(),
            source_graph: OnceLock::new(),
            source_graph_budget: budget,
            source_graph_max_files: max_files,
            source_graph_configuration_warning: configuration_warning,
            architecture_cache: OnceLock::new(),
            rank_cache: OnceLock::new(),
            indexed_at_unix_ms,
            revision,
            revision_status,
        };
        for file in walk_repository(root) {
            index.graph.add_file(&file.path);
            Arc::make_mut(&mut index.files).insert(file.path.clone(), file);
        }
        index.rebuild_dependency_index();
        index.rebuild_import_edges();
        index
    }

    pub fn get_repo_architecture(
        &self,
        focus_path: Option<&str>,
        token_budget: usize,
    ) -> Result<RepoArchitecture, serde_json::Error> {
        self.get_repo_architecture_page(ArchitecturePageRequest {
            focus_path,
            token_budget,
            module_offset: 0,
            module_limit: 0,
            ranked_file_offset: 0,
            ranked_file_limit: 25,
            file_filter: ArchitectureFileFilter::default(),
        })
    }

    pub fn get_repo_architecture_page(
        &self,
        request: ArchitecturePageRequest<'_>,
    ) -> Result<RepoArchitecture, serde_json::Error> {
        let ArchitecturePageRequest {
            focus_path,
            token_budget,
            module_offset,
            module_limit,
            ranked_file_offset,
            ranked_file_limit,
            file_filter,
        } = request;
        let module_limit = module_limit.min(50);
        let ranked_file_limit = ranked_file_limit.min(100);
        let normalized_focus = match focus_path.map(|focus| self.normalize_focus_path(focus)) {
            Some(Ok(focus)) => Some(focus),
            Some(Err(message)) => {
                let scope = focus_path.unwrap_or_default().to_owned();
                return Ok(RepoArchitecture {
                    root: self.root.to_string_lossy().replace('\\', "/"),
                    file_count: 0,
                    language_counts: BTreeMap::new(),
                    file_role_counts: BTreeMap::new(),
                    modules: Vec::new(),
                    total_modules: 0,
                    module_offset,
                    module_limit,
                    next_module_offset: None,
                    ranked_files: Vec::new(),
                    ranked_file_details: Vec::new(),
                    total_ranked_files: 0,
                    ranked_file_offset,
                    ranked_file_limit,
                    next_ranked_file_offset: None,
                    scope,
                    scope_resolution_status: "scope_outside_root".to_owned(),
                    scope_error: Some(message),
                    evidence: self.evidence("indexed_source_files".to_owned()),
                    requested_token_budget: token_budget,
                    token_budget: token_budget.min(MAX_ARCHITECTURE_BUDGET),
                    returned_tokens: 0,
                    budget_status: "scope_error".to_owned(),
                    truncated: false,
                });
            }
            None => None,
        };
        let cache = self.architecture_cache();
        let scoped_paths = |path: &String| {
            normalized_focus
                .as_ref()
                .is_none_or(|focus| self.path_in_scope(path, focus))
        };
        let mut language_counts = BTreeMap::new();
        let scoped_files: Vec<&SourceFile> = self
            .files
            .iter()
            .filter(|(path, _)| scoped_paths(path))
            .map(|(_, file)| file)
            .collect();
        for file in &scoped_files {
            if let Some(language) = file.language {
                *language_counts.entry(format!("{language:?}")).or_insert(0) += 1;
            }
        }
        let mut file_role_counts = BTreeMap::new();
        for file in &scoped_files {
            *file_role_counts
                .entry(query_symbols::file_kind(&file.path, &file.source).to_owned())
                .or_insert(0) += 1;
        }
        let ranked_files_all: Vec<(String, f64)> = self
            .ranked_files()
            .iter()
            .filter(|(path, _)| {
                normalized_focus
                    .as_ref()
                    .is_none_or(|focus| self.path_in_scope(path, focus))
            })
            .filter(|(path, _)| {
                self.files.get(path).is_some_and(|file| {
                    match query_symbols::file_kind(path, &file.source) {
                        "test" => file_filter.include_tests,
                        "generated" => file_filter.include_generated,
                        "vendored" => file_filter.include_vendored,
                        _ => true,
                    }
                })
            })
            .cloned()
            .collect();
        let total_ranked_files = ranked_files_all.len();
        let ranked_files: Vec<(String, f64)> = ranked_files_all
            .iter()
            .skip(ranked_file_offset)
            .take(ranked_file_limit)
            .cloned()
            .collect();
        let mut modules: Vec<ModuleSummary> = cache
            .modules
            .iter()
            .filter(|module| {
                normalized_focus
                    .as_ref()
                    .is_none_or(|focus| module_in_scope(&module.path, focus))
            })
            .cloned()
            .map(|mut module| {
                if let Some(focus) = normalized_focus.as_deref() {
                    module
                        .dependencies
                        .retain(|dependency| module_in_scope(dependency, focus));
                }
                module
            })
            .collect();
        modules.sort_by(|left, right| {
            right
                .file_count
                .cmp(&left.file_count)
                .then_with(|| left.path.cmp(&right.path))
        });
        let total_modules = modules.len();
        let modules: Vec<ModuleSummary> = modules
            .into_iter()
            .skip(module_offset)
            .take(module_limit)
            .collect();
        let scope = normalized_focus.clone().unwrap_or_else(|| ".".to_owned());
        let mut architecture = RepoArchitecture {
            root: self.root.to_string_lossy().replace('\\', "/"),
            file_count: scoped_files.len(),
            language_counts,
            file_role_counts,
            modules: Vec::new(),
            total_modules,
            module_offset,
            module_limit,
            next_module_offset: (module_offset + modules.len() < total_modules)
                .then_some(module_offset + modules.len()),
            ranked_files: Vec::new(),
            ranked_file_details: Vec::new(),
            total_ranked_files,
            ranked_file_offset,
            ranked_file_limit,
            next_ranked_file_offset: (ranked_file_offset + ranked_files.len() < total_ranked_files)
                .then_some(ranked_file_offset + ranked_files.len()),
            scope: scope.clone(),
            scope_resolution_status: if normalized_focus.is_some() {
                "matched".to_owned()
            } else {
                "all_indexed_files".to_owned()
            },
            scope_error: None,
            evidence: self.evidence(scope),
            requested_token_budget: token_budget,
            token_budget: token_budget.min(MAX_ARCHITECTURE_BUDGET),
            returned_tokens: 0,
            budget_status: "within_budget".to_owned(),
            truncated: false,
        };
        let budget = architecture.token_budget;
        if budget == 0 {
            architecture.returned_tokens = architecture_token_count(&architecture)?;
            architecture.truncated =
                module_offset < total_modules || ranked_file_offset < total_ranked_files;
            architecture.budget_status = "metadata_exceeds_budget".to_owned();
            architecture.next_module_offset =
                (module_offset < total_modules).then_some(module_offset);
            architecture.next_ranked_file_offset =
                (ranked_file_offset < total_ranked_files).then_some(ranked_file_offset);
            return Ok(architecture);
        }
        architecture.returned_tokens = architecture_token_count(&architecture)?;
        if architecture.returned_tokens > budget {
            architecture.truncated =
                module_offset < total_modules || ranked_file_offset < total_ranked_files;
            architecture.budget_status = "metadata_exceeds_budget".to_owned();
            architecture.next_module_offset =
                (module_offset < total_modules).then_some(module_offset);
            architecture.next_ranked_file_offset =
                (ranked_file_offset < total_ranked_files).then_some(ranked_file_offset);
            architecture.returned_tokens = architecture_token_count(&architecture)?;
            return Ok(architecture);
        }
        if token_budget > MAX_ARCHITECTURE_BUDGET {
            architecture.budget_status = "budget_capped_at_maximum".to_owned();
        }
        for (path, rank) in ranked_files {
            let file_role = self
                .files
                .get(&path)
                .map(|file| query_symbols::file_kind(&path, &file.source))
                .unwrap_or("unknown")
                .to_owned();
            architecture.ranked_files.push((path.clone(), rank));
            architecture.ranked_file_details.push(RankedFileDetail {
                path,
                score: rank,
                file_role,
                score_components: BTreeMap::from([("pagerank_centrality".to_owned(), rank)]),
            });
            let tokens = architecture_token_count(&architecture)?;
            if tokens > budget {
                architecture.ranked_files.pop();
                architecture.ranked_file_details.pop();
                architecture.truncated = true;
                break;
            }
            architecture.returned_tokens = tokens;
        }
        for module in modules {
            architecture.modules.push(module);
            let tokens = architecture_token_count(&architecture)?;
            if tokens > budget {
                architecture.modules.pop();
                architecture.truncated = true;
                break;
            }
            architecture.returned_tokens = tokens;
        }
        loop {
            architecture.returned_tokens = architecture_token_count(&architecture)?;
            if architecture.returned_tokens <= budget {
                break;
            }
            if architecture.modules.pop().is_none() {
                if architecture.ranked_files.pop().is_some() {
                    architecture.ranked_file_details.pop();
                } else {
                    architecture.budget_status = "metadata_exceeds_budget".to_owned();
                    break;
                }
            }
            architecture.truncated = true;
        }
        let included_modules = architecture.modules.len();
        let included_ranked_files = architecture.ranked_files.len();
        architecture.next_module_offset = (module_offset + included_modules < total_modules)
            .then_some(module_offset + included_modules);
        architecture.next_ranked_file_offset = (ranked_file_offset + included_ranked_files
            < total_ranked_files)
            .then_some(ranked_file_offset + included_ranked_files);
        architecture.truncated |= architecture.next_module_offset.is_some()
            || architecture.next_ranked_file_offset.is_some();
        loop {
            let actual_tokens = architecture_token_count(&architecture)?;
            architecture.returned_tokens = actual_tokens;
            if actual_tokens <= budget {
                break;
            }
            if architecture.modules.pop().is_none() {
                if architecture.ranked_files.pop().is_some() {
                    architecture.ranked_file_details.pop();
                } else {
                    architecture.budget_status = "metadata_exceeds_budget".to_owned();
                    architecture.next_module_offset =
                        (module_offset < total_modules).then_some(module_offset);
                    architecture.next_ranked_file_offset =
                        (ranked_file_offset < total_ranked_files).then_some(ranked_file_offset);
                    architecture.returned_tokens = architecture_token_count(&architecture)?;
                    break;
                }
            }
            architecture.truncated = true;
            architecture.next_module_offset = (module_offset + architecture.modules.len()
                < total_modules)
                .then_some(module_offset + architecture.modules.len());
            architecture.next_ranked_file_offset =
                (ranked_file_offset + architecture.ranked_files.len() < total_ranked_files)
                    .then_some(ranked_file_offset + architecture.ranked_files.len());
        }
        Ok(architecture)
    }

    pub fn find_request_entrypoints(
        &self,
        http_method: Option<&str>,
        route_path: &str,
        page_offset: usize,
        page_limit: usize,
    ) -> RequestEntrypointReport {
        let started = std::time::Instant::now();
        let graph = self.source_relationships();
        let method = http_method.map(str::to_ascii_uppercase);
        let matching: Vec<&RouteRegistration> = graph
            .route_registrations
            .iter()
            .filter(|registration| route_template_matches(&registration.route_path, route_path))
            .filter(|registration| {
                method
                    .as_deref()
                    .is_none_or(|method| registration.method.as_deref() == Some(method))
            })
            .collect();
        let total_matches = matching.len();
        let page_limit = page_limit.clamp(1, MAX_HOTSPOT_PAGE_SIZE);
        let matches: Vec<RequestEntrypoint> = matching
            .iter()
            .skip(page_offset)
            .take(page_limit)
            .map(|registration| RequestEntrypoint {
                method: registration.method.clone(),
                route_path: registration.route_path.clone(),
                handler: registration
                    .handler
                    .as_ref()
                    .and_then(|handler| graph.functions.get(handler))
                    .cloned(),
                handler_expression: registration.handler_expression.clone(),
                registration_function: graph
                    .functions
                    .get(&registration.registration_function)
                    .cloned(),
                evidence_path: registration.path.clone(),
                evidence_line: registration.line,
                evidence_source: registration.source.clone(),
                confidence: registration.confidence.clone(),
            })
            .collect();
        let next_offset =
            (page_offset + matches.len() < total_matches).then_some(page_offset + matches.len());
        let status = if total_matches == 0 {
            if graph.build_status == "complete" {
                "not_found"
            } else {
                "not_found_in_partial_graph"
            }
        } else if total_matches > 1 {
            "ambiguous"
        } else if matching[0]
            .handler
            .as_ref()
            .is_none_or(|handler| !graph.functions.contains_key(handler))
        {
            "unresolved_handler"
        } else {
            "found"
        };
        let last_resolved_edge = matching
            .iter()
            .find_map(|registration| {
                let handler = registration.handler.as_ref()?;
                graph.relationships.iter().find(|edge| {
                    edge.kind == "route_registration"
                        && edge.from == registration.registration_function
                        && edge.to == *handler
                })
            })
            .cloned();
        let diagnostics =
            self.source_graph_diagnostics(started.elapsed().as_millis(), last_resolved_edge);
        RequestEntrypointReport {
            http_method: method,
            route_path: route_path.to_owned(),
            status: status.to_owned(),
            matches,
            total_matches,
            page_offset,
            page_limit,
            next_offset,
            truncated: next_offset.is_some(),
            evidence: self.evidence(format!(
                "http_route:{}{}",
                http_method
                    .map(|method| format!("{} ", method.to_ascii_uppercase()))
                    .unwrap_or_default(),
                route_path
            )),
            diagnostics,
        }
    }

    pub fn evidence(&self, scope: String) -> QueryEvidence {
        QueryEvidence {
            indexed_at_unix_ms: self.indexed_at_unix_ms,
            revision: self.revision.clone(),
            revision_status: self.revision_status.clone(),
            scope,
        }
    }

    pub fn raw_source_token_count(&self, paths: &[String]) -> Result<usize, String> {
        paths.iter().try_fold(0usize, |total, path| {
            let resolved = self
                .resolve_file_path(path)
                .ok_or_else(|| format!("Could not resolve inspected source path: {path}"))?;
            let source = self
                .files
                .get(&resolved)
                .ok_or_else(|| format!("Inspected source file is no longer indexed: {path}"))?;
            let tokens = ContextPacker::exact_tokens(&source.source)?;
            total
                .checked_add(tokens)
                .ok_or_else(|| "Source token count overflowed usize".to_owned())
        })
    }

    fn architecture_cache(&self) -> &ArchitectureCache {
        self.architecture_cache.get_or_init(|| {
            let mut modules: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let mut file_modules = BTreeMap::new();
            for path in self.files.keys() {
                let relative = Path::new(path)
                    .strip_prefix(&self.root)
                    .unwrap_or(Path::new(path));
                let module = relative
                    .parent()
                    .map(normalize_path)
                    .unwrap_or_else(|| ".".to_owned());
                modules
                    .entry(module.clone())
                    .or_default()
                    .push(path.clone());
                file_modules.insert(path.clone(), module);
            }
            let mut dependencies: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for edge in self.graph.graph().edge_references() {
                let source = &self.graph.graph()[edge.source()];
                let target = &self.graph.graph()[edge.target()];
                if let (Some(source_module), Some(target_module)) =
                    (file_modules.get(source), file_modules.get(target))
                {
                    if source_module != target_module {
                        dependencies
                            .entry(source_module.clone())
                            .or_default()
                            .insert(target_module.clone());
                    }
                }
            }
            let mut modules: Vec<ModuleSummary> = modules
                .into_iter()
                .map(|(path, mut files)| {
                    files.sort();
                    ModuleSummary {
                        dependencies: dependencies
                            .remove(&path)
                            .unwrap_or_default()
                            .into_iter()
                            .take(8)
                            .collect(),
                        path,
                        file_count: files.len(),
                        representative_files: files.into_iter().take(3).collect(),
                    }
                })
                .collect();
            modules.sort_by(|left, right| {
                right
                    .file_count
                    .cmp(&left.file_count)
                    .then_with(|| left.path.cmp(&right.path))
            });
            ArchitectureCache { modules }
        })
    }

    fn ranked_files(&self) -> &[(String, f64)] {
        self.rank_cache.get_or_init(|| {
            if self.graph.edge_count() == 0 {
                Vec::new()
            } else {
                pagerank(&self.graph, 15)
            }
        })
    }

    fn normalize_focus_path(&self, focus: &str) -> Result<String, String> {
        let root = self
            .root
            .canonicalize()
            .unwrap_or_else(|_| self.root.clone());
        let path = Path::new(focus);
        let candidate = if path.is_absolute() {
            path.to_owned()
        } else {
            root.join(path)
        };
        let relative = candidate.strip_prefix(&root).map_err(|_| {
            format!(
                "scope_outside_root: `{focus}` is outside the indexed repository root `{}`. Use a relative path inside the repository, such as `src`.",
                root.display()
            )
        })?;
        if relative
            .components()
            .any(|component| component == std::path::Component::ParentDir)
        {
            return Err(format!(
                "scope_outside_root: `{focus}` escapes the indexed repository root `{}`. Use a relative path inside the repository, such as `src`.",
                root.display()
            ));
        }
        if let Ok(canonical_candidate) = candidate.canonicalize()
            && !canonical_candidate.starts_with(&root)
        {
            return Err(format!(
                "scope_outside_root: `{focus}` resolves outside the indexed repository root `{}`. Use a relative path inside the repository, such as `src`.",
                root.display()
            ));
        }
        Ok(normalize_path(relative))
    }

    fn path_in_scope(&self, path: &str, focus: &str) -> bool {
        let relative = Path::new(path)
            .strip_prefix(&self.root)
            .map(normalize_path)
            .unwrap_or_else(|_| normalize_path(Path::new(path)));
        module_in_scope(&relative, focus)
    }

    pub fn inspect_compressed_files(
        &self,
        paths: &[String],
        include_bodies_for: &[String],
    ) -> FileInspection {
        self.inspect_compressed_files_page(paths, include_bodies_for, 0, MAX_INSPECTED_FILES, 8000)
    }

    pub fn inspect_compressed_files_page(
        &self,
        paths: &[String],
        include_bodies_for: &[String],
        file_offset: usize,
        file_limit: usize,
        token_budget: usize,
    ) -> FileInspection {
        self.inspect_compressed_files_page_with_body_range(
            paths,
            include_bodies_for,
            file_offset,
            file_limit,
            token_budget,
            BodyRange {
                char_offset: 0,
                char_limit: MAX_BODY_CHARS,
            },
        )
    }

    pub fn inspect_compressed_files_page_with_body_range(
        &self,
        paths: &[String],
        include_bodies_for: &[String],
        file_offset: usize,
        file_limit: usize,
        token_budget: usize,
        body_range: BodyRange,
    ) -> FileInspection {
        let body_char_offset = body_range.char_offset;
        let body_char_limit = body_range.char_limit;
        let mut resolved = Vec::new();
        let mut missing_paths = Vec::new();
        for path in paths {
            if let Some(resolved_path) = self.resolve_file_path(path) {
                resolved.push(resolved_path);
            } else {
                missing_paths.push(path.clone());
            }
        }
        let missing_path_count = missing_paths.len();
        let suggested_paths = missing_paths
            .iter()
            .take(20)
            .map(|path| (path.clone(), self.suggest_file_paths(path)))
            .filter(|(_, suggestions)| !suggestions.is_empty())
            .collect();
        let total_files = resolved.len();
        let file_limit = file_limit.min(MAX_INSPECTED_FILES);
        let page: Vec<String> = resolved
            .iter()
            .skip(file_offset)
            .take(file_limit)
            .cloned()
            .collect();
        missing_paths.truncate(20);
        let body_requests: Vec<String> = include_bodies_for
            .iter()
            .take(MAX_BODY_REQUESTS)
            .cloned()
            .collect();
        let omitted_body_request_count =
            include_bodies_for.len().saturating_sub(body_requests.len());
        self.ensure_skeletons_for(&page);
        let skeleton_cache: BTreeMap<String, Skeleton> = {
            let cache = self
                .skeletons
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            page.iter()
                .filter_map(|path| {
                    cache
                        .get(path)
                        .cloned()
                        .map(|skeleton| (path.clone(), skeleton))
                })
                .collect()
        };
        let mut output = Vec::new();
        let mut remaining_body_chars = MAX_TOTAL_BODY_CHARS;
        for path in &page {
            let skeleton = skeleton_cache.get(path);
            let declarations = skeleton
                .map(|skeleton| {
                    if body_requests.is_empty() {
                        skeleton.declarations.clone()
                    } else {
                        skeleton
                            .declarations
                            .iter()
                            .filter(|declaration| {
                                body_requests
                                    .iter()
                                    .any(|symbol| declaration_matches(declaration, symbol))
                            })
                            .cloned()
                            .collect()
                    }
                })
                .unwrap_or_default();
            let parse_error = if skeleton.is_none() {
                self.parse_error_for_file(path)
            } else {
                None
            };
            let requested_bodies = self.requested_bodies_for_file(
                path,
                &body_requests,
                body_char_offset,
                body_char_limit.min(MAX_BODY_CHARS),
                &mut remaining_body_chars,
            );
            output.push(CompressedFile {
                path: path.clone(),
                imports: self
                    .files
                    .get(path)
                    .map(|file| imports(file.language, &file.source))
                    .unwrap_or_default(),
                exports: skeleton
                    .map(|skeleton| skeleton.exports.clone())
                    .unwrap_or_default(),
                declarations,
                parse_status: if skeleton.is_some() {
                    "parsed"
                } else {
                    "failed"
                }
                .to_owned(),
                parse_error,
                requested_bodies,
            });
        }
        let token_budget = token_budget.min(MAX_ARCHITECTURE_BUDGET);
        let mut inspection = FileInspection {
            files: Vec::new(),
            missing_paths,
            missing_path_count,
            suggested_paths,
            omitted_paths: Vec::new(),
            omitted_path_count: total_files.saturating_sub(file_offset + output.len()),
            omitted_body_request_count,
            total_files,
            file_offset,
            file_limit,
            next_offset: None,
            token_budget,
            returned_tokens: 0,
            response_byte_budget: MAX_INSPECTION_RESPONSE_BYTES,
            returned_bytes: 0,
            token_count_status: "exact_cl100k_base".to_owned(),
            budget_status: "within_budget".to_owned(),
            preflight_warning: (paths.len().saturating_sub(file_offset) > file_limit
                || include_bodies_for.len() > MAX_BODY_REQUESTS
                || (page.len().saturating_mul(600)
                    + page
                        .len()
                        .saturating_mul(body_requests.len())
                        .saturating_mul(body_char_limit.min(MAX_BODY_CHARS)))
                    > token_budget.saturating_mul(4))
                .then(|| {
                    "The requested files and body ranges are likely to exceed the token or 16 KB response budget. Narrow paths or body requests, lower body_char_limit, or page with file_offset/body_char_offset.".to_owned()
                }),
            truncated: false,
            evidence: self.evidence("requested_files".to_owned()),
        };
        for file in output {
            inspection.files.push(file);
            (inspection.returned_tokens, inspection.returned_bytes) =
                match refresh_inspection_metrics(&mut inspection) {
                    Ok(metrics) => metrics,
                    Err(error) => {
                        inspection.files.clear();
                        inspection.token_count_status = "unavailable".to_owned();
                        inspection.budget_status = format!("token_count_failed: {error}");
                        inspection.truncated = true;
                        inspection.next_offset = (file_offset < total_files).then_some(file_offset);
                        return inspection;
                    }
                };
            if inspection.returned_tokens > token_budget
                || inspection.returned_bytes > inspection.response_byte_budget
            {
                inspection.files.pop();
                break;
            }
        }
        let included = inspection.files.len();
        inspection.next_offset =
            (file_offset + included < total_files).then_some(file_offset + included);
        inspection.omitted_path_count = total_files.saturating_sub(file_offset + included);
        inspection.omitted_paths = resolved
            .iter()
            .skip(file_offset + included)
            .take(20)
            .cloned()
            .collect();
        inspection.truncated = inspection.next_offset.is_some()
            || inspection.omitted_body_request_count > 0
            || inspection
                .files
                .iter()
                .any(|file| file.requested_bodies.iter().any(|body| body.truncated));
        loop {
            (inspection.returned_tokens, inspection.returned_bytes) =
                match refresh_inspection_metrics(&mut inspection) {
                    Ok(metrics) => metrics,
                    Err(error) => {
                        inspection.files.clear();
                        inspection.token_count_status = "unavailable".to_owned();
                        inspection.budget_status = format!("token_count_failed: {error}");
                        inspection.truncated = true;
                        inspection.next_offset = (file_offset < total_files).then_some(file_offset);
                        return inspection;
                    }
                };
            if inspection.returned_tokens <= token_budget
                && inspection.returned_bytes <= inspection.response_byte_budget
            {
                break;
            }
            if inspection.files.pop().is_none() {
                inspection.budget_status =
                    if inspection.returned_bytes > inspection.response_byte_budget {
                        "metadata_exceeds_response_byte_budget"
                    } else {
                        "metadata_exceeds_token_budget"
                    }
                    .to_owned();
                inspection.next_offset = (file_offset < total_files).then_some(file_offset);
                break;
            }
            let included = inspection.files.len();
            inspection.next_offset =
                (file_offset + included < total_files).then_some(file_offset + included);
            inspection.omitted_path_count = total_files.saturating_sub(file_offset + included);
            inspection.omitted_paths = resolved
                .iter()
                .skip(file_offset + included)
                .take(20)
                .cloned()
                .collect();
            inspection.truncated = true;
        }
        if inspection.returned_tokens > token_budget
            || inspection.returned_bytes > inspection.response_byte_budget
        {
            inspection.budget_status = "metadata_truncated_to_budget".to_owned();
            inspection.preflight_warning = Some(
                "Some path and suggestion details were omitted to honor the serialized response budget; use the reported counts and narrow the requested paths for details.".to_owned(),
            );
            inspection.truncated = true;
            loop {
                match refresh_inspection_metrics(&mut inspection) {
                    Ok((tokens, bytes)) => {
                        inspection.returned_tokens = tokens;
                        inspection.returned_bytes = bytes;
                    }
                    Err(error) => {
                        inspection.token_count_status = "unavailable".to_owned();
                        inspection.budget_status = format!("token_count_failed: {error}");
                        break;
                    }
                }
                if inspection.returned_tokens <= token_budget
                    && inspection.returned_bytes <= inspection.response_byte_budget
                {
                    break;
                }
                let removed_detail = inspection.suggested_paths.pop_last().is_some()
                    || inspection.missing_paths.pop().is_some()
                    || inspection.omitted_paths.pop().is_some();
                if !removed_detail {
                    inspection.budget_status =
                        if inspection.returned_bytes > inspection.response_byte_budget {
                            "metadata_exceeds_response_byte_budget"
                        } else {
                            "metadata_exceeds_token_budget"
                        }
                        .to_owned();
                    break;
                }
            }
        }
        match refresh_inspection_metrics(&mut inspection) {
            Ok((tokens, bytes)) => {
                inspection.returned_tokens = tokens;
                inspection.returned_bytes = bytes;
                if tokens > token_budget || bytes > inspection.response_byte_budget {
                    inspection.budget_status = if bytes > inspection.response_byte_budget {
                        "metadata_exceeds_response_byte_budget"
                    } else {
                        "metadata_exceeds_token_budget"
                    }
                    .to_owned();
                    inspection.truncated = true;
                    if let Ok((stable_tokens, stable_bytes)) =
                        refresh_inspection_metrics(&mut inspection)
                    {
                        inspection.returned_tokens = stable_tokens;
                        inspection.returned_bytes = stable_bytes;
                    }
                }
            }
            Err(error) => {
                inspection.token_count_status = "unavailable".to_owned();
                inspection.budget_status = format!("token_count_failed: {error}");
                inspection.truncated = true;
            }
        }
        inspection
    }

    fn requested_bodies_for_file(
        &self,
        path: &str,
        requested: &[String],
        body_char_offset: usize,
        body_char_limit: usize,
        remaining_chars: &mut usize,
    ) -> Vec<RequestedBody> {
        if requested.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let Some(file) = self.files.get(path) else {
            results.extend(requested.iter().cloned().map(|request| RequestedBody {
                requested: request,
                status: "file_unavailable".to_owned(),
                declaration: None,
                body: None,
                body_char_offset,
                total_body_chars: None,
                next_body_char_offset: None,
                available_declarations: Vec::new(),
                available_declarations_count: 0,
                available_declarations_truncated: false,
                truncated: false,
                reason: Some("file is not present in the index".to_owned()),
            }));
            return results;
        };
        let Some(language) = file.language else {
            results.extend(requested.iter().cloned().map(|request| RequestedBody {
                requested: request,
                status: "unsupported_language".to_owned(),
                declaration: None,
                body: None,
                body_char_offset,
                total_body_chars: None,
                next_body_char_offset: None,
                available_declarations: Vec::new(),
                available_declarations_count: 0,
                available_declarations_truncated: false,
                truncated: false,
                reason: Some("no Tree-sitter grammar is registered for this file".to_owned()),
            }));
            return results;
        };
        let extracted = Skeletonizer::new(language)
            .and_then(|mut skeletonizer| skeletonizer.requested_bodies(&file.source, requested));
        let extracted = match extracted {
            Ok(extracted) => extracted,
            Err(error) => {
                results.extend(requested.iter().cloned().map(|request| RequestedBody {
                    requested: request,
                    status: "parse_failed".to_owned(),
                    declaration: None,
                    body: None,
                    body_char_offset,
                    total_body_chars: None,
                    next_body_char_offset: None,
                    available_declarations: Vec::new(),
                    available_declarations_count: 0,
                    available_declarations_truncated: false,
                    truncated: false,
                    reason: Some(error.to_string()),
                }));
                return results;
            }
        };

        for request in requested {
            let matches: Vec<_> = extracted
                .iter()
                .filter(|(candidate, _, _)| candidate == request)
                .collect();
            let skeletons = self
                .skeletons
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (available_declarations, available_declarations_count) = if matches.is_empty() {
                declaration_suggestions(skeletons.get(path), request)
            } else {
                (Vec::new(), 0)
            };
            let available_declarations_truncated =
                available_declarations_count > available_declarations.len();
            let result = match matches.as_slice() {
                [] => RequestedBody {
                    requested: request.clone(),
                    status: "not_found".to_owned(),
                    declaration: None,
                    body: None,
                    body_char_offset,
                    total_body_chars: None,
                    next_body_char_offset: None,
                    available_declarations,
                    available_declarations_count,
                    available_declarations_truncated,
                    truncated: false,
                    reason: Some("no matching declaration was found in this file".to_owned()),
                },
                [(_, declaration, None)] => RequestedBody {
                    requested: request.clone(),
                    status: "declaration_without_body".to_owned(),
                    declaration: Some(declaration.clone()),
                    body: None,
                    body_char_offset,
                    total_body_chars: None,
                    next_body_char_offset: None,
                    available_declarations: Vec::new(),
                    available_declarations_count: 0,
                    available_declarations_truncated: false,
                    truncated: false,
                    reason: Some("the matching declaration has no body node".to_owned()),
                },
                [(_, declaration, Some(body))] => {
                    let allowed_chars = MAX_BODY_CHARS.min(*remaining_chars);
                    let total_body_chars = body.chars().count();
                    let included: String = body
                        .chars()
                        .skip(body_char_offset)
                        .take(allowed_chars.min(body_char_limit))
                        .collect();
                    let included_chars = included.chars().count();
                    let next_body_char_offset = (body_char_offset + included_chars
                        < total_body_chars)
                        .then_some(body_char_offset + included_chars);
                    let truncated = next_body_char_offset.is_some();
                    *remaining_chars = remaining_chars.saturating_sub(included.chars().count());
                    RequestedBody {
                        requested: request.clone(),
                        status: if body_char_offset >= total_body_chars {
                            "out_of_range".to_owned()
                        } else if allowed_chars == 0 || body_char_limit == 0 {
                            "not_included".to_owned()
                        } else if truncated {
                            "truncated".to_owned()
                        } else {
                            "included".to_owned()
                        },
                        declaration: Some(declaration.clone()),
                        body: (included_chars > 0).then_some(included),
                        body_char_offset,
                        total_body_chars: Some(total_body_chars),
                        next_body_char_offset,
                        available_declarations: Vec::new(),
                        available_declarations_count: 0,
                        available_declarations_truncated: false,
                        truncated,
                        reason: if body_char_offset >= total_body_chars {
                            Some(format!(
                                "body_char_offset {body_char_offset} exceeds the body length of {total_body_chars} characters"
                            ))
                        } else if allowed_chars == 0 || body_char_limit == 0 {
                            Some(format!(
                                "inspection is limited to {MAX_TOTAL_BODY_CHARS} body characters per call"
                            ))
                        } else {
                            truncated.then(|| {
                                "retrieve the next body page using next_body_char_offset".to_owned()
                            })
                        },
                    }
                }
                _ => RequestedBody {
                    requested: request.clone(),
                    status: "ambiguous".to_owned(),
                    declaration: None,
                    body: None,
                    body_char_offset,
                    total_body_chars: None,
                    next_body_char_offset: None,
                    available_declarations: Vec::new(),
                    available_declarations_count: 0,
                    available_declarations_truncated: false,
                    truncated: false,
                    reason: Some(
                        "multiple matching declarations were found in this file; qualify the symbol more precisely"
                            .to_owned(),
                    ),
                },
            };
            results.push(result);
        }
        results
    }

    fn parse_error_for_file(&self, path: &str) -> Option<String> {
        let file = self.files.get(path)?;
        let language = file.language?;
        let mut skeletonizer = match Skeletonizer::new(language) {
            Ok(skeletonizer) => skeletonizer,
            Err(error) => return Some(error.to_string()),
        };
        match skeletonizer.skeleton(&file.source) {
            Ok(_) => None,
            Err(error) => Some(error.to_string()),
        }
    }

    pub fn get_recent_hotspots(&self) -> HotspotReport {
        self.build_hotspot_report(
            &[],
            &[],
            &BTreeSet::new(),
            false,
            false,
            (0, MAX_HOTSPOT_PAGE_SIZE),
        )
    }

    pub fn get_recent_hotspots_scoped(
        &self,
        paths: &[String],
        symbols: &[String],
        include_generated: bool,
        include_vendored: bool,
    ) -> HotspotReport {
        self.get_recent_hotspots_scoped_page(
            paths,
            symbols,
            include_generated,
            include_vendored,
            0,
            MAX_HOTSPOT_PAGE_SIZE,
        )
    }

    pub fn get_recent_hotspots_scoped_page(
        &self,
        paths: &[String],
        symbols: &[String],
        include_generated: bool,
        include_vendored: bool,
        page_offset: usize,
        page_limit: usize,
    ) -> HotspotReport {
        let mut scoped_files = BTreeSet::new();
        for path in paths {
            let candidate = Path::new(path);
            let absolute = if candidate.is_absolute() {
                normalize_path(candidate)
            } else {
                normalize_path(&self.root.join(candidate))
            };
            let scope_path = absolute.trim_end_matches('/');
            for indexed_path in self.files.keys() {
                if indexed_path == scope_path
                    || indexed_path
                        .strip_prefix(scope_path)
                        .is_some_and(|suffix| suffix.starts_with('/'))
                {
                    scoped_files.insert(indexed_path.clone());
                }
            }
        }
        if !symbols.is_empty() {
            let resolved_symbols: Vec<(String, Vec<SymbolDeclaration>)> = symbols
                .iter()
                .map(|symbol| (symbol.clone(), self.resolve_symbol_declarations(symbol)))
                .collect();
            let source_graph = self.source_relationships();
            for (symbol, declarations) in resolved_symbols {
                let symbol_name = symbol.rsplit("::").next().unwrap_or(&symbol);
                let targets: BTreeSet<String> = declarations
                    .iter()
                    .flat_map(|declaration| {
                        source_graph
                            .functions
                            .values()
                            .filter(|function| {
                                function.path == declaration.path
                                    && declaration_matches(&function.signature, symbol_name)
                            })
                            .map(|function| function.id.clone())
                    })
                    .collect();
                for declaration in declarations {
                    scoped_files.insert(declaration.path);
                }
                for edge in &source_graph.relationships {
                    if targets.contains(&edge.from) || targets.contains(&edge.to) {
                        if let Some(function) = source_graph.functions.get(&edge.from) {
                            scoped_files.insert(function.path.clone());
                        }
                        if let Some(function) = source_graph.functions.get(&edge.to) {
                            scoped_files.insert(function.path.clone());
                        }
                    }
                }
            }
        }
        self.build_hotspot_report(
            paths,
            symbols,
            &scoped_files,
            include_generated,
            include_vendored,
            (page_offset, page_limit),
        )
    }

    fn build_hotspot_report(
        &self,
        paths: &[String],
        symbols: &[String],
        scoped_files: &BTreeSet<String>,
        include_generated: bool,
        include_vendored: bool,
        page: (usize, usize),
    ) -> HotspotReport {
        let (page_offset, page_limit) = page;
        let has_scope = !paths.is_empty() || !symbols.is_empty();
        let scope_file_count = if has_scope {
            scoped_files.len()
        } else {
            self.files.len()
        };
        let scope_resolution_status = if !has_scope {
            "all_indexed_files"
        } else if scoped_files.is_empty() {
            "no_matching_files"
        } else {
            "matched"
        }
        .to_owned();
        let scope = if has_scope {
            format!(
                "union of path scopes [{}] and symbol scopes [{}]; symbol scopes include declarations and one-hop source relationships",
                paths
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                symbols
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            "all indexed source files".to_owned()
        };
        let rank = self
            .ranked_files()
            .iter()
            .cloned()
            .collect::<BTreeMap<_, _>>();
        let history = self.git_churn();
        let mut excluded_generated_count = 0;
        let mut excluded_vendored_count = 0;
        let mut hotspots: Vec<Hotspot> = history
            .changes
            .into_iter()
            .filter(|(path, recent_churn)| {
                *recent_churn > 0
                    && self.files.contains_key(path)
                    && (!has_scope || scoped_files.contains(path))
            })
            .filter_map(|(path, recent_churn)| {
                let file = self.files.get(&path)?;
                match query_symbols::file_kind(&path, &file.source) {
                    "generated" if !include_generated => {
                        excluded_generated_count += 1;
                        return None;
                    }
                    "vendored" if !include_vendored => {
                        excluded_vendored_count += 1;
                        return None;
                    }
                    _ => {}
                }
                Some((path, recent_churn))
            })
            .map(|(path, recent_churn)| {
                let pagerank = rank.get(&path).copied().unwrap_or(0.0);
                let centrality_component = pagerank * 100.0;
                Hotspot {
                    path,
                    pagerank,
                    recent_churn,
                    centrality_component,
                    changed_commit_component: recent_churn,
                    score: centrality_component + recent_churn as f64,
                }
            })
            .collect();
        hotspots.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.path.cmp(&right.path))
        });
        let total_files = hotspots.len();
        let has_hotspots = total_files > 0;
        let page_limit = page_limit.clamp(1, MAX_HOTSPOT_PAGE_SIZE);
        let files: Vec<_> = hotspots
            .into_iter()
            .skip(page_offset)
            .take(page_limit)
            .collect();
        let next_offset =
            (page_offset + files.len() < total_files).then_some(page_offset + files.len());
        let status = if history.status != "available" {
            history.status.clone()
        } else if !has_hotspots {
            "no_qualifying_files".to_owned()
        } else {
            "files_found".to_owned()
        };
        let history_confidence = if history.status != "available" {
            "unavailable".to_owned()
        } else if history.analyzed_commits < 10 {
            "sparse".to_owned()
        } else {
            "sampled".to_owned()
        };
        let ranking_confidence = match history_confidence.as_str() {
            "unavailable" => "unavailable",
            "sparse" => "limited",
            _ => "sampled",
        }
        .to_owned();
        let ranking_note = match ranking_confidence.as_str() {
            "unavailable" => {
                "No usable commit history is available, so recency ranking is unavailable."
                    .to_owned()
            }
            "limited" => format!(
                "Only {} commits were analyzed (fewer than 10); treat changed-commit counts and combined ordering as a weak signal.",
                history.analyzed_commits
            ),
            _ => format!(
                "Based on {} analyzed commits; the combined ranking is a prioritization hint, not evidence of causation or future risk.",
                history.analyzed_commits
            ),
        };
        let index_confidence = match self.revision_status.as_str() {
            "clean" => "indexed_revision_matches_checkout".to_owned(),
            "dirty" => "dirty_checkout_may_differ_from_commit_history".to_owned(),
            _ => "index_revision_unavailable".to_owned(),
        };
        HotspotReport {
            status,
            window_commits: history.window_commits,
            analyzed_commits: history.analyzed_commits,
            window_base_revision: history.window_base_revision,
            head_revision: history.head_revision,
            index_revision_status: self.revision_status.clone(),
            scope,
            scope_file_count,
            scope_resolution_status,
            total_files,
            page_offset,
            page_limit,
            next_offset,
            truncated: next_offset.is_some(),
            included_generated: include_generated,
            included_vendored: include_vendored,
            excluded_generated_count,
            excluded_vendored_count,
            history_confidence,
            ranking_confidence,
            ranking_note,
            index_confidence,
            definition: "Up to 100 commits, ordered by commit time; analyzed_commits counts successful diffs. History is sparse below 10 analyzed commits. The base revision is the oldest included commit. Qualifying files are indexed source files changed at least once and matching the requested scope. Generated and vendored files are excluded unless explicitly enabled. Score = centrality_component (PageRank * 100) + changed_commit_component (changed-commit count). Dirty index status lowers confidence because current checkout contents may differ from analyzed commit history.".to_owned(),
            files,
            evidence: self.evidence("indexed_source_files".to_owned()),
        }
    }

    pub fn update_file(&mut self, path: &Path) -> bool {
        let resolved_path = if path.is_absolute() {
            path.to_owned()
        } else {
            self.root.join(path)
        };
        let normalized = normalize_path(&resolved_path);
        let existed = self.files.contains_key(&normalized);
        match fs::read_to_string(&resolved_path) {
            Ok(source) => {
                if let Some(language) = crate::walker::language_for_path(&resolved_path) {
                    let mut skeletonizer = match Skeletonizer::new(language) {
                        Ok(value) => value,
                        Err(_) => return false,
                    };
                    let skeleton = match skeletonizer.skeleton(&source) {
                        Ok(value) => value,
                        Err(_) => return false,
                    };
                    Arc::make_mut(&mut self.files).insert(
                        normalized.clone(),
                        SourceFile {
                            path: normalized.clone(),
                            language: Some(language),
                            source,
                        },
                    );
                    self.skeletons
                        .get_mut()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(normalized.clone(), skeleton);
                    self.graph.add_file(&normalized);
                    if existed {
                        self.rebuild_file_import_edges(&normalized);
                    } else {
                        self.rebuild_dependency_index();
                        self.rebuild_import_edges();
                    }
                    self.source_graph.take();
                    self.architecture_cache.take();
                    self.rank_cache.take();
                    self.refresh_freshness();
                    return true;
                }
            }
            Err(_) => {
                let resolved = self.resolve_file_path(&normalized).unwrap_or(normalized);
                Arc::make_mut(&mut self.files).remove(&resolved);
                self.skeletons
                    .get_mut()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&resolved);
                self.graph.remove_file(&resolved);
                self.rebuild_dependency_index();
                self.architecture_cache.take();
                self.rank_cache.take();
                self.source_graph.take();
                self.refresh_freshness();
            }
        }
        false
    }

    fn ensure_skeletons_for(&self, paths: &[String]) {
        let skeletons = self
            .skeletons
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let missing: Vec<(String, Language, String)> = paths
            .iter()
            .filter(|path| !skeletons.contains_key(*path))
            .filter_map(|path| {
                self.files.get(path).and_then(|file| {
                    file.language
                        .map(|language| (path.clone(), language, file.source.clone()))
                })
            })
            .collect();
        drop(skeletons);
        let parsed: Vec<(String, Skeleton)> = missing
            .par_iter()
            .filter_map(|(path, language, source)| {
                let mut parser = Skeletonizer::new(*language).ok()?;
                let skeleton = parser.skeleton(source).ok()?;
                Some((path.clone(), skeleton))
            })
            .collect();
        let mut skeletons = self
            .skeletons
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (path, skeleton) in parsed {
            skeletons.entry(path).or_insert(skeleton);
        }
    }

    fn rebuild_import_edges(&mut self) {
        self.graph.clear_imports();
        for (path, file) in self.files.iter() {
            for import in imports(file.language, &file.source) {
                for candidate in
                    self.dependency_index
                        .resolve(&self.root, path, file.language, &import)
                {
                    self.graph.add_import(path, &candidate);
                }
            }
        }
    }

    fn rebuild_file_import_edges(&mut self, path: &str) {
        self.graph.remove_imports_from(path);
        if let Some(file) = self.files.get(path) {
            for import in imports(file.language, &file.source) {
                for candidate in
                    self.dependency_index
                        .resolve(&self.root, path, file.language, &import)
                {
                    self.graph.add_import(path, &candidate);
                }
            }
        }
    }

    fn rebuild_dependency_index(&mut self) {
        self.dependency_index = Arc::new(DependencyIndex::new(&self.root, &self.files));
    }

    pub(crate) fn source_relationships(&self) -> Arc<SourceGraph> {
        self.source_graph
            .get_or_init(|| {
                let placeholder = SourceGraph {
                    build_status: "building".to_owned(),
                    ..SourceGraph::default()
                };
                let progress = Arc::new(SourceGraphProgress::default());
                progress.publish_graph(&placeholder, "building");
                let runtime = Arc::new(SourceGraphRuntime {
                    progress: Arc::clone(&progress),
                });
                let root = self.root.clone();
                let files = Arc::clone(&self.files);
                let dependency_index = Arc::clone(&self.dependency_index);
                let budget = self.source_graph_budget;
                let max_files = self.source_graph_max_files;
                let worker_progress = Arc::clone(&progress);
                let worker = thread::Builder::new()
                    .name("flashmap-source-graph".to_owned())
                    .spawn(move || {
                        let graph = SourceGraph::build_with_budget_and_progress(
                            &root,
                            &files,
                            &dependency_index,
                            budget,
                            max_files,
                            &worker_progress,
                        );
                        worker_progress.finish(&graph);
                    });
                if let Err(error) = worker {
                    progress.fail(format!("Could not start source-graph worker: {error}"));
                }
                runtime
            })
            .progress
            .graph_snapshot()
    }

    fn source_graph_progress(&self) -> SourceGraphProgressSnapshot {
        self.source_graph
            .get()
            .map(|runtime| runtime.progress.snapshot())
            .unwrap_or_default()
    }

    pub fn get_source_graph_status(&self) -> SourceGraphDiagnostics {
        self.source_graph_diagnostics(0, None)
    }

    #[cfg(test)]
    pub(crate) fn set_source_graph_for_test(&self, graph: SourceGraph) -> bool {
        let progress = Arc::new(SourceGraphProgress::default());
        progress.finish(&graph);
        self.source_graph
            .set(Arc::new(SourceGraphRuntime { progress }))
            .is_ok()
    }

    pub(crate) fn source_graph_diagnostics(
        &self,
        elapsed_ms: u128,
        last_resolved_edge: Option<crate::relationships::SourceRelationship>,
    ) -> SourceGraphDiagnostics {
        let graph = self.source_relationships();
        let progress = self.source_graph_progress();
        let status = if graph.build_status == "building" {
            if progress.status.is_empty() {
                "queued".to_owned()
            } else {
                progress.status.clone()
            }
        } else {
            graph.build_status.clone()
        };
        let in_progress = matches!(status.as_str(), "queued" | "building" | "resolving");
        let incomplete = status != "complete";
        let partial_reason = incomplete.then(|| match status.as_str() {
            "queued" | "building" | "resolving" => {
                "Source-graph construction is running in the background. Published snapshots may contain parsed declarations or partially resolved edges; missing relationships are not verified until the build completes.".to_owned()
            }
            "worker_start_failed" => progress
                .error
                .clone()
                .unwrap_or_else(|| "The source-graph worker could not start.".to_owned()),
            "parse_budget_exceeded" => format!(
                "Source-graph parsing reached its hard allowance of {} ms (half of the {} ms total ceiling); the worker resolved relationships from the parsed files and stopped.",
                MAX_SOURCE_GRAPH_BUDGET_MS / 2,
                MAX_SOURCE_GRAPH_BUDGET_MS
            ),
            "time_budget_exceeded" => format!(
                "Source-graph construction reached its hard total time ceiling of {} ms.",
                MAX_SOURCE_GRAPH_BUDGET_MS
            ),
            "file_limit_exceeded" => format!(
                "Source-graph construction indexed {} of {} files before reaching its hard ceiling of {} files.",
                graph.indexed_source_files, graph.total_source_files, MAX_SOURCE_GRAPH_MAX_FILES
            ),
            _ => format!("Source graph is incomplete: {status}."),
        });
        let retry_guidance = match status.as_str() {
            "queued" | "building" | "resolving" => {
                "Construction continues in the background. This query used the latest published snapshot; rerun it for newer edges or poll get_source_graph_status until construction completes.".to_owned()
            }
            "worker_start_failed" => {
                "The background worker could not start. Restart the MCP server and check system thread/resource limits before retrying.".to_owned()
            }
            "parse_budget_exceeded" | "time_budget_exceeded" | "file_limit_exceeded" => format!(
                "The worker stopped at an absolute safety ceiling; this index will not continue automatically past it. Narrow the indexed repository to improve coverage. {SOURCE_GRAPH_BUDGET_ENV} and {SOURCE_GRAPH_MAX_FILES_ENV} control checkpoint cadence, not the hard ceilings; retrying the same scope is unlikely to improve coverage."
            ),
            _ if incomplete => {
                "Review the partial reason and retry guidance. This build will not continue automatically after reaching a hard ceiling.".to_owned()
            }
            _ => {
                "The source graph build completed; retrying the same query is unlikely to change the result.".to_owned()
            }
        };
        SourceGraphDiagnostics {
            elapsed_ms,
            build_elapsed_ms: progress.elapsed_ms.max(graph.elapsed_ms),
            source_graph_budget_ms: u64::try_from(self.source_graph_budget.as_millis()).ok(),
            source_graph_max_files: self.source_graph_max_files,
            source_graph_hard_budget_ms: MAX_SOURCE_GRAPH_BUDGET_MS,
            source_graph_hard_max_files: MAX_SOURCE_GRAPH_MAX_FILES,
            source_graph_budget_mode: "checkpoint_slice".to_owned(),
            configuration_warning: self.source_graph_configuration_warning.clone(),
            scope: "Go calls, registrations, wrappers, and dispatch boundaries; same-file and selected cross-file direct calls through unambiguous explicit imports, with unresolved method-dispatch boundaries in Rust, Python, TypeScript, and JavaScript".to_owned(),
            phase: if progress.phase.is_empty() {
                status.clone()
            } else {
                progress.phase.clone()
            },
            progress_percent: if !in_progress {
                100
            } else if status == "resolving" {
                95
            } else {
                progress
                    .indexed_source_files
                    .saturating_mul(90)
                    .checked_div(progress.total_source_files)
                    .unwrap_or_default()
                    .min(90) as u8
            },
            status,
            coverage_status: if incomplete {
                "partial".to_owned()
            } else {
                "complete".to_owned()
            },
            indexed_go_files: graph.indexed_go_files.max(progress.indexed_go_files),
            total_go_files: graph.total_go_files.max(progress.total_go_files),
            indexed_source_files: graph
                .indexed_source_files
                .max(progress.indexed_source_files),
            total_source_files: graph.total_source_files.max(progress.total_source_files),
            indexed_files_by_language: if progress.indexed_files_by_language.is_empty() {
                graph.indexed_files_by_language.clone()
            } else {
                progress.indexed_files_by_language
            },
            total_files_by_language: if progress.total_files_by_language.is_empty() {
                graph.total_files_by_language.clone()
            } else {
                progress.total_files_by_language
            },
            partial_reason,
            missing_edges_may_change_result: incomplete,
            retry_appropriate: in_progress,
            retry_guidance,
            last_resolved_edge,
        }
    }

    fn resolve_file_path(&self, path: &str) -> Option<String> {
        if self.files.contains_key(path) {
            return Some(path.to_owned());
        }
        let candidate = Path::new(path);
        let absolute = if candidate.is_absolute() {
            normalize_path(candidate)
        } else {
            normalize_path(&self.root.join(candidate))
        };
        self.files.contains_key(&absolute).then_some(absolute)
    }

    fn suggest_file_paths(&self, requested: &str) -> Vec<String> {
        let normalized_requested = requested.replace('\\', "/");
        let requested_parts: Vec<&str> = normalized_requested
            .trim_start_matches("./")
            .trim_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        if requested_parts.is_empty() {
            return Vec::new();
        }
        let mut candidates: Vec<(usize, &String)> = self
            .files
            .keys()
            .filter_map(|path| {
                let path_parts: Vec<&str> =
                    path.split('/').filter(|part| !part.is_empty()).collect();
                let full_suffix_matches = requested_parts
                    .iter()
                    .rev()
                    .zip(path_parts.iter().rev())
                    .take_while(|(requested, candidate)| requested == candidate)
                    .count();
                let parent_suffix_matches = requested_parts
                    .iter()
                    .rev()
                    .zip(path_parts.iter().rev().skip(1))
                    .take_while(|(requested, candidate)| requested == candidate)
                    .count();
                let suffix_matches = full_suffix_matches.max(parent_suffix_matches);
                (suffix_matches >= 2).then_some((suffix_matches, path))
            })
            .collect();
        candidates.sort_by(|(left_count, left_path), (right_count, right_path)| {
            right_count
                .cmp(left_count)
                .then_with(|| left_path.cmp(right_path))
        });
        candidates
            .into_iter()
            .take(3)
            .map(|(_, path)| {
                Path::new(path)
                    .strip_prefix(&self.root)
                    .map(normalize_path)
                    .unwrap_or_else(|_| path.clone())
            })
            .collect()
    }

    fn refresh_freshness(&mut self) {
        self.indexed_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default();
        (self.revision, self.revision_status) = repository_revision(&self.root);
    }
}

fn module_in_scope(path: &str, focus: &str) -> bool {
    focus.is_empty()
        || focus == "."
        || path == focus
        || path
            .strip_prefix(focus)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn route_template_matches(template: &str, route_path: &str) -> bool {
    if template == route_path {
        return true;
    }
    let template_segments: Vec<&str> = template.trim_matches('/').split('/').collect();
    let route_segments: Vec<&str> = route_path.trim_matches('/').split('/').collect();
    let mut route_index = 0;
    for segment in template_segments {
        let catch_all = segment.starts_with('*')
            || segment.starts_with("{*")
            || segment
                .strip_prefix('{')
                .and_then(|value| value.strip_suffix('}'))
                .is_some_and(|value| value.ends_with("..."));
        if catch_all {
            return route_index < route_segments.len();
        }
        let parameter =
            segment.starts_with(':') || segment.starts_with('{') && segment.ends_with('}');
        let Some(route_segment) = route_segments.get(route_index) else {
            return false;
        };
        if parameter {
            if route_segment.is_empty() {
                return false;
            }
        } else if segment != *route_segment {
            return false;
        }
        route_index += 1;
    }
    route_index == route_segments.len()
}

fn architecture_token_count(architecture: &RepoArchitecture) -> Result<usize, serde_json::Error> {
    let serialized = serde_json::to_string(architecture)?;
    ContextPacker::exact_tokens(&serialized)
        .map_err(|error| serde_json::Error::io(std::io::Error::other(error)))
}

fn declaration_suggestions(skeleton: Option<&Skeleton>, requested: &str) -> (Vec<String>, usize) {
    let Some(skeleton) = skeleton else {
        return (Vec::new(), 0);
    };
    let requested = requested
        .rsplit("::")
        .next()
        .unwrap_or(requested)
        .to_ascii_lowercase();
    let mut ranked: Vec<(usize, &String)> = skeleton
        .declarations
        .iter()
        .map(|declaration| {
            let lowercase = declaration.to_ascii_lowercase();
            let score = if lowercase.contains(&requested) {
                1000
            } else {
                lowercase
                    .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
                    .map(|token| {
                        requested
                            .chars()
                            .zip(token.chars())
                            .take_while(|(left, right)| left == right)
                            .count()
                    })
                    .max()
                    .unwrap_or_default()
            };
            (score, declaration)
        })
        .collect();
    ranked.sort_by(|(left_score, left), (right_score, right)| {
        right_score.cmp(left_score).then_with(|| left.cmp(right))
    });
    let total = ranked.len();
    let suggestions = ranked
        .into_iter()
        .take(5)
        .map(|(_, declaration)| declaration.chars().take(120).collect())
        .collect();
    (suggestions, total)
}

fn refresh_inspection_metrics(inspection: &mut FileInspection) -> Result<(usize, usize), String> {
    for _ in 0..8 {
        let serialized = serde_json::to_string(inspection).map_err(|error| error.to_string())?;
        let tokens = ContextPacker::exact_tokens(&serialized)?;
        let bytes = serialized.len();
        if tokens == inspection.returned_tokens && bytes == inspection.returned_bytes {
            return Ok((tokens, bytes));
        }
        inspection.returned_tokens = tokens;
        inspection.returned_bytes = bytes;
    }
    Err("serialized response metrics did not stabilize".to_owned())
}

fn repository_revision(root: &Path) -> (Option<String>, String) {
    let Ok(repository) = git2::Repository::discover(root) else {
        return (None, "unavailable".to_owned());
    };
    let Ok(head) = repository.head() else {
        return (None, "no_head".to_owned());
    };
    let Some(oid) = head.target() else {
        return (None, "no_head".to_owned());
    };
    let revision = Some(oid.to_string());
    let revision_status = match repository.statuses(None) {
        Ok(statuses) if statuses.is_empty() => "clean",
        Ok(_) => "dirty",
        Err(_) => "worktree_status_unavailable",
    };
    (revision, revision_status.to_owned())
}
