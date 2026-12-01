use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::command::GitCommand;
use super::identity::Identity;
use super::repository::Repository;

static NEXT_REPOSITORY: AtomicUsize = AtomicUsize::new(0);

pub struct TestRepository {
    pub repository: Repository,
    root: PathBuf,
    remote: Option<PathBuf>,
}

impl TestRepository {
    pub fn new() -> Self {
        let root = unique_directory();
        let repository = Repository::init(&root, "main")
            .expect("git must be installed to run the tests")
            .with_identity(Some(test_identity()));
        Self {
            repository,
            root,
            remote: None,
        }
    }

    pub fn with_remote() -> Self {
        let mut test = Self::new();
        let remote = unique_directory();
        std::fs::create_dir_all(&remote).unwrap();
        GitCommand::new()
            .directory(&remote)
            .args(["init", "--quiet", "--bare", "--initial-branch", "main"])
            .run()
            .unwrap();
        test.repository
            .add_remote("origin", &remote.display().to_string())
            .unwrap();
        test.remote = Some(remote);
        test
    }

    pub fn clone_remote(&self) -> Self {
        let remote = self.remote.as_ref().expect("the repository has no remote");
        let root = unique_directory();
        let repository = Repository::clone_from(&remote.display().to_string(), &root)
            .unwrap()
            .with_identity(Some(test_identity()));
        Self {
            repository,
            root,
            remote: None,
        }
    }

    pub fn git(&self, arguments: &[&str]) -> String {
        self.repository
            .git()
            .args(arguments)
            .text()
            .unwrap_or_else(|error| panic!("git {arguments:?} failed: {error}"))
    }

    pub fn write(&self, path: &str, content: &str) {
        self.write_bytes(path, content.as_bytes());
    }

    pub fn write_bytes(&self, path: &str, content: &[u8]) {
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
        if let Some(remote) = &self.remote {
            let _ = std::fs::remove_dir_all(remote);
        }
    }
}

fn unique_directory() -> PathBuf {
    let number = NEXT_REPOSITORY.fetch_add(1, Ordering::Relaxed);
    let directory =
        std::env::temp_dir().join(format!("gitkrab-test-{}-{number}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    directory
}

fn test_identity() -> Identity {
    Identity {
        name: "Ada Lovelace".to_string(),
        email: "ada@example.com".to_string(),
    }
}
