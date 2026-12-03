use std::collections::HashSet;
use std::fs::Metadata;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::error::GitResult;
use super::repository::Repository;

const INDEX_FILE: &str = "index";
const SETTLING_TIME: Duration = Duration::from_secs(2);
const ATTRIBUTES_FILE: &str = ".gitattributes";
const INFO_ATTRIBUTES_FILE: &str = "info/attributes";
const LOCAL_CONFIG_FILE: &str = "config";
const FILE_ORIGIN: &str = "file:";
const ATTRIBUTES_FILE_KEY: &str = "core.attributesfile";
const HOME_PREFIX: &str = "~/";
const HOME_VARIABLE: &str = "HOME";
const CONFIG_HOME_VARIABLE: &str = "XDG_CONFIG_HOME";
const DEFAULT_CONFIG_HOME: &str = ".config";
const DEFAULT_ATTRIBUTES_FILE: &str = "git/attributes";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkingFileStamp {
    length: u64,
    modified: Option<SystemTime>,
    changed: Option<SystemTime>,
    inode: u64,
    directory: bool,
}

impl WorkingFileStamp {
    pub const TELLS_EVERY_REWRITE: bool = cfg!(unix);

    pub fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        Some(Self {
            length: metadata.len(),
            modified: metadata.modified().ok(),
            changed: changed_time(&metadata),
            inode: inode(&metadata),
            directory: metadata.is_dir(),
        })
    }

    pub fn is_directory(self) -> bool {
        self.directory
    }

    pub fn is_settled_at(self, moment: SystemTime) -> bool {
        self.modified
            .max(self.changed)
            .and_then(|latest| moment.duration_since(latest).ok())
            .is_some_and(|age| age >= SETTLING_TIME)
    }
}

#[cfg(unix)]
fn changed_time(metadata: &Metadata) -> Option<SystemTime> {
    let seconds = u64::try_from(metadata.ctime()).ok()?;
    let nanoseconds = u32::try_from(metadata.ctime_nsec()).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanoseconds))
}

#[cfg(not(unix))]
fn changed_time(_metadata: &Metadata) -> Option<SystemTime> {
    None
}

#[cfg(unix)]
fn inode(metadata: &Metadata) -> u64 {
    metadata.ino()
}

#[cfg(not(unix))]
fn inode(_metadata: &Metadata) -> u64 {
    0
}

impl Repository {
    pub fn working_file_stamp(&self, path: &str) -> Option<WorkingFileStamp> {
        WorkingFileStamp::of(&self.root().join(path))
    }

    pub fn index_stamp(&self) -> Option<WorkingFileStamp> {
        WorkingFileStamp::of(&self.git_directory().join(INDEX_FILE))
    }

    pub fn diff_setting_files(&self, path: &str) -> GitResult<Vec<PathBuf>> {
        let listed = self
            .git()
            .args(["config", "--list", "--show-origin", "-z"])
            .text()?;
        let mut entries = listed.split('\0');
        let mut files = Vec::new();
        let mut attributes_file = None;
        while let (Some(origin), Some(entry)) = (entries.next(), entries.next()) {
            if let Some(file) = origin.strip_prefix(FILE_ORIGIN) {
                files.push(self.root().join(file));
            }
            if let Some((key, value)) = entry.split_once('\n')
                && key == ATTRIBUTES_FILE_KEY
            {
                attributes_file = Some(value.to_string());
            }
        }
        let common_directory = self.common_directory();
        files.push(common_directory.join(LOCAL_CONFIG_FILE));
        files.push(common_directory.join(INFO_ATTRIBUTES_FILE));
        files.extend(match attributes_file {
            Some(file) => self.expanded_path(&file),
            None => default_attributes_file(),
        });
        files.extend(
            Path::new(path)
                .ancestors()
                .skip(1)
                .map(|folder| self.root().join(folder).join(ATTRIBUTES_FILE)),
        );
        let mut seen = HashSet::new();
        files.retain(|file| seen.insert(file.clone()));
        Ok(files)
    }

    fn expanded_path(&self, path: &str) -> Option<PathBuf> {
        match path.strip_prefix(HOME_PREFIX) {
            Some(inside_home) => home_directory().map(|home| home.join(inside_home)),
            None => Some(self.root().join(path)),
        }
    }
}

