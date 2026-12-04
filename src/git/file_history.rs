use super::diff::parse_name_status;
use super::error::GitResult;
use super::log::parse_commit;
use super::model::{ChangeKind, Commit, FileChange, SharedStrings};
use super::repository::Repository;

const RECORD_SEPARATOR: char = '\u{1e}';
const COMMIT_TERMINATOR: char = '\0';
const HISTORY_FORMAT: &str =
    "--format=%x1e%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%s%x1f%b";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRevision {
    pub commit: Commit,
    pub change: FileChange,
}

impl Repository {
    pub fn file_history(
        &self,
        revisions: &[String],
        path: &str,
        limit: usize,
    ) -> GitResult<Vec<FileRevision>> {
        let output = self
            .git()
            .args(["log", "--follow", "--name-status", "-z", HISTORY_FORMAT])
            .arg(format!("--max-count={limit}"))
            .args(revisions)
            .literal_paths([path])
            .text()?;
        Ok(parse_file_history(&output, path))
    }
}

fn parse_file_history(output: &str, path: &str) -> Vec<FileRevision> {
    let mut current_path = path.to_string();
    let mut shared = SharedStrings::default();
    output
        .split(RECORD_SEPARATOR)
        .filter_map(|record| {
            let (commit, status) = record.split_once(COMMIT_TERMINATOR)?;
            let commit = parse_commit(commit, &mut shared)?;
            let change = parse_name_status(status.trim_start_matches('\n'))
                .into_iter()
                .next()
                .unwrap_or_else(|| FileChange {
                    path: current_path.clone(),
                    old_path: None,
                    kind: ChangeKind::Modified,
                });
            current_path = change.old_path.clone().unwrap_or(change.path.clone());
            Some(FileRevision { commit, change })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn lists_the_commits_that_changed_a_file() {
        let test = TestRepository::new();
        let created = test.commit_file("notes.txt", "one\n", "Start the notes");
        test.commit_file("other.txt", "x\n", "Add another file");
        let edited = test.commit_file(
            "notes.txt",
            "one\ntwo\n",
            "Extend the notes\n\nWith a body.",
        );

        let history = test.repository.file_history(&[], "notes.txt", 50).unwrap();

        let ids: Vec<&str> = history
            .iter()
            .map(|revision| &*revision.commit.id)
            .collect();
        assert_eq!(ids, vec![edited.as_str(), created.as_str()]);
        assert_eq!(&*history[0].commit.summary, "Extend the notes");
        assert_eq!(&*history[0].commit.body, "With a body.");
        assert_eq!(history[0].change.kind, ChangeKind::Modified);
        assert_eq!(history[1].change.kind, ChangeKind::Added);
        assert_eq!(history[1].change.path, "notes.txt");
    }

    #[test]
    fn follows_a_file_across_a_rename() {
        let test = TestRepository::new();
        test.commit_file("old.txt", "one\ntwo\nthree\n", "Add the file");
        test.git(&["mv", "old.txt", "new.txt"]);
        test.git(&["commit", "--quiet", "-m", "Rename the file"]);
        test.commit_file("new.txt", "one\ntwo\nthree\nfour\n", "Extend the file");

        let history = test.repository.file_history(&[], "new.txt", 50).unwrap();

        let summary: Vec<(&str, ChangeKind, &str)> = history
            .iter()
            .map(|revision| {
                (
                    &*revision.commit.summary,
                    revision.change.kind,
                    revision.change.path.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("Extend the file", ChangeKind::Modified, "new.txt"),
                ("Rename the file", ChangeKind::Renamed, "new.txt"),
                ("Add the file", ChangeKind::Added, "old.txt"),
            ]
        );
        assert_eq!(history[1].change.old_path.as_deref(), Some("old.txt"));
    }

    #[test]
    fn lists_only_the_commits_of_the_named_file() {
        let test = TestRepository::new();
        let created = test.commit_file("file[1].txt", "one\n", "Add the file");
        test.commit_file("file1.txt", "one\n", "Add a file with a similar name");

        let history = test
            .repository
            .file_history(&[], "file[1].txt", 50)
            .unwrap();

        let ids: Vec<&str> = history
            .iter()
            .map(|revision| &*revision.commit.id)
            .collect();
        assert_eq!(ids, vec![created.as_str()]);
    }

    #[test]
    fn stops_at_the_requested_revision_and_limit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "1\n", "First");
        test.commit_file("a.txt", "2\n", "Second");
        test.commit_file("a.txt", "3\n", "Third");

        let from_first = test.repository.file_history(&[first], "a.txt", 50).unwrap();
        let limited = test.repository.file_history(&[], "a.txt", 2).unwrap();

        assert_eq!(from_first.len(), 1);
        assert_eq!(limited.len(), 2);
        assert_eq!(&*limited[0].commit.summary, "Third");
    }

    #[cfg(unix)]
    #[test]
    fn keeps_names_with_quotes_and_control_characters_as_they_are() {
        let test = TestRepository::new();
        test.commit_file("say \"hi\".txt", "one\ntwo\nthree\n", "Add the file");
        test.git(&["mv", "say \"hi\".txt", "tab\there.txt"]);
        test.git(&["commit", "--quiet", "-m", "Rename the file"]);
        test.commit_file(
            "tab\there.txt",
            "one\ntwo\nthree\nfour\n",
            "Extend the file",
        );

        let history = test
            .repository
            .file_history(&[], "tab\there.txt", 50)
            .unwrap();

        let paths: Vec<(&str, Option<&str>)> = history
            .iter()
            .map(|revision| {
                (
                    revision.change.path.as_str(),
                    revision.change.old_path.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            paths,
            vec![
                ("tab\there.txt", None),
                ("tab\there.txt", Some("say \"hi\".txt")),
                ("say \"hi\".txt", None),
            ]
        );
        let patch = test
            .repository
            .commit_file_patch(&history[0].commit, &history[0].change, 3)
            .unwrap();
        assert!(patch.contains("+four"), "{patch}");
        let blame = test
            .repository
            .blame(Some(&history[1].commit.id), &history[1].change.path)
            .unwrap();
        assert_eq!(blame.lines.len(), 3);
    }
}
