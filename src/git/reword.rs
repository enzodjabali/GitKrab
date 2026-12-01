use std::collections::HashMap;

use super::command::GitCommand;
use super::error::{GitError, GitResult};
use super::repository::Repository;

const MESSAGE_FILE: &str = "COMMIT_EDITMSG";
const HOOK_COMMAND_SINCE: (u32, u32) = (2, 36);
const SIGNATURE_HEADERS: [&[u8]; 2] = [b"gpgsig", b"gpgsig-sha256"];

impl Repository {
    pub fn ensure_no_operation_before_rewording(&self) -> GitResult<()> {
        match self.pending_operation() {
            Some(operation) => Err(GitError::Io(format!(
                "{} is in progress, finish or abort it before changing a message",
                operation.label()
            ))),
            None => Ok(()),
        }
    }

    pub fn reword_commit(&self, branch: &str, commit: &str, message: &str) -> GitResult<String> {
        self.ensure_no_operation_before_rewording()?;
        let reference = format!("refs/heads/{branch}");
        let tip = self.resolve(&reference)?;
        let commit = self.resolve(commit)?;
        if !self.contains_commit(&tip, &commit)? {
            return Err(GitError::Io(format!(
                "This commit is not part of {branch}, its message was not changed"
            )));
        }
        let message = self.message_accepted_by_hooks(message)?;
        let mut ids = vec![commit.clone()];
        ids.extend(self.descendants_up_to(&commit, &tip)?);
        let objects = self.read_commit_objects(&ids)?;
        let committer = self.git().args(["var", "GIT_COMMITTER_IDENT"]).text()?;

        let mut rewritten: HashMap<String, String> = HashMap::new();
        for (id, object) in ids.iter().zip(objects) {
            let copy = object.rewritten(&rewritten, committer.trim());
            let copy = if *id == commit {
                copy.with_message(&message)
            } else {
                copy
            };
            rewritten.insert(id.clone(), self.write_commit_object(&copy.to_bytes())?);
        }
        let new_tip = rewritten
            .get(&tip)
            .cloned()
            .ok_or_else(|| GitError::Io("The new branch tip could not be found".to_string()))?;
        self.git()
            .args(["update-ref", "-m"])
            .arg(format!(
                "reword: {}",
                message.lines().next().unwrap_or_default()
            ))
            .args([reference.as_str(), new_tip.as_str(), tip.as_str()])
            .run()?;
        Ok(new_tip)
    }

    fn contains_commit(&self, tip: &str, commit: &str) -> GitResult<bool> {
        let outside = self
            .git()
            .args(["rev-list", "--count"])
            .arg(commit)
            .arg(format!("^{tip}"))
            .text()?;
        Ok(outside.trim() == "0")
    }

    fn descendants_up_to(&self, commit: &str, tip: &str) -> GitResult<Vec<String>> {
        let output = self
            .git()
            .args(["rev-list", "--topo-order", "--reverse", "--ancestry-path"])
            .arg(format!("{commit}..{tip}"))
            .text()?;
        Ok(output.lines().map(str::to_string).collect())
    }

    fn read_commit_objects(&self, ids: &[String]) -> GitResult<Vec<CommitObject>> {
        let output = self
            .git()
            .args(["cat-file", "--batch"])
            .input(ids.iter().map(|id| format!("{id}\n")).collect::<String>())
            .output()?;
        let mut rest = output.as_slice();
        let mut objects = Vec::with_capacity(ids.len());
        for id in ids {
            let unreadable = || GitError::Io(format!("The commit {id} could not be read"));
            let end = rest
                .iter()
                .position(|byte| *byte == b'\n')
                .ok_or_else(unreadable)?;
            let header = String::from_utf8_lossy(&rest[..end]).into_owned();
            let mut fields = header.split(' ');
            let (Some(_), Some("commit"), Some(size)) =
                (fields.next(), fields.next(), fields.next())
            else {
                return Err(unreadable());
            };
            let size: usize = size.parse().map_err(|_| unreadable())?;
            let content = rest.get(end + 1..end + 1 + size).ok_or_else(unreadable)?;
            objects.push(CommitObject::parse(content).ok_or_else(unreadable)?);
            rest = rest.get(end + 2 + size..).unwrap_or_default();
        }
        Ok(objects)
    }

    fn write_commit_object(&self, content: &[u8]) -> GitResult<String> {
        let id = self
            .git()
            .args(["hash-object", "-t", "commit", "-w", "--stdin"])
            .input(content)
            .text()?;
        Ok(id.trim().to_string())
    }

