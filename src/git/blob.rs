use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::error::{GitError, GitResult};
use super::repository::Repository;

const PARTIAL_PREFIX: &str = ".partial-";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionLocation {
    Commit(String),
    Index,
    WorkingTree,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersion {
    pub location: VersionLocation,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionBytes {
    pub size: u64,
    pub bytes: Option<Vec<u8>>,
}

impl FileVersion {
    pub fn in_commit(commit: &str, path: &str) -> Self {
        Self {
            location: VersionLocation::Commit(commit.to_string()),
            path: path.to_string(),
        }
    }

    pub fn in_index(path: &str) -> Self {
        Self {
            location: VersionLocation::Index,
            path: path.to_string(),
        }
    }

    pub fn in_working_tree(path: &str) -> Self {
        Self {
            location: VersionLocation::WorkingTree,
            path: path.to_string(),
        }
    }

    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    fn object_name(&self) -> Option<String> {
        match &self.location {
            VersionLocation::Commit(commit) => Some(format!("{commit}:{}", self.path)),
            VersionLocation::Index => Some(format!(":{}", self.path)),
            VersionLocation::WorkingTree => None,
        }
    }
}

impl Repository {
    pub fn read_version(&self, version: &FileVersion, limit: u64) -> GitResult<VersionBytes> {
        let Some(name) = version.object_name() else {
            return read_file(&self.root().join(&version.path), limit);
        };
        let size = self.git().args(["cat-file", "-s"]).arg(&name).text()?;
        let size: u64 = size
            .trim()
            .parse()
            .map_err(|_| GitError::Io(format!("The size of {} could not be read", version.path)))?;
        if size > limit {
            return Ok(VersionBytes { size, bytes: None });
        }
        let bytes = self.git().args(["cat-file", "blob"]).arg(&name).output()?;
        Ok(VersionBytes {
            size: bytes.len() as u64,
            bytes: Some(bytes),
        })
    }

    pub fn export_version(&self, version: &FileVersion, folder: &Path) -> GitResult<PathBuf> {
        let Some(name) = version.object_name() else {
            return Ok(self.root().join(&version.path));
        };
        let id = self
            .git()
            .args(["rev-parse", "--verify"])
            .arg(&name)
            .text()?;
        let id = id.trim();
        let directory = folder.join(id);
        let target = directory.join(version.file_name());
        if target.is_file() {
            return Ok(target);
        }
        create_private_folder(&directory)?;
        let partial = directory.join(format!("{PARTIAL_PREFIX}{}", version.file_name()));
        self.git()
            .args(["cat-file", "blob", id])
            .write_output(File::create(&partial)?)?;
        protect_copy(&partial)?;
        std::fs::rename(&partial, &target)?;
        Ok(target)
    }
}

fn read_file(path: &Path, limit: u64) -> GitResult<VersionBytes> {
    let size = std::fs::metadata(path)?.len();
    if size > limit {
        return Ok(VersionBytes { size, bytes: None });
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let size = bytes.len() as u64;
    Ok(VersionBytes {
        size,
        bytes: (size <= limit).then_some(bytes),
    })
}

#[cfg(unix)]
fn create_private_folder(folder: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
}

#[cfg(unix)]
fn protect_copy(file: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o400))
}

#[cfg(not(unix))]
fn create_private_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)
}

