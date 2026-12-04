use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::command::GitCommand;
use super::error::{GitError, GitResult};
use super::identity::Identity;

const NOT_A_REPOSITORY: &str = "not a git repository";
const DOT_GIT: &str = ".git";
const GIT_DIR_VARIABLE: &str = "GIT_DIR";
const GIT_WORK_TREE_VARIABLE: &str = "GIT_WORK_TREE";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    root: PathBuf,
    git_directory: PathBuf,
    location: PathBuf,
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
        let root = PathBuf::from(lines.next().ok_or_else(not_a_repository)?);
        let git_directory = PathBuf::from(lines.next().ok_or_else(not_a_repository)?);
        let location = if finds_git_directory(&root, &git_directory) {
            root.clone()
        } else {
            holding_folder(&git_directory)
        };
        Ok(Self {
            root,
            git_directory,
            location,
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

    pub fn location(&self) -> &Path {
        &self.location
    }

    pub fn name(&self) -> String {
        self.location
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.location.display().to_string())
    }

    pub fn git(&self) -> GitCommand {
        let command = GitCommand::new().directory(&self.root);
        let command = if self.is_found_from_its_work_tree() {
            command
        } else {
            command
                .env(GIT_DIR_VARIABLE, &self.git_directory.to_string_lossy())
                .env(GIT_WORK_TREE_VARIABLE, &self.root.to_string_lossy())
        };
        match &self.identity {
            Some(identity) => command
                .env("GIT_AUTHOR_NAME", &identity.name)
                .env("GIT_AUTHOR_EMAIL", &identity.email)
                .env("GIT_COMMITTER_NAME", &identity.name)
                .env("GIT_COMMITTER_EMAIL", &identity.email),
            None => command,
        }
    }

    fn is_found_from_its_work_tree(&self) -> bool {
        self.location == self.root
    }
}

fn finds_git_directory(root: &Path, git_directory: &Path) -> bool {
    GitCommand::new()
        .directory(root)
        .args(["rev-parse", "--absolute-git-dir"])
        .text()
        .is_ok_and(|output| output.lines().next().map(Path::new) == Some(git_directory))
}

fn holding_folder(git_directory: &Path) -> PathBuf {
    match git_directory.parent() {
        Some(parent) if git_directory.file_name() == Some(OsStr::new(DOT_GIT)) => {
            parent.to_path_buf()
        }
        _ => git_directory.to_path_buf(),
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
    use crate::git::SharedStrings;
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

    fn identity() -> Identity {
        Identity {
            name: "Ada Lovelace".to_string(),
            email: "ada@example.com".to_string(),
        }
    }

    fn summaries(repository: &Repository) -> Vec<String> {
        repository
            .log(&["HEAD".to_string()], 0, 10, &mut SharedStrings::default())
            .unwrap()
            .into_iter()
            .map(|commit| commit.summary.into_string())
            .collect()
    }

    fn commit_everything(repository: &Repository, message: &str) {
        repository.git().args(["add", "--all"]).run().unwrap();
        repository
            .git()
            .args(["commit", "--quiet", "--message", message])
            .run()
            .unwrap();
    }

    #[test]
    fn works_in_a_work_tree_set_by_core_worktree_inside_another_repository() {
        let outer = TestRepository::new();
        outer.commit_file("outer.txt", "outer\n", "Outer commit");
        let holder = outer.repository.root().join("meta");
        let site = outer.repository.root().join("site");
        Repository::init(&holder, "main").unwrap();
        outer.write("site/site.txt", "site\n");
        GitCommand::new()
            .directory(&holder)
            .args(["config", "core.worktree"])
            .arg(&site)
            .run()
            .unwrap();
        outer.write("outer.txt", "outer changed\n");

        let repository = Repository::open(&holder)
            .unwrap()
            .with_identity(Some(identity()));
        commit_everything(&repository, "Site commit");

        assert_eq!(repository.root(), site);
        assert_eq!(repository.git_directory(), holder.join(".git"));
        assert_eq!(repository.location(), holder);
        assert_eq!(repository.name(), "meta");
        assert_eq!(summaries(&repository), vec!["Site commit"]);
        assert!(repository.status().unwrap().status.is_clean());
        assert_eq!(summaries(&outer.repository), vec!["Outer commit"]);
        assert_eq!(outer.read("outer.txt"), "outer changed\n");
    }

    #[test]
    fn works_in_the_work_tree_of_a_bare_layout_repository() {
        let outer = TestRepository::new();
        outer.commit_file("outer.txt", "outer\n", "Outer commit");
        let dotfiles = outer.repository.root().join("dotfiles");
        let home = outer.repository.root().join("home");
        std::fs::create_dir_all(&dotfiles).unwrap();
        outer.write("home/.profile", "export EDITOR=vi\n");
        let git = || GitCommand::new().directory(&dotfiles);
        git()
            .args(["init", "--quiet", "--bare", "--initial-branch", "main"])
            .run()
            .unwrap();
        git().args(["config", "core.bare", "false"]).run().unwrap();
        git()
            .args(["config", "core.worktree"])
            .arg(&home)
            .run()
            .unwrap();

        let repository = Repository::open(&dotfiles)
            .unwrap()
            .with_identity(Some(identity()));
        commit_everything(&repository, "Track the profile");

        assert_eq!(repository.root(), home);
        assert_eq!(repository.git_directory(), dotfiles);
        assert_eq!(repository.location(), dotfiles);
        assert_eq!(repository.name(), "dotfiles");
        assert_eq!(summaries(&repository), vec!["Track the profile"]);
        assert_eq!(summaries(&outer.repository), vec!["Outer commit"]);
    }

    #[test]
    fn lets_git_find_ordinary_repositories_and_linked_work_trees() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let linked_root = test.repository.root().join("linked");
        test.repository
            .git()
            .args(["worktree", "add", "--quiet", "-b", "side"])
            .arg(&linked_root)
            .run()
            .unwrap();
        let linked = Repository::open(&linked_root).unwrap();

        let exported = test.git(&[
            "-c",
            "alias.exported=!printenv GIT_DIR GIT_WORK_TREE; true",
            "exported",
        ]);

        assert_eq!(exported, "");
        assert_eq!(test.repository.location(), test.repository.root());
        assert_eq!(linked.root(), linked_root);
        assert_eq!(linked.location(), linked_root);
    }
}