    fn message_accepted_by_hooks(&self, message: &str) -> GitResult<String> {
        let file = self.git_directory().join(MESSAGE_FILE);
        std::fs::write(&file, cleaned_message(message))?;
        let version = GitCommand::new().arg("version").text()?;
        if runs_hooks_by_name(&version) {
            self.git()
                .args(["hook", "run", "--ignore-missing", "commit-msg", "--"])
                .arg(&file)
                .run()?;
        }
        let accepted = cleaned_message(&String::from_utf8_lossy(&std::fs::read(&file)?));
        if accepted.is_empty() {
            return Err(GitError::Io(
                "The message is empty, it was not changed".to_string(),
            ));
        }
        Ok(accepted)
    }
}

fn cleaned_message(message: &str) -> String {
    let mut cleaned = String::new();
    let mut after_blank_line = false;
    for line in message.lines().map(str::trim_end) {
        if line.is_empty() {
            after_blank_line = !cleaned.is_empty();
            continue;
        }
        if after_blank_line {
            cleaned.push('\n');
            after_blank_line = false;
        }
        cleaned.push_str(line);
        cleaned.push('\n');
    }
    cleaned
}

fn runs_hooks_by_name(version: &str) -> bool {
    let Some(number) = version.trim().strip_prefix("git version ") else {
        return false;
    };
    let mut parts = number.split(|character: char| !character.is_ascii_digit());
    let mut next = || parts.next().and_then(|part| part.parse::<u32>().ok());
    match (next(), next()) {
        (Some(major), Some(minor)) => (major, minor) >= HOOK_COMMAND_SINCE,
        _ => false,
    }
}

struct CommitObject {
    headers: Vec<Vec<u8>>,
    message: Vec<u8>,
}

impl CommitObject {
    fn parse(content: &[u8]) -> Option<Self> {
        let split = content.windows(2).position(|pair| pair == b"\n\n")?;
        let mut headers: Vec<Vec<u8>> = Vec::new();
        for line in content[..split].split(|byte| *byte == b'\n') {
            match headers.last_mut() {
                Some(header) if line.first() == Some(&b' ') => {
                    header.push(b'\n');
                    header.extend_from_slice(line);
                }
                _ => headers.push(line.to_vec()),
            }
        }
        Some(Self {
            headers,
            message: content[split + 2..].to_vec(),
        })
    }

    fn rewritten(self, rewritten: &HashMap<String, String>, committer: &str) -> Self {
        let replaced = |id: &[u8]| rewritten.get(String::from_utf8_lossy(id).as_ref());
        let headers = self
            .headers
            .into_iter()
            .filter(|header| !is_signature(header))
            .filter(|header| {
                header_name(header) != b"mergetag"
                    || header
                        .strip_prefix(b"mergetag object ")
                        .and_then(|rest| rest.split(|byte| *byte == b'\n').next())
                        .is_none_or(|id| replaced(id).is_none())
            })
            .map(|header| match header_name(&header) {
                b"committer" => format!("committer {committer}").into_bytes(),
                b"parent" => match replaced(&header[b"parent ".len()..]) {
                    Some(new_parent) => format!("parent {new_parent}").into_bytes(),
                    None => header,
                },
                _ => header,
            })
            .collect();
        Self { headers, ..self }
    }

    fn with_message(self, message: &str) -> Self {
        let headers = self
            .headers
            .into_iter()
            .filter(|header| header_name(header) != b"encoding")
            .collect();
        Self {
            headers,
            message: message.as_bytes().to_vec(),
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut content = self.headers.join(&b'\n');
        content.extend_from_slice(b"\n\n");
        content.extend_from_slice(&self.message);
        content
    }
}

fn header_name(header: &[u8]) -> &[u8] {
    header
        .split(|byte| *byte == b' ')
        .next()
        .unwrap_or_default()
}

fn is_signature(header: &[u8]) -> bool {
    SIGNATURE_HEADERS.contains(&header_name(header))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    const DETAILS: &str = "--format=%T%n%an <%ae> %ad%n%B";

    fn commit_at(test: &TestRepository, path: &str, message: &str, date: &str, author: &str) {
        test.write(path, message);
        test.git(&["add", "--all"]);
        test.repository
            .git()
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date)
            .args([
                "commit",
                "--quiet",
                "--message",
                message,
                "--author",
                author,
            ])
            .run()
            .unwrap();
    }

