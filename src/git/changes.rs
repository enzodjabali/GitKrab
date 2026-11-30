use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;

use super::branch::ResetMode;
use super::error::{GitError, GitResult};
use super::model::{ChangeKind, FileChange};
use super::repository::Repository;

const DISCARD_STASH_MESSAGE: &str = "gitrsui discarded changes";
const KEPT_STASH_MESSAGE: &str = "Changes gitrsui could not put back";
const EVERY_PATH: [&str; 0] = [];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscardSnapshot {
    pub tracked: Option<String>,
    pub untracked: Option<String>,
}

impl DiscardSnapshot {
    pub fn is_empty(&self) -> bool {
        self.tracked.is_none() && self.untracked.is_none()
    }
}

impl Repository {
    pub fn has_commits(&self) -> bool {
        self.git()
            .args(["rev-parse", "--quiet", "--verify", "HEAD"])
            .run()
            .is_ok()
    }

    pub fn has_staged_changes(&self) -> GitResult<bool> {
        let staged = self
            .git()
            .args(["diff", "--cached", "--name-only", "-z"])
            .output()?;
        Ok(!staged.is_empty())
    }

    pub fn stage(&self, paths: &[String]) -> GitResult<()> {
        self.git().args(["add", "--all"]).literal_paths(paths).run()
    }

    pub fn stage_all(&self) -> GitResult<()> {
        self.git().args(["add", "--all"]).run()
    }

    pub fn unstage(&self, paths: &[String]) -> GitResult<()> {
        if self.has_commits() {
            self.git()
                .args(["reset", "--quiet", "HEAD"])
                .literal_paths(paths)
                .run()
        } else {
            self.git()
                .args(["rm", "--cached", "--quiet", "-r"])
                .literal_paths(paths)
                .run()
        }
    }

    pub fn unstage_all(&self) -> GitResult<()> {
        if self.has_commits() {
            self.git().args(["reset", "--quiet", "HEAD"]).run()
        } else {
            self.git()
                .args(["rm", "--cached", "--quiet", "-r", "."])
                .run()
        }
    }

    pub fn discard(&self, changes: &[FileChange]) -> GitResult<DiscardSnapshot> {
        if !self.has_commits() {
            self.discard_without_snapshot(changes)?;
            return Ok(DiscardSnapshot::default());
        }
        let (untracked, tracked): (Vec<&FileChange>, Vec<&FileChange>) = changes
            .iter()
            .partition(|change| change.kind == ChangeKind::Untracked);
        let mut snapshot = DiscardSnapshot::default();
        if !tracked.is_empty() {
            snapshot.tracked = self.snapshot_into_dropped_stash(
                &["--keep-index"],
                tracked.iter().map(|change| &change.path),
            )?;
        }
        if !untracked.is_empty() {
            snapshot.untracked = self.snapshot_into_dropped_stash(
                &["--include-untracked"],
                untracked.iter().map(|change| &change.path),
            )?;
        }
        Ok(snapshot)
    }

    pub fn restore_discarded(
        &self,
        snapshot: &DiscardSnapshot,
        changes: &[FileChange],
    ) -> GitResult<()> {
        let (untracked, tracked): (Vec<&FileChange>, Vec<&FileChange>) = changes
            .iter()
            .partition(|change| change.kind == ChangeKind::Untracked);
        let tracked: Vec<&str> = tracked.iter().map(|change| change.path.as_str()).collect();
        let untracked: Vec<&str> = untracked
            .iter()
            .map(|change| change.path.as_str())
            .collect();
        let nothing_tracked = HashSet::new();
        let tracked_edited = snapshot.tracked.is_some() && self.edited_in_working_tree(&tracked)?;
        let untracked_replaced = snapshot.untracked.is_some()
            && untracked
                .iter()
                .any(|path| self.untracked_entry_at(path, &nothing_tracked).is_some());
        if tracked_edited || untracked_replaced {
            return Err(GitError::Io(
                "These files changed since they were discarded, undoing would overwrite them"
                    .to_string(),
            ));
        }
        if let Some(tracked_snapshot) = &snapshot.tracked {
            self.restore_paths_from(tracked_snapshot, &tracked)?;
        }
        if let Some(untracked_snapshot) = &snapshot.untracked {
            self.restore_paths_from(&format!("{untracked_snapshot}^3"), &untracked)?;
        }
        Ok(())
    }

    fn edited_in_working_tree(&self, paths: &[&str]) -> GitResult<bool> {
        let edited = self
            .git()
            .args(["diff", "--name-only"])
            .literal_paths(paths)
            .text()?;
        Ok(!edited.trim().is_empty())
    }

