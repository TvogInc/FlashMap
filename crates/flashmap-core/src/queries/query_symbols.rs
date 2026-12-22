use super::{
    ArchitecturalPath, BlastRadius, ImpactFile, PathNode, PathStep, RepositoryIndex,
    SymbolDeclaration, SymbolResolution,
};
use crate::dependencies::imports;
use petgraph::visit::{EdgeRef, NodeIndexable};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Instant;

const MAX_PATH_BOUNDARIES: usize = 25;
const MAX_BOUNDARY_CANDIDATES: usize = 10;

struct SourcePathSearch {
    path: Option<Vec<String>>,
    previous: BTreeMap<String, Option<String>>,
    last_resolved_edge: Option<crate::relationships::SourceRelationship>,
}

impl RepositoryIndex {
    pub fn get_symbol_blast_radius(&self, symbol: &str) -> BlastRadius {
        self.get_symbol_blast_radius_page(symbol, 0, super::DEFAULT_IMPACT_PAGE_SIZE)
    }

    pub fn get_symbol_blast_radius_page(
        &self,
        symbol: &str,
        page_offset: usize,
        page_limit: usize,
    ) -> BlastRadius {
        let started = Instant::now();
        let page_limit = page_limit.clamp(1, super::MAX_IMPACT_PAGE_SIZE);
        let all_resolved_declarations = self.resolve_symbol_declarations(symbol);
        let source_graph = self.source_relationships();
        let graph_complete = source_graph.build_status == "complete";
        let all_declaring_files: Vec<String> = all_resolved_declarations
            .iter()
            .map(|declaration| declaration.path.clone())
            .collect();
        let resolution_status = resolution_status(all_resolved_declarations.len()).to_owned();

        let name = symbol_anchor(symbol).1;
        let referenced_name = symbol_parts(name).last().copied().unwrap_or(name);
        let target_ids: BTreeSet<String> = all_resolved_declarations
            .iter()
            .flat_map(|declaration| {
                source_graph
                    .functions
                    .values()
                    .filter(|function| {
                        function.path == declaration.path
                            && declaration_matches(&function.signature, name)
                    })
                    .map(|function| function.id.clone())
            })
            .collect();
        let declaration_count = all_resolved_declarations.len();
        let mut ranked_declarations = all_resolved_declarations.clone();
        let declaration_ranks: BTreeMap<&str, f64> = self
            .ranked_files()
            .iter()
            .map(|(path, score)| (path.as_str(), *score))
            .collect();
        ranked_declarations.sort_by(|left, right| {
            declaration_ranks
                .get(right.path.as_str())
                .copied()
                .unwrap_or_default()
                .partial_cmp(
                    &declaration_ranks
                        .get(left.path.as_str())
                        .copied()
                        .unwrap_or_default(),
                )
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.path.cmp(&right.path))
        });
        let resolved_declarations: Vec<_> = ranked_declarations
            .iter()
            .skip(page_offset)
            .take(page_limit)
            .cloned()
            .collect();
        let declaring_files: Vec<String> = resolved_declarations
            .iter()
            .map(|declaration| declaration.path.clone())
            .collect();
        let resolved_edges: Vec<_> = source_graph
            .relationships
            .iter()
            .filter(|edge| edge.kind == "call" && edge.resolved && target_ids.contains(&edge.to))
            .collect();
        let mut caller_edges = BTreeMap::new();
        for edge in &resolved_edges {
            if let Some(function) = source_graph.functions.get(&edge.from) {
                caller_edges.entry(function.path.clone()).or_insert(*edge);
            }
        }
        let all_callers: BTreeSet<String> = caller_edges.keys().cloned().collect();
        let callers: BTreeSet<String> = all_callers
            .iter()
            .filter(|path| is_default_impact_file(path, &self.files[*path].source))
            .cloned()
            .collect();
        let all_implementers: BTreeSet<String> = source_graph
            .boundaries
            .iter()
            .flat_map(|boundary| boundary.candidates.iter())
            .filter(|candidate| target_ids.contains(*candidate))
            .filter_map(|candidate| source_graph.functions.get(candidate))
            .map(|function| function.path.clone())
            .collect();
        let implementers: BTreeSet<String> = all_implementers
            .iter()
            .filter(|path| is_default_impact_file(path, &self.files[*path].source))
            .cloned()
            .collect();

