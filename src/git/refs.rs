use std::collections::HashSet;

use super::error::GitResult;
use super::model::{Branch, References, Remote, RemoteBranch, Replacement, Stash, Tag};
use super::repository::Repository;

const FIELD_SEPARATOR: char = '\u{1f}';
const REFERENCE_FORMAT: &str = "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(objecttype)%1f%(upstream:short)%1f%(upstream:track)%1f%(HEAD)";
const STASH_FORMAT: &str = "--format=%H%x1f%P%x1f%gs%x1f%ct";
const LOCAL_PREFIX: &str = "refs/heads/";
const REMOTE_PREFIX: &str = "refs/remotes/";
const TAG_PREFIX: &str = "refs/tags/";
const REPLACE_PREFIX: &str = "refs/replace/";

impl Repository {
    pub fn references(&self, remotes: &[Remote]) -> GitResult<References> {
        let remote_names: Vec<String> = remotes.iter().map(|remote| remote.name.clone()).collect();
        let output = self
            .git()
            .args(["for-each-ref", REFERENCE_FORMAT])
            .args([LOCAL_PREFIX, REMOTE_PREFIX, TAG_PREFIX, REPLACE_PREFIX])
            .text()?;
        Ok(parse_references(&output, &remote_names))
    }

    pub fn references_containing(&self, commit: &str) -> GitResult<HashSet<String>> {
        let output = self
            .git()
            .args(["for-each-ref", "--format=%(refname)", "--contains", commit])
            .args([LOCAL_PREFIX, REMOTE_PREFIX, TAG_PREFIX])
            .text()?;
        Ok(output.lines().map(str::to_string).collect())
    }

    pub fn remotes(&self) -> GitResult<Vec<Remote>> {
        let output = self.git().args(["remote", "-v"]).text()?;
        Ok(parse_remotes(&output))
    }

    pub fn stashes(&self) -> GitResult<Vec<Stash>> {
        let output = self.git().args(["stash", "list", STASH_FORMAT]).text()?;
        Ok(parse_stashes(&output))
    }
}

pub fn parse_references(output: &str, remotes: &[String]) -> References {
    let mut references = References::default();
    for line in output.lines() {
        let fields: Vec<&str> = line.split(FIELD_SEPARATOR).collect();
        let [name, object, peeled, kind, upstream, track, head] = fields[..] else {
            continue;
        };
        if let Some(branch) = name.strip_prefix(LOCAL_PREFIX) {
            let (ahead, behind, upstream_gone) = parse_tracking(track);
            references.branches.push(Branch {
                name: branch.to_string(),
                target: object.to_string(),
                upstream: Some(upstream.to_string()).filter(|upstream| !upstream.is_empty()),
                upstream_gone,
                ahead,
                behind,
                is_head: head == "*",
            });
        } else if let Some(branch) = name.strip_prefix(REMOTE_PREFIX) {
            if let Some(remote_branch) = parse_remote_branch(branch, object, remotes) {
                references.remote_branches.push(remote_branch);
            }
        } else if let Some(tag) = name.strip_prefix(TAG_PREFIX) {
            let annotated = kind == "tag";
            let target = if annotated && !peeled.is_empty() {
                peeled
            } else {
                object
            };
            references.tags.push(Tag {
                name: tag.to_string(),
                target: target.to_string(),
                annotated,
            });
        } else if let Some(original) = name.strip_prefix(REPLACE_PREFIX) {
            references.replacements.push(Replacement {
                original: original.to_string(),
                replacement: object.to_string(),
            });
        }
    }
    references
}

