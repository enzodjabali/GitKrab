use std::collections::HashMap;
use std::time::SystemTime;

use super::error::GitResult;
use super::repository::Repository;

const COMMIT_ID_LENGTH: usize = 40;
const UNCOMMITTED_ID: &str = "0000000000000000000000000000000000000000";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlameCommit {
    pub id: String,
    pub author: String,
    pub author_email: String,
    pub time: i64,
    pub summary: String,
}

impl BlameCommit {
    pub fn is_uncommitted(&self) -> bool {
        self.id == UNCOMMITTED_ID
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    pub commit: usize,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blame {
    pub commits: Vec<BlameCommit>,
    pub lines: Vec<BlameLine>,
}

impl Blame {
    pub fn starts_group(&self, line: usize) -> bool {
        match line.checked_sub(1) {
            Some(previous) => self.lines[previous].commit != self.lines[line].commit,
            None => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkingFileStamp {
    length: u64,
    modified: Option<SystemTime>,
}

impl Repository {
    pub fn working_file_stamp(&self, path: &str) -> Option<WorkingFileStamp> {
        let metadata = std::fs::symlink_metadata(self.root().join(path)).ok()?;
        Some(WorkingFileStamp {
            length: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    pub fn blame(&self, revision: Option<&str>, path: &str) -> GitResult<Blame> {
        let output = self
            .git()
            .args(["blame", "--porcelain"])
            .args(revision)
            .arg("--")
            .arg(path)
            .text()?;
        Ok(parse_blame(&output))
    }
}

fn parse_blame(output: &str) -> Blame {
    let mut blame = Blame::default();
    let mut index_by_id: HashMap<String, usize> = HashMap::new();
    let mut current = 0;
    for line in output.lines() {
        if let Some(text) = line.strip_prefix('\t') {
            blame.lines.push(BlameLine {
                commit: current,
                text: text.to_string(),
            });
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if is_commit_id(key) {
            current = *index_by_id.entry(key.to_string()).or_insert_with(|| {
                blame.commits.push(BlameCommit {
                    id: key.to_string(),
                    ..BlameCommit::default()
                });
                blame.commits.len() - 1
            });
            continue;
        }
        let Some(commit) = blame.commits.get_mut(current) else {
            continue;
        };
        match key {
            "author" => commit.author = value.to_string(),
            "author-mail" => {
                commit.author_email = value
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_string()
            }
            "author-time" => commit.time = value.parse().unwrap_or(0),
            "summary" => commit.summary = value.to_string(),
            _ => {}
        }
    }
    blame
}

fn is_commit_id(text: &str) -> bool {
    text.len() == COMMIT_ID_LENGTH && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use crate::git::test_support::TestRepository;

    #[test]
    fn attributes_every_line_to_its_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("poem.txt", "one\ntwo\nthree\n", "Write the poem");
        let second = test.commit_file("poem.txt", "one\n2\nthree\n\tfour\n", "Edit the poem");

        let blame = test.repository.blame(None, "poem.txt").unwrap();

        let lines: Vec<(&str, &str)> = blame
            .lines
            .iter()
            .map(|line| (blame.commits[line.commit].id.as_str(), line.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            vec![
                (first.as_str(), "one"),
                (second.as_str(), "2"),
                (first.as_str(), "three"),
                (second.as_str(), "\tfour"),
            ]
        );
        let author = &blame.commits[blame.lines[0].commit];
        assert_eq!(author.author, "Ada Lovelace");
        assert_eq!(author.author_email, "ada@example.com");
        assert_eq!(author.summary, "Write the poem");
        assert!(author.time > 0);
        assert!(blame.starts_group(0));
        assert!(blame.starts_group(1));
        assert!(blame.starts_group(2));
    }

    #[test]
    fn groups_consecutive_lines_of_the_same_commit() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\ntwo\n", "Add the file");

        let blame = test.repository.blame(None, "a.txt").unwrap();

        assert_eq!(blame.commits.len(), 1);
        assert!(blame.starts_group(0));
        assert!(!blame.starts_group(1));
    }

    #[test]
    fn reads_an_older_revision_and_uncommitted_lines() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "one\n", "Add the file");
        test.commit_file("a.txt", "one\ntwo\n", "Extend the file");
        test.write("a.txt", "one\ntwo\nthree\n");

        let old = test.repository.blame(Some(&first), "a.txt").unwrap();
        let working = test.repository.blame(None, "a.txt").unwrap();

        assert_eq!(old.lines.len(), 1);
        assert_eq!(working.lines.len(), 3);
        assert!(working.commits[working.lines[2].commit].is_uncommitted());
        assert!(!working.commits[working.lines[0].commit].is_uncommitted());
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

    #[test]
    fn fails_for_a_file_that_does_not_exist() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add the file");

        assert!(test.repository.blame(None, "missing.txt").is_err());
    }
}
