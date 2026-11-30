use super::error::GitResult;
use super::repository::Repository;

const SUBMODULE_MODE: &str = "160000";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingOperation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl PendingOperation {
    pub fn label(&self) -> &'static str {
        match self {
            PendingOperation::Merge => "A merge",
            PendingOperation::Rebase => "A rebase",
            PendingOperation::CherryPick => "A cherry pick",
            PendingOperation::Revert => "A revert",
        }
    }

    pub fn can_skip(&self) -> bool {
        matches!(
            self,
            PendingOperation::Rebase | PendingOperation::CherryPick | PendingOperation::Revert
        )
    }

    fn command(&self) -> &'static str {
        match self {
            PendingOperation::Merge => "merge",
            PendingOperation::Rebase => "rebase",
            PendingOperation::CherryPick => "cherry-pick",
            PendingOperation::Revert => "revert",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictSide {
    Current,
    Incoming,
}

impl ConflictSide {
    fn stage(&self) -> &'static str {
        match self {
            ConflictSide::Current => "2",
            ConflictSide::Incoming => "3",
        }
    }
}

impl Repository {
    pub fn pending_operation(&self) -> Option<PendingOperation> {
        let exists = |name: &str| self.git_directory().join(name).exists();
        if exists("rebase-merge") || exists("rebase-apply") {
            Some(PendingOperation::Rebase)
        } else if exists("MERGE_HEAD") {
            Some(PendingOperation::Merge)
        } else if exists("CHERRY_PICK_HEAD") {
            Some(PendingOperation::CherryPick)
        } else if exists("REVERT_HEAD") {
            Some(PendingOperation::Revert)
        } else {
            None
        }
    }

    pub fn continue_operation(&self, operation: PendingOperation) -> GitResult<()> {
        self.git().args([operation.command(), "--continue"]).run()
    }

    pub fn abort_operation(&self, operation: PendingOperation) -> GitResult<()> {
        self.git().args([operation.command(), "--abort"]).run()
    }

    pub fn skip_operation(&self, operation: PendingOperation) -> GitResult<()> {
        self.git().args([operation.command(), "--skip"]).run()
    }

    pub fn take_side(&self, path: &str, side: ConflictSide) -> GitResult<()> {
        let flag = match side {
            ConflictSide::Current => "--ours",
            ConflictSide::Incoming => "--theirs",
        };
        if let Some(commit) = self.conflicted_submodule_commit(path, side.stage())? {
            return self
                .git()
                .args(["update-index", "--cacheinfo"])
                .arg(format!("{SUBMODULE_MODE},{commit},{path}"))
                .run();
        }
        let keeps_surviving_file = self
            .deleting_side(path)?
            .is_some_and(|deleting| deleting != side);
        if keeps_surviving_file && self.has_working_file(path) {
            return self.git().arg("add").literal_paths([path]).run();
        }
        let taken = self
            .git()
            .args(["checkout", flag])
            .literal_paths([path])
            .run();
        match taken {
            Ok(()) => self.git().arg("add").literal_paths([path]).run(),
            Err(_) => self
                .git()
                .args(["rm", "--quiet", "--force"])
                .literal_paths([path])
                .run(),
        }
    }

    fn has_working_file(&self, path: &str) -> bool {
        std::fs::symlink_metadata(self.root().join(path)).is_ok_and(|metadata| !metadata.is_dir())
    }

    fn conflicted_submodule_commit(&self, path: &str, stage: &str) -> GitResult<Option<String>> {
        let entries = self
            .git()
            .args(["ls-files", "--unmerged", "-z"])
            .literal_paths([path])
            .text()?;
        Ok(entries.split('\0').find_map(|entry| {
            let (description, entry_path) = entry.split_once('\t')?;
            let mut fields = description.split(' ');
            let (mode, object, entry_stage) = (fields.next()?, fields.next()?, fields.next()?);
            (entry_path == path && entry_stage == stage && mode == SUBMODULE_MODE)
                .then(|| object.to_string())
        }))
    }

