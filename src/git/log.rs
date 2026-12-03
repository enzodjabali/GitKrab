use std::collections::HashSet;

use super::error::GitResult;
use super::model::Commit;
use super::repository::Repository;

const FIELD_SEPARATOR: char = '\u{1f}';
const RECORD_SEPARATOR: char = '\u{1e}';
const LOG_FORMAT: &str =
    "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%s%x1f%b%x1e";
const PARENTS_FORMAT: &str = "--format=%H %P";

impl Repository {
    pub fn log(&self, revisions: &[String], skip: usize, limit: usize) -> GitResult<Vec<Commit>> {
        if revisions.is_empty() {
            return Ok(Vec::new());
        }
        let output = self
            .git()
            .args(["log", "--date-order", LOG_FORMAT])
            .arg(format!("--skip={skip}"))
            .arg(format!("--max-count={limit}"))
            .arg("--stdin")
            .input(revisions.join("\n"))
            .text()?;
        Ok(parse_log(&output))
    }

    pub fn newest_first_parent_descendant(
        &self,
        revisions: &[String],
        target: &str,
    ) -> GitResult<String> {
        let output = self
            .git()
            .args(["log", "--date-order", "--ancestry-path", PARENTS_FORMAT])
            .arg(format!("^{target}"))
            .arg("--stdin")
            .input(revisions.join("\n"))
            .text()?;
        Ok(newest_reaching(&output, target).to_string())
    }
}

fn newest_reaching<'a>(output: &'a str, target: &'a str) -> &'a str {
    let mut reaching = HashSet::from([target]);
    let mut newest = target;
    for line in output.lines().rev() {
        let mut ids = line.split_whitespace();
        if let (Some(id), Some(parent)) = (ids.next(), ids.next())
            && reaching.contains(parent)
        {
            reaching.insert(id);
            newest = id;
        }
    }
    newest
}

pub fn parse_log(output: &str) -> Vec<Commit> {
    output
        .split(RECORD_SEPARATOR)
        .filter_map(|record| parse_commit(record.trim_start_matches('\n')))
        .collect()
}

pub fn parse_commit(record: &str) -> Option<Commit> {
    let mut fields = record.splitn(10, FIELD_SEPARATOR);
    let id = fields.next().filter(|id| !id.is_empty())?.to_string();
    let parents = fields
        .next()?
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let author_name = fields.next()?.to_string();
    let author_email = fields.next()?.to_string();
    let author_time = fields.next()?.parse().unwrap_or(0);
    let committer_name = fields.next()?.to_string();
    let committer_email = fields.next()?.to_string();
    let commit_time = fields.next()?.parse().unwrap_or(0);
    let summary = fields.next()?.to_string();
    let body = fields.next().unwrap_or("").trim_end().to_string();
    Some(Commit {
        id,
        parents,
        author_name,
        author_email,
        author_time,
        committer_name,
        committer_email,
        commit_time,
        summary,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn parses_commits_with_parents_and_body() {
        let output = "aaa\u{1f}bbb ccc\u{1f}Ada\u{1f}ada@example.com\u{1f}100\u{1f}Bob\u{1f}bob@example.com\u{1f}200\u{1f}Merge things\u{1f}first line\nsecond line\n\u{1e}\nbbb\u{1f}\u{1f}Ada\u{1f}ada@example.com\u{1f}50\u{1f}Ada\u{1f}ada@example.com\u{1f}50\u{1f}Initial commit\u{1f}\u{1e}\n";
        let commits = parse_log(output);

        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].id, "aaa");
        assert_eq!(commits[0].parents, vec!["bbb", "ccc"]);
        assert_eq!(commits[0].author_name, "Ada");
        assert_eq!(commits[0].committer_email, "bob@example.com");
        assert_eq!(commits[0].author_time, 100);
        assert_eq!(commits[0].commit_time, 200);
        assert_eq!(commits[0].summary, "Merge things");
        assert_eq!(commits[0].body, "first line\nsecond line");
        assert!(commits[0].is_merge());
        assert!(commits[1].parents.is_empty());
        assert!(commits[1].body.is_empty());
    }

    #[test]
    fn ignores_empty_output() {
        assert!(parse_log("").is_empty());
        assert!(parse_log("\n").is_empty());
    }

    #[test]
    fn keeps_separators_inside_the_body() {
        let output = "aaa\u{1f}\u{1f}A\u{1f}a@b\u{1f}1\u{1f}A\u{1f}a@b\u{1f}1\u{1f}Subject\u{1f}body with \u{1f} inside\u{1e}";
        let commits = parse_log(output);

        assert_eq!(commits[0].body, "body with \u{1f} inside");
    }

    #[test]
    fn finds_the_newest_commit_whose_first_parent_line_reaches_the_target() {
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "a", "Base");
        test.git(&["checkout", "--quiet", "-b", "topic"]);
        let topic = test.commit_file("b.txt", "b", "Topic");
        test.git(&["checkout", "--quiet", "main"]);
        let main = test.commit_file("c.txt", "c", "Main");
        test.git(&["merge", "--quiet", "--no-ff", "--no-edit", "topic"]);
        let merge = test.repository.head_id().unwrap();
        test.git(&["checkout", "--quiet", "-b", "later", &topic]);
        let later = test.commit_file("d.txt", "d", "Later");
        let newest = |revisions: &[&str], target: &str| {
            let revisions: Vec<String> = revisions.iter().map(|name| name.to_string()).collect();
            test.repository
                .newest_first_parent_descendant(&revisions, target)
                .unwrap()
        };

        assert_eq!(newest(&["main"], &base), merge);
        assert_eq!(newest(&["main"], &main), merge);
        assert_eq!(newest(&["main"], &merge), merge);
        assert_eq!(newest(&["main"], &topic), topic);
        assert_eq!(newest(&["main", "later"], &topic), later);
    }
}