fn home_directory() -> Option<PathBuf> {
    std::env::var_os(HOME_VARIABLE)
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

fn default_attributes_file() -> Option<PathBuf> {
    let config_home = std::env::var_os(CONFIG_HOME_VARIABLE)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_directory().map(|home| home.join(DEFAULT_CONFIG_HOME)))?;
    Some(config_home.join(DEFAULT_ATTRIBUTES_FILE))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use crate::git::test_support::TestRepository;

    #[cfg(unix)]
    const CLOCK_TICK: Duration = Duration::from_millis(50);

    #[cfg(unix)]
    fn modified_time(test: &TestRepository, path: &str) -> SystemTime {
        std::fs::metadata(test.repository.root().join(path))
            .and_then(|metadata| metadata.modified())
            .unwrap()
    }

    #[cfg(unix)]
    fn set_modified(test: &TestRepository, path: &str, moment: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(test.repository.root().join(path))
            .and_then(|file| file.set_modified(moment))
            .unwrap();
    }

    #[test]
    fn stamps_the_working_file_until_it_changes() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add the file");
        let stamp = test.repository.working_file_stamp("a.txt");

        assert!(stamp.is_some());
        assert_eq!(test.repository.working_file_stamp("a.txt"), stamp);
        test.write("a.txt", "one\ntwo\n");
        assert_ne!(test.repository.working_file_stamp("a.txt"), stamp);
        assert_eq!(test.repository.working_file_stamp("missing.txt"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_rewrite_that_keeps_the_size_and_the_modified_time_changes_the_stamp() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add the file");
        let past = SystemTime::now() - Duration::from_secs(300);
        set_modified(&test, "a.txt", past);
        let stamp = test.repository.working_file_stamp("a.txt");
        std::thread::sleep(CLOCK_TICK);

        test.write("a.txt", "two\n");
        set_modified(&test, "a.txt", past);

        assert_eq!(modified_time(&test, "a.txt"), past);
        assert_ne!(test.repository.working_file_stamp("a.txt"), stamp);
    }

    #[test]
    fn stamps_the_index_until_it_is_written() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add the file");
        let stamp = test.repository.index_stamp();

        assert!(stamp.is_some());
        test.write("b.txt", "two\n");
        assert_eq!(test.repository.index_stamp(), stamp);
        test.git(&["add", "b.txt"]);
        assert_ne!(test.repository.index_stamp(), stamp);
    }

    #[test]
    fn settles_once_the_file_has_not_changed_for_a_while() {
        let test = TestRepository::new();
        test.write("a.txt", "one\n");
        let stamp = test.repository.working_file_stamp("a.txt").unwrap();
        let now = SystemTime::now();

        assert!(!stamp.is_settled_at(now));
        assert!(!stamp.is_settled_at(SystemTime::UNIX_EPOCH));
        assert!(stamp.is_settled_at(now + Duration::from_secs(3)));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_whose_modified_time_was_set_back_is_not_settled_until_its_change_settles() {
        let test = TestRepository::new();
        test.write("a.txt", "one\n");
        set_modified(&test, "a.txt", SystemTime::now() - Duration::from_secs(300));
        let stamp = test.repository.working_file_stamp("a.txt").unwrap();
        let now = SystemTime::now();

        assert!(!stamp.is_settled_at(now));
        assert!(stamp.is_settled_at(now + Duration::from_secs(3)));
    }

    #[test]
    fn tells_a_folder_from_a_file() {
        let test = TestRepository::new();
        test.commit_file("lib/a.txt", "one\n", "Add the file");
        let is_directory = |path: &str| {
            test.repository
                .working_file_stamp(path)
                .map(|stamp| stamp.is_directory())
        };

        assert_eq!(is_directory("lib"), Some(true));
        assert_eq!(is_directory("lib/a.txt"), Some(false));
    }

    #[test]
    fn lists_every_file_that_shapes_the_diff_of_a_working_file() {
        let test = TestRepository::new();
        test.commit_file("src/ui/a.txt", "one\n", "Add the file");
        let root = test.repository.root().to_path_buf();
        let git_directory = test.repository.git_directory().to_path_buf();
        let custom = root.join("custom-attributes");
        test.git(&[
            "config",
            "core.attributesFile",
            &custom.display().to_string(),
        ]);

        let files = test.repository.diff_setting_files("src/ui/a.txt").unwrap();

        for expected in [
            git_directory.join("config"),
            git_directory.join("info/attributes"),
            custom,
            root.join(".gitattributes"),
            root.join("src/.gitattributes"),
            root.join("src/ui/.gitattributes"),
        ] {
            assert!(
                files.contains(&expected),
                "{expected:?} is not in {files:?}"
            );
        }
        assert!(!files.contains(&root.join("src/ui/a.txt/.gitattributes")));
        let mut unique = files.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), files.len());
    }

    #[test]
    fn a_linked_work_tree_lists_the_shared_config() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add the file");
        let linked_root = test.repository.root().join("linked");
        test.git(&[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "linked",
            &linked_root.display().to_string(),
        ]);
        let linked = crate::git::Repository::open(&linked_root).unwrap();
        let shared = test.repository.git_directory();
        std::fs::create_dir_all(shared.join("info")).unwrap();
        std::fs::write(shared.join("info/attributes"), "*.txt -diff\n").unwrap();
        let canonical = |file: &std::path::Path| std::fs::canonicalize(file).ok();

        let files: Vec<_> = linked
            .diff_setting_files("a.txt")
            .unwrap()
            .iter()
            .filter_map(|file| canonical(file))
            .collect();

        for expected in [shared.join("config"), shared.join("info/attributes")] {
            assert!(files.contains(&canonical(&expected).unwrap()));
        }
    }
}