    pub fn deleting_side(&self, path: &str) -> GitResult<Option<ConflictSide>> {
        let entries = self
            .git()
            .args(["ls-files", "--unmerged", "-z"])
            .literal_paths([path])
            .text()?;
        let stages: Vec<&str> = entries
            .split('\0')
            .filter_map(|entry| {
                let (description, entry_path) = entry.split_once('\t')?;
                if entry_path != path {
                    return None;
                }
                description.split(' ').nth(2)
            })
            .collect();
        let has = |side: ConflictSide| stages.contains(&side.stage());
        Ok(
            match (has(ConflictSide::Current), has(ConflictSide::Incoming)) {
                (false, true) => Some(ConflictSide::Current),
                (true, false) => Some(ConflictSide::Incoming),
                _ => None,
            },
        )
    }

    pub fn resolve_with(&self, path: &str, content: &str) -> GitResult<()> {
        std::fs::write(self.root().join(path), content)?;
        self.git().arg("add").literal_paths([path]).run()
    }

    pub fn working_file(&self, path: &str) -> GitResult<Option<String>> {
        let bytes = std::fs::read(self.root().join(path))?;
        if bytes.contains(&0) {
            return Ok(None);
        }
        Ok(String::from_utf8(bytes).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::ChangeKind;
    use crate::git::test_support::TestRepository;

    fn conflicted_merge() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "base\n", "Base");
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        test.commit_file("a.txt", "incoming\n", "Feature change");
        test.git(&["checkout", "--quiet", "main"]);
        test.commit_file("a.txt", "current\n", "Main change");
        assert!(test.repository.merge("feature", true).is_err());
        test
    }

    fn conflicted_paths(test: &TestRepository) -> Vec<String> {
        test.repository
            .status()
            .unwrap()
            .status
            .conflicted
            .into_iter()
            .map(|change| change.path)
            .collect()
    }

