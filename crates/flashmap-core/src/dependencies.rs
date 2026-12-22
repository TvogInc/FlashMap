use crate::skeletonizer::Language;
use crate::walker::{SourceFile, normalize_path};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

pub struct DependencyIndex {
    by_suffix: HashMap<String, Vec<String>>,
    by_basename: HashMap<String, Vec<String>>,
    go_module: Option<String>,
}

impl DependencyIndex {
    pub fn new(root: &Path, files: &BTreeMap<String, SourceFile>) -> Self {
        let mut index = Self {
            by_suffix: HashMap::new(),
            by_basename: HashMap::new(),
            go_module: std::fs::read_to_string(root.join("go.mod"))
                .ok()
                .and_then(|contents| {
                    contents.lines().find_map(|line| {
                        line.trim()
                            .strip_prefix("module ")
                            .map(|module| module.trim().to_owned())
                    })
                }),
        };
        for path in files.keys() {
            let relative = Path::new(path)
                .strip_prefix(root)
                .map(normalize_path)
                .unwrap_or_else(|_| normalize_path(Path::new(path)));
            if relative.split('/').any(|part| part == "vendor") {
                continue;
            }
            let module_path = without_extension(&relative);
            let parts: Vec<&str> = module_path
                .split('/')
                .filter(|part| !part.is_empty())
                .collect();
            if let Some(basename) = parts.last() {
                index
                    .by_basename
                    .entry((*basename).to_owned())
                    .or_default()
                    .push(path.clone());
            }
            for start in 0..parts.len() {
                let suffix = parts[start..].join("/");
                index
                    .by_suffix
                    .entry(suffix)
                    .or_default()
                    .push(path.clone());
                if start + 1 < parts.len() {
                    let directory_suffix = parts[start..parts.len() - 1].join("/");
                    index
                        .by_suffix
                        .entry(directory_suffix)
                        .or_default()
                        .push(path.clone());
                }
            }
        }
        index
    }

    pub fn resolve(
        &self,
        root: &Path,
        from: &str,
        language: Option<Language>,
        import: &str,
    ) -> Vec<String> {
        let normalized = import.trim().trim_matches('"').trim_matches('\'');
        let mut candidates = BTreeSet::new();

        if matches!(language, Some(Language::TypeScript | Language::JavaScript))
            && (normalized.starts_with("./") || normalized.starts_with("../"))
        {
            if let Ok(relative_from) = Path::new(from).strip_prefix(root) {
                let base = relative_from.parent().unwrap_or(Path::new(""));
                let joined = normalize_path(&base.join(normalized));
                let key = without_extension(&joined);
                if let Some(paths) = self.by_suffix.get(&key) {
                    candidates.extend(paths.iter().cloned());
                }
                for extension in ["ts", "tsx", "js", "jsx", "mjs", "cjs"] {
                    let exact = format!("{joined}.{extension}");
                    let exact = normalize_path(Path::new(&exact));
                    if let Some(paths) = self.by_suffix.get(&without_extension(&exact)) {
                        candidates.extend(paths.iter().cloned());
                    }
                }
            }
        }

        let path_like = match language {
            Some(Language::Rust) => normalized.replace("::", "/"),
            Some(Language::Java | Language::Kotlin | Language::CSharp) => {
                normalized.replace('.', "/")
            }
            _ => normalized.to_owned(),
        };
        let mut path_like = path_like.trim_matches('/').to_owned();
        if path_like.starts_with("crate/") {
            path_like = path_like.trim_start_matches("crate/").to_owned();
        }
        if !path_like.is_empty() {
            if matches!(language, Some(Language::Go)) {
                if path_like.contains('/') {
                    if let Some(paths) = self.by_suffix.get(&without_extension(&path_like)) {
                        candidates.extend(paths.iter().cloned());
                    }
                    if candidates.is_empty() {
                        if let Some(module) = self.go_module.as_deref() {
                            if let Some(local_path) = path_like.strip_prefix(&format!("{module}/"))
                            {
                                if let Some(paths) = self.by_suffix.get(local_path) {
                                    candidates.extend(paths.iter().cloned());
                                }
                            }
                        }
                    }
                }
            } else {
                if let Some(paths) = self.by_suffix.get(&without_extension(&path_like)) {
                    candidates.extend(paths.iter().cloned());
                }
                let segments: Vec<&str> = path_like.split('/').collect();
                for start in 0..segments.len() {
                    let suffix = segments[start..].join("/");
                    if let Some(paths) = self.by_suffix.get(&suffix) {
                        candidates.extend(paths.iter().cloned());
                    }
                }
                if matches!(language, Some(Language::Rust)) && segments.len() > 1 {
                    for end in (1..segments.len()).rev() {
                        let module_path = segments[..end].join("/");
                        if let Some(paths) = self.by_suffix.get(&module_path) {
                            candidates.extend(paths.iter().cloned());
                        }
                    }
                }
            }
        }

        if candidates.is_empty() && !matches!(language, Some(Language::Go)) {
            let normalized_path = match language {
                Some(Language::Rust) => normalized.replace("::", "/"),
                Some(Language::Java | Language::Kotlin | Language::CSharp) => {
                    normalized.replace('.', "/")
                }
                _ => normalized.to_owned(),
            };
            let basename = normalized_path.rsplit('/').next().unwrap_or(normalized);
            if let Some(paths) = self.by_basename.get(basename) {
                candidates.extend(paths.iter().cloned());
            }
        }

        candidates.into_iter().filter(|path| path != from).collect()
    }
}

