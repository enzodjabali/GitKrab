use super::error::GitResult;
use super::model::{ChangeKind, FileChange, Head, WorkingStatus};
use super::repository::Repository;

const UNCHANGED: char = '.';
const INITIAL_COMMIT: &str = "(initial)";
const DETACHED_HEAD: &str = "(detached)";
const SHOW_UNTRACKED_FILES_SETTING: &str = "status.showUntrackedFiles";
const FALSE_SPELLINGS: [&str; 3] = ["false", "no", "off"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusReport {
    pub head: Head,
    pub status: WorkingStatus,
}

impl Repository {
    pub fn status(&self) -> GitResult<StatusReport> {
        let untracked_files = if self.hides_untracked_files() {
            "--untracked-files=no"
        } else {
            "--untracked-files=all"
        };
        let output = self
            .git()
            .args([
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                untracked_files,
            ])
            .text()?;
        Ok(parse_status(&output))
    }

    pub fn hides_untracked_files(&self) -> bool {
        self.git()
            .args(["config", "--get", SHOW_UNTRACKED_FILES_SETTING])
            .text()
            .is_ok_and(|setting| means_false(setting.strip_suffix('\n').unwrap_or(&setting)))
    }
}

fn means_false(setting: &str) -> bool {
    setting.is_empty()
        || FALSE_SPELLINGS
            .iter()
            .any(|spelling| setting.eq_ignore_ascii_case(spelling))
        || setting.parse::<i64>() == Ok(0)
}

pub fn parse_status(output: &str) -> StatusReport {
    let mut object_id = String::new();
    let mut branch = String::new();
    let mut status = WorkingStatus::default();

    let mut entries = output.split('\0');
    while let Some(entry) = entries.next() {
        if let Some(value) = entry.strip_prefix("# branch.oid ") {
            object_id = value.to_string();
        } else if let Some(value) = entry.strip_prefix("# branch.head ") {
            branch = value.to_string();
        } else if let Some(rest) = entry.strip_prefix("1 ") {
            let mut fields = rest.splitn(8, ' ');
            let codes = fields.next().unwrap_or_default();
            if let Some(path) = fields.nth(6) {
                push_tracked(&mut status, codes, path, None);
            }
        } else if let Some(rest) = entry.strip_prefix("2 ") {
            let mut fields = rest.splitn(9, ' ');
            let codes = fields.next().unwrap_or_default();
            let path = fields.nth(7);
            let old_path = entries.next();
            if let Some(path) = path {
                push_tracked(&mut status, codes, path, old_path);
            }
        } else if let Some(rest) = entry.strip_prefix("u ") {
            if let Some(path) = rest.splitn(10, ' ').nth(9) {
                status
                    .conflicted
                    .push(change(path, None, ChangeKind::Conflicted));
            }
        } else if let Some(path) = entry.strip_prefix("? ") {
            status
                .unstaged
                .push(change(path, None, ChangeKind::Untracked));
        }
    }

    sort_changes(&mut status.staged);
    sort_changes(&mut status.unstaged);
    sort_changes(&mut status.conflicted);

    let head = if object_id == INITIAL_COMMIT {
        Head::Unborn(branch)
    } else if branch == DETACHED_HEAD {
        Head::Detached(object_id)
    } else {
        Head::Branch(branch)
    };
    StatusReport { head, status }
}

fn push_tracked(status: &mut WorkingStatus, codes: &str, path: &str, old_path: Option<&str>) {
    let mut codes = codes.chars();
    let staged = codes.next().unwrap_or(UNCHANGED);
    let unstaged = codes.next().unwrap_or(UNCHANGED);
    if let Some(kind) = ChangeKind::from_status_letter(staged) {
        status.staged.push(change(path, old_path, kind));
    }
    if let Some(kind) = ChangeKind::from_status_letter(unstaged) {
        status.unstaged.push(change(path, None, kind));
    }
}

fn change(path: &str, old_path: Option<&str>, kind: ChangeKind) -> FileChange {
    FileChange {
        path: path.to_string(),
        old_path: old_path.map(str::to_string),
        kind,
    }
}

pub fn sort_changes(changes: &mut [FileChange]) {
    changes.sort_by_cached_key(|change| change.path.to_lowercase());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    const HASH: &str = "0000000000000000000000000000000000000000";

    #[test]
    fn parses_branch_and_changes() {
        let output = format!(
            "# branch.oid abc123\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +1 -0\0\
             1 M. N... 100644 100644 100644 {HASH} {HASH} src/staged.rs\0\
             1 .M N... 100644 100644 100644 {HASH} {HASH} src/with space.rs\0\
             1 MM N... 100644 100644 100644 {HASH} {HASH} both.rs\0\
             1 D. N... 100644 000000 000000 {HASH} {HASH} gone.rs\0\
             2 R. N... 100644 100644 100644 {HASH} {HASH} R100 new name.rs\0old name.rs\0\
             u UU N... 100644 100644 100644 100644 {HASH} {HASH} {HASH} conflict.rs\0\
             ? notes.txt\0"
        );
        let report = parse_status(&output);

        assert_eq!(report.head, Head::Branch("main".to_string()));
        let staged: Vec<(&str, ChangeKind)> = report
            .status
            .staged
            .iter()
            .map(|change| (change.path.as_str(), change.kind))
            .collect();
        assert_eq!(
            staged,
            vec![
                ("both.rs", ChangeKind::Modified),
                ("gone.rs", ChangeKind::Deleted),
                ("new name.rs", ChangeKind::Renamed),
                ("src/staged.rs", ChangeKind::Modified),
            ]
        );
        assert_eq!(
            report.status.staged[2].old_path.as_deref(),
            Some("old name.rs")
        );
        let unstaged: Vec<(&str, ChangeKind)> = report
            .status
            .unstaged
            .iter()
            .map(|change| (change.path.as_str(), change.kind))
            .collect();
        assert_eq!(
            unstaged,
            vec![
                ("both.rs", ChangeKind::Modified),
                ("notes.txt", ChangeKind::Untracked),
                ("src/with space.rs", ChangeKind::Modified),
            ]
        );
        assert_eq!(report.status.conflicted[0].path, "conflict.rs");
        assert_eq!(report.status.change_count(), 8);
    }

    #[test]
    fn leaves_out_untracked_files_when_the_repository_hides_them() {
        let test = TestRepository::new();
        test.commit_file("config/app.toml", "debug = false\n", "Track the settings");
        test.git(&["config", "status.showUntrackedFiles", "no"]);
        test.write("config/app.toml", "debug = true\n");
        test.write(".ssh/id_ed25519", "private\n");

        let report = test.repository.status().unwrap();

        let unstaged: Vec<&str> = report
            .status
            .unstaged
            .iter()
            .map(|change| change.path.as_str())
            .collect();
        assert_eq!(unstaged, vec!["config/app.toml"]);
    }

    #[test]
    fn reads_every_spelling_of_the_setting_that_hides_untracked_files() {
        let test = TestRepository::new();
        assert!(!test.repository.hides_untracked_files());

        for (setting, hidden) in [
            ("no", true),
            ("false", true),
            ("off", true),
            ("0", true),
            ("No", true),
            ("OFF", true),
            ("", true),
            ("normal", false),
            ("all", false),
            ("true", false),
            ("yes", false),
            ("on", false),
            ("1", false),
        ] {
            test.git(&["config", SHOW_UNTRACKED_FILES_SETTING, setting]);
            assert_eq!(test.repository.hides_untracked_files(), hidden, "{setting}");
        }
    }

    #[test]
    fn follows_the_last_value_of_the_setting_that_hides_untracked_files() {
        let test = TestRepository::new();
        test.commit_file(".bashrc", "alias ll='ls -l'\n", "Track the shell settings");
        test.git(&["config", "--add", SHOW_UNTRACKED_FILES_SETTING, "all"]);
        test.git(&["config", "--add", SHOW_UNTRACKED_FILES_SETTING, "no"]);
        test.write(".bashrc", "alias la='ls -a'\n");
        test.write(".ssh/id_ed25519", "private\n");

        assert!(test.repository.hides_untracked_files());
        let report = test.repository.status().unwrap();
        let unstaged: Vec<&str> = report
            .status
            .unstaged
            .iter()
            .map(|change| change.path.as_str())
            .collect();
        assert_eq!(unstaged, vec![".bashrc"]);

        test.git(&["config", "--add", SHOW_UNTRACKED_FILES_SETTING, "normal"]);
        assert!(!test.repository.hides_untracked_files());
    }

    #[test]
    fn detects_detached_and_unborn_heads() {
        let detached = parse_status("# branch.oid abc123\0# branch.head (detached)\0");
        assert_eq!(detached.head, Head::Detached("abc123".to_string()));
        assert!(detached.status.is_clean());

        let unborn = parse_status("# branch.oid (initial)\0# branch.head main\0");
        assert_eq!(unborn.head, Head::Unborn("main".to_string()));
    }
}
