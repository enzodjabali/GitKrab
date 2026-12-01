use super::error::GitResult;
use super::repository::Repository;

impl Repository {
    pub fn create_tag(&self, name: &str, target: &str, message: &str) -> GitResult<()> {
        if message.trim().is_empty() {
            self.git().args(["tag", "--", name, target]).run()
        } else {
            self.git()
                .args(["tag", "--annotate", "--cleanup=whitespace", "--file", "-"])
                .args(["--", name, target])
                .input(message.trim())
                .run()
        }
    }

    pub fn annotate_tag(&self, name: &str, message: &str) -> GitResult<()> {
        let target = self.resolve(&format!("refs/tags/{name}"))?;
        self.git()
            .args([
                "tag",
                "--annotate",
                "--force",
                "--cleanup=whitespace",
                "--file",
                "-",
            ])
            .args(["--", name, &target])
            .input(message.trim())
            .run()
    }

    pub fn delete_tag(&self, name: &str) -> GitResult<()> {
        self.git().args(["tag", "--delete", "--", name]).run()
    }

    pub fn tag_object(&self, name: &str) -> GitResult<String> {
        let id = self
            .git()
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/tags/{name}"))
            .text()?;
        Ok(id.trim().to_string())
    }

    pub fn restore_tag(&self, name: &str, object: &str) -> GitResult<()> {
        self.git()
            .args(["update-ref", "--"])
            .arg(format!("refs/tags/{name}"))
            .args([object, ""])
            .run()
    }
}

#[cfg(test)]
mod tests {
    use crate::git::test_support::TestRepository;
    use crate::git::{Repository, Tag};

    fn tags(test: &TestRepository) -> Vec<Tag> {
        let remotes = test.repository.remotes().unwrap();
        test.repository.references(&remotes).unwrap().tags
    }

    #[test]
    fn creates_lightweight_and_annotated_tags() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.commit_file("a.txt", "b\n", "Second");

        test.repository.create_tag("1.0.0", &first, "").unwrap();
        test.repository
            .create_tag("1.1.0", "HEAD", "Second release")
            .unwrap();

        let tags = tags(&test);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].target, first);
        assert!(!tags[0].annotated);
        assert!(tags[1].annotated);
        assert_eq!(
            test.git(&["tag", "--list", "--format=%(contents:subject)", "1.1.0"])
                .trim(),
            "Second release"
        );

        test.repository.delete_tag("1.0.0").unwrap();
        assert_eq!(self::tags(&test).len(), 1);
    }

    #[test]
    fn annotates_a_lightweight_tag_on_the_same_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.commit_file("a.txt", "b\n", "Second");
        test.repository.create_tag("1.0.0", &first, "").unwrap();

        test.repository
            .annotate_tag("1.0.0", "First release")
            .unwrap();

        let tags = tags(&test);
        assert!(tags[0].annotated);
        assert_eq!(tags[0].target, first);
        assert_eq!(
            test.git(&["tag", "--list", "--format=%(contents:subject)", "1.0.0"])
                .trim(),
            "First release"
        );
    }

    #[test]
    fn keeps_the_lines_of_a_tag_message_that_start_with_a_hash() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let message = "#42 Hotfix release\n\n# Changes\n- fix crash";

        test.repository
            .create_tag("1.0.0", "HEAD", message)
            .unwrap();

        assert_eq!(
            test.git(&["tag", "--list", "--format=%(contents)", "1.0.0"])
                .trim(),
            message
        );
    }

    #[test]
    fn accepts_the_tag_names_git_accepts() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");

        for name in ["1.0.0", "release/2", "v 1", "-v1", "v1.lock", "a..b", "v1/"] {
            let created = test.repository.create_tag(name, "HEAD", "").is_ok();
            assert_eq!(Repository::is_valid_tag_name(name), created, "{name}");
        }
    }

    #[test]
    fn pushes_and_deletes_remote_tags() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository.create_tag("1.0.0", "HEAD", "").unwrap();

        test.repository.push_tag("origin", "1.0.0").unwrap();
        assert!(
            test.git(&["ls-remote", "--tags", "origin"])
                .contains("refs/tags/1.0.0")
        );

        test.repository
            .delete_remote_tag("origin", "1.0.0")
            .unwrap();
        assert!(test.git(&["ls-remote", "--tags", "origin"]).is_empty());
    }
}
