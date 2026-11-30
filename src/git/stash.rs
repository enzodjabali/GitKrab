use super::error::{GitError, GitResult};
use super::model::Stash;
use super::repository::Repository;

impl Repository {
    pub fn stash_reference(&self, id: &str) -> GitResult<String> {
        self.stashes()?
            .iter()
            .find(|stash| stash.id == id)
            .map(Stash::reference)
            .ok_or_else(|| GitError::Io("This stash no longer exists".to_string()))
    }

    pub fn stash_push(&self, message: &str) -> GitResult<()> {
        let command = self.git().args(["stash", "push", "--quiet"]);
        let command = if self.hides_untracked_files() {
            command
        } else {
            command.arg("--include-untracked")
        };
        if message.trim().is_empty() {
            command.run()
        } else {
            command.args(["--message", message.trim()]).run()
        }
    }

    pub fn stash_pop(&self, reference: &str) -> GitResult<()> {
        self.git()
            .args(["stash", "pop", "--quiet", "--index", reference])
            .run()
    }

    pub fn stash_apply(&self, reference: &str) -> GitResult<()> {
        self.git()
            .args(["stash", "apply", "--quiet", "--index", reference])
            .run()
    }

    pub fn stash_drop(&self, reference: &str) -> GitResult<()> {
        self.git()
            .args(["stash", "drop", "--quiet", reference])
            .run()
    }
}

#[cfg(test)]
mod tests {
    use crate::git::test_support::TestRepository;

    #[test]
    fn stashes_and_restores_changes() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("a.txt", "changed\n");
        test.write("new.txt", "new\n");

        test.repository.stash_push("Half done").unwrap();
        assert!(test.repository.status().unwrap().status.is_clean());
        let stashes = test.repository.stashes().unwrap();
        assert_eq!(stashes.len(), 1);
        assert!(stashes[0].message.ends_with("Half done"));

        test.repository
            .stash_apply(&stashes[0].reference())
            .unwrap();
        assert_eq!(test.read("a.txt"), "changed\n");
        assert_eq!(test.repository.stashes().unwrap().len(), 1);

        test.git(&["checkout", "--quiet", "--", "a.txt"]);
        std::fs::remove_file(test.repository.root().join("new.txt")).unwrap();
        test.repository.stash_pop("stash@{0}").unwrap();
        assert_eq!(test.read("new.txt"), "new\n");
        assert!(test.repository.stashes().unwrap().is_empty());
    }

    #[test]
    fn finds_a_stash_after_others_were_added() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("a.txt", "old\n");
        test.repository.stash_push("Old experiment").unwrap();
        let old = test.repository.stashes().unwrap()[0].id.clone();
        test.write("a.txt", "new\n");
        test.repository.stash_push("Keep this one").unwrap();

        assert_eq!(test.repository.stash_reference(&old).unwrap(), "stash@{1}");
        test.repository
            .stash_drop(&test.repository.stash_reference(&old).unwrap())
            .unwrap();
        let left = test.repository.stashes().unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].message.ends_with("Keep this one"));
        assert!(test.repository.stash_reference(&old).is_err());
    }

    #[test]
    fn stashing_leaves_the_untracked_files_the_repository_hides_on_disk() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["config", "status.showUntrackedFiles", "no"]);
        test.write("a.txt", "changed\n");
        test.write(".ssh/id_ed25519", "private\n");

        test.repository.stash_push("").unwrap();

        assert_eq!(test.read("a.txt"), "a\n");
        assert!(test.repository.root().join(".ssh/id_ed25519").exists());
        test.repository.stash_pop("stash@{0}").unwrap();
        assert_eq!(test.read("a.txt"), "changed\n");
    }

    #[test]
    fn drops_a_stash() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("a.txt", "changed\n");
        test.repository.stash_push("").unwrap();

        test.repository.stash_drop("stash@{0}").unwrap();

        assert!(test.repository.stashes().unwrap().is_empty());
        assert_eq!(test.read("a.txt"), "a\n");
    }
}