    fn summaries(test: &TestRepository) -> Vec<String> {
        test.git(&["log", "--reverse", "--format=%s"])
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn details(test: &TestRepository, revision: &str) -> String {
        test.git(&["log", "-1", DETAILS, revision])
    }

    #[test]
    fn rewords_a_commit_in_the_middle_and_keeps_the_content_authors_and_dates_after_it() {
        let test = TestRepository::new();
        let ada = "Ada Lovelace <ada@example.com>";
        let grace = "Grace Hopper <grace@example.com>";
        commit_at(&test, "a.txt", "First", "2026-01-01T10:00:00+0100", ada);
        let first = test.repository.head_id().unwrap();
        commit_at(&test, "b.txt", "Second", "2026-01-02T10:00:00+0100", grace);
        let second = test.repository.head_id().unwrap();
        commit_at(&test, "c.txt", "Third", "2026-01-03T10:00:00+0200", grace);
        commit_at(&test, "d.txt", "Fourth", "2026-01-04T10:00:00-0500", ada);
        let later_before = [details(&test, "HEAD~1"), details(&test, "HEAD")];
        let author_before = test.git(&["log", "-1", "--format=%an <%ae> %ad", &second]);

        let tip = test
            .repository
            .reword_commit(
                "main",
                &second,
                "It's \"quoted\" & costs $5\n\nWith a body.",
            )
            .unwrap();

        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(
            summaries(&test),
            vec!["First", "It's \"quoted\" & costs $5", "Third", "Fourth"]
        );
        assert_eq!(
            test.git(&["log", "-1", "--format=%B", "HEAD~2"]),
            "It's \"quoted\" & costs $5\n\nWith a body.\n\n"
        );
        assert_eq!(
            test.git(&["log", "-1", "--format=%an <%ae> %ad", "HEAD~2"]),
            author_before
        );
        assert_eq!(test.git(&["rev-parse", "HEAD~3"]).trim(), first);
        assert_eq!(
            [details(&test, "HEAD~1"), details(&test, "HEAD")],
            later_before
        );
        for rewritten in ["HEAD~2", "HEAD~1", "HEAD"] {
            let committer = test.git(&["log", "-1", "--format=%cn %cI", rewritten]);
            assert!(committer.starts_with("Ada Lovelace "), "{committer}");
            assert!(!committer.contains("2026-01-0"), "{committer}");
        }
        assert!(test.repository.status().unwrap().status.is_clean());
    }

    #[test]
    fn rewords_the_first_commit_of_the_branch() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a", "First");
        test.commit_file("b.txt", "b", "Second");
        let second_before = details(&test, "HEAD");

        test.repository
            .reword_commit("main", &first, "Start")
            .unwrap();

        assert_eq!(summaries(&test), vec!["Start", "Second"]);
        assert_eq!(test.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
        assert_eq!(details(&test, "HEAD"), second_before);
    }

    #[test]
    fn keeps_a_later_merge_with_its_resolved_conflict_and_its_merged_branch() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "First");
        test.git(&["switch", "--quiet", "--create", "side"]);
        let side = test.commit_file("a.txt", "side\n", "Side");
        test.git(&["switch", "--quiet", "main"]);
        let target = test.commit_file("b.txt", "b\n", "Target");
        test.commit_file("a.txt", "main\n", "Main");
        test.repository
            .git()
            .args(["merge", "--quiet", "side"])
            .run()
            .unwrap_err();
        test.write("a.txt", "resolved by hand\n");
        test.write("extra.txt", "added while merging\n");
        test.git(&["add", "--all"]);
        test.git(&["commit", "--quiet", "--no-edit"]);
        test.commit_file("c.txt", "c\n", "Last");
        let merge_before = details(&test, "HEAD~1");