        let mut all_reverse_imports = BTreeSet::new();
        let mut predecessor = BTreeMap::new();
        let mut queue: VecDeque<String> = all_declaring_files.iter().cloned().collect();
        while let Some(dependency) = queue.pop_front() {
            let Some(node) = self.graph.index_for(&dependency) else {
                continue;
            };
            for edge in self
                .graph
                .graph()
                .edges_directed(node, petgraph::Direction::Incoming)
            {
                let dependent = self.graph.graph()[edge.source()].clone();
                if !all_declaring_files.contains(&dependent)
                    && all_reverse_imports.insert(dependent.clone())
                {
                    predecessor.insert(dependent.clone(), dependency.clone());
                    queue.push_back(dependent);
                }
            }
        }
        let reverse_imports: BTreeSet<String> = all_reverse_imports
            .iter()
            .filter(|path| is_default_impact_file(path, &self.files[*path].source))
            .cloned()
            .collect();
        let all_lexical: BTreeSet<String> = self
            .files
            .iter()
            .filter(|(path, file)| {
                !all_declaring_files.contains(path)
                    && !all_callers.contains(*path)
                    && !all_implementers.contains(*path)
                    && contains_identifier(&file.source, referenced_name)
            })
            .map(|(path, _)| path.clone())
            .collect();
        let lexical: BTreeSet<String> = all_lexical
            .iter()
            .filter(|path| is_default_impact_file(path, &self.files[*path].source))
            .cloned()
            .collect();
        let mut impact_breakdown = BTreeMap::new();
        impact_breakdown.insert(
            "resolved_callers".to_owned(),
            impact_kind_counts(&all_callers, &self.files),
        );
        impact_breakdown.insert(
            "implementer_candidates".to_owned(),
            impact_kind_counts(&all_implementers, &self.files),
        );
        impact_breakdown.insert(
            "reverse_import_dependents".to_owned(),
            impact_kind_counts(&all_reverse_imports, &self.files),
        );
        impact_breakdown.insert(
            "lexical_only_matches".to_owned(),
            impact_kind_counts(&all_lexical, &self.files),
        );