#[cfg(not(unix))]
fn protect_copy(_file: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    const LIMIT: u64 = 1024;

    fn read(test: &TestRepository, version: &FileVersion) -> VersionBytes {
        test.repository.read_version(version, LIMIT).unwrap()
    }

    fn content(test: &TestRepository, version: &FileVersion) -> Vec<u8> {
        read(test, version)
            .bytes
            .expect("the version fits the limit")
    }

    #[test]
    fn reads_a_file_from_a_commit_the_index_and_the_working_tree() {
        let test = TestRepository::new();
        let first = test.commit_file("logo.png", "first\0", "Add the logo");
        test.commit_file("logo.png", "second\0", "Change the logo");
        test.write("logo.png", "staged\0");
        test.git(&["add", "logo.png"]);
        test.write("logo.png", "working\0");

        assert_eq!(
            content(&test, &FileVersion::in_commit(&first, "logo.png")),
            b"first\0"
        );
        assert_eq!(
            content(&test, &FileVersion::in_commit("HEAD", "logo.png")),
            b"second\0"
        );
        assert_eq!(
            content(&test, &FileVersion::in_index("logo.png")),
            b"staged\0"
        );
        assert_eq!(
            content(&test, &FileVersion::in_working_tree("logo.png")),
            b"working\0"
        );
    }

    #[test]
    fn reads_the_side_a_deletion_removed() {
        let test = TestRepository::new();
        let added = test.commit_file("assets/old.bin", "gone\0", "Add the file");
        test.git(&["rm", "--quiet", "assets/old.bin"]);
        test.git(&["commit", "--quiet", "--message", "Remove the file"]);

        assert_eq!(
            content(&test, &FileVersion::in_commit(&added, "assets/old.bin")),
            b"gone\0"
        );
        assert!(
            test.repository
                .read_version(&FileVersion::in_commit("HEAD", "assets/old.bin"), LIMIT)
                .is_err()
        );
        assert!(
            test.repository
                .read_version(&FileVersion::in_working_tree("assets/old.bin"), LIMIT)
                .is_err()
        );
    }

    #[test]
    fn gives_only_the_size_of_a_version_above_the_limit() {
        let test = TestRepository::new();
        let large = "x".repeat(LIMIT as usize + 1);
        let exact = "y".repeat(LIMIT as usize);
        test.commit_file("large.bin", &large, "Add a large file");
        test.commit_file("exact.bin", &exact, "Add a file at the limit");

        for version in [
            FileVersion::in_commit("HEAD", "large.bin"),
            FileVersion::in_index("large.bin"),
            FileVersion::in_working_tree("large.bin"),
        ] {
            assert_eq!(
                read(&test, &version),
                VersionBytes {
                    size: LIMIT + 1,
                    bytes: None
                },
                "{version:?}"
            );
        }
        assert_eq!(
            read(&test, &FileVersion::in_commit("HEAD", "exact.bin")).size,
            LIMIT
        );
        assert_eq!(
            content(&test, &FileVersion::in_working_tree("exact.bin")).len(),
            LIMIT as usize
        );
    }

    #[test]
    fn exports_a_stored_version_once_under_its_own_name() {
        let test = TestRepository::new();
        let first = test.commit_file("docs/report.pdf", "%PDF-1 first", "Add the report");
        test.commit_file("docs/report.pdf", "%PDF-1 second", "Change the report");
        let folder =
            std::env::temp_dir().join(format!("gitrsui-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);

        let old = FileVersion::in_commit(&first, "docs/report.pdf");
        let exported = test.repository.export_version(&old, &folder).unwrap();
        let again = test.repository.export_version(&old, &folder).unwrap();
        let current = test
            .repository
            .export_version(&FileVersion::in_index("docs/report.pdf"), &folder)
            .unwrap();
        let working = test
            .repository
            .export_version(&FileVersion::in_working_tree("docs/report.pdf"), &folder)
            .unwrap();

        assert_eq!(exported, again);
        assert_eq!(exported.file_name().unwrap(), "report.pdf");
        assert!(exported.starts_with(&folder));
        assert_eq!(std::fs::read(&exported).unwrap(), b"%PDF-1 first");
        assert_eq!(
            std::fs::metadata(&exported)
                .unwrap()
                .permissions()
                .readonly(),
            cfg!(unix)
        );
        assert_ne!(current, exported);
        assert_eq!(std::fs::read(&current).unwrap(), b"%PDF-1 second");
        assert_eq!(working, test.repository.root().join("docs/report.pdf"));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