fn parse_remote_branch(name: &str, target: &str, remotes: &[String]) -> Option<RemoteBranch> {
    let remote = remotes
        .iter()
        .filter(|remote| {
            name.strip_prefix(remote.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|remote| remote.len())
        .cloned()
        .or_else(|| name.split('/').next().map(str::to_string))?;
    let branch = name.get(remote.len() + 1..)?;
    if branch.is_empty() || branch == "HEAD" {
        return None;
    }
    Some(RemoteBranch {
        remote,
        name: branch.to_string(),
        target: target.to_string(),
    })
}

fn parse_tracking(track: &str) -> (usize, usize, bool) {
    let track = track.trim_start_matches('[').trim_end_matches(']');
    if track == "gone" {
        return (0, 0, true);
    }
    let mut ahead = 0;
    let mut behind = 0;
    for part in track.split(", ") {
        if let Some(count) = part.strip_prefix("ahead ") {
            ahead = count.parse().unwrap_or(0);
        } else if let Some(count) = part.strip_prefix("behind ") {
            behind = count.parse().unwrap_or(0);
        }
    }
    (ahead, behind, false)
}

pub fn parse_remotes(output: &str) -> Vec<Remote> {
    let mut remotes: Vec<Remote> = Vec::new();
    for line in output.lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        if remotes.iter().any(|remote| remote.name == name) {
            continue;
        }
        let url = rest.rsplit_once(" (").map_or(rest, |(url, _)| url);
        remotes.push(Remote {
            name: name.to_string(),
            url: url.to_string(),
        });
    }
    remotes
}

pub fn parse_stashes(output: &str) -> Vec<Stash> {
    output
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let mut fields = line.split(FIELD_SEPARATOR);
            let id = fields.next().filter(|id| !id.is_empty())?.to_string();
            let parents = fields
                .next()?
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let message = fields.next()?.to_string();
            let time = fields.next()?.parse().unwrap_or(0);
            Some(Stash {
                index,
                id,
                parents,
                message,
                time,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    fn line(fields: [&str; 7]) -> String {
        fields.join("\u{1f}")
    }

    #[test]
    fn parses_local_branches_with_tracking() {
        let output = [
            line([
                "refs/heads/main",
                "aaa",
                "",
                "commit",
                "origin/main",
                "[ahead 2, behind 1]",
                "*",
            ]),
            line(["refs/heads/feature/login", "bbb", "", "commit", "", "", " "]),
            line([
                "refs/heads/old",
                "ccc",
                "",
                "commit",
                "origin/old",
                "[gone]",
                " ",
            ]),
        ]
        .join("\n");
        let references = parse_references(&output, &["origin".to_string()]);

        assert_eq!(references.branches.len(), 3);
        let main = &references.branches[0];
        assert_eq!(main.name, "main");
        assert_eq!(main.upstream.as_deref(), Some("origin/main"));
        assert_eq!((main.ahead, main.behind), (2, 1));
        assert!(main.is_head);
        assert_eq!(references.branches[1].name, "feature/login");
        assert_eq!(references.branches[1].upstream, None);
        assert!(references.branches[2].upstream_gone);
    }

    #[test]
    fn reads_the_replaced_commits() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "one\n", "First");
        let second = test.commit_file("a.txt", "two\n", "Second");
        test.git(&["replace", "--graft", &second]);
        let remotes = test.repository.remotes().unwrap();

        let references = test.repository.references(&remotes).unwrap();

        assert_eq!(references.replacements.len(), 1);
        assert_eq!(references.replacements[0].original, second);
        assert_ne!(references.replacements[0].replacement, second);
        assert_ne!(references.replacements[0].replacement, first);
        assert_eq!(references.branches.len(), 1);
        assert!(references.tags.is_empty());
    }

    #[test]
    fn parses_remote_branches_and_skips_remote_head() {
        let output = [
            line(["refs/remotes/origin/HEAD", "aaa", "", "commit", "", "", " "]),
            line([
                "refs/remotes/origin/feature/login",
                "bbb",
                "",
                "commit",
                "",
                "",
                " ",
            ]),
            line([
                "refs/remotes/team/fork/main",
                "ccc",
                "",
                "commit",
                "",
                "",
                " ",
            ]),
        ]
        .join("\n");
        let remotes = ["origin".to_string(), "team/fork".to_string()];
        let references = parse_references(&output, &remotes);

        assert_eq!(references.remote_branches.len(), 2);
        assert_eq!(references.remote_branches[0].remote, "origin");
        assert_eq!(references.remote_branches[0].name, "feature/login");
        assert_eq!(references.remote_branches[1].remote, "team/fork");
        assert_eq!(references.remote_branches[1].full_name(), "team/fork/main");
    }

    #[test]
    fn parses_lightweight_and_annotated_tags() {
        let output = [
            line([
                "refs/tags/1.0.0",
                "tagobject",
                "commit1",
                "tag",
                "",
                "",
                " ",
            ]),
            line(["refs/tags/light", "commit2", "", "commit", "", "", " "]),
        ]
        .join("\n");
        let references = parse_references(&output, &[]);

        assert_eq!(references.tags[0].target, "commit1");
        assert!(references.tags[0].annotated);
        assert_eq!(references.tags[1].target, "commit2");
        assert!(!references.tags[1].annotated);
    }

    #[test]
    fn parses_remotes_once_per_name() {
        let output = "origin\tssh://git@example.com/a/b.git (fetch)\norigin\tssh://git@example.com/a/b.git (push)\nfork\thttps://example.com/c.git (fetch)\n";
        let remotes = parse_remotes(output);

        assert_eq!(remotes.len(), 2);
        assert_eq!(remotes[0].name, "origin");
        assert_eq!(remotes[0].url, "ssh://git@example.com/a/b.git");
        assert_eq!(remotes[1].url, "https://example.com/c.git");
    }

    #[test]
    fn parses_stashes_in_order() {
        let output = "s1\u{1f}base idx\u{1f}WIP on main: abc message\u{1f}10\ns0\u{1f}base idx untracked\u{1f}On main: custom\u{1f}5\n";
        let stashes = parse_stashes(output);

        assert_eq!(stashes.len(), 2);
        assert_eq!(stashes[0].reference(), "stash@{0}");
        assert_eq!(stashes[0].parents, vec!["base", "idx"]);
        assert_eq!(stashes[1].index, 1);
        assert_eq!(stashes[1].message, "On main: custom");
    }

    #[test]
    fn lists_the_branches_and_tags_that_contain_a_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["branch", "old"]);
        test.git(&["update-ref", "refs/remotes/origin/main", &first]);
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.repository
            .create_tag("1.0.0", "HEAD", "Release 1.0.0")
            .unwrap();
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();

        assert_eq!(
            test.repository.references_containing(&second).unwrap(),
            names(&["refs/heads/main", "refs/tags/1.0.0"])
        );
        assert_eq!(
            test.repository.references_containing(&first).unwrap(),
            names(&[
                "refs/heads/main",
                "refs/heads/old",
                "refs/remotes/origin/main",
                "refs/tags/1.0.0",
            ])
        );
    }
}