        let ranked_callers = self.rank_impact_paths(&callers);
        let ranked_imports = self.rank_impact_paths(&reverse_imports);
        let ranked_implementers = self.rank_impact_paths(&implementers);
        let ranked_lexical = self.rank_impact_paths(&lexical);
        let caller_files: Vec<ImpactFile> = ranked_callers
            .iter()
            .skip(page_offset)
            .take(page_limit)
            .map(|path| {
                let edge = caller_edges[path];
                ImpactFile {
                    path: path.clone(),
                    file_kind: file_kind(path, &self.files[path].source).to_owned(),
                    evidence: edge.source.clone(),
                    edge_type: Some(edge.kind.clone()),
                    line: Some(edge.line),
                    confidence: Some(edge.confidence.clone()),
                }
            })
            .collect();
        let import_files: Vec<ImpactFile> = ranked_imports
            .iter()
            .skip(page_offset)
            .take(page_limit)
            .map(|path| ImpactFile {
                path: path.clone(),
                file_kind: file_kind(path, self.files[path].source.as_str()).to_owned(),
                evidence: "reachable through reverse import dependencies; not a call edge"
                    .to_owned(),
                edge_type: Some("import_dependency".to_owned()),
                line: None,
                confidence: Some("heuristically_resolved_import_target".to_owned()),
            })
            .collect();
        let implementer_files: Vec<ImpactFile> = ranked_implementers
            .iter()
            .skip(page_offset)
            .take(page_limit)
            .map(|path| ImpactFile {
                path: path.clone(),
                file_kind: file_kind(path, &self.files[path].source).to_owned(),
                evidence: "candidate method for an unresolved interface dispatch; implementation is not type-checked".to_owned(),
                edge_type: Some("interface_dispatch".to_owned()),
                line: None,
                confidence: Some("candidate_not_verified".to_owned()),
            })
            .collect();
        let lexical_files: Vec<ImpactFile> = ranked_lexical
            .iter()
            .skip(page_offset)
            .take(page_limit)
            .map(|path| ImpactFile {
                path: path.clone(),
                file_kind: file_kind(path, &self.files[path].source).to_owned(),
                evidence: format!("lexical identifier occurrence: {referenced_name}"),
                edge_type: Some("lexical_reference".to_owned()),
                line: None,
                confidence: Some("low_lexical_only".to_owned()),
            })
            .collect();
        let mut representative_paths = Vec::new();
        for path in ranked_callers.iter().take(3) {
            let edge = caller_edges[path];
            let target_file = source_graph.functions[&edge.to].path.clone();
            representative_paths.push(super::RepresentativePath {
                symbol: symbol.to_owned(),
                files: if path == &target_file {
                    vec![path.clone()]
                } else {
                    vec![path.clone(), target_file]
                },
                transitions: vec!["resolved_call".to_owned()],
            });
        }
        for path in ranked_imports.iter().take(3) {
            let mut files = vec![path.clone()];
            let mut current = path.as_str();
            while let Some(parent) = predecessor.get(current) {
                files.push(parent.clone());
                current = parent;
            }
            files.reverse();
            let transitions = std::iter::repeat_n(
                "reverse_import_dependency".to_owned(),
                files.len().saturating_sub(1),
            )
            .collect();
            representative_paths.push(super::RepresentativePath {
                symbol: symbol.to_owned(),
                transitions,
                files,
            });
        }
        let all_impact_files: BTreeSet<String> = all_callers
            .union(&all_implementers)
            .cloned()
            .chain(all_reverse_imports.iter().cloned())
            .chain(all_lexical.iter().cloned())
            .collect();
        let excluded_count = |kind| {
            all_impact_files
                .iter()
                .filter(|path| file_kind(path, &self.files[*path].source) == kind)
                .count()
        };
        let last_resolved_edge = resolved_edges.last().map(|edge| (*edge).clone());
        let downstream_total = callers.len();
        let next_offset = [
            callers.len(),
            reverse_imports.len(),
            implementers.len(),
            lexical.len(),
            declaration_count,
        ]
        .into_iter()
        .any(|count| page_offset + page_limit < count)
        .then_some(page_offset + page_limit);
        let truncated = next_offset.is_some();
        let incomplete = !graph_complete;
        let category_status = if incomplete { "incomplete" } else { "complete" };
        let mut category_completeness = BTreeMap::from([
            ("resolved_callers".to_owned(), category_status.to_owned()),
            (
                "implementer_candidates".to_owned(),
                category_status.to_owned(),
            ),
            (
                "lexical_only_matches".to_owned(),
                category_status.to_owned(),
            ),
            (
                "reverse_import_dependents".to_owned(),
                "complete".to_owned(),
            ),
            ("declarations".to_owned(), "complete".to_owned()),
        ]);
        if !graph_complete {
            category_completeness.insert(
                "resolved_callers".to_owned(),
                "incomplete_source_graph".to_owned(),
            );
            category_completeness.insert(
                "implementer_candidates".to_owned(),
                "incomplete_source_graph".to_owned(),
            );
            category_completeness.insert(
                "lexical_only_matches".to_owned(),
                "incomplete_source_graph".to_owned(),
            );
        }
        BlastRadius {
            symbol: symbol.to_owned(),
            impact_status: if incomplete {
                "incomplete_source_graph".to_owned()
            } else if resolved_declarations.is_empty() {
                "symbol_not_found_in_indexed_sources".to_owned()
            } else {
                "complete".to_owned()
            },
            category_completeness,
            declaring_files,
            resolved_declarations,
            declaration_count,
            resolution_status,
            downstream_files: ranked_callers
                .iter()
                .skip(page_offset)
                .take(page_limit)
                .cloned()
                .collect(),
            downstream_total: graph_complete.then_some(downstream_total),
            truncated,
            direct_total: graph_complete.then_some(downstream_total),
            transitive_total: reverse_imports.len(),
            direct_dependents: caller_files.clone(),
            transitive_dependents: import_files.clone(),
            resolved_callers: caller_files,
            resolved_caller_count: graph_complete.then_some(callers.len()),
            resolved_reference_count: graph_complete.then_some(resolved_edges.len()),
            implementers: implementer_files,
            implementer_count: graph_complete.then_some(implementers.len()),
            reverse_import_dependents: import_files,
            reverse_import_dependent_count: reverse_imports.len(),
            lexical_only_matches: lexical_files,
            lexical_only_match_count: lexical.len(),
            impact_breakdown,
            excluded_generated_count: excluded_count("generated"),
            excluded_vendored_count: excluded_count("vendored"),
            representative_paths,
            graph_scope: "Resolved callers use Go AST call expressions resolved by package identity or inferred receiver type. Interface implementation candidates are unverified, not resolved calls. Reverse-import dependents are separate from calls. Lexical-only matches are low confidence and excluded from the default impact summary. Generated and vendored files are excluded from default lists; impact_breakdown reports category counts.".to_owned(),
            diagnostics: self.source_graph_diagnostics(
                started.elapsed().as_millis(),
                last_resolved_edge,
            ),
            page_offset,
            page_limit,
            next_offset,
            evidence: self.evidence("indexed_source_files".to_owned()),
        }
    }

    fn rank_impact_paths(&self, paths: &BTreeSet<String>) -> Vec<String> {
        let ranks: BTreeMap<&str, f64> = self
            .ranked_files()
            .iter()
            .map(|(path, score)| (path.as_str(), *score))
            .collect();
        let mut ranked: Vec<String> = paths.iter().cloned().collect();
        ranked.sort_by(|left, right| {
            ranks
                .get(right.as_str())
                .copied()
                .unwrap_or_default()
                .partial_cmp(&ranks.get(left.as_str()).copied().unwrap_or_default())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.cmp(right))
        });
        ranked
    }

    pub fn find_architectural_path(&self, from_symbol: &str, to_symbol: &str) -> ArchitecturalPath {
        let started = Instant::now();
        let from_resolution = self.resolve_symbol(from_symbol);
        let to_resolution = self.resolve_symbol(to_symbol);
        let source_graph = self.source_relationships();
        let mut files = Vec::new();
        let mut steps = Vec::new();
        let mut ordered_nodes = Vec::new();
        let mut import_fallback_files = Vec::new();
        let mut import_fallback_steps = Vec::new();
        let mut unresolved_boundaries = Vec::new();
        let mut unresolved_transitions = Vec::new();
        let mut path_kind = "none".to_owned();
        let mut traversed_last_edge = None;
        let mut unresolved_boundaries_truncated = false;
        let status = if from_resolution.status != "resolved" {
            from_resolution.status.clone()
        } else if to_resolution.status != "resolved" {
            to_resolution.status.clone()
        } else {
            let starts = self.source_ids_for_resolution(&from_resolution);
            let goals: BTreeSet<String> = self
                .source_ids_for_resolution(&to_resolution)
                .into_iter()
                .collect();
            let search = self.source_relationship_path(&starts, &goals);
            traversed_last_edge = search.last_resolved_edge;
            let source_path = search.path;
            let previous = search.previous;
            let reachable: BTreeSet<String> = previous.keys().cloned().collect();
            let reachable_boundaries: Vec<_> = source_graph
                .boundaries
                .iter()
                .filter(|boundary| reachable.contains(&boundary.from))
                .cloned()
                .collect();
            unresolved_boundaries_truncated = reachable_boundaries.len() > MAX_PATH_BOUNDARIES;
            unresolved_boundaries = reachable_boundaries
                .into_iter()
                .take(MAX_PATH_BOUNDARIES)
                .collect();
            for boundary in &mut unresolved_boundaries {
                if boundary.candidates.len() > MAX_BOUNDARY_CANDIDATES {
                    boundary.candidates.truncate(MAX_BOUNDARY_CANDIDATES);
                    boundary.candidates_truncated = true;
                }
            }
            if let Some(symbol_path) = source_path {
                for id in &symbol_path {
                    if let Some(function) = source_graph.functions.get(id)
                        && files.last() != Some(&function.path)
                    {
                        files.push(function.path.clone());
                    }
                }
                for pair in symbol_path.windows(2) {
                    if let Some(edge) = source_graph
                        .relationships
                        .iter()
                        .find(|edge| edge.from == pair[0] && edge.to == pair[1] && edge.resolved)
                    {
                        let from = &source_graph.functions[&edge.from];
                        let to = &source_graph.functions[&edge.to];
                        steps.push(PathStep {
                            from_file: from.path.clone(),
                            to_file: to.path.clone(),
                            evidence_path: Some(edge.path.clone()),
                            edge_type: edge.kind.clone(),
                            direction: "forward_source_relationship".to_owned(),
                            confidence: edge.confidence.clone(),
                            resolved: edge.resolved,
                            from_symbol: Some(edge.from.clone()),
                            to_symbol: Some(edge.to.clone()),
                            import_specifier: None,
                            evidence_line: Some(edge.line),
                            evidence_text: Some(edge.source.clone()),
                        });
                    }
                }
                ordered_nodes = symbol_path
                    .iter()
                    .enumerate()
                    .filter_map(|(index, id)| {
                        source_graph.functions.get(id).map(|function| PathNode {
                            file: function.path.clone(),
                            symbol: Some(id.clone()),
                            role: if index == 0 {
                                "source_symbol".to_owned()
                            } else if index == symbol_path.len() - 1 {
                                "target_symbol".to_owned()
                            } else {
                                "intermediate_symbol".to_owned()
                            },
                        })
                    })
                    .collect();
                path_kind = "source_relationships".to_owned();
                "found".to_owned()
            } else {
                unresolved_transitions.push(
                    "No fully resolved source-relationship path connects the requested symbols. Unresolved dispatch and wrapper boundaries are reported separately.".to_owned(),
                );
                if source_graph.build_status != "complete" {
                    unresolved_transitions.push(format!(
                        "The source graph is partial ({} of {} supported source files indexed; {}). Missing edges may be caused by the build limit.",
                        source_graph.indexed_source_files,
                        source_graph.total_source_files,
                        source_graph.build_status
                    ));
                    if path_kind == "none" {
                        path_kind = "partial_source_graph".to_owned();
                    }
                }
                if starts.is_empty() || goals.is_empty() {
                    unresolved_transitions.push(
                        "The resolved declarations are not indexed functions in a supported source language. Direct same-file calls are extracted for Go, Rust, Python, TypeScript, and JavaScript; cross-file and dynamic dispatch may remain unresolved.".to_owned(),
                    );
                }
                let blocking_boundary = source_graph
                    .boundaries
                    .iter()
                    .filter(|boundary| reachable.contains(&boundary.from))
                    .find(|boundary| {
                        boundary
                            .candidates
                            .iter()
                            .any(|candidate| goals.contains(candidate))
                    })
                    .or_else(|| {
                        source_graph
                            .boundaries
                            .iter()
                            .find(|boundary| reachable.contains(&boundary.from))
                    })
                    .cloned();
                if let Some(boundary) = blocking_boundary {
                    let partial_path = reconstruct_source_path(&boundary.from, &previous);
                    for id in &partial_path {
                        if let Some(function) = source_graph.functions.get(id)
                            && files.last() != Some(&function.path)
                        {
                            files.push(function.path.clone());
                        }
                    }
                    for pair in partial_path.windows(2) {
                        if let Some(edge) = source_graph.relationships.iter().find(|edge| {
                            edge.from == pair[0] && edge.to == pair[1] && edge.resolved
                        }) {
                            let from = &source_graph.functions[&edge.from];
                            let to = &source_graph.functions[&edge.to];
                            steps.push(PathStep {
                                from_file: from.path.clone(),
                                to_file: to.path.clone(),
                                evidence_path: Some(edge.path.clone()),
                                edge_type: edge.kind.clone(),
                                direction: "forward_source_relationship".to_owned(),
                                confidence: edge.confidence.clone(),
                                resolved: true,
                                from_symbol: Some(edge.from.clone()),
                                to_symbol: Some(edge.to.clone()),
                                import_specifier: None,
                                evidence_line: Some(edge.line),
                                evidence_text: Some(edge.source.clone()),
                            });
                        }
                    }
                    ordered_nodes = partial_path
                        .iter()
                        .enumerate()
                        .filter_map(|(index, id)| {
                            source_graph.functions.get(id).map(|function| PathNode {
                                file: function.path.clone(),
                                symbol: Some(id.clone()),
                                role: if index == 0 {
                                    "source_symbol".to_owned()
                                } else {
                                    "intermediate_symbol".to_owned()
                                },
                            })
                        })
                        .collect();
                    if let Some(candidate) = boundary
                        .candidates
                        .iter()
                        .find(|candidate| goals.contains(*candidate))
                    {
                        if let Some(target) = source_graph.functions.get(candidate) {
                            if files.last() != Some(&target.path) {
                                files.push(target.path.clone());
                            }
                            steps.push(PathStep {
                                from_file: source_graph.functions[&boundary.from].path.clone(),
                                to_file: target.path.clone(),
                                evidence_path: Some(boundary.path.clone()),
                                edge_type: boundary.kind.clone(),
                                direction: "unresolved_dispatch_boundary".to_owned(),
                                confidence: "candidate_not_verified".to_owned(),
                                resolved: false,
                                from_symbol: Some(boundary.from.clone()),
                                to_symbol: Some(candidate.clone()),
                                import_specifier: None,
                                evidence_line: Some(boundary.line),
                                evidence_text: Some(boundary.source.clone()),
                            });
                            ordered_nodes.push(PathNode {
                                file: target.path.clone(),
                                symbol: Some(candidate.clone()),
                                role: "unresolved_candidate".to_owned(),
                            });
                        }
                    }
                    path_kind = "partial_source_relationships".to_owned();
                } else if let Some(edge) = traversed_last_edge.as_ref() {
                    let mut partial_path = reconstruct_source_path(&edge.from, &previous);
                    if partial_path.last() != Some(&edge.to) {
                        partial_path.push(edge.to.clone());
                    }
                    for id in &partial_path {
                        if let Some(function) = source_graph.functions.get(id)
                            && files.last() != Some(&function.path)
                        {
                            files.push(function.path.clone());
                        }
                    }
                    for pair in partial_path.windows(2) {
                        if let Some(resolved_edge) =
                            source_graph.relationships.iter().find(|item| {
                                item.from == pair[0] && item.to == pair[1] && item.resolved
                            })
                        {
                            let from = &source_graph.functions[&resolved_edge.from];
                            let to = &source_graph.functions[&resolved_edge.to];
                            steps.push(PathStep {
                                from_file: from.path.clone(),
                                to_file: to.path.clone(),
                                evidence_path: Some(resolved_edge.path.clone()),
                                edge_type: resolved_edge.kind.clone(),
                                direction: "forward_source_relationship".to_owned(),
                                confidence: resolved_edge.confidence.clone(),
                                resolved: true,
                                from_symbol: Some(resolved_edge.from.clone()),
                                to_symbol: Some(resolved_edge.to.clone()),
                                import_specifier: None,
                                evidence_line: Some(resolved_edge.line),
                                evidence_text: Some(resolved_edge.source.clone()),
                            });
                        }
                    }
                    ordered_nodes = partial_path
                        .iter()
                        .enumerate()
                        .filter_map(|(index, id)| {
                            source_graph.functions.get(id).map(|function| PathNode {
                                file: function.path.clone(),
                                symbol: Some(id.clone()),
                                role: if index == 0 {
                                    "source_symbol".to_owned()
                                } else {
                                    "last_resolved_segment".to_owned()
                                },
                            })
                        })
                        .collect();
                    unresolved_transitions.push(format!(
                        "Partial trace stops after source-backed {} at {}:{}; no complete path to the target was proven.",
                        edge.kind, edge.path, edge.line
                    ));
                    path_kind = if source_graph.build_status == "complete" {
                        "partial_source_relationships"
                    } else {
                        "partial_source_graph"
                    }
                    .to_owned();
                }
                let from = &from_resolution.matches[0].path;
                let to = &to_resolution.matches[0].path;
                if from != to
                    && let (Some(from_index), Some(to_index)) =
                        (self.graph.index_for(from), self.graph.index_for(to))
                {
                    import_fallback_files = self.undirected_path(from_index, to_index);
                }
                for pair in import_fallback_files.windows(2) {
                    import_fallback_steps.push(self.describe_file_edge(&pair[0], &pair[1]));
                }
                if !import_fallback_files.is_empty() {
                    if path_kind == "none" {
                        path_kind = "import_fallback_only".to_owned();
                    }
                    unresolved_transitions.push(
                        "An import-graph fallback exists, but imports are not call transitions and are not used to bridge the source path.".to_owned(),
                    );
                }
                if source_graph.build_status == "complete" {
                    "no_source_path".to_owned()
                } else {
                    "no_source_path_with_incomplete_graph".to_owned()
                }
            }
        };
        if status != "found" {
            if from_resolution.status != "resolved" {
                unresolved_transitions.push(format!(
                    "Source symbol `{from_symbol}` resolution status: {}.",
                    from_resolution.status
                ));
            }
            if to_resolution.status != "resolved" {
                unresolved_transitions.push(format!(
                    "Target symbol `{to_symbol}` resolution status: {}.",
                    to_resolution.status
                ));
            }
        }
        let last_resolved_edge = steps
            .iter()
            .rev()
            .find(|step| step.resolved)
            .and_then(|step| {
                source_graph.relationships.iter().find(|edge| {
                    Some(&edge.from) == step.from_symbol.as_ref()
                        && Some(&edge.to) == step.to_symbol.as_ref()
                })
            })
            .cloned()
            .or(traversed_last_edge);
        let diagnostics =
            self.source_graph_diagnostics(started.elapsed().as_millis(), last_resolved_edge);
        ArchitecturalPath {
            from_symbol: from_symbol.to_owned(),
            to_symbol: to_symbol.to_owned(),
            from_resolution,
            to_resolution,
            status,
            files,
            steps,
            ordered_nodes,
            import_fallback_files,
            import_fallback_steps,
            unresolved_boundaries,
            unresolved_boundaries_truncated,
            unresolved_transitions,
            path_kind,
            trace_scope: "Source-backed Go call and callback-registration relationships are primary. Interface dispatch and wrapper arguments that cannot be proven are explicit boundaries. File-import paths remain a separate fallback and never establish a call transition.".to_owned(),
            diagnostics,
            evidence: self.evidence("indexed_source_files".to_owned()),
        }
    }

    fn source_ids_for_resolution(&self, resolution: &SymbolResolution) -> Vec<String> {
        let (_, symbol_name) = symbol_anchor(&resolution.query);
        let source_graph = self.source_relationships();
        resolution
            .matches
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
            .collect()
    }

    fn source_relationship_path(
        &self,
        starts: &[String],
        goals: &BTreeSet<String>,
    ) -> SourcePathSearch {
        let mut queue = VecDeque::new();
        let mut previous: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut last_resolved_edge = None;
        let source_graph = self.source_relationships();
        for start in starts {
            if previous.insert(start.clone(), None).is_none() {
                queue.push_back(start.clone());
            }
        }
        let mut found = None;
        while let Some(current) = queue.pop_front() {
            if goals.contains(&current) {
                found = Some(current);
                break;
            }
            for edge in source_graph.relationships.iter().filter(|edge| {
                edge.from == current
                    && edge.resolved
                    && matches!(edge.kind.as_str(), "call" | "route_registration")
            }) {
                last_resolved_edge = Some(edge.clone());
                if previous.contains_key(&edge.to) {
                    continue;
                }
                previous.insert(edge.to.clone(), Some(current.clone()));
                queue.push_back(edge.to.clone());
            }
        }
        let Some(current) = found else {
            return SourcePathSearch {
                path: None,
                previous,
                last_resolved_edge,
            };
        };
        SourcePathSearch {
            path: Some(reconstruct_source_path(&current, &previous)),
            previous,
            last_resolved_edge,
        }
    }

    fn describe_file_edge(&self, from: &str, to: &str) -> PathStep {
        if let Some((specifier, line, callsite)) = self.import_evidence(from, to) {
            return PathStep {
                from_file: from.to_owned(),
                to_file: to.to_owned(),
                evidence_path: Some(from.to_owned()),
                edge_type: "import_dependency".to_owned(),
                direction: "forward_import_dependency".to_owned(),
                confidence: "heuristically_resolved_import_target".to_owned(),
                resolved: false,
                from_symbol: None,
                to_symbol: None,
                import_specifier: Some(specifier),
                evidence_line: line,
                evidence_text: callsite,
            };
        }
        if let Some((specifier, line, callsite)) = self.import_evidence(to, from) {
            return PathStep {
                from_file: from.to_owned(),
                to_file: to.to_owned(),
                evidence_path: Some(to.to_owned()),
                edge_type: "import_dependency".to_owned(),
                direction: "reverse_import_dependency".to_owned(),
                confidence: "heuristically_resolved_import_target".to_owned(),
                resolved: false,
                from_symbol: None,
                to_symbol: None,
                import_specifier: Some(specifier),
                evidence_line: line,
                evidence_text: callsite,
            };
        }
        PathStep {
            from_file: from.to_owned(),
            to_file: to.to_owned(),
            evidence_path: None,
            edge_type: "unresolved".to_owned(),
            direction: "unknown".to_owned(),
            confidence: "unresolved".to_owned(),
            resolved: false,
            from_symbol: None,
            to_symbol: None,
            import_specifier: None,
            evidence_line: None,
            evidence_text: None,
        }
    }

    fn import_evidence(
        &self,
        importer: &str,
        imported: &str,
    ) -> Option<(String, Option<usize>, Option<String>)> {
        let file = self.files.get(importer)?;
        imports(file.language, &file.source)
            .into_iter()
            .find(|specifier| {
                self.dependency_index
                    .resolve(&self.root, importer, file.language, specifier)
                    .iter()
                    .any(|candidate| candidate == imported)
            })
            .map(|specifier| {
                let site = file
                    .source
                    .lines()
                    .enumerate()
                    .find(|(_, line)| line.contains(&specifier));
                (
                    specifier,
                    site.map(|(index, _)| index + 1),
                    site.map(|(_, line)| line.trim().to_owned()),
                )
            })
    }

    fn candidate_files_for_symbol(&self, symbol: &str) -> Vec<String> {
        let (_, symbol_name) = symbol_anchor(symbol);
        self.files
            .iter()
            .filter(|(_, file)| source_may_declare(&file.source, symbol_name))
            .map(|(path, _)| path.clone())
            .collect()
    }

    pub(super) fn resolve_symbol_declarations(&self, symbol: &str) -> Vec<SymbolDeclaration> {
        let (file_path, symbol_name) = symbol_anchor(symbol);
        let candidates = if let Some(file_path) = file_path {
            self.resolve_file_path(&file_path.replace('\\', "/"))
                .into_iter()
                .collect()
        } else {
            self.candidate_files_for_symbol(symbol_name)
        };
        self.ensure_skeletons_for(&candidates);
        let skeletons = self
            .skeletons
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        candidates
            .iter()
            .filter_map(|path| {
                skeletons.get(path).map(|skeleton| {
                    skeleton
                        .declarations
                        .iter()
                        .filter(|declaration| declaration_matches(declaration, symbol_name))
                        .map(|declaration| SymbolDeclaration {
                            path: path.clone(),
                            declaration: declaration.clone(),
                        })
                        .collect::<Vec<_>>()
                })
            })
            .flatten()
            .collect()
    }

    fn resolve_symbol(&self, symbol: &str) -> SymbolResolution {
        let matches = self.resolve_symbol_declarations(symbol);
        SymbolResolution {
            query: symbol.to_owned(),
            status: resolution_status(matches.len()).to_owned(),
            matches,
        }
    }

    fn undirected_path(
        &self,
        start: petgraph::graph::NodeIndex,
        goal: petgraph::graph::NodeIndex,
    ) -> Vec<String> {
        let graph = self.graph.graph();
        let mut queue = VecDeque::from([start]);
        let mut previous = vec![None; graph.node_bound()];
        previous[start.index()] = Some(start);
        while let Some(current) = queue.pop_front() {
            if current == goal {
                break;
            }
            let neighbors = graph
                .edges_directed(current, petgraph::Direction::Outgoing)
                .map(|edge| edge.target())
                .chain(
                    graph
                        .edges_directed(current, petgraph::Direction::Incoming)
                        .map(|edge| edge.source()),
                );
            for neighbor in neighbors {
                if previous[neighbor.index()].is_none() {
                    previous[neighbor.index()] = Some(current);
                    if neighbor == goal {
                        return reconstruct_path(graph, start, goal, &previous);
                    }
                    queue.push_back(neighbor);
                }
            }
        }
        reconstruct_path(graph, start, goal, &previous)
    }
}

