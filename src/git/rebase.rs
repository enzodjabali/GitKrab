use super::error::GitResult;
use super::repository::Repository;

const TODO_VARIABLE: &str = "GITKRAB_REBASE_TODO";
const SEQUENCE_EDITOR: &str = "printf '%s' \"$GITKRAB_REBASE_TODO\" >";
const MESSAGES_DIRECTORY: &str = "gitkrab-rebase";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebaseAction {
    Pick,
    Reword,
    Squash,
    Drop,
}

impl RebaseAction {
    pub const ALL: [RebaseAction; 4] = [
        RebaseAction::Pick,
        RebaseAction::Reword,
        RebaseAction::Squash,
        RebaseAction::Drop,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            RebaseAction::Pick => "Pick",
            RebaseAction::Reword => "Reword",
            RebaseAction::Squash => "Squash",
            RebaseAction::Drop => "Drop",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseStep {
    pub commit: String,
    pub action: RebaseAction,
    pub message: String,
}

impl Repository {
    pub fn rebase_interactively(&self, base: Option<&str>, steps: &[RebaseStep]) -> GitResult<()> {
        if steps.is_empty() {
            return Ok(());
        }
        self.write_reworded_messages(steps)?;
        let command = self
            .git()
            .args([
                "rebase",
                "--interactive",
                "--autostash",
                "--reschedule-failed-exec",
            ])
            .env("GIT_SEQUENCE_EDITOR", SEQUENCE_EDITOR)
            .env(TODO_VARIABLE, &build_todo(steps));
        match base {
            Some(base) => command.arg(base).run(),
            None => command.arg("--root").run(),
        }
    }

    fn write_reworded_messages(&self, steps: &[RebaseStep]) -> GitResult<()> {
        let directory = self.git_directory().join(MESSAGES_DIRECTORY);
        if directory.exists() {
            std::fs::remove_dir_all(&directory)?;
        }
        std::fs::create_dir_all(&directory)?;
        for (index, step) in steps.iter().enumerate() {
            if step.action == RebaseAction::Reword {
                std::fs::write(directory.join(message_file(index)), &step.message)?;
            }
        }
        Ok(())
    }
}

fn message_file(index: usize) -> String {
    format!("message-{index}")
}

fn build_todo(steps: &[RebaseStep]) -> String {
    let mut todo = String::new();
    for (index, step) in steps.iter().enumerate() {
        let commit = &step.commit;
        match step.action {
            RebaseAction::Pick => todo.push_str(&format!("pick {commit}\n")),
            RebaseAction::Squash => todo.push_str(&format!("squash {commit}\n")),
            RebaseAction::Drop => todo.push_str(&format!("drop {commit}\n")),
            RebaseAction::Reword => {
                let file = message_file(index);
                todo.push_str(&format!("pick {commit}\n"));
                todo.push_str(&format!(
                    "exec git commit --amend --allow-empty --quiet --file \"$(git rev-parse --git-path {MESSAGES_DIRECTORY}/{file})\"\n"
                ));
            }
        }
    }
    todo
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::PendingOperation;
    use crate::git::test_support::TestRepository;

    fn step(commit: &str, action: RebaseAction) -> RebaseStep {
        RebaseStep {
            commit: commit.to_string(),
            action,
            message: String::new(),
        }
    }

    fn summaries(test: &TestRepository) -> Vec<String> {
        test.git(&["log", "--reverse", "--format=%s"])
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn rewords_a_commit_in_the_middle() {
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "a", "First");
        let second = test.commit_file("b.txt", "b", "Second");
        let third = test.commit_file("c.txt", "c", "Third");
        let reworded = RebaseStep {
            commit: second,
            action: RebaseAction::Reword,
            message: "It's \"quoted\" & costs $5\n\nWith a body.".to_string(),
        };

        test.repository
            .rebase_interactively(Some(&base), &[reworded, step(&third, RebaseAction::Pick)])
            .unwrap();

        assert_eq!(
            summaries(&test),
            vec!["First", "It's \"quoted\" & costs $5", "Third"]
        );
        assert_eq!(
            test.git(&["log", "-1", "--format=%b", "HEAD~1"]).trim(),
            "With a body."
        );
        assert_eq!(test.read("c.txt"), "c");
    }

    #[test]
    fn rewords_a_commit_without_changes() {
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "a", "First");
        test.git(&["commit", "--quiet", "--allow-empty", "--message", "Empty"]);
        let empty = test.repository.head_id().unwrap();
        let third = test.commit_file("c.txt", "c", "Third");
        let reworded = RebaseStep {
            commit: empty,
            action: RebaseAction::Reword,
            message: "Empty, reworded".to_string(),
        };

        test.repository
            .rebase_interactively(Some(&base), &[reworded, step(&third, RebaseAction::Pick)])
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
        assert_eq!(summaries(&test), vec!["First", "Empty, reworded", "Third"]);
    }

    #[test]
    fn squashes_a_commit_into_the_previous_one() {
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "a", "First");
        let second = test.commit_file("b.txt", "b", "Second");
        let third = test.commit_file("c.txt", "c", "Third");

        test.repository
            .rebase_interactively(
                Some(&base),
                &[
                    step(&second, RebaseAction::Pick),
                    step(&third, RebaseAction::Squash),
                ],
            )
            .unwrap();

        assert_eq!(summaries(&test), vec!["First", "Second"]);
        let message = test.git(&["log", "-1", "--format=%B"]);
        assert!(message.contains("Second") && message.contains("Third"));
        assert_eq!(test.read("b.txt"), "b");
        assert_eq!(test.read("c.txt"), "c");
    }

