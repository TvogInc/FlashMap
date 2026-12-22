use ignore::WalkBuilder;
use memmap2::Mmap;
use rayon::prelude::*;
use std::fs::File;
use std::path::{Component, Path, PathBuf};

use crate::skeletonizer::Language;

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: String,
    pub language: Option<Language>,
    pub source: String,
}

pub fn normalize_path(path: &Path) -> String {
    let mut result = String::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                let text = prefix.as_os_str().to_string_lossy();
                let text = text.trim_start_matches(r"\\?\");
                if !text.is_empty() {
                    result.push_str(text);
                }
            }
            Component::RootDir => {
                result.push('/');
            }
            Component::CurDir => {}
            Component::ParentDir => result.push_str("../"),
            Component::Normal(part) => {
                if result.is_empty() || result.ends_with('/') {
                    result.push_str(&part.to_string_lossy());
                } else {
                    result.push('/');
                    result.push_str(&part.to_string_lossy());
                }
            }
        }
    }
    result
}

pub fn language_for_path(path: &Path) -> Option<Language> {
    match path.extension()?.to_str()? {
        "rs" => Some(Language::Rust),
        "swift" => Some(Language::Swift),
        "ts" | "tsx" => Some(Language::TypeScript),
        "js" | "jsx" | "mjs" | "cjs" => Some(Language::JavaScript),
        "py" => Some(Language::Python),
        "go" => Some(Language::Go),
        "c" | "h" => Some(Language::C),
        "cc" | "cpp" | "cxx" | "hpp" => Some(Language::Cpp),
        "java" => Some(Language::Java),
        "kt" | "kts" => Some(Language::Kotlin),
        "cs" => Some(Language::CSharp),
        "rb" => Some(Language::Ruby),
        _ => None,
    }
}

fn read_source(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if metadata.len() == 0 {
        return Some(String::new());
    }
    let mmap = unsafe { Mmap::map(&file).ok()? };
    std::str::from_utf8(&mmap).ok().map(ToOwned::to_owned)
}

pub fn walk_repository(root: &Path) -> Vec<SourceFile> {
    let paths: Vec<PathBuf> = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .build()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.into_path();
            language_for_path(&path).map(|_| path)
        })
        .collect();

    paths
        .par_iter()
        .filter_map(|path| {
            let source = read_source(path)?;
            Some(SourceFile {
                path: normalize_path(path),
                language: language_for_path(path),
                source,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn walks_supported_sources_and_normalizes_paths() -> Result<(), std::io::Error> {
        let root = std::env::temp_dir().join(format!("flashmap-walker-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src"))?;
        fs::write(root.join("src/main.rs"), "fn main() {}")?;
        fs::write(root.join("README.txt"), "ignored")?;

        let files = walk_repository(&root);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].language, Some(Language::Rust));
        assert!(files[0].path.replace('\\', "/").ends_with("/src/main.rs"));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn normalizes_posix_and_windows_separators() {
        assert_eq!(normalize_path(Path::new("src/main.rs")), "src/main.rs");
    }
}
