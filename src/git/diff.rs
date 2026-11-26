use super::error::GitResult;
use super::model::{ChangeKind, Commit, FileChange};
use super::repository::Repository;
use super::status::sort_changes;

const NULL_DEVICE: &str = "/dev/null";

impl Repository {
    pub fn empty_tree(&self) -> GitResult<String> {
        let id = self
            .git()
            .args(["hash-object", "-t", "tree", "--stdin"])
            .input("")
            .text()?;
        Ok(id.trim().to_string())
    }

    pub fn commit_changes(&self, commit: &Commit) -> GitResult<Vec<FileChange>> {
        let base = self.comparison_base(commit)?;
        let output = self
            .git()
            .args(["diff", "--name-status", "--find-renames", "-z"])
            .arg(&base)
            .arg(&commit.id)
            .text()?;
        Ok(parse_name_status(&output))
    }

    pub fn commit_file_patch(
        &self,
        commit: &Commit,
        change: &FileChange,
        context_lines: usize,
    ) -> GitResult<String> {
        let base = self.comparison_base(commit)?;
        self.git()
            .args(["diff", "--find-renames", "--no-ext-diff"])
            .arg(format!("--unified={context_lines}"))
            .arg(&base)
            .arg(&commit.id)
            .arg("--")
            .args(change.old_path.as_ref())
            .arg(&change.path)
            .text()
    }

    pub fn working_file_patch(
        &self,
        change: &FileChange,
        staged: bool,
        context_lines: usize,
    ) -> GitResult<String> {
        let unified = format!("--unified={context_lines}");
        if change.kind == ChangeKind::Untracked {
            return self
                .git()
                .args(["diff", "--no-index", "--no-ext-diff", &unified, "--"])
                .arg(NULL_DEVICE)
                .arg(&change.path)
                .accept_exit_code(1)
                .text();
        }
        let command = self
            .git()
            .args(["diff", "--find-renames", "--no-ext-diff", &unified]);
        let command = if staged {
            command.arg("--cached")
        } else {
            command
        };
        command
            .arg("--")
            .args(change.old_path.as_ref())
            .arg(&change.path)
            .text()
    }

    pub fn file_at(&self, revision: &str, path: &str) -> GitResult<Vec<u8>> {
        self.git()
            .arg("show")
            .arg(format!("{revision}:{path}"))
            .output()
    }

    fn comparison_base(&self, commit: &Commit) -> GitResult<String> {
        match commit.parents.first() {
            Some(parent) => Ok(parent.clone()),
            None => self.empty_tree(),
        }
    }
}

