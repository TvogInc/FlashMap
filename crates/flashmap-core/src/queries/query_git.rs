use super::RepositoryIndex;
use crate::walker::normalize_path;
use std::collections::BTreeMap;

pub(super) struct GitChurn {
    pub changes: BTreeMap<String, usize>,
    pub status: String,
    pub analyzed_commits: usize,
    pub window_commits: usize,
    pub window_base_revision: Option<String>,
    pub head_revision: Option<String>,
}

impl RepositoryIndex {
    pub(super) fn git_churn(&self) -> GitChurn {
        let mut churn = BTreeMap::new();
        let Ok(repo) = git2::Repository::discover(&self.root) else {
            return GitChurn {
                changes: churn,
                status: "no_git_history".to_owned(),
                analyzed_commits: 0,
                window_commits: 0,
                window_base_revision: None,
                head_revision: None,
            };
        };
        let Ok(mut revwalk) = repo.revwalk() else {
            return GitChurn {
                changes: churn,
                status: "history_unavailable".to_owned(),
                analyzed_commits: 0,
                window_commits: 0,
                window_base_revision: None,
                head_revision: None,
            };
        };
        if revwalk.push_head().is_err() {
            return GitChurn {
                changes: churn,
                status: "no_git_history".to_owned(),
                analyzed_commits: 0,
                window_commits: 0,
                window_base_revision: None,
                head_revision: None,
            };
        }
        let Ok(workdir) = repo.workdir().unwrap_or(&self.root).canonicalize() else {
            return GitChurn {
                changes: churn,
                status: "history_unavailable".to_owned(),
                analyzed_commits: 0,
                window_commits: 0,
                window_base_revision: None,
                head_revision: None,
            };
        };
        let Ok(index_root) = self.root.canonicalize() else {
            return GitChurn {
                changes: churn,
                status: "history_unavailable".to_owned(),
                analyzed_commits: 0,
                window_commits: 0,
                window_base_revision: None,
                head_revision: None,
            };
        };
        let _ = revwalk.set_sorting(git2::Sort::TIME);
        let mut analyzed_commits = 0;
        let mut window_revisions = Vec::new();
        for result in revwalk.take(100) {
            let Ok(oid) = result else {
                return GitChurn {
                    changes: churn,
                    status: "history_unavailable".to_owned(),
                    analyzed_commits,
                    window_commits: window_revisions.len(),
                    window_base_revision: window_revisions.last().cloned(),
                    head_revision: window_revisions.first().cloned(),
                };
            };
            window_revisions.push(oid.to_string());
            let Ok(commit) = repo.find_commit(oid) else {
                return GitChurn {
                    changes: churn,
                    status: "history_unavailable".to_owned(),
                    analyzed_commits,
                    window_commits: window_revisions.len(),
                    window_base_revision: window_revisions.last().cloned(),
                    head_revision: window_revisions.first().cloned(),
                };
            };
            let Ok(tree) = commit.tree() else {
                return GitChurn {
                    changes: churn,
                    status: "history_unavailable".to_owned(),
                    analyzed_commits,
                    window_commits: window_revisions.len(),
                    window_base_revision: window_revisions.last().cloned(),
                    head_revision: window_revisions.first().cloned(),
                };
            };
            let parent_tree = commit.parent(0).ok().and_then(|parent| parent.tree().ok());
            let Ok(diff) = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None) else {
                return GitChurn {
                    changes: churn,
                    status: "history_unavailable".to_owned(),
                    analyzed_commits,
                    window_commits: window_revisions.len(),
                    window_base_revision: window_revisions.last().cloned(),
                    head_revision: window_revisions.first().cloned(),
                };
            };
            let mut callback = |delta: git2::DiffDelta<'_>, _progress: f32| {
                if let Some(path) = delta.new_file().path() {
                    let changed_path = workdir.join(path);
                    if let Ok(relative) = changed_path.strip_prefix(&index_root) {
                        let normalized = normalize_path(&self.root.join(relative));
                        *churn.entry(normalized).or_insert(0) += 1;
                    }
                }
                true
            };
            if diff.foreach(&mut callback, None, None, None).is_err() {
                return GitChurn {
                    changes: churn,
                    status: "history_unavailable".to_owned(),
                    analyzed_commits,
                    window_commits: window_revisions.len(),
                    window_base_revision: window_revisions.last().cloned(),
                    head_revision: window_revisions.first().cloned(),
                };
            }
            analyzed_commits += 1;
        }
        GitChurn {
            changes: churn,
            status: if window_revisions.is_empty() {
                "no_commits_in_window".to_owned()
            } else if analyzed_commits == 0 {
                "history_unavailable".to_owned()
            } else {
                "available".to_owned()
            },
            analyzed_commits,
            window_commits: window_revisions.len(),
            window_base_revision: window_revisions.last().cloned(),
            head_revision: window_revisions.first().cloned(),
        }
    }
}
