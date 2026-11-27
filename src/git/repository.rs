use std::path::{Path, PathBuf};

use super::command::GitCommand;
use super::error::{GitError, GitResult};
use super::identity::Identity;

const NOT_A_REPOSITORY: &str = "not a git repository";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    root: PathBuf,
    git_directory: PathBuf,
    identity: Option<Identity>,
}

impl Repository {
    pub fn open(path: &Path) -> GitResult<Self> {
        let not_a_repository = || GitError::NotARepository(path.display().to_string());
        if !path.is_dir() {
            return Err(not_a_repository());
        }
        let output = GitCommand::new()
            .directory(path)
            .args(["rev-parse", "--show-toplevel", "--absolute-git-dir"])
            .text()
            .map_err(|error| match error {
                GitError::CommandFailed { message, .. } if message.contains(NOT_A_REPOSITORY) => {
                    not_a_repository()
                }
                other => other,
            })?;
        let mut lines = output.lines();
        let root = lines.next().ok_or_else(not_a_repository)?;
        let git_directory = lines.next().ok_or_else(not_a_repository)?;
        Ok(Self {
            root: PathBuf::from(root),
            git_directory: PathBuf::from(git_directory),
            identity: None,
        })
    }

    pub fn is_valid_branch_name(name: &str) -> bool {
        name != "@"
            && GitCommand::new()
                .args(["check-ref-format", "--branch", name])
                .run()
                .is_ok()
    }

    pub fn is_valid_tag_name(name: &str) -> bool {
        !name.starts_with('-') && is_valid_reference(&format!("refs/tags/{name}"))
    }

    pub fn is_valid_remote_name(name: &str) -> bool {
        is_valid_reference(&format!("refs/remotes/{name}/test"))
    }

    pub fn init(path: &Path, default_branch: &str) -> GitResult<Self> {
        std::fs::create_dir_all(path)?;
        GitCommand::new()
            .directory(path)
            .args(["init", "--initial-branch", default_branch])
            .run()?;
        Self::open(path)
    }

    pub fn clone_from(url: &str, destination: &Path) -> GitResult<Self> {
        GitCommand::new()
            .args(["clone", "--quiet", "--"])
            .arg(url)
            .arg(destination)
            .run()?;
        Self::open(destination)
    }

    pub fn create_first_commit(&self) -> GitResult<()> {
        const README: &str = "README.md";
        std::fs::write(self.root.join(README), format!("# {}\n", self.name()))?;
        self.git().args(["add", README]).run()?;
        self.git()
            .args(["commit", "--quiet", "--message", "Initial commit"])
            .run()
    }

    pub fn with_identity(mut self, identity: Option<Identity>) -> Self {
        self.identity = identity;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn git_directory(&self) -> &Path {
        &self.git_directory
    }

    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string())
    }

    pub fn git(&self) -> GitCommand {
        let command = GitCommand::new().directory(&self.root);
        match &self.identity {
            Some(identity) => command
                .env("GIT_AUTHOR_NAME", &identity.name)
                .env("GIT_AUTHOR_EMAIL", &identity.email)
                .env("GIT_COMMITTER_NAME", &identity.name)
                .env("GIT_COMMITTER_EMAIL", &identity.email),
            None => command,
        }
    }
}

fn is_valid_reference(reference: &str) -> bool {
    GitCommand::new()
        .args(["check-ref-format", reference])
        .run()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn keeps_the_reason_git_gives_for_not_opening_a_repository() {
        let test = TestRepository::new();
        let config = test.repository.git_directory().join("config");
        let mut content = std::fs::read_to_string(&config).unwrap();
        content.push_str("[core\n");
        std::fs::write(&config, content).unwrap();

        let error = Repository::open(test.repository.root()).unwrap_err();

        assert!(error.to_string().contains("bad config line"), "{error}");
    }
}