    #[test]
    fn reports_a_merge_with_conflicts() {
        let test = conflicted_merge();

        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::Merge)
        );
        assert_eq!(conflicted_paths(&test), vec!["a.txt"]);
        let status = test.repository.status().unwrap().status;
        assert_eq!(status.conflicted[0].kind, ChangeKind::Conflicted);
        assert!(
            test.repository
                .working_file("a.txt")
                .unwrap()
                .unwrap()
                .contains("<<<<<<<")
        );
        test.write("latin.txt", "x");
        std::fs::write(test.repository.root().join("latin.txt"), b"caf\xe9\n").unwrap();
        assert_eq!(test.repository.working_file("latin.txt").unwrap(), None);
        std::fs::write(test.repository.root().join("logo.png"), b"\x89PNG\0\0").unwrap();
        assert_eq!(test.repository.working_file("logo.png").unwrap(), None);
    }

    #[test]
    fn aborts_a_merge() {
        let test = conflicted_merge();

        test.repository
            .abort_operation(PendingOperation::Merge)
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
        assert_eq!(test.read("a.txt"), "current\n");
    }

    #[test]
    fn takes_one_side_and_continues() {
        let test = conflicted_merge();

        test.repository
            .take_side("a.txt", ConflictSide::Incoming)
            .unwrap();
        assert!(conflicted_paths(&test).is_empty());
        test.repository
            .continue_operation(PendingOperation::Merge)
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
        assert_eq!(test.read("a.txt"), "incoming\n");
        assert_eq!(
            test.git(&["rev-list", "--count", "--merges", "HEAD"])
                .trim(),
            "1"
        );
    }

    #[test]
    fn takes_a_side_only_for_the_named_file() {
        let test = TestRepository::new();
        test.write("c1.txt", "base\n");
        test.commit_file("c[1].txt", "base\n", "Base");
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        test.commit_file("c[1].txt", "incoming\n", "Feature change");
        test.git(&["checkout", "--quiet", "main"]);
        test.commit_file("c[1].txt", "current\n", "Main change");
        assert!(test.repository.merge("feature", true).is_err());
        test.write("c1.txt", "local edit\n");

        test.repository
            .take_side("c[1].txt", ConflictSide::Incoming)
            .unwrap();

        assert_eq!(test.read("c[1].txt"), "incoming\n");
        assert_eq!(test.read("c1.txt"), "local edit\n");
        let status = test.repository.status().unwrap().status;
        let staged: Vec<&str> = status
            .staged
            .iter()
            .map(|change| change.path.as_str())
            .collect();
        assert_eq!(staged, vec!["c[1].txt"]);
    }

    fn conflicted_submodule_merge() -> (TestRepository, String, String) {
        let dependency = TestRepository::new();
        dependency.commit_file("lib.txt", "base\n", "Base");
        dependency.git(&["checkout", "--quiet", "-b", "current"]);
        let current = dependency.commit_file("lib.txt", "current\n", "Current");
        dependency.git(&["checkout", "--quiet", "-b", "incoming", "main"]);
        let incoming = dependency.commit_file("lib.txt", "incoming\n", "Incoming");
        dependency.git(&["checkout", "--quiet", "main"]);

        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let url = dependency.repository.root().display().to_string();
        test.git(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "--quiet",
            &url,
            "libs/dep",
        ]);
        test.git(&["commit", "--quiet", "-m", "Add the dependency"]);
        let move_dependency = |commit: &str, message: &str| {
            test.git(&["-C", "libs/dep", "checkout", "--quiet", "--detach", commit]);
            test.git(&["add", "libs/dep"]);
            test.git(&["commit", "--quiet", "-m", message]);
        };
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        move_dependency(&incoming, "Feature dependency");
        test.git(&["checkout", "--quiet", "main"]);
        move_dependency(&current, "Main dependency");
        assert!(test.repository.merge("feature", true).is_err());
        assert_eq!(conflicted_paths(&test), vec!["libs/dep"]);
        (test, current, incoming)
    }

    #[test]
    fn takes_one_side_of_a_conflicted_submodule() {
        let (test, _, incoming) = conflicted_submodule_merge();

        test.repository
            .take_side("libs/dep", ConflictSide::Incoming)
            .unwrap();
        assert!(conflicted_paths(&test).is_empty());
        test.repository
            .continue_operation(PendingOperation::Merge)
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
        assert_eq!(test.git(&["rev-parse", "HEAD:libs/dep"]).trim(), incoming);

        let (test, current, _) = conflicted_submodule_merge();
        test.git(&["-C", "libs/dep", "checkout", "--quiet", "--detach", "main"]);

        test.repository
            .take_side("libs/dep", ConflictSide::Current)
            .unwrap();

        assert!(conflicted_paths(&test).is_empty());
        assert_eq!(test.git(&["rev-parse", ":libs/dep"]).trim(), current);
    }

    fn modify_delete_merge(deleted_by: ConflictSide) -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "base\n", "Base");
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        let change_or_delete = |deletes: bool, content: &str, message: &str| {
            if deletes {
                test.git(&["rm", "--quiet", "a.txt"]);
                test.git(&["commit", "--quiet", "--message", message]);
            } else {
                test.commit_file("a.txt", content, message);
            }
        };
        change_or_delete(
            deleted_by == ConflictSide::Incoming,
            "incoming\n",
            "Feature change",
        );
        test.git(&["checkout", "--quiet", "main"]);
        change_or_delete(
            deleted_by == ConflictSide::Current,
            "current\n",
            "Main change",
        );
        assert!(test.repository.merge("feature", true).is_err());
        assert_eq!(conflicted_paths(&test), vec!["a.txt"]);
        test
    }

    #[test]
    fn tells_which_side_deleted_a_conflicted_file() {
        let test = modify_delete_merge(ConflictSide::Incoming);
        assert_eq!(
            test.repository.deleting_side("a.txt").unwrap(),
            Some(ConflictSide::Incoming)
        );
        assert_eq!(test.read("a.txt"), "current\n");

        let test = modify_delete_merge(ConflictSide::Current);
        assert_eq!(
            test.repository.deleting_side("a.txt").unwrap(),
            Some(ConflictSide::Current)
        );
        assert_eq!(test.read("a.txt"), "incoming\n");

        let test = conflicted_merge();
        assert_eq!(test.repository.deleting_side("a.txt").unwrap(), None);
    }

    #[test]
    fn takes_the_deleting_side_of_a_modify_delete_conflict() {
        let test = modify_delete_merge(ConflictSide::Incoming);

        test.repository
            .take_side("a.txt", ConflictSide::Incoming)
            .unwrap();

        assert!(conflicted_paths(&test).is_empty());
        assert!(!test.repository.root().join("a.txt").exists());
        test.repository
            .continue_operation(PendingOperation::Merge)
            .unwrap();
        assert!(test.repository.status().unwrap().status.is_clean());
    }

    #[test]
    fn keeps_the_edits_made_to_the_surviving_file_of_a_modify_delete_conflict() {
        for (deleted_by, kept) in [
            (ConflictSide::Incoming, ConflictSide::Current),
            (ConflictSide::Current, ConflictSide::Incoming),
        ] {
            let test = modify_delete_merge(deleted_by);
            test.write("a.txt", "adapted\n");

            test.repository.take_side("a.txt", kept).unwrap();

            assert!(conflicted_paths(&test).is_empty());
            assert_eq!(test.read("a.txt"), "adapted\n");
            assert_eq!(test.git(&["show", ":a.txt"]), "adapted\n");
        }
    }

    #[test]
    fn restores_the_surviving_file_of_a_modify_delete_conflict_removed_from_disk() {
        let test = modify_delete_merge(ConflictSide::Incoming);
        std::fs::remove_file(test.repository.root().join("a.txt")).unwrap();

        test.repository
            .take_side("a.txt", ConflictSide::Current)
            .unwrap();

        assert!(conflicted_paths(&test).is_empty());
        assert_eq!(test.read("a.txt"), "current\n");
        assert_eq!(test.git(&["show", ":a.txt"]), "current\n");
    }

    #[test]
    fn resolves_with_edited_content() {
        let test = conflicted_merge();

        test.repository.resolve_with("a.txt", "both\n").unwrap();
        test.repository
            .continue_operation(PendingOperation::Merge)
            .unwrap();

        assert_eq!(test.read("a.txt"), "both\n");
        assert!(test.repository.status().unwrap().status.is_clean());
    }

    #[test]
    fn skips_an_empty_cherry_pick() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let picked = test.commit_file("a.txt", "b\n", "Second");
        assert!(test.repository.cherry_pick(&picked).is_err());
        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::CherryPick)
        );

        test.repository
            .skip_operation(PendingOperation::CherryPick)
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
    }

    #[test]
    fn continues_a_rebase_after_resolving() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "base\n", "Base");
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        test.commit_file("a.txt", "incoming\n", "Feature change");
        test.git(&["checkout", "--quiet", "main"]);
        test.commit_file("a.txt", "current\n", "Main change");
        test.git(&["checkout", "--quiet", "feature"]);
        assert!(test.repository.rebase("main").is_err());
        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::Rebase)
        );

        test.repository.resolve_with("a.txt", "resolved\n").unwrap();
        test.repository
            .continue_operation(PendingOperation::Rebase)
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
        assert_eq!(test.read("a.txt"), "resolved\n");
        assert_eq!(
            test.git(&["log", "-1", "--format=%s"]).trim(),
            "Feature change"
        );
    }
}