        test.repository
            .reword_commit("main", &target, "Target, reworded")
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
        assert_eq!(test.git(&["rev-parse", "HEAD~1^2"]).trim(), side);
        assert_eq!(details(&test, "HEAD~1"), merge_before);
        assert_eq!(
            test.git(&["log", "-1", "--format=%s", "HEAD~1^1~1"]).trim(),
            "Target, reworded"
        );
        assert_eq!(test.read("a.txt"), "resolved by hand\n");
        assert_eq!(test.read("extra.txt"), "added while merging\n");
        assert!(test.repository.status().unwrap().status.is_clean());
    }

    #[test]
    fn rewords_a_merge_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "side"]);
        let side = test.commit_file("b.txt", "b\n", "Side");
        test.git(&["switch", "--quiet", "main"]);
        test.git(&["merge", "--quiet", "--no-ff", "--no-edit", "side"]);
        let merge = test.repository.head_id().unwrap();
        test.commit_file("c.txt", "c\n", "Last");

        test.repository
            .reword_commit("main", &merge, "Bring in the side work")
            .unwrap();

        assert_eq!(
            test.git(&["log", "-1", "--format=%s%n%P", "HEAD~1"]),
            format!("Bring in the side work\n{first} {side}\n")
        );
    }

    #[test]
    fn leaves_staged_unstaged_and_untracked_changes_untouched() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("b.txt", "b\n", "Second");
        test.commit_file("c.txt", "c\n", "Third");
        test.write("a.txt", "staged\n");
        test.git(&["add", "a.txt"]);
        test.write("b.txt", "unstaged\n");
        test.write("notes.txt", "untracked\n");
        let status_before = test.repository.status().unwrap().status;

        test.repository
            .reword_commit("main", &second, "Second, reworded")
            .unwrap();

        assert_eq!(test.repository.status().unwrap().status, status_before);
        assert_eq!(test.git(&["diff", "--cached", "--name-only"]), "a.txt\n");
        assert_eq!(test.read("a.txt"), "staged\n");
        assert_eq!(test.read("b.txt"), "unstaged\n");
        assert_eq!(test.read("notes.txt"), "untracked\n");
        assert_eq!(test.git(&["stash", "list"]), "");
    }

    #[test]
    fn refuses_a_commit_outside_the_branch_or_during_another_operation() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "First");
        test.git(&["switch", "--quiet", "--create", "side"]);
        let outside = test.commit_file("a.txt", "side\n", "Side");
        test.git(&["switch", "--quiet", "main"]);
        let second = test.commit_file("a.txt", "main\n", "Second");

        assert!(
            test.repository
                .reword_commit("main", &outside, "Moved")
                .is_err()
        );
        test.repository
            .git()
            .args(["merge", "--quiet", "side"])
            .run()
            .unwrap_err();
        let error = test
            .repository
            .reword_commit("main", &second, "During a merge")
            .unwrap_err();

        assert!(
            error.to_string().contains("A merge is in progress"),
            "{error}"
        );
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(summaries(&test), vec!["First", "Second"]);
    }

    #[cfg(unix)]
    #[test]
    fn passes_the_new_message_through_the_commit_message_hook() {
        use std::os::unix::fs::PermissionsExt;
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a", "feat: first");
        test.commit_file("b.txt", "b", "feat: second");
        let tip = test.repository.head_id().unwrap();
        let hook = test.repository.git_directory().join("hooks/commit-msg");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(
            &hook,
            "#!/bin/sh\ngrep -q '^feat:' \"$1\" || { echo 'Start with feat:' >&2; exit 1; }\nprintf '\\nChecked-by: hook\\n' >> \"$1\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let rejected = test
            .repository
            .reword_commit("main", &first, "First, reworded")
            .unwrap_err();
        assert!(
            rejected.to_string().contains("Start with feat:"),
            "{rejected}"
        );
        assert_eq!(test.repository.head_id(), Some(tip));

        test.repository
            .reword_commit("main", &first, "feat: first, reworded")
            .unwrap();
        assert_eq!(
            test.git(&["log", "-1", "--format=%B", "HEAD~1"]),
            "feat: first, reworded\n\nChecked-by: hook\n\n"
        );
    }

    #[test]
    fn cleans_the_message_like_git_does_when_no_editor_opens() {
        for message in [
            "Summary",
            "\n  Summary  \n\n\n\nFirst line \n\tIndented\n\n",
            "Summary\r\n\r\nBody\r\n",
            "# Not a comment here\n\nBody",
            " \n\t\n",
        ] {
            let by_git = GitCommand::new().arg("stripspace").input(message).text();

            assert_eq!(cleaned_message(message), by_git.unwrap(), "{message:?}");
        }
    }

    #[test]
    fn runs_hooks_by_name_from_the_git_version_that_can() {
        assert!(runs_hooks_by_name("git version 2.36.0\n"));
        assert!(runs_hooks_by_name("git version 2.47.1.windows.1"));
        assert!(runs_hooks_by_name("git version 2.39.5 (Apple Git-154)"));
        assert!(runs_hooks_by_name("git version 3.0.0"));
        assert!(!runs_hooks_by_name("git version 2.34.1"));
        assert!(!runs_hooks_by_name("unexpected"));
    }
}