fn resolution_status(matches: usize) -> &'static str {
    match matches {
        0 => "not_found",
        1 => "resolved",
        _ => "ambiguous",
    }
}

fn symbol_anchor(symbol: &str) -> (Option<&str>, &str) {
    if let Some((path, name)) = symbol.split_once("::")
        && (path.contains('/')
            || path.contains('\\')
            || std::path::Path::new(path).extension().is_some())
    {
        return (Some(path), name);
    }
    (None, symbol)
}

fn reconstruct_path(
    graph: &petgraph::graph::DiGraph<String, ()>,
    start: petgraph::graph::NodeIndex,
    goal: petgraph::graph::NodeIndex,
    previous: &[Option<petgraph::graph::NodeIndex>],
) -> Vec<String> {
    if previous[goal.index()].is_none() {
        return Vec::new();
    }
    let mut path = vec![goal];
    let mut current = goal;
    while current != start {
        let Some(parent) = previous[current.index()] else {
            return Vec::new();
        };
        path.push(parent);
        current = parent;
    }
    path.reverse();
    path.into_iter().map(|node| graph[node].clone()).collect()
}

fn reconstruct_source_path(end: &str, previous: &BTreeMap<String, Option<String>>) -> Vec<String> {
    let mut path = vec![end.to_owned()];
    let mut current = end;
    while let Some(Some(parent)) = previous.get(current) {
        path.push(parent.clone());
        current = parent;
    }
    path.reverse();
    path
}

