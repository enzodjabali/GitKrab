use std::path::PathBuf;

use super::repository::Repository;

const COMMON_DIRECTORY_FILE: &str = "commondir";
const SHALLOW_FILE: &str = "shallow";
const GRAFTS_FILE: &str = "info/grafts";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryBoundary {
    shallow: Option<Vec<u8>>,
    grafts: Option<Vec<u8>>,
}

impl Repository {
    pub fn history_boundary(&self) -> HistoryBoundary {
        let common_directory = self.common_directory();
        let read = |name: &str| std::fs::read(common_directory.join(name)).ok();
        HistoryBoundary {
            shallow: read(SHALLOW_FILE),
            grafts: read(GRAFTS_FILE),
        }
    }

    pub(super) fn common_directory(&self) -> PathBuf {
        let git_directory = self.git_directory();
        match std::fs::read_to_string(git_directory.join(COMMON_DIRECTORY_FILE)) {
            Ok(common_directory) => git_directory.join(common_directory.trim_end()),
            Err(_) => git_directory.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn follows_the_shallow_and_grafts_files() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "one\n", "First");
        test.commit_file("a.txt", "two\n", "Second");
        let git_directory = test.repository.git_directory().to_path_buf();
        let complete = test.repository.history_boundary();

        assert_eq!(complete, HistoryBoundary::default());
        std::fs::write(git_directory.join(SHALLOW_FILE), format!("{first}\n")).unwrap();
        let shallow = test.repository.history_boundary();
        assert_ne!(shallow, complete);
        assert_eq!(test.repository.history_boundary(), shallow);

        std::fs::create_dir_all(git_directory.join("info")).unwrap();
        std::fs::write(git_directory.join(GRAFTS_FILE), format!("{first}\n")).unwrap();
        assert_ne!(test.repository.history_boundary(), shallow);

        std::fs::remove_file(git_directory.join(SHALLOW_FILE)).unwrap();
        std::fs::remove_file(git_directory.join(GRAFTS_FILE)).unwrap();
        assert_eq!(test.repository.history_boundary(), complete);
    }

    #[test]
    fn a_linked_work_tree_reads_the_shared_shallow_file() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "one\n", "First");
        test.commit_file("a.txt", "two\n", "Second");
        let linked_root = test.repository.root().join("linked");
        test.git(&[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "linked",
            &linked_root.display().to_string(),
        ]);
        let linked = Repository::open(&linked_root).unwrap();
        let complete = linked.history_boundary();

        std::fs::write(
            test.repository.git_directory().join(SHALLOW_FILE),
            format!("{first}\n"),
        )
        .unwrap();

        assert_ne!(linked.git_directory(), test.repository.git_directory());
        assert_ne!(linked.history_boundary(), complete);
        assert_eq!(
            linked.history_boundary(),
            test.repository.history_boundary()
        );
    }
}
