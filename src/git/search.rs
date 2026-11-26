use super::error::GitResult;
use super::repository::Repository;

const FIELD_SEPARATOR: char = '\u{1f}';
const RECORD_SEPARATOR: char = '\u{1e}';
const SEARCH_FORMAT: &str = "--format=%H%x1f%an%x1f%ae%x1f%s%x1f%b%x1e";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub id: String,
    pub position: usize,
}

impl Repository {
    pub fn search_commits(&self, revisions: &[String], query: &str) -> GitResult<Vec<SearchMatch>> {
        let query = query.trim().to_lowercase();
        if query.is_empty() || revisions.is_empty() {
            return Ok(Vec::new());
        }
        let output = self
            .git()
            .args(["log", "--date-order", SEARCH_FORMAT, "--stdin"])
            .input(revisions.join("\n"))
            .text()?;
        Ok(find_matches(&output, &query))
    }
}

fn find_matches(output: &str, query: &str) -> Vec<SearchMatch> {
    output
        .split(RECORD_SEPARATOR)
        .map(|record| record.trim_start_matches('\n'))
        .filter(|record| !record.is_empty())
        .enumerate()
        .filter_map(|(position, record)| {
            let (id, details) = record.split_once(FIELD_SEPARATOR)?;
            let matches = id.starts_with(query) || details.to_lowercase().contains(query);
            matches.then(|| SearchMatch {
                id: id.to_string(),
                position,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    fn head_revision() -> Vec<String> {
        vec!["HEAD".to_string()]
    }

    #[test]
    fn finds_commits_by_message_author_and_id() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a", "Add the parser");
        let second = test.commit_file("b.txt", "b", "Fix the lexer\n\nThe PARSER was fine.");
        let third = test.commit_file("c.txt", "c", "Document the usage");
        let search = |query: &str| {
            test.repository
                .search_commits(&head_revision(), query)
                .unwrap()
        };

        let by_message = search("parser");
        assert_eq!(
            by_message,
            vec![
                SearchMatch {
                    id: second.clone(),
                    position: 1
                },
                SearchMatch {
                    id: first.clone(),
                    position: 2
                },
            ]
        );
        assert_eq!(search("  USAGE ")[0].id, third);
        assert_eq!(search(&second[..8])[0].id, second);
        assert_eq!(search("ada@example.com").len(), 3);
        assert!(search("nothing like this").is_empty());
    }

    #[test]
    fn ignores_empty_queries_and_empty_repositories() {
        let test = TestRepository::new();

        assert!(
            test.repository
                .search_commits(&[], "anything")
                .unwrap()
                .is_empty()
        );
        test.commit_file("a.txt", "a", "Add a file");
        assert!(
            test.repository
                .search_commits(&head_revision(), "   ")
                .unwrap()
                .is_empty()
        );
    }
}