pub fn imports(language: Option<Language>, source: &str) -> Vec<String> {
    let Some(language) = language else {
        return Vec::new();
    };
    let mut imports = BTreeSet::new();
    let mut in_go_import_block = false;
    for line in source.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("//")
            || line.starts_with('#') && language != Language::C && language != Language::Cpp
        {
            continue;
        }
        match language {
            Language::Rust => {
                if let Some(value) = line
                    .strip_prefix("use ")
                    .or_else(|| line.strip_prefix("pub use "))
                    .or_else(|| line.strip_prefix("mod "))
                {
                    imports.insert(value.trim_end_matches(';').trim().to_owned());
                }
            }
            Language::Go => {
                if line == "import (" {
                    in_go_import_block = true;
                    continue;
                }
                if in_go_import_block && line == ")" {
                    in_go_import_block = false;
                    continue;
                }
                if line.starts_with("import ") || in_go_import_block {
                    if let Some(import) = first_quoted_value(line) {
                        imports.insert(import);
                    }
                }
            }
            Language::TypeScript | Language::JavaScript => {
                if line.starts_with("import ")
                    || line.starts_with("export ")
                    || line.contains("require(")
                {
                    if let Some(import) = last_quoted_value(line) {
                        imports.insert(import);
                    }
                }
            }
            Language::Python => {
                if let Some(value) = line
                    .strip_prefix("from ")
                    .or_else(|| line.strip_prefix("import "))
                {
                    imports.insert(value.split_whitespace().next().unwrap_or("").to_owned());
                }
            }
            Language::Java => {
                if let Some(value) = line.strip_prefix("import ") {
                    imports.insert(value.trim_end_matches(';').trim().to_owned());
                }
            }
            Language::C | Language::Cpp => {
                if let Some(value) = line.strip_prefix("#include") {
                    let value = value.trim().trim_matches(['<', '>', '"']);
                    imports.insert(value.to_owned());
                }
            }
            Language::CSharp => {
                if let Some(value) = line.strip_prefix("using ") {
                    imports.insert(value.trim_end_matches(';').trim().to_owned());
                }
            }
            Language::Swift => {
                if let Some(value) = line.strip_prefix("import ") {
                    imports.insert(value.split_whitespace().last().unwrap_or("").to_owned());
                }
            }
            Language::Kotlin => {
                if let Some(value) = line.strip_prefix("import ") {
                    imports.insert(value.trim().to_owned());
                }
            }
            Language::Ruby => {
                if line.starts_with("require") || line.starts_with("require_relative") {
                    if let Some(import) = first_quoted_value(line) {
                        imports.insert(import);
                    }
                }
            }
        }
    }
    imports
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect()
}

fn without_extension(path: &str) -> String {
    let path = PathBuf::from(path);
    path.with_extension("").to_string_lossy().replace('\\', "/")
}

fn first_quoted_value(line: &str) -> Option<String> {
    quoted_values(line).into_iter().next()
}

fn last_quoted_value(line: &str) -> Option<String> {
    quoted_values(line).into_iter().last()
}

fn quoted_values(line: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut quote = None;
    let mut current = String::new();
    for character in line.chars() {
        match quote {
            Some(delimiter) if character == delimiter => {
                values.push(std::mem::take(&mut current));
                quote = None;
            }
            Some(_) => current.push(character),
            None if character == '"' || character == '\'' || character == '`' => {
                quote = Some(character);
            }
            None => {}
        }
    }
    values
}

#[cfg(test)]
#[path = "dependencies/tests.rs"]
mod tests;