pub fn parse_name_status(output: &str) -> Vec<FileChange> {
    let mut changes = Vec::new();
    let mut fields = output.split('\0');
    while let Some(status) = fields.next() {
        let Some(kind) = status
            .chars()
            .next()
            .and_then(ChangeKind::from_status_letter)
        else {
            continue;
        };
        let Some(first_path) = fields.next() else {
            break;
        };
        let change = if matches!(kind, ChangeKind::Renamed | ChangeKind::Copied) {
            let Some(new_path) = fields.next() else {
                break;
            };
            FileChange {
                path: new_path.to_string(),
                old_path: Some(first_path.to_string()),
                kind,
            }
        } else {
            FileChange {
                path: first_path.to_string(),
                old_path: None,
                kind,
            }
        };
        changes.push(change);
    }
    sort_changes(&mut changes);
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn parses_name_status_entries_sorted_by_path() {
        let output =
            "M\0src/zeta.rs\0A\0Alpha.txt\0D\0beta/gone.rs\0R087\0old/name.rs\0new/name.rs\0";
        let changes = parse_name_status(output);

        let summary: Vec<(&str, ChangeKind)> = changes
            .iter()
            .map(|change| (change.path.as_str(), change.kind))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("Alpha.txt", ChangeKind::Added),
                ("beta/gone.rs", ChangeKind::Deleted),
                ("new/name.rs", ChangeKind::Renamed),
                ("src/zeta.rs", ChangeKind::Modified),
            ]
        );
        assert_eq!(changes[2].old_path.as_deref(), Some("old/name.rs"));
        assert_eq!(changes[2].file_name(), "name.rs");
        assert_eq!(changes[2].directory(), "new/");
        assert_eq!(changes[0].directory(), "");
    }

    #[test]
    fn ignores_empty_name_status_output() {
        assert!(parse_name_status("").is_empty());
    }

    fn commit_at(test: &TestRepository, revision: &str) -> Commit {
        let commits = test.repository.log(&[revision.to_string()], 1).unwrap();
        commits.into_iter().next().unwrap()
    }

    #[test]
    fn lists_the_changes_of_root_regular_and_merge_commits() {
        let test = TestRepository::new();
        test.commit_file("README.md", "one\n", "First");
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        test.commit_file("feature.txt", "feature\n", "Feature");
        test.git(&["checkout", "--quiet", "main"]);
        test.commit_file("README.md", "two\n", "Second");
        test.git(&["merge", "--quiet", "--no-ff", "feature", "-m", "Merge"]);

        let root = test
            .repository
            .commit_changes(&commit_at(&test, "HEAD~2"))
            .unwrap();
        let regular = test
            .repository
            .commit_changes(&commit_at(&test, "HEAD~1"))
            .unwrap();
        let merge = test
            .repository
            .commit_changes(&commit_at(&test, "HEAD"))
            .unwrap();

        assert_eq!(root.len(), 1);
        assert_eq!(root[0].kind, ChangeKind::Added);
        assert_eq!(regular[0].kind, ChangeKind::Modified);
        assert_eq!(merge.len(), 1);
        assert_eq!(merge[0].path, "feature.txt");
    }

    #[test]
    fn produces_patches_for_commits_and_renames() {
        let test = TestRepository::new();
        test.commit_file("old.txt", "one\ntwo\nthree\n", "First");
        test.git(&["mv", "old.txt", "new.txt"]);
        test.write("new.txt", "one\ntwo\nthree\nfour\n");
        test.git(&["add", "--all"]);
        test.git(&["commit", "--quiet", "--message", "Rename"]);

        let commit = commit_at(&test, "HEAD");
        let changes = test.repository.commit_changes(&commit).unwrap();
        let patch = test
            .repository
            .commit_file_patch(&commit, &changes[0], 3)
            .unwrap();

        assert_eq!(changes[0].kind, ChangeKind::Renamed);
        assert_eq!(changes[0].old_path.as_deref(), Some("old.txt"));
        assert!(patch.contains("rename from old.txt"));
        assert!(patch.contains("+four"));
    }

    #[test]
    fn produces_patches_for_working_tree_files() {
        let test = TestRepository::new();
        test.commit_file("tracked.txt", "one\n", "First");
        test.write("tracked.txt", "one\nstaged\n");
        test.git(&["add", "tracked.txt"]);
        test.write("tracked.txt", "one\nstaged\nunstaged\n");
        test.write("new file.txt", "fresh\n");
        let status = test.repository.status().unwrap().status;
        let untracked = status
            .unstaged
            .iter()
            .find(|change| change.kind == ChangeKind::Untracked)
            .unwrap();
        let unstaged = status
            .unstaged
            .iter()
            .find(|change| change.kind == ChangeKind::Modified)
            .unwrap();

        let staged_patch = test
            .repository
            .working_file_patch(&status.staged[0], true, 3)
            .unwrap();
        let unstaged_patch = test
            .repository
            .working_file_patch(unstaged, false, 3)
            .unwrap();
        let untracked_patch = test
            .repository
            .working_file_patch(untracked, false, 3)
            .unwrap();

        assert!(staged_patch.contains("+staged"));
        assert!(!staged_patch.contains("+unstaged"));
        assert!(unstaged_patch.contains("+unstaged"));
        assert!(untracked_patch.contains("+fresh"));
        assert!(untracked_patch.contains("new file.txt"));
    }

    #[test]
    fn reads_a_file_at_a_revision() {
        let test = TestRepository::new();
        test.commit_file("file.txt", "first\n", "First");
        test.commit_file("file.txt", "second\n", "Second");

        let content = test.repository.file_at("HEAD~1", "file.txt").unwrap();

        assert_eq!(content, b"first\n");
        assert_eq!(test.read("file.txt"), "second\n");
    }
}
