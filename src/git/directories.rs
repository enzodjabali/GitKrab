use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::error::GitResult;
use super::repository::Repository;

const GIT_ENTRY: &str = ".git";

impl Repository {
    pub fn watched_directories(&self) -> GitResult<HashSet<PathBuf>> {
        let untracked: &[&str] = if self.hides_untracked_files() {
            &[]
        } else {
            &["--others", "--exclude-standard"]
        };
        let listed = self
            .git()
            .args(["ls-files", "-z", "--cached"])
            .args(untracked)
            .text()?;
        let mut directories = HashSet::from([self.root().to_path_buf()]);
        for path in listed.split('\0') {
            for parent in Path::new(path).ancestors().skip(1) {
                if parent.as_os_str().is_empty() || !directories.insert(self.root().join(parent)) {
                    break;
                }
            }
        }
        Ok(directories)
    }

    pub fn unignored_directories(
        &self,
        created: impl IntoIterator<Item = PathBuf>,
    ) -> GitResult<Vec<PathBuf>> {
        let created: Vec<PathBuf> = created
            .into_iter()
            .filter(|path| self.is_directory_inside_work_tree(path))
            .collect();
        if self.hides_untracked_files() {
            return self.tracked_directories_within(&created);
        }
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        let mut level = created;
        while !level.is_empty() {
            level.retain(|directory| seen.insert(directory.clone()));
            let kept = self.without_ignored(level)?;
            level = kept
                .iter()
                .flat_map(|directory| subdirectories(directory))
                .collect();
            found.extend(kept);
        }
        Ok(found)
    }

    fn tracked_directories_within(&self, created: &[PathBuf]) -> GitResult<Vec<PathBuf>> {
        if created.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .watched_directories()?
            .into_iter()
            .filter(|directory| created.iter().any(|new| directory.starts_with(new)))
            .collect())
    }

    fn is_directory_inside_work_tree(&self, path: &Path) -> bool {
        let inside_work_tree = path
            .strip_prefix(self.root())
            .is_ok_and(|relative| !relative.as_os_str().is_empty());
        inside_work_tree && !path.starts_with(self.git_directory()) && is_work_tree_directory(path)
    }

    fn without_ignored(&self, directories: Vec<PathBuf>) -> GitResult<Vec<PathBuf>> {
        if directories.is_empty() {
            return Ok(directories);
        }
        let relative: Vec<String> = directories
            .iter()
            .map(|directory| {
                directory
                    .strip_prefix(self.root())
                    .unwrap_or(directory)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let input: String = relative.iter().map(|path| format!("{path}\0")).collect();
        let output = self
            .git()
            .args(["check-ignore", "-z", "--stdin"])
            .input(input)
            .accept_exit_code(1)
            .text()?;
        let ignored: HashSet<&str> = output.split('\0').collect();
        Ok(directories
            .into_iter()
            .zip(&relative)
            .filter(|(_, path)| !ignored.contains(path.as_str()))
            .map(|(directory, _)| directory)
            .collect())
    }
}

fn is_work_tree_directory(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name != GIT_ENTRY)
        && path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
        && path.join(GIT_ENTRY).symlink_metadata().is_err()
}

fn subdirectories(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_work_tree_directory(path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    fn relative(
        test: &TestRepository,
        directories: impl IntoIterator<Item = PathBuf>,
    ) -> Vec<String> {
        let root = test.repository.root();
        let mut names: Vec<String> = directories
            .into_iter()
            .map(|directory| {
                directory
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn watches_the_folders_of_tracked_and_untracked_files_but_not_ignored_ones() {
        let test = TestRepository::new();
        test.commit_file(
            ".gitignore",
            "target/\nnode_modules/\n",
            "Ignore build output",
        );
        test.commit_file(
            "src/ui/repository/mod.rs",
            "mod store;\n",
            "Add a nested module",
        );
        test.write("notes/drafts/today.md", "untracked\n");
        test.write("target/debug/gitkrab", "binary\n");
        test.write("node_modules/left-pad/index.js", "module\n");

        let directories = test.repository.watched_directories().unwrap();

        assert!(directories.contains(test.repository.root()));
        assert_eq!(
            relative(&test, directories),
            vec![
                "",
                "notes",
                "notes/drafts",
                "src",
                "src/ui",
                "src/ui/repository"
            ]
        );
    }

    #[test]
    fn watches_only_tracked_folders_when_untracked_files_are_hidden() {
        let test = TestRepository::new();
        test.commit_file(".config/app/settings.toml", "theme\n", "Track a setting");
        test.git(&["config", "status.showUntrackedFiles", "no"]);
        test.write("projects/app/main.c", "untracked\n");
        test.write(".ssh/id_ed25519", "secret\n");

        let directories = test.repository.watched_directories().unwrap();

        assert_eq!(
            relative(&test, directories),
            vec!["", ".config", ".config/app"]
        );
    }

    #[test]
    fn follows_only_new_folders_with_tracked_files_when_untracked_files_are_hidden() {
        let test = TestRepository::new();
        test.commit_file("readme.txt", "home\n", "Start the dotfiles");
        test.git(&["config", "status.showUntrackedFiles", "no"]);
        test.commit_file(".local/bin/tool", "script\n", "Track a tool");
        test.write("downloads/archive/data.bin", "untracked\n");
        let created = vec![
            test.repository.root().join(".local"),
            test.repository.root().join("downloads"),
        ];

        let found = test.repository.unignored_directories(created).unwrap();

        assert_eq!(relative(&test, found), vec![".local", ".local/bin"]);
    }

    #[test]
    fn watches_the_parent_of_a_submodule_but_not_its_contents() {
        let dependency = TestRepository::new();
        dependency.commit_file("lib/core.txt", "library\n", "Add the library");
        let test = TestRepository::new();
        test.commit_file("README.md", "readme\n", "First");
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
        test.git(&["init", "--quiet", "scratch"]);
        test.write("scratch/notes.txt", "nested repository\n");

        let directories = test.repository.watched_directories().unwrap();

        assert_eq!(relative(&test, directories), vec!["", "libs"]);
    }

    #[test]
    fn follows_new_folders_unless_git_ignores_them() {
        let test = TestRepository::new();
        test.commit_file(".gitignore", "build/\n*.cache\n", "Ignore build output");
        let root = test.repository.root();
        test.write("feature/api/handler.rs", "fn handle() {}\n");
        test.write("feature/build/handler.o", "object\n");
        test.write("feature/data.cache/entry", "cached\n");
        std::fs::create_dir_all(root.join("feature/empty")).unwrap();
        std::fs::create_dir_all(root.join("build/release")).unwrap();
        test.git(&["init", "--quiet", "feature/vendored"]);

        let found = test
            .repository
            .unignored_directories([
                root.join("feature"),
                root.join("feature/api"),
                root.join("build"),
                root.join("feature/api/handler.rs"),
                root.join("missing"),
                root.join(".git"),
                root.to_path_buf(),
            ])
            .unwrap();

        assert_eq!(
            relative(&test, found),
            vec!["feature", "feature/api", "feature/empty"]
        );
    }
}
