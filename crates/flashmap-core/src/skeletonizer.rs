use std::collections::BTreeSet;
use thiserror::Error;
use tree_sitter::{Language as TsLanguage, Node, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Language {
    Rust,
    Swift,
    TypeScript,
    JavaScript,
    Python,
    Go,
    C,
    Cpp,
    Java,
    Kotlin,
    CSharp,
    Ruby,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skeleton {
    pub imports: Vec<String>,
    pub exports: Vec<String>,
    pub declarations: Vec<String>,
}

#[derive(Debug, Error)]
pub enum SkeletonError {
    #[error("tree-sitter could not set the grammar for {0:?}")]
    Grammar(Language),
    #[error("tree-sitter could not parse source")]
    Parse,
}

pub struct Skeletonizer {
    parser: Parser,
}

impl Skeletonizer {
    pub fn new(language: Language) -> Result<Self, SkeletonError> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_language(language)?)
            .map_err(|_| SkeletonError::Grammar(language))?;
        Ok(Self { parser })
    }

    pub fn skeleton(&mut self, source: &str) -> Result<Skeleton, SkeletonError> {
        let tree = self
            .parser
            .parse(source, None)
            .ok_or(SkeletonError::Parse)?;
        let mut imports = BTreeSet::new();
        let mut exports = BTreeSet::new();
        let mut declarations = BTreeSet::new();
        collect_nodes(
            tree.root_node(),
            source.as_bytes(),
            &mut imports,
            &mut exports,
            &mut declarations,
        );
        Ok(Skeleton {
            imports: imports.into_iter().collect(),
            exports: exports.into_iter().collect(),
            declarations: declarations.into_iter().collect(),
        })
    }

    pub(crate) fn requested_bodies(
        &mut self,
        source: &str,
        requested: &[String],
    ) -> Result<Vec<(String, String, Option<String>)>, SkeletonError> {
        let tree = self
            .parser
            .parse(source, None)
            .ok_or(SkeletonError::Parse)?;
        let mut matches = BTreeSet::new();
        let mut bodies = Vec::new();
        collect_requested_bodies(
            tree.root_node(),
            source.as_bytes(),
            requested,
            &mut matches,
            &mut bodies,
        );
        Ok(bodies)
    }
}

fn tree_sitter_language(language: Language) -> Result<TsLanguage, SkeletonError> {
    let result = match language {
        Language::Rust => tree_sitter_rust::language(),
        Language::Swift => tree_sitter_swift::language(),
        Language::TypeScript | Language::JavaScript => {
            tree_sitter_typescript::language_typescript()
        }
        Language::Python => tree_sitter_python::language(),
        Language::Go => tree_sitter_go::language(),
        Language::C => tree_sitter_c::language(),
        Language::Cpp => tree_sitter_cpp::language(),
        Language::Java => tree_sitter_java::language(),
        Language::Kotlin => return Err(SkeletonError::Grammar(language)),
        Language::CSharp => tree_sitter_c_sharp::language(),
        Language::Ruby => tree_sitter_ruby::language(),
    };
    Ok(result)
}

fn node_text(node: Node<'_>, source: &[u8]) -> Option<String> {
    node.utf8_text(source).ok().map(ToOwned::to_owned)
}

fn is_import_kind(kind: &str) -> bool {
    matches!(
        kind,
        "use_declaration"
            | "import_declaration"
            | "import_statement"
            | "import_spec"
            | "import"
            | "package_clause"
            | "require"
    )
}

fn is_export_kind(kind: &str) -> bool {
    matches!(kind, "export_statement" | "export_specifier")
}

fn is_declaration_kind(kind: &str) -> bool {
    matches!(
        kind,
        "struct_item"
            | "enum_item"
            | "impl_item"
            | "trait_item"
            | "type_item"
            | "function_item"
            | "class_declaration"
            | "class_specifier"
            | "interface_declaration"
            | "object_declaration"
            | "function_declaration"
            | "method_declaration"
            | "method_definition"
            | "abstract_method"
            | "type_alias"
            | "type_definition"
            | "type_declaration"
            | "type_spec"
            | "namespace_declaration"
            | "module"
    )
}

fn collect_nodes(
    node: Node<'_>,
    source: &[u8],
    imports: &mut BTreeSet<String>,
    exports: &mut BTreeSet<String>,
    declarations: &mut BTreeSet<String>,
) {
    let kind = node.kind();
    if is_import_kind(kind) {
        if let Some(text) = node_text(node, source) {
            imports.insert(text.lines().next().unwrap_or(&text).trim().to_owned());
        }
    } else if is_export_kind(kind) {
        if let Some(text) = node_text(node, source) {
            exports.insert(text.lines().next().unwrap_or(&text).trim().to_owned());
        }
    } else if is_declaration_kind(kind) {
        if let Some(text) = node_text(node, source) {
            declarations.insert(declaration_skeleton(node, &text));
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_nodes(child, source, imports, exports, declarations);
    }
}

fn declaration_skeleton(node: Node<'_>, full_text: &str) -> String {
    let body_kinds = [
        "declaration_list",
        "field_declaration_list",
        "block",
        "class_body",
        "enum_class_body",
    ];
    let mut cursor = node.walk();
    if let Some(body) = node
        .children(&mut cursor)
        .find(|child| body_kinds.contains(&child.kind()))
    {
        let start = body.start_byte().saturating_sub(node.start_byte());
        if let Some(signature) = full_text.get(..start) {
            let signature = signature.trim();
            if !signature.is_empty() {
                return format!("{signature} {{ ... }}");
            }
        }
    }
    full_text
        .lines()
        .next()
        .unwrap_or(full_text)
        .trim()
        .to_owned()
}

fn collect_requested_bodies(
    node: Node<'_>,
    source: &[u8],
    requested: &[String],
    matches: &mut BTreeSet<(String, String, Option<String>)>,
    bodies: &mut Vec<(String, String, Option<String>)>,
) {
    if is_declaration_kind(node.kind())
        && let Some(full_text) = node_text(node, source)
    {
        let signature = declaration_skeleton(node, &full_text);
        for symbol in requested {
            if crate::queries::query_symbols::declaration_matches(&signature, symbol) {
                let mut cursor = node.walk();
                let body = node
                    .children(&mut cursor)
                    .find(|child| {
                        matches!(
                            child.kind(),
                            "declaration_list"
                                | "field_declaration_list"
                                | "block"
                                | "class_body"
                                | "enum_class_body"
                        )
                    })
                    .and_then(|body| node_text(body, source));
                let entry = (symbol.clone(), signature.clone(), body);
                if matches.insert(entry.clone()) {
                    bodies.push(entry);
                }
            }
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_requested_bodies(child, source, requested, matches, bodies);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_rust_signature_and_use() -> Result<(), SkeletonError> {
        let mut skeletonizer = Skeletonizer::new(Language::Rust)?;
        let skeleton = skeletonizer.skeleton(
            "use std::collections::HashMap;\n\npub struct Example;\n\npub fn run(input: HashMap<String, String>) -> bool { true }",
        )?;

        assert!(skeleton.imports.iter().any(|text| text.contains("HashMap")));
        assert!(
            skeleton
                .declarations
                .iter()
                .any(|text| text.contains("pub fn run"))
        );
        assert!(
            skeleton
                .declarations
                .iter()
                .any(|text| text.contains("{ ... }"))
        );
        Ok(())
    }
}