pub(super) fn file_kind(path: &str, source: &str) -> &'static str {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    if normalized.split('/').any(|part| {
        matches!(
            part,
            "vendor" | "third_party" | "third-party" | "node_modules"
        )
    }) {
        "vendored"
    } else if normalized
        .split('/')
        .any(|part| matches!(part, "test" | "tests" | "__tests__" | "spec" | "specs"))
        || normalized.contains(".test.")
        || normalized.contains(".spec.")
        || normalized.ends_with("_test.go")
    {
        "test"
    } else if normalized.contains("generated")
        || source
            .lines()
            .take(5)
            .any(|line| line.contains("Code generated") || line.contains("DO NOT EDIT"))
    {
        "generated"
    } else {
        "production"
    }
}

pub(super) fn is_default_impact_file(path: &str, source: &str) -> bool {
    !matches!(file_kind(path, source), "generated" | "vendored")
}

fn impact_kind_counts(
    paths: &BTreeSet<String>,
    files: &BTreeMap<String, crate::walker::SourceFile>,
) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::from([
        ("production".to_owned(), 0),
        ("test".to_owned(), 0),
        ("generated".to_owned(), 0),
        ("vendored".to_owned(), 0),
    ]);
    for path in paths {
        if let Some(file) = files.get(path) {
            *counts
                .entry(file_kind(path, &file.source).to_owned())
                .or_default() += 1;
        }
    }
    counts
}

