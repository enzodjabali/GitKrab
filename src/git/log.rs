use super::error::GitResult;
use super::model::Commit;
use super::repository::Repository;

const FIELD_SEPARATOR: char = '\u{1f}';
const RECORD_SEPARATOR: char = '\u{1e}';
const LOG_FORMAT: &str =
    "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%s%x1f%b%x1e";

impl Repository {
    pub fn log(&self, revisions: &[String], limit: usize) -> GitResult<Vec<Commit>> {
        if revisions.is_empty() {
            return Ok(Vec::new());
        }
        let output = self
            .git()
            .args(["log", "--date-order", LOG_FORMAT])
            .arg(format!("--max-count={limit}"))
            .arg("--stdin")
            .input(revisions.join("\n"))
            .text()?;
        Ok(parse_log(&output))
    }

    pub fn file_log(&self, path: &str, limit: usize) -> GitResult<Vec<Commit>> {
        let output = self
            .git()
            .args(["log", "--follow", LOG_FORMAT])
            .arg(format!("--max-count={limit}"))
            .arg("--")
            .arg(path)
            .text()?;
        Ok(parse_log(&output))
    }
}

pub fn parse_log(output: &str) -> Vec<Commit> {
    output
        .split(RECORD_SEPARATOR)
        .filter_map(|record| parse_commit(record.trim_start_matches('\n')))
        .collect()
}

fn parse_commit(record: &str) -> Option<Commit> {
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
}
