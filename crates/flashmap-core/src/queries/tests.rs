use super::*;
use std::fs;
use std::time::Instant;

fn wait_for_source_graph(index: &RepositoryIndex) -> SourceGraphDiagnostics {
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let status = index.get_source_graph_status();
        if !matches!(status.status.as_str(), "queued" | "building" | "resolving") {
            return status;
        }
        assert!(Instant::now() < deadline, "source-graph build timed out");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn temporary_repository() -> Result<PathBuf, std::io::Error> {
    let root = std::env::temp_dir().join(format!("flashmap-queries-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    fs::create_dir_all(root.join("src/nested"))?;
    fs::write(
        root.join("src/a.rs"),
        "use crate::b::B;\n\npub struct A;\n\npub fn run_a() -> B { B }",
    )?;
    fs::write(root.join("src/b.rs"), "pub struct B;\n\npub fn run_b() {}")?;
    fs::write(root.join("src/nested/c.rs"), "pub fn nested() {}")?;
    Ok(root)
}

fn create_hotspot_history(
    commit_count: usize,
) -> Result<(PathBuf, String, String), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "flashmap-hotspot-history-{commit_count}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    let repository = git2::Repository::init(&root)?;
    let mut previous = None;
    let mut first_revision = String::new();
    let mut head_revision = String::new();
    for sequence in 0..commit_count {
        for (path, name) in [("src/a.rs", "a"), ("src/b.rs", "b")] {
            fs::write(
                root.join(path),
                format!("pub fn {name}() {{ let revision = {sequence}; }}\n"),
            )?;
        }
        let mut git_index = repository.index()?;
        git_index.add_path(Path::new("src/a.rs"))?;
        git_index.add_path(Path::new("src/b.rs"))?;
        git_index.write()?;
        let tree_oid = git_index.write_tree()?;
        let tree = repository.find_tree(tree_oid)?;
        let time = git2::Time::new(1_700_000_000 + sequence as i64, 0);
        let signature = git2::Signature::new("FlashMap Test", "test@example.invalid", &time)?;
        let parent = previous
            .map(|oid| repository.find_commit(oid))
            .transpose()?;
        let parents = parent.iter().collect::<Vec<_>>();
        let oid = repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "update source fixtures",
            &tree,
            &parents,
        )?;
        if sequence == 0 {
            first_revision = oid.to_string();
        }
        head_revision = oid.to_string();
        previous = Some(oid);
    }
    Ok((root, first_revision, head_revision))
}

#[test]
fn supports_all_five_queries_and_incremental_updates() -> Result<(), Box<dyn std::error::Error>> {
    let root = temporary_repository()?;
    let mut index = RepositoryIndex::build(&root);

    let architecture = index.get_repo_architecture(None, 8000)?;
    assert!(architecture.file_count >= 2);
    assert!(architecture.ranked_files.len() >= 2);
    assert!(architecture.ranked_files.len() <= 25);
    assert!(architecture.modules.is_empty());
    assert!(architecture.total_modules > 0);
    assert_eq!(
        architecture.returned_tokens,
        ContextPacker::exact_tokens(&serde_json::to_string(&architecture)?)
            .map_err(std::io::Error::other)?
    );
    let first_module_page = index.get_repo_architecture_page(ArchitecturePageRequest {
        focus_path: None,
        token_budget: 8000,
        module_offset: 0,
        module_limit: 1,
        ranked_file_offset: 0,
        ranked_file_limit: 0,
        file_filter: ArchitectureFileFilter::default(),
    })?;
    assert_eq!(first_module_page.modules.len(), 1);
    assert_eq!(first_module_page.module_offset, 0);
    assert_eq!(
        first_module_page.next_module_offset,
        Some(1),
        "total modules: {}, page paths: {:?}",
        first_module_page.total_modules,
        first_module_page
            .modules
            .iter()
            .map(|module| &module.path)
            .collect::<Vec<_>>()
    );
    let indexed_file_count = architecture.file_count;

    let compressed =
        index.inspect_compressed_files(&["src/a.rs".to_owned()], &["run_a".to_owned()]);
    assert_eq!(compressed.files.len(), 1);
    assert_eq!(compressed.files[0].declarations.len(), 1);
    assert_eq!(compressed.files[0].requested_bodies[0].status, "included");
    assert!(
        compressed.files[0].requested_bodies[0]
            .body
            .as_deref()
            .is_some_and(|body| body.contains("B"))
    );
    assert_eq!(
        compressed.returned_tokens,
        ContextPacker::exact_tokens(&serde_json::to_string(&compressed)?)
            .map_err(std::io::Error::other)?
    );
    let first_inspection_page = index.inspect_compressed_files_page(
        &["src/a.rs".to_owned(), "src/b.rs".to_owned()],
        &[],
        0,
        1,
        8000,
    );
    assert_eq!(first_inspection_page.files.len(), 1);
    assert_eq!(first_inspection_page.next_offset, Some(1));
    let second_inspection_page = index.inspect_compressed_files_page(
        &["src/a.rs".to_owned(), "src/b.rs".to_owned()],
        &[],
        1,
        1,
        8000,
    );
    assert_eq!(second_inspection_page.files.len(), 1);
    assert_eq!(second_inspection_page.next_offset, None);

    wait_for_source_graph(&index);
    let blast = index.get_symbol_blast_radius("run_a");
    assert_eq!(blast.symbol, "run_a");
    assert!(!blast.declaring_files.is_empty());

    let path = index.find_architectural_path("run_a", "run_b");
    assert_eq!(path.from_symbol, "run_a");
    assert_eq!(path.to_symbol, "run_b");
    assert_eq!(path.status, "no_source_path");
    assert!(!path.import_fallback_files.is_empty());

    let hotspots = index.get_recent_hotspots();
    assert_eq!(hotspots.status, "no_git_history");
    assert!(hotspots.files.is_empty());
    assert_eq!(hotspots.window_commits, 0);

    let sample = root.join("src/a.rs");
    fs::write(&sample, "pub fn run_a_updated() { let _ = 1; }")?;
    let started = Instant::now();
    assert!(index.update_file(&sample));
    assert!(started.elapsed() < std::time::Duration::from_millis(5));

    let new_file = root.join("src/c.rs");
    fs::write(&new_file, "pub fn run_c() {}")?;
    assert!(index.update_file(&new_file));
    assert_eq!(
        index.get_repo_architecture(None, 8000)?.file_count,
        indexed_file_count + 1
    );

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn architecture_reports_file_roles_and_filters_nonproduction_rankings()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "flashmap-architecture-roles-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    fs::create_dir_all(root.join("tests"))?;
    fs::create_dir_all(root.join("vendor"))?;
    fs::write(
        root.join("src/main.rs"),
        "use crate::helper::Helper;\npub fn main_entry() -> Helper { Helper }\n",
    )?;
    fs::write(root.join("src/helper.rs"), "pub struct Helper;\n")?;
    fs::write(
        root.join("src/generated.rs"),
        "// Code generated by fixture. DO NOT EDIT.\npub fn generated() {}\n",
    )?;
    fs::write(root.join("tests/example.rs"), "pub fn test_entry() {}\n")?;
    fs::write(root.join("vendor/dep.rs"), "pub fn vendored_entry() {}\n")?;
    let index = RepositoryIndex::build(&root);

    let all_roles = index.get_repo_architecture(None, 8000)?;
    assert_eq!(
        all_roles.file_role_counts,
        BTreeMap::from([
            ("generated".to_owned(), 1),
            ("production".to_owned(), 2),
            ("test".to_owned(), 1),
            ("vendored".to_owned(), 1),
        ])
    );
    assert!(all_roles.ranked_file_details.iter().all(|detail| {
        detail.score_components.get("pagerank_centrality") == Some(&detail.score)
    }));

    let production_only = index.get_repo_architecture_page(ArchitecturePageRequest {
        focus_path: None,
        token_budget: 8000,
        module_offset: 0,
        module_limit: 0,
        ranked_file_offset: 0,
        ranked_file_limit: 25,
        file_filter: ArchitectureFileFilter {
            include_tests: false,
            include_generated: false,
            include_vendored: false,
        },
    })?;
    assert_eq!(production_only.total_ranked_files, 2);
    assert!(
        production_only
            .ranked_file_details
            .iter()
            .all(|detail| detail.file_role == "production")
    );

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn request_entrypoint_lookup_is_exact_and_reports_ambiguity()
-> Result<(), Box<dyn std::error::Error>> {
    let root =
        std::env::temp_dir().join(format!("flashmap-route-entrypoints-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("routes.go"),
        "package routes\ntype Router struct{}\ntype RouteBuilder struct{}\nfunc (r *Router) Handle(pattern string, handler any) {}\nfunc (r *Router) GET(pattern string) *RouteBuilder { return nil }\nfunc (r *Router) Route(route *RouteBuilder) {}\nfunc (r *RouteBuilder) To(handler any) *RouteBuilder { return nil }\nfunc List() {}\nfunc Create() {}\nfunc CreateAlt() {}\nfunc Wrap(next func()) func() { return next }\nfunc Register(r *Router) {\n r.Handle(\"GET /pods\", List)\n r.Handle(\"POST /pods\", Create)\n r.Handle(\"POST /pods\", CreateAlt)\n r.Handle(\"PUT /wrapped\", Wrap(Create))\n r.Handle(\"GET /closure\", func() {})\n r.Handle(\"GET /pods/{name}\", List)\n r.Handle(\"GET /api/:version/items\", List)\n r.Handle(\"GET /static/*filepath\", List)\n r.Get(\"/chi/pods/{name}\", List)\n r.Route(r.GET(\"/restful/pods\").To(List))\n}\nfunc (r *Router) Get(pattern string, handler any) {}\n",
    )?;
    let index = RepositoryIndex::build(&root);
    wait_for_source_graph(&index);

    let get = index.find_request_entrypoints(Some("get"), "/pods", 0, 10);
    assert_eq!(get.status, "found");
    assert_eq!(get.total_matches, 1);
    assert_eq!(
        get.matches[0]
            .handler
            .as_ref()
            .map(|handler| handler.name.as_str()),
        Some("List")
    );
    assert!(get.matches[0].evidence_path.ends_with("routes.go"));
    assert_eq!(get.matches[0].evidence_line, 13);

    let path_parameter = index.find_request_entrypoints(Some("GET"), "/pods/pod-123", 0, 10);
    assert_eq!(path_parameter.status, "found");
    assert_eq!(path_parameter.matches[0].route_path, "/pods/{name}");
    let colon_parameter = index.find_request_entrypoints(Some("GET"), "/api/v2/items", 0, 10);
    assert_eq!(colon_parameter.status, "found");
    let catch_all = index.find_request_entrypoints(Some("GET"), "/static/css/site.css", 0, 10);
    assert_eq!(catch_all.status, "found");
    let chi_route = index.find_request_entrypoints(Some("GET"), "/chi/pods/pod-123", 0, 10);
    assert_eq!(chi_route.status, "found");
    assert_eq!(
        chi_route.matches[0]
            .handler
            .as_ref()
            .map(|handler| handler.name.as_str()),
        Some("List")
    );
    let restful_route = index.find_request_entrypoints(Some("GET"), "/restful/pods", 0, 10);
    assert_eq!(restful_route.status, "found");
    assert_eq!(
        restful_route.matches[0]
            .handler
            .as_ref()
            .map(|handler| handler.name.as_str()),
        Some("List")
    );
    let wrong_depth = index.find_request_entrypoints(Some("GET"), "/pods/pod-123/extra", 0, 10);
    assert_eq!(wrong_depth.status, "not_found");

    let wrapped = index.find_request_entrypoints(Some("PUT"), "/wrapped", 0, 10);
    assert_eq!(wrapped.status, "found");
    assert_eq!(
        wrapped.matches[0]
            .handler
            .as_ref()
            .map(|handler| handler.name.as_str()),
        Some("Wrap")
    );
    let unresolved = index.find_request_entrypoints(Some("GET"), "/closure", 0, 10);
    assert_eq!(unresolved.status, "unresolved_handler");
    assert!(unresolved.matches[0].handler.is_none());

    let post = index.find_request_entrypoints(Some("POST"), "/pods", 0, 1);
    assert_eq!(post.status, "ambiguous");
    assert_eq!(post.total_matches, 2);
    assert!(post.truncated);
    assert_eq!(post.next_offset, Some(1));

    let missing = index.find_request_entrypoints(Some("DELETE"), "/pods", 0, 10);
    assert_eq!(missing.status, "not_found");
    let partial = RepositoryIndex::build_with_source_graph_budget(
        &root,
        std::time::Duration::ZERO,
        usize::MAX,
    );
    let missing_from_partial = partial.find_request_entrypoints(Some("POST"), "/pods", 0, 10);
    assert_eq!(missing_from_partial.status, "not_found_in_partial_graph");
    assert!(missing_from_partial.diagnostics.retry_appropriate);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn traces_go_symbols_through_a_shared_imported_package() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("flashmap-go-queries-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("pkg/handlers"))?;
    fs::create_dir_all(root.join("staging/src/k8s.io/apiserver/pkg/registry/rest"))?;
    fs::create_dir_all(root.join("staging/src/k8s.io/apiserver/pkg/registry/generic/registry"))?;
    fs::write(
        root.join("pkg/handlers/create.go"),
        "package handlers\nimport \"k8s.io/apiserver/pkg/registry/rest\"\nfunc CreateResource(storage rest.Storage) {}",
    )?;
    fs::write(
        root.join("staging/src/k8s.io/apiserver/pkg/registry/rest/rest.go"),
        "package rest\ntype Storage interface {}",
    )?;
    fs::write(
        root.join("staging/src/k8s.io/apiserver/pkg/registry/generic/registry/store.go"),
        "package registry\nimport \"k8s.io/apiserver/pkg/registry/rest\"\ntype Store struct{}\nfunc (s *Store) Create(storage rest.Storage) {}",
    )?;

    let index = RepositoryIndex::build(&root);
    wait_for_source_graph(&index);
    let path = index.find_architectural_path("CreateResource", "Store.Create");
    assert_eq!(path.status, "no_source_path", "{path:?}");
    assert!(path.files.is_empty());
    assert_eq!(path.import_fallback_files.len(), 3);
    assert!(
        path.import_fallback_files
            .iter()
            .any(|file| file.ends_with("/rest/rest.go"))
    );
    assert!(path.steps.is_empty());
    assert_eq!(path.import_fallback_steps.len(), 2);
    assert!(
        path.import_fallback_steps
            .iter()
            .any(|step| step.direction == "reverse_import_dependency")
    );
    assert!(
        path.unresolved_transitions
            .iter()
            .any(|message| message.contains("imports are not call transitions"))
    );

    let blast = index.get_symbol_blast_radius("Storage");
    assert!(
        blast
            .declaring_files
            .iter()
            .any(|file| file.ends_with("/rest/rest.go"))
    );
    assert_eq!(blast.direct_total, Some(0));
    assert!(
        blast
            .lexical_only_matches
            .iter()
            .any(|file| file.path.ends_with("/pkg/handlers/create.go")),
        "{blast:?}"
    );
    assert!(
        blast
            .graph_scope
            .contains("Lexical-only matches are low confidence")
    );

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn traces_go_registration_and_calls_but_stops_at_unresolved_interface_dispatch()
-> Result<(), Box<dyn std::error::Error>> {
    let root =
        std::env::temp_dir().join(format!("flashmap-go-relationships-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("flow.go"),
        "package api\n\
         type Storage interface { Create() }\n\
         type Store struct{}\n\
         func (s *Store) Create() {}\n\
         type Router interface { Handle(string, any) }\n\
         func Register(router Router, storage Storage) { router.Handle(\"/pods\", handler); _ = storage }\n\
         func handler(storage Storage) { adapter(storage) }\n\
         func adapter(storage Storage) { storage.Create() }\n",
    )?;

    let index = RepositoryIndex::build(&root);
    wait_for_source_graph(&index);
    let path = index.find_architectural_path("Register", "Store.Create");
    assert_eq!(path.status, "no_source_path", "{path:?}");
    assert_eq!(path.path_kind, "partial_source_relationships");
    assert!(
        path.steps
            .iter()
            .any(|step| step.edge_type == "route_registration")
    );
    assert!(path.steps.iter().any(|step| step.edge_type == "call"));
    assert!(
        path.steps
            .iter()
            .any(|step| { step.edge_type == "interface_dispatch" && !step.resolved })
    );
    assert!(
        path.unresolved_boundaries.iter().any(|boundary| {
            boundary.kind == "interface_dispatch"
                && boundary
                    .candidates
                    .iter()
                    .any(|candidate| candidate.ends_with("Store.Create"))
        }),
        "{path:?}"
    );
    assert!(path.import_fallback_steps.is_empty());

    let blast = index.get_symbol_blast_radius("Store.Create");
    assert_eq!(blast.resolved_caller_count, Some(0));
    assert_eq!(blast.implementer_count, Some(1));
    assert_eq!(
        blast.implementers[0].confidence.as_deref(),
        Some("candidate_not_verified")
    );

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn resolves_go_calls_across_imports_and_static_receivers() -> Result<(), Box<dyn std::error::Error>>
{
    let root =
        std::env::temp_dir().join(format!("flashmap-go-resolved-calls-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("pkg/a"))?;
    fs::create_dir_all(root.join("pkg/b"))?;
    fs::write(root.join("go.mod"), "module example.com/flash\n")?;
    fs::write(
        root.join("pkg/a/a.go"),
        "package a\nimport \"example.com/flash/pkg/b\"\nfunc Start() { b.Finish() }\n",
    )?;
    fs::write(
        root.join("pkg/b/b.go"),
        "package b\nfunc Finish() {}\ntype Store struct{}\nfunc (s *Store) Create() {}\nfunc (s *Store) Run() { s.Create() }\n",
    )?;

    let index = RepositoryIndex::build(&root);
    wait_for_source_graph(&index);
    let imported_call = index.find_architectural_path("Start", "Finish");
    assert_eq!(imported_call.status, "found", "{imported_call:?}");
    assert_eq!(imported_call.steps[0].edge_type, "call");
    assert!(imported_call.steps[0].resolved);
    assert!(imported_call.steps[0].evidence_line.is_some());

    let method_call = index.find_architectural_path("Store.Run", "Store.Create");
    assert_eq!(method_call.status, "found", "{method_call:?}");
    assert_eq!(method_call.steps[0].confidence, "static_receiver_type");

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn reports_callback_wrappers_as_unresolved_boundaries() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "flashmap-go-wrapper-boundary-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("flow.go"),
        "package api\n\
         type Router interface { To(any) }\n\
         func Register(router Router) { router.To(adapt(handler)) }\n\
         func adapt(next func()) {}\n\
         func handler() {}\n",
    )?;

    let index = RepositoryIndex::build(&root);
    wait_for_source_graph(&index);
    let path = index.find_architectural_path("Register", "handler");
    assert_eq!(path.status, "no_source_path");
    assert_eq!(path.path_kind, "partial_source_relationships");
    assert!(
        path.steps
            .iter()
            .any(|step| step.edge_type == "route_registration"),
        "{path:?}"
    );
    assert!(
        path.steps
            .iter()
            .any(|step| step.edge_type == "wrapper" && !step.resolved),
        "{path:?}"
    );
    assert!(path.unresolved_boundaries.iter().any(|boundary| {
        boundary.kind == "wrapper" && boundary.confidence.contains("not_verified")
    }));

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn file_qualified_symbols_disambiguate_and_report_resolution()
-> Result<(), Box<dyn std::error::Error>> {
    let root =
        std::env::temp_dir().join(format!("flashmap-qualified-symbols-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    fs::write(root.join("src/one.go"), "package sample\nfunc Create() {}")?;
    fs::write(root.join("src/two.go"), "package sample\nfunc Create() {}")?;
    fs::write(
        root.join("src/finish.go"),
        "package sample\nfunc Finish() {}",
    )?;

    let index = RepositoryIndex::build(&root);
    let blast = index.get_symbol_blast_radius("src/one.go::Create");
    assert_eq!(blast.resolution_status, "resolved");
    assert_eq!(blast.resolved_declarations.len(), 1);
    assert!(blast.resolved_declarations[0].path.ends_with("/src/one.go"));

    let path = index.find_architectural_path("Create", "Finish");
    assert_eq!(path.status, "ambiguous");
    assert_eq!(path.from_resolution.matches.len(), 2);
    assert!(path.files.is_empty());
    assert!(path.steps.is_empty());

    let path = index.find_architectural_path("src/one.go::Create", "src/finish.go::Finish");
    assert_eq!(path.from_resolution.status, "resolved");
    assert_eq!(path.to_resolution.status, "resolved");

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn architecture_is_focused_and_respects_the_token_budget() -> Result<(), Box<dyn std::error::Error>>
{
    let root = std::env::temp_dir().join(format!(
        "flashmap-architecture-budget-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    fs::write(root.join("src/a.rs"), "pub fn one() {}")?;
    fs::write(root.join("src/b.rs"), "pub fn two() {}")?;
    let index = RepositoryIndex::build(&root);
    let focused = index.get_repo_architecture(Some("src/a.rs"), 256)?;
    assert_eq!(focused.scope, "src/a.rs");
    assert_eq!(focused.file_count, 1);
    assert!(focused.returned_tokens <= focused.token_budget);
    assert!(focused.evidence.indexed_at_unix_ms > 0);
    assert_eq!(focused.evidence.revision_status, "unavailable");

    let tiny_budget = index.get_repo_architecture(Some("src"), 1)?;
    assert_eq!(tiny_budget.budget_status, "metadata_exceeds_budget");
    assert!(tiny_budget.modules.is_empty());
    assert!(tiny_budget.ranked_files.is_empty());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn blast_radius_separates_lexical_and_import_dependents_by_file_kind()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "flashmap-blast-radius-evidence-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    for path in ["src", "tests", "vendor", "generated"] {
        fs::create_dir_all(root.join(path))?;
    }
    fs::write(root.join("src/a.rs"), "pub fn run_shared() {}")?;
    fs::write(
        root.join("src/b.rs"),
        "use crate::a;\npub fn run_b() { run_shared(); }",
    )?;
    fs::write(
        root.join("src/c.rs"),
        "use crate::b;\npub fn run_c() { run_b(); }",
    )?;
    fs::write(
        root.join("tests/use.rs"),
        "use crate::a;\nfn test_use() { run_shared(); }",
    )?;
    fs::write(
        root.join("vendor/copy.rs"),
        "use crate::a;\npub fn vendor_use() { run_shared(); }",
    )?;
    fs::write(
        root.join("generated/bindings.rs"),
        "// generated file\nuse crate::a;\npub fn generated_use() { run_shared(); }",
    )?;

    let index = RepositoryIndex::build(&root);
    wait_for_source_graph(&index);
    let blast = index.get_symbol_blast_radius("src/a.rs::run_shared");
    assert_eq!(blast.direct_total, Some(0));
    assert_eq!(blast.lexical_only_match_count, 2);
    assert_eq!(blast.reverse_import_dependent_count, 3);
    assert_eq!(
        blast.impact_breakdown["lexical_only_matches"]["generated"],
        1
    );
    assert_eq!(
        blast.impact_breakdown["lexical_only_matches"]["vendored"],
        1
    );
    assert_eq!(
        blast.impact_breakdown["reverse_import_dependents"]["generated"],
        1
    );
    assert_eq!(
        blast.impact_breakdown["reverse_import_dependents"]["vendored"],
        1
    );
    assert_eq!(blast.excluded_generated_count, 1);
    assert_eq!(blast.excluded_vendored_count, 1);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn incomplete_source_graph_never_reports_zero_callers_as_complete()
-> Result<(), Box<dyn std::error::Error>> {
    let root =
        std::env::temp_dir().join(format!("flashmap-incomplete-blast-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    fs::write(root.join("src/target.rs"), "pub fn Target() {}")?;
    let index =
        RepositoryIndex::build_with_source_graph_budget(&root, Duration::from_secs(30), 50_000);
    let graph = SourceGraph {
        build_status: "time_budget_exceeded".to_owned(),
        indexed_go_files: 1253,
        total_go_files: 18_381,
        elapsed_ms: 5_000,
        ..SourceGraph::default()
    };
    assert!(index.set_source_graph_for_test(graph));

    let blast = index.get_symbol_blast_radius("Target");
    assert_eq!(blast.impact_status, "incomplete_source_graph");
    assert_eq!(blast.resolved_caller_count, None);
    assert_eq!(blast.implementer_count, None);
    assert_eq!(
        blast.category_completeness["resolved_callers"],
        "incomplete_source_graph"
    );
    assert_eq!(blast.diagnostics.indexed_go_files, 1253);
    assert_eq!(blast.diagnostics.total_go_files, 18_381);
    assert!(blast.diagnostics.missing_edges_may_change_result);
    assert_eq!(blast.diagnostics.source_graph_budget_ms, Some(30_000));
    assert_eq!(blast.diagnostics.source_graph_max_files, 50_000);
    assert!(
        blast
            .diagnostics
            .retry_guidance
            .contains("absolute safety ceiling")
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn source_graph_configuration_limits_control_checkpoint_cadence()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!(
        "flashmap-source-graph-limit-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    fs::write(
        root.join("src/a.go"),
        "package api\nfunc Start() { Target() }\n",
    )?;
    fs::write(root.join("src/b.go"), "package api\nfunc Target() {}\n")?;

    let index = RepositoryIndex::build_with_source_graph_budget(&root, Duration::from_secs(5), 1);
    wait_for_source_graph(&index);
    let blast = index.get_symbol_blast_radius("Target");

    assert_eq!(blast.diagnostics.status, "complete");
    assert_eq!(blast.diagnostics.coverage_status, "complete");
    assert_eq!(blast.diagnostics.indexed_source_files, 2);
    assert_eq!(blast.diagnostics.total_source_files, 2);
    assert_eq!(blast.diagnostics.source_graph_budget_ms, Some(5_000));
    assert_eq!(blast.diagnostics.source_graph_max_files, 1);
    assert_eq!(blast.diagnostics.source_graph_hard_budget_ms, 300_000);
    assert_eq!(blast.diagnostics.source_graph_hard_max_files, 200_000);
    assert_eq!(
        blast.diagnostics.source_graph_budget_mode,
        "checkpoint_slice"
    );
    assert!(!blast.diagnostics.missing_edges_may_change_result);
    assert!(!blast.diagnostics.retry_appropriate);
    assert!(blast.diagnostics.partial_reason.is_none());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn source_graph_environment_limits_validate_and_cap_values() {
    let mut warnings = Vec::new();
    assert_eq!(
        parse_source_graph_limit("GRAPH_LIMIT", "12000", 30_000, 300_000, &mut warnings),
        12_000
    );
    assert!(warnings.is_empty());

    assert_eq!(
        parse_source_graph_limit("GRAPH_LIMIT", "999999", 30_000, 300_000, &mut warnings),
        300_000
    );
    assert!(
        warnings
            .last()
            .is_some_and(|warning| warning.contains("maximum"))
    );

    assert_eq!(
        parse_source_graph_limit("GRAPH_LIMIT", "invalid", 30_000, 300_000, &mut warnings),
        30_000
    );
    assert!(
        warnings
            .last()
            .is_some_and(|warning| warning.contains("positive integer"))
    );
}

#[test]
fn incomplete_trace_returns_the_last_source_backed_segment()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("flashmap-partial-trace-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("flow.go"),
        "package api\nfunc Start() { Middle() }\nfunc Middle() {}\nfunc Target() {}\n",
    )?;
    fs::write(root.join("other.go"), "package api\nfunc Other() {}\n")?;
    let index = RepositoryIndex::build(&root);
    let mut graph = SourceGraph::build(&index.root, &index.files, &index.dependency_index);
    graph.build_status = "time_budget_exceeded".to_owned();
    graph.indexed_go_files = 1;
    graph.total_go_files = 2;
    graph.elapsed_ms = 5_000;
    assert!(index.set_source_graph_for_test(graph));

    let trace = index.find_architectural_path("Start", "Target");
    assert_eq!(trace.status, "no_source_path_with_incomplete_graph");
    assert_eq!(trace.path_kind, "partial_source_graph");
    assert_eq!(trace.steps.len(), 1);
    assert_eq!(trace.steps[0].edge_type, "call");
    assert!(trace.steps[0].resolved);
    assert!(trace.steps[0].evidence_line.is_some());
    assert_eq!(trace.diagnostics.coverage_status, "partial");
    assert!(trace.diagnostics.missing_edges_may_change_result);
    assert!(
        trace
            .unresolved_transitions
            .iter()
            .any(|message| message.contains("Partial trace stops after source-backed"))
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn blast_radius_results_are_ranked_and_pageable() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("flashmap-blast-pages-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    fs::write(root.join("target.go"), "package main\nfunc Target() {}\n")?;
    for index in 0..12 {
        fs::write(
            root.join(format!("caller{index}.go")),
            format!("package main\nfunc Caller{index}() {{ Target() }}\n"),
        )?;
    }
    let index = RepositoryIndex::build(&root);
    wait_for_source_graph(&index);

    let first = index.get_symbol_blast_radius_page("Target", 0, 3);
    assert_eq!(first.impact_status, "complete");
    assert_eq!(first.resolved_callers.len(), 3);
    assert_eq!(first.page_offset, 0);
    assert_eq!(first.page_limit, 3);
    assert_eq!(first.next_offset, Some(3));
    assert_eq!(first.resolved_caller_count, Some(12));

    let second = index.get_symbol_blast_radius_page("Target", 3, 3);
    assert_eq!(second.resolved_callers.len(), 3);
    assert_eq!(second.page_offset, 3);
    assert_eq!(second.next_offset, Some(6));
    assert_ne!(
        first.resolved_callers[0].path,
        second.resolved_callers[0].path
    );
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn hotspot_report_explains_a_git_history_without_qualifying_source_files()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("flashmap-hotspot-status-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root)?;
    let repository = git2::Repository::init(&root)?;
    let signature = git2::Signature::now("FlashMap Test", "test@example.invalid")?;

    fs::write(root.join("README.md"), "first\n")?;
    let mut index = repository.index()?;
    index.add_path(std::path::Path::new("README.md"))?;
    index.write()?;
    let first_tree = repository.find_tree(index.write_tree()?)?;
    let first = repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "initial",
        &first_tree,
        &[],
    )?;

    fs::write(root.join("README.md"), "second\n")?;
    index.add_path(std::path::Path::new("README.md"))?;
    index.write()?;
    let second_tree = repository.find_tree(index.write_tree()?)?;
    let parent = repository.find_commit(first)?;
    repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "documentation only",
        &second_tree,
        &[&parent],
    )?;

    let index = RepositoryIndex::build(&root);
    let hotspots = index.get_recent_hotspots();
    assert_eq!(hotspots.status, "no_qualifying_files");
    assert_eq!(hotspots.analyzed_commits, 2);
    assert_eq!(hotspots.window_commits, 2);
    assert!(hotspots.window_base_revision.is_some());
    assert!(hotspots.head_revision.is_some());
    assert_eq!(hotspots.index_revision_status, "clean");
    assert_eq!(hotspots.history_confidence, "sparse");
    assert_eq!(
        hotspots.index_confidence,
        "indexed_revision_matches_checkout"
    );
    assert!(hotspots.files.is_empty());
    assert!(hotspots.evidence.revision.is_some());
    assert_eq!(hotspots.evidence.revision_status, "clean");
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn hotspot_ranking_confidence_components_and_100_commit_window_are_explicit()
-> Result<(), Box<dyn std::error::Error>> {
    for (commit_count, confidence) in [(9, "limited"), (10, "sampled"), (100, "sampled")] {
        let (root, first_revision, head_revision) = create_hotspot_history(commit_count)?;
        let index = RepositoryIndex::build(&root);
        let first = index.get_recent_hotspots_scoped_page(&[], &[], false, false, 0, 1);
        assert_eq!(first.status, "files_found");
        assert_eq!(first.analyzed_commits, commit_count);
        assert_eq!(first.window_commits, commit_count);
        assert_eq!(
            first.history_confidence,
            if commit_count < 10 {
                "sparse"
            } else {
                "sampled"
            }
        );
        assert_eq!(first.ranking_confidence, confidence);
        assert!(first.ranking_note.contains(&commit_count.to_string()));
        assert_eq!(first.head_revision.as_deref(), Some(head_revision.as_str()));
        assert_eq!(
            first.window_base_revision.as_deref(),
            Some(first_revision.as_str())
        );
        assert_eq!(first.index_confidence, "indexed_revision_matches_checkout");
        assert_eq!(first.total_files, 2);
        assert_eq!(first.files.len(), 1);
        assert!(first.truncated);
        assert_eq!(first.next_offset, Some(1));
        assert_eq!(first.files[0].changed_commit_component, commit_count);
        assert_eq!(
            first.files[0].score,
            first.files[0].centrality_component + first.files[0].changed_commit_component as f64
        );
        assert!(first.files[0].path.ends_with("/src/a.rs"));

        let second = index.get_recent_hotspots_scoped_page(&[], &[], false, false, 1, 1);
        assert_eq!(second.files.len(), 1);
        assert!(second.files[0].path.ends_with("/src/b.rs"));
        assert_eq!(second.next_offset, None);
        assert!(!second.truncated);
        fs::remove_dir_all(root)?;
    }
    Ok(())
}

#[test]
fn hotspot_reports_scope_paths_and_excludes_generated_and_vendored_files()
-> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("flashmap-hotspot-scope-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for directory in ["src", "generated", "vendor"] {
        fs::create_dir_all(root.join(directory))?;
    }
    let repository = git2::Repository::init(&root)?;
    let signature = git2::Signature::now("FlashMap Test", "test@example.invalid")?;
    for (path, contents) in [
        ("src/target.rs", "pub fn target() {}\n"),
        (
            "generated/bindings.rs",
            "// generated\npub fn generated() {}\n",
        ),
        ("vendor/dependency.rs", "pub fn dependency() {}\n"),
    ] {
        fs::write(root.join(path), contents)?;
    }
    let mut git_index = repository.index()?;
    for path in [
        "src/target.rs",
        "generated/bindings.rs",
        "vendor/dependency.rs",
    ] {
        git_index.add_path(std::path::Path::new(path))?;
    }
    git_index.write()?;
    let tree = repository.find_tree(git_index.write_tree()?)?;
    repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "initial source files",
        &tree,
        &[],
    )?;
    fs::write(
        root.join("src/target.rs"),
        "pub fn target() { let _ = 1; }\n",
    )?;

    let index = RepositoryIndex::build(&root);
    let scoped = index.get_recent_hotspots_scoped(&["src".to_owned()], &[], false, false);
    assert_eq!(scoped.scope_resolution_status, "matched");
    assert_eq!(scoped.files.len(), 1);
    assert!(scoped.files[0].path.ends_with("/src/target.rs"));

    let symbol_scoped = index.get_recent_hotspots_scoped(&[], &["target".to_owned()], false, false);
    assert_eq!(symbol_scoped.scope_resolution_status, "matched");
    assert_eq!(symbol_scoped.files.len(), 1);
    assert!(symbol_scoped.files[0].path.ends_with("/src/target.rs"));

    let default = index.get_recent_hotspots_scoped(&[], &[], false, false);
    assert_eq!(default.files.len(), 1);
    assert_eq!(default.excluded_generated_count, 1);
    assert_eq!(default.excluded_vendored_count, 1);
    assert_eq!(default.index_revision_status, "dirty");
    assert!(default.index_confidence.contains("dirty_checkout"));

    let inclusive = index.get_recent_hotspots_scoped(&[], &[], true, true);
    assert_eq!(inclusive.files.len(), 3);
    assert_eq!(inclusive.total_files, 3);
    let first_page = index.get_recent_hotspots_scoped_page(&[], &[], true, true, 0, 2);
    assert_eq!(first_page.files.len(), 2);
    assert_eq!(first_page.next_offset, Some(2));
    assert!(first_page.truncated);
    let second_page = index.get_recent_hotspots_scoped_page(&[], &[], true, true, 2, 2);
    assert_eq!(second_page.files.len(), 1);
    assert_eq!(second_page.next_offset, None);
    assert!(!second_page.truncated);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn architecture_rejects_scopes_outside_the_repository() -> Result<(), Box<dyn std::error::Error>> {
    let root = temporary_repository()?;
    let index = RepositoryIndex::build(&root);
    let outside = root.join("../another-repository");

    let absolute =
        index.get_repo_architecture(Some(outside.to_str().ok_or("invalid path")?), 8000)?;
    assert_eq!(absolute.scope_resolution_status, "scope_outside_root");
    assert_eq!(absolute.file_count, 0);
    assert!(
        absolute
            .scope_error
            .as_deref()
            .is_some_and(|error| error.contains("indexed repository root"))
    );

    let traversal = index.get_repo_architecture(Some("../another-repository"), 8000)?;
    assert_eq!(traversal.scope_resolution_status, "scope_outside_root");
    assert!(traversal.scope_error.is_some());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn inspection_reports_truncated_and_unavailable_bodies() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("flashmap-body-limits-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src"))?;
    let long_body = format!("pub fn large() {{ let _ = \"{}\"; }}", "x".repeat(5000));
    fs::write(root.join("src/large.rs"), long_body)?;
    let index = RepositoryIndex::build(&root);

    let inspection = index.inspect_compressed_files(
        &["src/large.rs".to_owned()],
        &["large".to_owned(), "not_found".to_owned()],
    );
    assert_eq!(inspection.files[0].requested_bodies[0].status, "truncated");
    assert_eq!(
        inspection.files[0].requested_bodies[0]
            .body
            .as_ref()
            .map(|body| body.chars().count()),
        Some(4000)
    );
    assert_eq!(inspection.files[0].requested_bodies[1].status, "not_found");

    let oversized_missing_path = "missing/".to_owned() + &"x".repeat(10_000);
    let bounded = index.inspect_compressed_files_page(&[oversized_missing_path], &[], 0, 1, 256);
    assert!(bounded.returned_tokens <= bounded.token_budget);
    assert_eq!(
        bounded.returned_tokens,
        ContextPacker::exact_tokens(&serde_json::to_string(&bounded)?)
            .map_err(std::io::Error::other)?
    );
    assert!(bounded.returned_bytes <= bounded.response_byte_budget);
    assert_eq!(
        bounded.returned_bytes,
        serde_json::to_string(&bounded)?.len()
    );
    assert!(bounded.truncated);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn inspection_suggests_root_correct_paths_and_pages_requested_bodies()
-> Result<(), Box<dyn std::error::Error>> {
    let root =
        std::env::temp_dir().join(format!("flashmap-inspection-pages-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("pkg/registry/core/pod"))?;
    let lines = (0..120)
        .map(|line| format!("    let value_{line} = {line};"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        root.join("pkg/registry/core/pod/storage.rs"),
        format!("pub fn NewStorage() {{\n{lines}\n}}\n"),
    )?;
    let index = RepositoryIndex::build(&root);

    let missing = index.inspect_compressed_files(
        &["staging/src/k8s.io/apiserver/pkg/registry/core/pod/storage.rs".to_owned()],
        &[],
    );
    assert_eq!(missing.missing_path_count, 1);
    assert_eq!(
        missing.suggested_paths["staging/src/k8s.io/apiserver/pkg/registry/core/pod/storage.rs"],
        ["pkg/registry/core/pod/storage.rs"]
    );
    let missing_directory = index.inspect_compressed_files(
        &["staging/src/k8s.io/apiserver/pkg/registry/core/pod".to_owned()],
        &[],
    );
    assert_eq!(
        missing_directory.suggested_paths["staging/src/k8s.io/apiserver/pkg/registry/core/pod"],
        ["pkg/registry/core/pod/storage.rs"]
    );

    let unavailable_body = index.inspect_compressed_files(
        &["pkg/registry/core/pod/storage.rs".to_owned()],
        &["NewREST".to_owned()],
    );
    assert_eq!(
        unavailable_body.files[0].requested_bodies[0].status,
        "not_found"
    );
    assert!(
        unavailable_body.files[0].requested_bodies[0]
            .available_declarations
            .iter()
            .any(|declaration| declaration.contains("NewStorage"))
    );
    assert_eq!(
        unavailable_body.files[0].requested_bodies[0].available_declarations_count,
        1
    );
    assert!(!unavailable_body.files[0].requested_bodies[0].available_declarations_truncated);

    let first_page = index.inspect_compressed_files_page_with_body_range(
        &["pkg/registry/core/pod/storage.rs".to_owned()],
        &["NewStorage".to_owned()],
        0,
        1,
        8000,
        BodyRange {
            char_offset: 0,
            char_limit: 100,
        },
    );
    let body = &first_page.files[0].requested_bodies[0];
    assert_eq!(body.status, "truncated");
    assert_eq!(body.body_char_offset, 0);
    let next_offset = body
        .next_body_char_offset
        .ok_or("missing body continuation")?;

    let next_page = index.inspect_compressed_files_page_with_body_range(
        &["pkg/registry/core/pod/storage.rs".to_owned()],
        &["NewStorage".to_owned()],
        0,
        1,
        8000,
        BodyRange {
            char_offset: next_offset,
            char_limit: 100,
        },
    );
    assert_eq!(
        next_page.files[0].requested_bodies[0].body_char_offset,
        next_offset
    );
    assert!(
        next_page.files[0].requested_bodies[0]
            .body
            .as_deref()
            .is_some_and(|body| !body.is_empty())
    );
    fs::remove_dir_all(root)?;
    Ok(())
}
