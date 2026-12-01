use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::error::{GitError, GitResult};
use super::repository::Repository;

const PARTIAL_PREFIX: &str = ".partial-";
const WORKING_COPY_PREFIX: &str = "working-tree-";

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
pub enum SaveTarget {
    File(PathBuf),
    Folder(PathBuf),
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

    pub fn export_copy(&self, version: &FileVersion, folder: &Path) -> GitResult<PathBuf> {
        if version.object_name().is_some() {
            return self.export_version(version, folder);
        }
        static NEXT_WORKING_COPY: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT_WORKING_COPY.fetch_add(1, Ordering::Relaxed);
        let directory = folder.join(format!("{WORKING_COPY_PREFIX}{number}"));
        let _ = std::fs::remove_dir_all(&directory);
        create_private_folder(&directory)?;
        let target = directory.join(version.file_name());
        std::fs::copy(self.root().join(&version.path), &target)?;
        protect_copy(&target)?;
        Ok(target)
    }

    pub fn save_version(&self, version: &FileVersion, target: SaveTarget) -> GitResult<PathBuf> {
        let target = match target {
            SaveTarget::File(path) => path,
            SaveTarget::Folder(folder) => unused_path(&folder, version.file_name()),
        };
        let Some(name) = version.object_name() else {
            std::fs::copy(self.root().join(&version.path), &target)?;
            return Ok(target);
        };
        let file_name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let partial = target.with_file_name(format!("{PARTIAL_PREFIX}{file_name}"));
        let written = self
            .git()
            .args(["cat-file", "blob"])
            .arg(&name)
            .write_output(File::create(&partial)?);
        if let Err(error) = written {
            let _ = std::fs::remove_file(&partial);
            return Err(error);
        }
        std::fs::rename(&partial, &target)?;
        Ok(target)
    }
}

fn unused_path(folder: &Path, name: &str) -> PathBuf {
    let wanted = folder.join(name);
    if !wanted.exists() {
        return wanted;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|number| folder.join(format!("{stem} ({number}){extension}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(wanted)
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

    fn scratch_folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("gitkrab-{name}-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn saves_a_stored_or_working_version_where_asked() {
        let test = TestRepository::new();
        let first = test.commit_file("dist/package.zip", "PK first\0", "Add the package");
        test.commit_file("dist/package.zip", "PK second\0", "Rebuild the package");
        test.write("dist/package.zip", "PK working\0");
        let folder = scratch_folder("save");
        let old = FileVersion::in_commit(&first, "dist/package.zip");
        let working = FileVersion::in_working_tree("dist/package.zip");
        let save = |version: &FileVersion, target| test.repository.save_version(version, target);

        let chosen = save(&old, SaveTarget::File(folder.join("old.zip"))).unwrap();
        let first_copy = save(&working, SaveTarget::Folder(folder.clone())).unwrap();
        let second_copy = save(&old, SaveTarget::Folder(folder.clone())).unwrap();

        assert_eq!(chosen, folder.join("old.zip"));
        assert_eq!(first_copy, folder.join("package.zip"));
        assert_eq!(second_copy, folder.join("package (2).zip"));
        assert_eq!(std::fs::read(&chosen).unwrap(), b"PK first\0");
        assert_eq!(std::fs::read(&first_copy).unwrap(), b"PK working\0");
        assert_eq!(std::fs::read(&second_copy).unwrap(), b"PK first\0");
        let mut names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["old.zip", "package (2).zip", "package.zip"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn leaves_nothing_behind_when_a_version_cannot_be_saved() {
        let test = TestRepository::new();
        test.commit_file("readme.md", "Hello\n", "Add the readme");
        let folder = scratch_folder("save-missing");

        let saved = test.repository.save_version(
            &FileVersion::in_commit("HEAD", "missing.md"),
            SaveTarget::Folder(folder.clone()),
        );

        assert!(saved.is_err());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn numbers_a_copy_instead_of_replacing_a_file() {
        let folder = scratch_folder("unused");
        std::fs::write(folder.join("logo.png"), b"taken").unwrap();
        std::fs::write(folder.join("logo (2).png"), b"taken").unwrap();
        std::fs::write(folder.join(".gitignore"), b"taken").unwrap();

        assert_eq!(unused_path(&folder, "notes.txt"), folder.join("notes.txt"));
        assert_eq!(
            unused_path(&folder, "logo.png"),
            folder.join("logo (3).png")
        );
        assert_eq!(
            unused_path(&folder, ".gitignore"),
            folder.join(".gitignore (2)")
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn exports_a_stored_version_once_under_its_own_name() {
        let test = TestRepository::new();
        let first = test.commit_file("docs/report.pdf", "%PDF-1 first", "Add the report");
        test.commit_file("docs/report.pdf", "%PDF-1 second", "Change the report");
        let folder =
            std::env::temp_dir().join(format!("gitkrab-export-test-{}", std::process::id()));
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

    #[test]
    fn copies_every_version_to_a_protected_file_under_its_own_name() {
        let test = TestRepository::new();
        let first = test.commit_file("dist/package.zip", "PK first\0", "Add the package");
        test.write("dist/package.zip", "PK working\0");
        let folder = scratch_folder("copy");
        let old = FileVersion::in_commit(&first, "dist/package.zip");
        let working = FileVersion::in_working_tree("dist/package.zip");

        let stored = test.repository.export_copy(&old, &folder).unwrap();
        let current = test.repository.export_copy(&working, &folder).unwrap();
        test.write("dist/package.zip", "PK changed\0");
        let changed = test.repository.export_copy(&working, &folder).unwrap();

        assert_eq!(
            stored,
            test.repository.export_version(&old, &folder).unwrap()
        );
        for (copy, content) in [
            (&stored, "PK first\0"),
            (&current, "PK working\0"),
            (&changed, "PK changed\0"),
        ] {
            assert!(copy.starts_with(&folder));
            assert_eq!(copy.file_name().unwrap(), "package.zip");
            assert_eq!(std::fs::read(copy).unwrap(), content.as_bytes());
            assert_eq!(
                std::fs::metadata(copy).unwrap().permissions().readonly(),
                cfg!(unix)
            );
        }
        assert_ne!(current, changed);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(!folder.exists());
    }
}
