use super::*;

#[test]
fn resolves_go_package_imports_to_internal_files() {
    let root = Path::new("/repo");
    let files = BTreeMap::from([
        (
            "/repo/staging/src/k8s.io/apiserver/pkg/registry/rest/rest.go".to_owned(),
            SourceFile {
                path: "/repo/staging/src/k8s.io/apiserver/pkg/registry/rest/rest.go".to_owned(),
                language: Some(Language::Go),
                source: "package rest".to_owned(),
            },
        ),
        (
            "/repo/pkg/handlers/create.go".to_owned(),
            SourceFile {
                path: "/repo/pkg/handlers/create.go".to_owned(),
                language: Some(Language::Go),
                source: "package handlers".to_owned(),
            },
        ),
    ]);
    let index = DependencyIndex::new(root, &files);
    let resolved = index.resolve(
        root,
        "/repo/pkg/handlers/create.go",
        Some(Language::Go),
        "k8s.io/apiserver/pkg/registry/rest",
    );
    assert_eq!(
        resolved,
        vec!["/repo/staging/src/k8s.io/apiserver/pkg/registry/rest/rest.go"]
    );
}

#[test]
fn does_not_guess_external_go_imports_by_package_basename() {
    let root = Path::new("/repo");
    let files = BTreeMap::from([(
        "/repo/internal/rest/rest.go".to_owned(),
        SourceFile {
            path: "/repo/internal/rest/rest.go".to_owned(),
            language: Some(Language::Go),
            source: "package rest".to_owned(),
        },
    )]);
    let index = DependencyIndex::new(root, &files);
    assert!(
        index
            .resolve(
                root,
                "/repo/internal/handlers.go",
                Some(Language::Go),
                "example.com/external/rest",
            )
            .is_empty()
    );
    assert!(
        index
            .resolve(
                root,
                "/repo/internal/handlers.go",
                Some(Language::Go),
                "time"
            )
            .is_empty()
    );
}

#[test]
fn resolves_imports_through_the_root_go_module() -> Result<(), std::io::Error> {
    let root = std::env::temp_dir().join(format!("flashmap-go-module-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("pkg/local"))?;
    std::fs::write(root.join("go.mod"), "module example.com/project\n")?;
    let source_path = normalize_path(&root.join("pkg/local/file.go"));
    let files = BTreeMap::from([(
        source_path.clone(),
        SourceFile {
            path: source_path.clone(),
            language: Some(Language::Go),
            source: "package local".to_owned(),
        },
    )]);
    let index = DependencyIndex::new(&root, &files);

    assert_eq!(
        index.resolve(
            &root,
            &normalize_path(&root.join("handlers.go")),
            Some(Language::Go),
            "example.com/project/pkg/local",
        ),
        vec![source_path]
    );
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn extracts_grouped_go_imports_and_rust_uses() {
    assert_eq!(
        imports(
            Some(Language::Go),
            "import (\n  \"context\"\n  \"k8s.io/apiserver/pkg/registry/rest\"\n)"
        ),
        vec![
            "context".to_owned(),
            "k8s.io/apiserver/pkg/registry/rest".to_owned()
        ]
    );
    assert_eq!(
        imports(Some(Language::Rust), "use crate::storage::Store;"),
        vec!["crate::storage::Store".to_owned()]
    );
}
