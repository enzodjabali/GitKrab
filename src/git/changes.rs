use super::error::GitResult;
use super::model::{ChangeKind, FileChange};
use super::repository::Repository;

const DISCARD_STASH_MESSAGE: &str = "gitrsui discarded changes";

impl Repository {
    pub fn has_commits(&self) -> bool {
        self.git()
            .args(["rev-parse", "--quiet", "--verify", "HEAD"])
            .run()
            .is_ok()
    }

    pub fn stage(&self, paths: &[String]) -> GitResult<()> {
        self.git().args(["add", "--all", "--"]).args(paths).run()
    }

    pub fn stage_all(&self) -> GitResult<()> {
        self.git().args(["add", "--all"]).run()
    }

    pub fn unstage(&self, paths: &[String]) -> GitResult<()> {
        if self.has_commits() {
            self.git()
                .args(["reset", "--quiet", "HEAD", "--"])
                .args(paths)
                .run()
        } else {
            self.git()
                .args(["rm", "--cached", "--quiet", "-r", "--"])
                .args(paths)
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

    pub fn discard(&self, changes: &[FileChange]) -> GitResult<Vec<String>> {
        if !self.has_commits() {
            self.discard_without_snapshot(changes)?;
            return Ok(Vec::new());
        }
        let (untracked, tracked): (Vec<&FileChange>, Vec<&FileChange>) = changes
            .iter()
            .partition(|change| change.kind == ChangeKind::Untracked);
        let mut snapshots = Vec::new();
        if !tracked.is_empty() {
            snapshots.extend(self.snapshot_into_dropped_stash("--keep-index", &tracked)?);
        }
        if !untracked.is_empty() {
            snapshots.extend(self.snapshot_into_dropped_stash("--include-untracked", &untracked)?);
        }
        Ok(snapshots)
    }

    pub fn discard_all(&self) -> GitResult<Vec<String>> {
        if !self.has_commits() {
            self.git()
                .args(["rm", "--cached", "--quiet", "-r", "--ignore-unmatch", "."])
                .run()?;
            self.git()
                .args(["clean", "--force", "-d", "--quiet"])
                .run()?;
            return Ok(Vec::new());
        }
        let snapshot = self.snapshot_into_dropped_stash("--include-untracked", &[])?;
        Ok(snapshot.into_iter().collect())
    }

    pub fn restore_snapshots(&self, snapshots: &[String], with_index: bool) -> GitResult<()> {
        for snapshot in snapshots {
            let command = self.git().args(["stash", "apply", "--quiet"]);
            let command = if with_index {
                command.arg("--index")
            } else {
                command
            };
            command.arg(snapshot).run()?;
        }
        Ok(())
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
                    .args(["checkout", "--quiet", "--"])
                    .arg(&change.path)
                    .run()?;
            }
        }
        Ok(())
    }

    fn snapshot_into_dropped_stash(
        &self,
        option: &str,
        changes: &[&FileChange],
    ) -> GitResult<Option<String>> {
        let before = self.stash_tip();
        self.git()
            .args(["stash", "push", "--quiet", option])
            .args(["--message", DISCARD_STASH_MESSAGE, "--"])
            .args(changes.iter().map(|change| &change.path))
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

        let snapshots = test.repository.discard(&chosen).unwrap();

        assert_eq!(snapshots.len(), 2);
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("b.txt"), "b changed\n");
        assert!(!test.repository.root().join("new.txt").exists());
        assert!(test.repository.stashes().unwrap().is_empty());

        test.repository
            .restore_snapshots(&snapshots, false)
            .unwrap();
        assert_eq!(test.read("a.txt"), "a changed\n");
        assert_eq!(test.read("new.txt"), "new\n");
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

        let snapshots = test.repository.discard_all().unwrap();

        assert!(status(&test).is_clean());
        assert_eq!(test.repository.stashes().unwrap().len(), 1);

        test.repository.restore_snapshots(&snapshots, true).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
        assert_eq!(test.read("b.txt"), "b again\n");
        assert_eq!(test.read("new.txt"), "new\n");
    }

    #[test]
    fn discarding_nothing_leaves_existing_stashes_alone() {
        let test = repository_with_changes();
        test.git(&["stash", "push", "--quiet", "--include-untracked"]);

        let snapshots = test.repository.discard_all().unwrap();

        assert!(snapshots.is_empty());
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