    fn restore_paths_from(&self, source: &str, paths: &[&str]) -> GitResult<()> {
        self.git()
            .args(["restore", "--worktree"])
            .arg(format!("--source={source}"))
            .literal_paths(paths)
            .run()
    }

    pub fn discard_all(&self) -> GitResult<Option<String>> {
        if !self.has_commits() {
            self.git()
                .args(["rm", "--cached", "--quiet", "-r", "--ignore-unmatch", "."])
                .run()?;
            self.git()
                .args(["clean", "--force", "-d", "--quiet"])
                .run()?;
            return Ok(None);
        }
        self.snapshot_into_dropped_stash(&["--include-untracked"], EVERY_PATH)
    }

    pub fn snapshot_changes_overwritten_by(&self, commit: &str) -> GitResult<DiscardSnapshot> {
        let tracked = self.snapshot_into_dropped_stash(&[], EVERY_PATH)?;
        let untracked = self
            .untracked_paths_in_the_way_of(commit)
            .and_then(|paths| {
                if paths.is_empty() {
                    return Ok(None);
                }
                self.snapshot_into_dropped_stash(&["--all"], &paths)
            });
        match untracked {
            Ok(untracked) => Ok(DiscardSnapshot { tracked, untracked }),
            Err(error) => {
                if let Some(tracked) = &tracked {
                    self.restore_snapshot(tracked)?;
                }
                Err(error)
            }
        }
    }

    pub fn put_back_after_failed_hard_reset(
        &self,
        head: &str,
        snapshot: &DiscardSnapshot,
    ) -> GitResult<()> {
        if self.reset(head, ResetMode::Hard).is_err() {
            return self.keep_in_stash_list(snapshot);
        }
        let unrestored = DiscardSnapshot {
            tracked: snapshot
                .tracked
                .clone()
                .filter(|tracked| self.restore_snapshot(tracked).is_err()),
            untracked: snapshot
                .untracked
                .clone()
                .filter(|untracked| self.apply_snapshot(untracked, false).is_err()),
        };
        self.keep_in_stash_list(&unrestored)
    }

    pub fn put_back_after_undoing_hard_reset(
        &self,
        reset_to: &str,
        snapshot: &DiscardSnapshot,
    ) -> GitResult<()> {
        if let Some(tracked) = &snapshot.tracked
            && let Err(error) = self.restore_snapshot(tracked)
        {
            return match self.reset_keeping_changes(reset_to) {
                Ok(()) => Err(error),
                Err(_) => self.keep_in_stash_list(snapshot),
            };
        }
        self.keep_in_stash_list(&DiscardSnapshot {
            tracked: None,
            untracked: snapshot
                .untracked
                .clone()
                .filter(|untracked| self.apply_snapshot(untracked, false).is_err()),
        })
    }

    fn keep_in_stash_list(&self, snapshot: &DiscardSnapshot) -> GitResult<()> {
        for part in snapshot.tracked.iter().chain(&snapshot.untracked) {
            self.git()
                .args(["stash", "store", "--quiet", "--message", KEPT_STASH_MESSAGE])
                .arg(part)
                .run()?;
        }
        if snapshot.is_empty() {
            Ok(())
        } else {
            Err(GitError::Io(
                "The local changes that could not be put back are kept in the stash list"
                    .to_string(),
            ))
        }
    }

    pub fn restore_snapshot(&self, snapshot: &str) -> GitResult<()> {
        self.apply_snapshot(snapshot, true)
    }

    fn apply_snapshot(&self, snapshot: &str, with_index: bool) -> GitResult<()> {
        let command = self.git().args(["stash", "apply", "--quiet"]);
        let command = if with_index {
            command.arg("--index")
        } else {
            command
        };
        command.arg(snapshot).run()
    }

    pub fn commit(&self, message: &str, amend: bool) -> GitResult<()> {
        let command = self.git().args(["commit", "--quiet", "--file", "-"]);
        let command = if amend {
            command.arg("--amend")
        } else {
            command
        };
        command.input(message).run()
    }

    pub fn head_message(&self) -> GitResult<String> {
        let message = self.git().args(["log", "-1", "--format=%B"]).text()?;
        Ok(message.trim_end().to_string())
    }

    pub fn amend_message(&self, message: &str) -> GitResult<()> {
        self.git()
            .args(["commit", "--quiet", "--amend", "--only", "--file", "-"])
            .input(message)
            .run()
    }

    pub fn ignore(&self, pattern: &str) -> GitResult<()> {
        let path = self.root().join(".gitignore");
        let mut content = std::fs::read_to_string(&path).unwrap_or_default();
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(pattern);
        content.push('\n');
        std::fs::write(path, content)?;
        Ok(())
    }

