use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::identity::Identity;
use super::repository::Repository;

static NEXT_REPOSITORY: AtomicUsize = AtomicUsize::new(0);

pub struct TestRepository {
    pub repository: Repository,
    root: PathBuf,
}

impl TestRepository {
    pub fn new() -> Self {
        let number = NEXT_REPOSITORY.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("gitrsui-test-{}-{number}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repository = Repository::init(&root, "main")
            .expect("git must be installed to run the tests")
            .with_identity(Some(Identity {
                name: "Ada Lovelace".to_string(),
                email: "ada@example.com".to_string(),
            }));
        Self { repository, root }
    }

    pub fn git(&self, arguments: &[&str]) -> String {
        self.repository
            .git()
            .args(arguments)
            .text()
            .unwrap_or_else(|error| panic!("git {arguments:?} failed: {error}"))
    }

    pub fn write(&self, path: &str, content: &str) {
        let target = self.root.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(target, content).unwrap();
    }

    pub fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root.join(path)).unwrap()
    }

    pub fn commit_file(&self, path: &str, content: &str, message: &str) -> String {
        self.write(path, content);
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", message]);
        self.git(&["rev-parse", "HEAD"]).trim().to_string()
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
