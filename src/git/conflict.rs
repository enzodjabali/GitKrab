use super::error::GitResult;
use super::repository::Repository;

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
        let taken = self.git().args(["checkout", flag, "--", path]).run();
        match taken {
            Ok(()) => self.git().args(["add", "--", path]).run(),
            Err(_) => self
                .git()
                .args(["rm", "--quiet", "--force", "--", path])
                .run(),
        }
    }

    pub fn resolve_with(&self, path: &str, content: &str) -> GitResult<()> {
        std::fs::write(self.root().join(path), content)?;
        self.git().args(["add", "--", path]).run()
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