    fn discard_without_snapshot(&self, changes: &[FileChange]) -> GitResult<()> {
        for change in changes {
            if change.kind == ChangeKind::Untracked {
                std::fs::remove_file(self.root().join(&change.path))?;
            } else {
                self.git()
                    .args(["checkout", "--quiet"])
                    .literal_paths([&change.path])
                    .run()?;
            }
        }
        Ok(())
    }

    fn untracked_paths_in_the_way_of(&self, commit: &str) -> GitResult<Vec<String>> {
        let index = self.git().args(["ls-files", "-z"]).text()?;
        let tracked: HashSet<&str> = index.split('\0').collect();
        let tree = self.git().args(["ls-tree", "-r", "-z", commit]).text()?;
        let mut in_the_way = BTreeSet::new();
        for entry in tree.split('\0') {
            let Some((description, path)) = entry.split_once('\t') else {
                continue;
            };
            if description.split(' ').nth(1) != Some("blob") || tracked.contains(path) {
                continue;
            }
            if let Some(occupied) = self.untracked_entry_at(path, &tracked) {
                in_the_way.insert(occupied);
            }
        }
        Ok(in_the_way.into_iter().collect())
    }

    fn untracked_entry_at(&self, path: &str, tracked: &HashSet<&str>) -> Option<String> {
        for (end, _) in path.match_indices('/') {
            let parent = &path[..end];
            let metadata = std::fs::symlink_metadata(self.root().join(parent)).ok()?;
            if !metadata.is_dir() {
                return (!tracked.contains(parent)).then(|| parent.to_string());
            }
        }
        std::fs::symlink_metadata(self.root().join(path))
            .ok()
            .map(|_| path.to_string())
    }

    fn snapshot_into_dropped_stash(
        &self,
        options: &[&str],
        paths: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> GitResult<Option<String>> {
        let before = self.stash_tip();
        self.git()
            .args(["stash", "push", "--quiet"])
            .args(options)
            .args(["--message", DISCARD_STASH_MESSAGE])
            .literal_paths(paths)
            .run()?;
        let after = self.stash_tip();
        if after == before {
            return Ok(None);
        }
        self.git().args(["stash", "drop", "--quiet"]).run()?;
        Ok(after)
    }

    fn stash_tip(&self) -> Option<String> {
        self.git()
            .args(["rev-parse", "--quiet", "--verify", "refs/stash"])
            .text()
            .ok()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::git::{StatusReport, WorkingStatus};

    fn status(test: &TestRepository) -> WorkingStatus {
        let StatusReport { status, .. } = test.repository.status().unwrap();
        status
    }

    fn paths(changes: &[FileChange]) -> Vec<&str> {
        changes.iter().map(|change| change.path.as_str()).collect()
    }

    fn repository_with_changes() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.commit_file("b.txt", "b\n", "Second");
        test.write("a.txt", "a changed\n");
        test.write("b.txt", "b changed\n");
        test.write("new.txt", "new\n");
        test
    }

    #[test]
    fn stages_and_unstages_files() {
        let test = repository_with_changes();

        test.repository
            .stage(&["a.txt".to_string(), "new.txt".to_string()])
            .unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["a.txt", "new.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["b.txt"]);

        test.repository.unstage(&["new.txt".to_string()]).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);

        test.repository.stage_all().unwrap();
        assert_eq!(status(&test).staged.len(), 3);
        test.repository.unstage_all().unwrap();
        assert!(status(&test).staged.is_empty());
        assert_eq!(status(&test).unstaged.len(), 3);
    }

    #[test]
    fn stages_and_unstages_before_the_first_commit() {
        let test = TestRepository::new();
        test.write("first.txt", "one\n");
        test.write("second.txt", "two\n");

        test.repository.stage_all().unwrap();
        assert_eq!(status(&test).staged.len(), 2);
        test.repository.unstage(&["first.txt".to_string()]).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["second.txt"]);
        test.repository.unstage_all().unwrap();
        assert!(status(&test).staged.is_empty());
        assert_eq!(test.read("first.txt"), "one\n");
    }