    #[test]
    fn drops_and_reorders_commits() {
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "a", "First");
        let second = test.commit_file("b.txt", "b", "Second");
        let third = test.commit_file("c.txt", "c", "Third");
        let fourth = test.commit_file("d.txt", "d", "Fourth");

        test.repository
            .rebase_interactively(
                Some(&base),
                &[
                    step(&fourth, RebaseAction::Pick),
                    step(&second, RebaseAction::Pick),
                    step(&third, RebaseAction::Drop),
                ],
            )
            .unwrap();

        assert_eq!(summaries(&test), vec!["First", "Fourth", "Second"]);
        assert!(!test.repository.root().join("c.txt").exists());
    }

    #[test]
    fn rebases_from_the_first_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a", "First");
        let second = test.commit_file("b.txt", "b", "Second");
        let reworded = RebaseStep {
            commit: first,
            action: RebaseAction::Reword,
            message: "Start".to_string(),
        };

        test.repository
            .rebase_interactively(None, &[reworded, step(&second, RebaseAction::Pick)])
            .unwrap();

        assert_eq!(summaries(&test), vec!["Start", "Second"]);
    }

    #[test]
    fn keeps_local_changes_and_stops_on_conflicts() {
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "one\n", "First");
        let second = test.commit_file("a.txt", "two\n", "Second");
        let third = test.commit_file("a.txt", "three\n", "Third");
        test.write("notes.txt", "local");

        let outcome = test.repository.rebase_interactively(
            Some(&base),
            &[
                step(&third, RebaseAction::Pick),
                step(&second, RebaseAction::Pick),
            ],
        );

        assert!(outcome.is_err());
        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::Rebase)
        );
        test.repository
            .abort_operation(PendingOperation::Rebase)
            .unwrap();
        assert_eq!(summaries(&test), vec!["First", "Second", "Third"]);
        assert_eq!(test.read("notes.txt"), "local");
    }

    #[cfg(unix)]
    #[test]
    fn keeps_a_rejected_reword_pending_until_it_succeeds() {
        use std::os::unix::fs::PermissionsExt;
        let test = TestRepository::new();
        let base = test.commit_file("a.txt", "a", "feat: first");
        let second = test.commit_file("b.txt", "b", "feat: second");
        let third = test.commit_file("c.txt", "c", "feat: third");
        let hook = test.repository.git_directory().join("hooks/commit-msg");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\ngrep -q '^feat:' \"$1\"\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let reworded = RebaseStep {
            commit: second,
            action: RebaseAction::Reword,
            message: "Second, reworded".to_string(),
        };

        let steps = [reworded, step(&third, RebaseAction::Pick)];
        assert!(
            test.repository
                .rebase_interactively(Some(&base), &steps)
                .is_err()
        );
        assert!(
            test.repository
                .continue_operation(PendingOperation::Rebase)
                .is_err()
        );
        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::Rebase)
        );

        std::fs::remove_file(&hook).unwrap();
        test.repository
            .continue_operation(PendingOperation::Rebase)
            .unwrap();

        assert_eq!(test.repository.pending_operation(), None);
        assert_eq!(
            summaries(&test),
            vec!["feat: first", "Second, reworded", "feat: third"]
        );
    }

    #[test]
    fn does_nothing_without_steps() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a", "First");

        test.repository.rebase_interactively(None, &[]).unwrap();

        assert_eq!(summaries(&test), vec!["First"]);
    }

    #[test]
    fn writes_one_instruction_per_step() {
        let todo = build_todo(&[
            step("aaa", RebaseAction::Pick),
            step("bbb", RebaseAction::Reword),
            step("ccc", RebaseAction::Squash),
            step("ddd", RebaseAction::Drop),
        ]);
        let lines: Vec<&str> = todo.lines().collect();

        assert_eq!(lines[0], "pick aaa");
        assert_eq!(lines[1], "pick bbb");
        assert!(lines[2].starts_with("exec git commit --amend"));
        assert!(lines[2].contains("gitkrab-rebase/message-1"));
        assert_eq!(lines[3], "squash ccc");
        assert_eq!(lines[4], "drop ddd");
    }
}