fn source_may_declare(source: &str, symbol: &str) -> bool {
    if symbol_parts(symbol)
        .iter()
        .any(|name| !source.contains(name))
    {
        return false;
    }
    source
        .lines()
        .any(|line| is_declaration_line(line) && declaration_matches(line, symbol))
}

pub(crate) fn declaration_matches(declaration: &str, symbol: &str) -> bool {
    let names = symbol_parts(symbol);
    let Some(name) = names.last() else {
        return false;
    };
    if let Some((keyword, rest)) = declaration_keyword_rest(declaration) {
        let declared_name = if keyword == "func" && rest.trim_start().starts_with('(') {
            rest.find(')')
                .map(|receiver_end| rest[receiver_end + 1..].trim_start())
                .unwrap_or(rest)
        } else {
            rest.trim_start()
        };
        let declared_name = declared_name
            .split(|character: char| !is_identifier_character(character))
            .find(|token| !token.is_empty());
        if declared_name != Some(*name) {
            return false;
        }
    } else {
        let signature = declaration.split('(').next().unwrap_or(declaration);
        let declared_name = signature
            .split_whitespace()
            .next_back()
            .map(|token| token.trim_matches(|character: char| !is_identifier_character(character)));
        if declared_name != Some(*name) {
            return false;
        }
    }

    names
        .iter()
        .take(names.len().saturating_sub(1))
        .all(|part| contains_identifier(declaration, part))
}