    #[test]
    fn discards_only_the_chosen_files_and_can_restore_them() {
        let test = repository_with_changes();
        let unstaged = status(&test).unstaged;
        let chosen: Vec<FileChange> = unstaged
            .into_iter()
            .filter(|change| change.path != "b.txt")
            .collect();

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert!(snapshot.tracked.is_some() && snapshot.untracked.is_some());
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("b.txt"), "b changed\n");
        assert!(!test.repository.root().join("new.txt").exists());
        assert!(test.repository.stashes().unwrap().is_empty());

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("a.txt"), "a changed\n");
        assert_eq!(test.read("new.txt"), "new\n");
        assert_eq!(test.read("b.txt"), "b changed\n");
    }

    #[test]
    fn restores_a_discard_next_to_staged_lines_without_a_conflict() {
        let test = TestRepository::new();
        test.commit_file("f.txt", "1\n2\n3\n4\n", "First");
        test.commit_file("gone.txt", "keep\n", "Second");
        test.write("f.txt", "1\ntwo\n3\n4\n");
        test.repository.stage(&["f.txt".to_string()]).unwrap();
        test.write("f.txt", "1\ntwo\nthree\n4\n");
        std::fs::remove_file(test.repository.root().join("gone.txt")).unwrap();
        let chosen = status(&test).unstaged;

        let snapshot = test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("f.txt"), "1\ntwo\n3\n4\n");
        assert_eq!(test.read("gone.txt"), "keep\n");

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("f.txt"), "1\ntwo\nthree\n4\n");
        assert!(!test.repository.root().join("gone.txt").exists());
        assert!(status(&test).conflicted.is_empty());
        assert_eq!(paths(&status(&test).staged), vec!["f.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["f.txt", "gone.txt"]);
    }

    #[test]
    fn refuses_to_restore_over_later_edits() {
        let test = repository_with_changes();
        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path == "a.txt")
            .collect();
        let snapshot = test.repository.discard(&chosen).unwrap();
        test.write("a.txt", "edited again\n");

        assert!(
            test.repository
                .restore_discarded(&snapshot, &chosen)
                .is_err()
        );
        assert_eq!(test.read("a.txt"), "edited again\n");
    }

    #[test]
    fn undoing_the_discard_of_a_new_file_leaves_the_other_files_alone() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a1\n", "First");
        test.write("a.txt", "a2\n");
        test.repository.stage(&["a.txt".to_string()]).unwrap();
        test.write("junk.txt", "junk\n");
        let chosen = status(&test).unstaged;
        let snapshot = test.repository.discard(&chosen).unwrap();
        assert!(!test.repository.root().join("junk.txt").exists());
        test.write("a.txt", "a3\n");
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();

        assert_eq!(test.read("junk.txt"), "junk\n");
        assert_eq!(test.read("a.txt"), "a3\n");
        assert_eq!(test.git(&["show", ":a.txt"]), "a3\n");
        assert!(status(&test).conflicted.is_empty());
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["junk.txt"]);
    }

    #[test]
    fn refuses_to_restore_anything_over_files_created_since_the_discard() {
        let test = repository_with_changes();
        test.write("drafts/plan.txt", "plan\n");
        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path != "b.txt")
            .collect();
        let snapshot = test.repository.discard(&chosen).unwrap();
        test.write("drafts", "now a file\n");

        assert!(
            test.repository
                .restore_discarded(&snapshot, &chosen)
                .is_err()
        );
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("drafts"), "now a file\n");
        assert!(!test.repository.root().join("new.txt").exists());

        std::fs::remove_file(test.repository.root().join("drafts")).unwrap();
        test.write("new.txt", "written again\n");

        assert!(
            test.repository
                .restore_discarded(&snapshot, &chosen)
                .is_err()
        );
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("new.txt"), "written again\n");
        assert!(!test.repository.root().join("drafts").exists());
    }

    #[test]
    fn acts_only_on_the_named_file_when_its_name_looks_like_a_pattern() {
        let test = TestRepository::new();
        test.commit_file("file[1].txt", "one\n", "First");
        test.commit_file("file1.txt", "one\n", "Second");
        test.write("file[1].txt", "two\n");
        test.write("file1.txt", "two\n");
        let named = vec!["file[1].txt".to_string()];

        test.repository.stage(&named).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["file[1].txt"]);
        test.repository.stage_all().unwrap();
        test.repository.unstage(&named).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["file1.txt"]);
        test.repository.unstage_all().unwrap();

        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path == "file[1].txt")
            .collect();
        let snapshot = test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("file[1].txt"), "one\n");
        assert_eq!(test.read("file1.txt"), "two\n");

        test.write("file1.txt", "three\n");
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("file[1].txt"), "two\n");
        assert_eq!(test.read("file1.txt"), "three\n");
    }

    #[test]
    fn acts_only_on_the_named_file_before_the_first_commit() {
        let test = TestRepository::new();
        test.write("file[1].txt", "one\n");
        test.write("file1.txt", "one\n");
        test.repository.stage_all().unwrap();
        test.write("file[1].txt", "two\n");
        test.write("file1.txt", "two\n");
        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path == "file[1].txt")
            .collect();

        test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("file[1].txt"), "one\n");
        assert_eq!(test.read("file1.txt"), "two\n");

        test.repository
            .unstage(&["file[1].txt".to_string()])
            .unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["file1.txt"]);
    }

    #[test]
    fn tells_whether_something_is_staged() {
        let test = TestRepository::new();
        test.write("first.txt", "first\n");
        assert!(!test.repository.has_staged_changes().unwrap());
        test.repository.stage(&["first.txt".to_string()]).unwrap();
        assert!(test.repository.has_staged_changes().unwrap());
        test.repository.commit("First", false).unwrap();
        assert!(!test.repository.has_staged_changes().unwrap());
    }

    #[test]
    fn discarding_without_commits_leaves_no_snapshot() {
        let test = TestRepository::new();
        test.write("draft.txt", "draft\n");
        let chosen = status(&test).unstaged;

        assert!(test.repository.discard(&chosen).unwrap().is_empty());
        assert!(!test.repository.root().join("draft.txt").exists());
        test.write("again.txt", "again\n");
        assert_eq!(test.repository.discard_all().unwrap(), None);
    }

    #[test]
    fn discarding_keeps_what_is_staged() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();
        test.write("a.txt", "a changed twice\n");
        test.repository.stage(&["b.txt".to_string()]).unwrap();
        let unstaged = status(&test).unstaged;
        let chosen: Vec<FileChange> = unstaged
            .into_iter()
            .filter(|change| change.path == "a.txt")
            .collect();

        test.repository.discard(&chosen).unwrap();

        assert_eq!(test.read("a.txt"), "a changed\n");
        assert_eq!(paths(&status(&test).staged), vec!["a.txt", "b.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["new.txt"]);
    }

    #[test]
    fn discards_everything_and_can_restore_it() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();
        test.git(&["stash", "push", "--quiet", "--", "b.txt"]);
        test.write("b.txt", "b again\n");

        let snapshot = test.repository.discard_all().unwrap().unwrap();

        assert!(status(&test).is_clean());
        assert_eq!(test.repository.stashes().unwrap().len(), 1);

        test.repository.restore_snapshot(&snapshot).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
        assert_eq!(test.read("b.txt"), "b again\n");
        assert_eq!(test.read("new.txt"), "new\n");
    }

    #[test]
    fn discarding_nothing_leaves_existing_stashes_alone() {
        let test = repository_with_changes();
        test.git(&["stash", "push", "--quiet", "--include-untracked"]);

        let snapshot = test.repository.discard_all().unwrap();

        assert_eq!(snapshot, None);
        assert_eq!(test.repository.stashes().unwrap().len(), 1);
    }

    #[test]
    fn commits_with_the_identity_of_the_repository() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository
            .commit("Change a\n\nWith a longer explanation.", false)
            .unwrap();

        assert_eq!(
            test.git(&["log", "-1", "--format=%an <%ae>|%s|%b"]).trim(),
            "Ada Lovelace <ada@example.com>|Change a|With a longer explanation."
        );
        assert_eq!(paths(&status(&test).unstaged), vec!["b.txt", "new.txt"]);
        assert_eq!(
            test.repository.head_message().unwrap(),
            "Change a\n\nWith a longer explanation."
        );
    }

    #[test]
    fn amends_the_last_commit() {
        let test = repository_with_changes();
        let before = test.git(&["rev-list", "--count", "HEAD"]);
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository.commit("Second, amended", true).unwrap();

        assert_eq!(test.git(&["rev-list", "--count", "HEAD"]), before);
        assert_eq!(test.repository.head_message().unwrap(), "Second, amended");
        assert!(test.git(&["show", "--stat", "--format="]).contains("a.txt"));
    }

    #[test]
    fn updates_the_message_without_taking_staged_changes() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository.amend_message("Second, reworded").unwrap();

        assert_eq!(test.repository.head_message().unwrap(), "Second, reworded");
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
        assert!(!test.git(&["show", "--stat", "--format="]).contains("a.txt"));
    }

    #[test]
    fn adds_patterns_to_the_ignore_file() {
        let test = repository_with_changes();
        test.write(".gitignore", "target");

        test.repository.ignore("new.txt").unwrap();

        assert_eq!(test.read(".gitignore"), "target\nnew.txt\n");
        assert_eq!(
            paths(&status(&test).unstaged),
            vec![".gitignore", "a.txt", "b.txt"]
        );
    }
}
