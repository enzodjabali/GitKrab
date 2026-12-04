use super::command::GitCommand;
use super::error::GitResult;
use super::model::{ChangeKind, Commit, FileChange, Stash};
use super::repository::Repository;
use super::status::sort_changes;

const NULL_DEVICE: &str = "/dev/null";
const STASH_UNTRACKED_PARENT: usize = 2;
const PATCH_SETTINGS: [&str; 4] = [
    "-c",
    "diff.autoRefreshIndex=false",
    "-c",
    "diff.suppressBlankEmpty=false",
];
const PATCH_OPTIONS: [&str; 5] = [
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--submodule=short",
];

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
        let base = self.comparison_base(&commit.parents)?;
        self.changes_between(&base, &commit.id)
    }

    pub fn stash_changes(&self, stash: &Stash) -> GitResult<Vec<FileChange>> {
        let base = self.comparison_base(&stash.parents)?;
        let mut changes = self.changes_between(&base, &stash.id)?;
        if let Some(untracked) = stash.parents.get(STASH_UNTRACKED_PARENT) {
            let untracked_changes = self.changes_between(&self.empty_tree()?, untracked)?;
            changes.extend(untracked_changes.into_iter().map(|change| FileChange {
                kind: ChangeKind::Untracked,
                ..change
            }));
            sort_changes(&mut changes);
        }
        Ok(changes)
    }

    pub fn commit_file_patch(
        &self,
        commit: &Commit,
        change: &FileChange,
        context_lines: usize,
    ) -> GitResult<String> {
        let base = self.comparison_base(&commit.parents)?;
        self.patch_between(&base, &commit.id, change, context_lines)
    }

    pub fn stash_file_patch(
        &self,
        stash: &Stash,
        change: &FileChange,
        context_lines: usize,
    ) -> GitResult<String> {
        match stash.parents.get(STASH_UNTRACKED_PARENT) {
            Some(untracked) if change.kind == ChangeKind::Untracked => {
                self.patch_between(&self.empty_tree()?, untracked, change, context_lines)
            }
            _ => {
                let base = self.comparison_base(&stash.parents)?;
                self.patch_between(&base, &stash.id, change, context_lines)
            }
        }
    }

    pub fn working_file_patch(
        &self,
        change: &FileChange,
        staged: bool,
        context_lines: usize,
    ) -> GitResult<String> {
        self.working_file_patch_command(change, staged, context_lines)
            .text()
    }

    pub fn working_file_patch_bytes(
        &self,
        change: &FileChange,
        staged: bool,
        context_lines: usize,
    ) -> GitResult<Vec<u8>> {
        self.working_file_patch_command(change, staged, context_lines)
            .output()
    }

    fn working_file_patch_command(
        &self,
        change: &FileChange,
        staged: bool,
        context_lines: usize,
    ) -> GitCommand {
        let unified = format!("--unified={context_lines}");
        if change.kind == ChangeKind::Untracked {
            return self
                .patch_command()
                .args(["--no-index", "--no-textconv", &unified, "--"])
                .arg(NULL_DEVICE)
                .arg(&change.path)
                .accept_exit_code(1);
        }
        let command = self
            .patch_command()
            .args(["--find-renames", "--no-textconv", &unified]);
        let command = if staged {
            command.arg("--cached")
        } else {
            command
        };
        command.literal_paths(change.old_path.iter().chain([&change.path]))
    }

    fn changes_between(&self, base: &str, target: &str) -> GitResult<Vec<FileChange>> {
        let output = self
            .git()
            .args(["diff", "--name-status", "--find-renames", "-z"])
            .arg(base)
            .arg(target)
            .text()?;
        Ok(parse_name_status(&output))
    }

    fn patch_between(
        &self,
        base: &str,
        target: &str,
        change: &FileChange,
        context_lines: usize,
    ) -> GitResult<String> {
        self.patch_command()
            .arg("--find-renames")
            .arg(format!("--unified={context_lines}"))
            .arg(base)
            .arg(target)
            .literal_paths(change.old_path.iter().chain([&change.path]))
            .text()
    }

    fn patch_command(&self) -> GitCommand {
        self.git()
            .args(PATCH_SETTINGS)
            .arg("diff")
            .args(PATCH_OPTIONS)
    }

    fn comparison_base(&self, parents: &[impl AsRef<str>]) -> GitResult<String> {
        match parents.first() {
            Some(parent) => Ok(parent.as_ref().to_string()),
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
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::git::SharedStrings;
    use crate::git::test_support::TestRepository;

    #[test]
    fn reads_a_file_patch_without_rewriting_the_index() {
        let test = TestRepository::new();
        test.commit_file("notes.txt", "first\n", "Add notes");
        std::fs::File::options()
            .write(true)
            .open(test.repository.root().join("notes.txt"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        let index = test.repository.git_directory().join("index");
        let before = std::fs::read(&index).unwrap();
        let change = FileChange {
            path: "notes.txt".to_string(),
            old_path: None,
            kind: ChangeKind::Modified,
        };
        let patch = test
            .repository
            .working_file_patch(&change, false, 3)
            .unwrap();
        assert!(patch.is_empty());
        assert!(
            std::fs::read(&index).unwrap() == before,
            "reading the patch rewrote the index"
        );
    }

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
        let commits = test
            .repository
            .log(&[revision.to_string()], 0, 1, &mut SharedStrings::default())
            .unwrap();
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
    fn produces_patches_only_for_the_named_file() {
        let test = TestRepository::new();
        test.write("file1.txt", "one\n");
        test.commit_file("file[1].txt", "one\n", "First");
        test.write("file1.txt", "two\n");
        test.commit_file("file[1].txt", "two\n", "Second");
        test.write("file1.txt", "three\n");
        test.write("file[1].txt", "three\n");
        let change = FileChange {
            path: "file[1].txt".to_string(),
            old_path: None,
            kind: ChangeKind::Modified,
        };

        let commit_patch = test
            .repository
            .commit_file_patch(&commit_at(&test, "HEAD"), &change, 3)
            .unwrap();
        let working_patch = test
            .repository
            .working_file_patch(&change, false, 3)
            .unwrap();

        assert!(commit_patch.contains("+two"));
        assert!(working_patch.contains("+three"));
        assert!(!commit_patch.contains("file1.txt"), "{commit_patch}");
        assert!(!working_patch.contains("file1.txt"), "{working_patch}");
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
    fn produces_plain_patches_whatever_the_personal_diff_settings() {
        let test = TestRepository::new();
        test.commit_file("notes.txt", "one\n", "First");
        test.commit_file("notes.txt", "two\n", "Second");
        test.write("notes.txt", "three\n");
        test.write("new.txt", "fresh\n");
        test.git(&["config", "diff.noprefix", "true"]);
        test.git(&["config", "color.diff", "always"]);
        let commit = commit_at(&test, "HEAD");
        let committed = test.repository.commit_changes(&commit).unwrap();
        let unstaged = test.repository.status().unwrap().status.unstaged;

        let patches = [
            test.repository
                .commit_file_patch(&commit, &committed[0], 3)
                .unwrap(),
            test.repository
                .working_file_patch(&unstaged[0], false, 3)
                .unwrap(),
            test.repository
                .working_file_patch(&unstaged[1], false, 3)
                .unwrap(),
        ];

        assert!(patches[0].starts_with("diff --git a/notes.txt b/notes.txt\n"));
        assert!(patches[1].starts_with("diff --git a/new.txt b/new.txt\n"));
        assert!(patches[2].starts_with("diff --git a/notes.txt b/notes.txt\n"));
        for patch in patches {
            assert!(!patch.contains('\u{1b}'), "{patch:?}");
        }
    }

    #[test]
    fn lists_and_shows_the_untracked_files_of_a_stash() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("a.txt", "changed\n");
        test.write("added.txt", "staged\n");
        test.git(&["add", "added.txt"]);
        test.write("notes/new.txt", "fresh\n");
        test.repository.stash_push("Half done").unwrap();
        let stash = test.repository.stashes().unwrap().remove(0);

        let changes = test.repository.stash_changes(&stash).unwrap();

        let summary: Vec<(&str, ChangeKind)> = changes
            .iter()
            .map(|change| (change.path.as_str(), change.kind))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("a.txt", ChangeKind::Modified),
                ("added.txt", ChangeKind::Added),
                ("notes/new.txt", ChangeKind::Untracked),
            ]
        );
        let patch =
            |change: &FileChange| test.repository.stash_file_patch(&stash, change, 3).unwrap();
        assert!(patch(&changes[0]).contains("+changed"));
        assert!(patch(&changes[1]).contains("+staged"));
        assert!(patch(&changes[2]).contains("+fresh"));
    }

    #[test]
    fn lists_a_stash_that_holds_only_untracked_files() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("new.txt", "fresh\n");
        test.repository.stash_push("").unwrap();
        let stash = test.repository.stashes().unwrap().remove(0);

        let changes = test.repository.stash_changes(&stash).unwrap();

        assert_eq!(
            changes,
            vec![FileChange {
                path: "new.txt".to_string(),
                old_path: None,
                kind: ChangeKind::Untracked,
            }]
        );
    }
}