fn declaration_keyword_rest(declaration: &str) -> Option<(&str, &str)> {
    let keywords = [
        "function",
        "interface",
        "namespace",
        "struct",
        "class",
        "trait",
        "enum",
        "type",
        "object",
        "module",
        "def",
        "func",
        "fn",
    ];
    let mut first = None;
    for keyword in keywords {
        for (start, _) in declaration.match_indices(keyword) {
            let before = declaration[..start].chars().next_back();
            let end = start + keyword.len();
            let after = declaration[end..].chars().next();
            if !before.is_some_and(is_identifier_character)
                && !after.is_some_and(is_identifier_character)
                && first.is_none_or(|(first_start, _, _)| start < first_start)
            {
                first = Some((start, keyword, &declaration[end..]));
            }
        }
    }
    first.map(|(_, keyword, rest)| (keyword, rest))
}

fn symbol_parts(symbol: &str) -> Vec<&str> {
    let (_, symbol) = symbol_anchor(symbol);
    let segments: Vec<&str> = symbol
        .split("::")
        .flat_map(|part| part.split('.'))
        .filter(|part| !part.is_empty())
        .collect();
    if segments.len() > 1 {
        segments[segments.len() - 2..].to_vec()
    } else {
        segments
    }
}

fn contains_identifier(text: &str, identifier: &str) -> bool {
    if identifier.is_empty() {
        return false;
    }
    text.match_indices(identifier).any(|(start, _)| {
        let before = text[..start].chars().next_back();
        let after = text[start + identifier.len()..].chars().next();
        !before.is_some_and(is_identifier_character) && !after.is_some_and(is_identifier_character)
    })
}

fn is_identifier_character(character: char) -> bool {
    character == '_' || character.is_ascii_alphanumeric()
}

fn is_declaration_line(line: &str) -> bool {
    let line = line.trim_start();
    [
        "func ",
        "pub ",
        "fn ",
        "def ",
        "class ",
        "struct ",
        "interface ",
        "function ",
        "export ",
        "type ",
        "enum ",
        "object ",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
        || line.contains(" func ")
}
