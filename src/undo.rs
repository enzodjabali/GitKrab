use crate::git::{FileChange, GitError, GitResult, PatchTarget, Repository, ResetMode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckoutTarget {
    Branch(String),
    Commit(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoableAction {
    Commit {
        before: Option<String>,
        after: String,
    },
    Checkout {
        from: CheckoutTarget,
        to: CheckoutTarget,
    },
    Discard {
        changes: Option<Vec<FileChange>>,
        snapshots: Vec<String>,
    },
    DiscardHunk {
        patch: String,
    },
    DeleteBranch {
        name: String,
        target: String,
        upstream: Option<String>,
    },
    Reset {
        from: String,
        to: String,
        mode: ResetMode,
        snapshots: Vec<String>,
    },
    RemoveRemote {
        name: String,
        url: String,
    },
    Rebase {
        from: String,
        to: String,
    },
}

impl UndoableAction {
    pub fn label(&self) -> &'static str {
        match self {
            UndoableAction::Commit { .. } => "commit",
            UndoableAction::Checkout { .. } => "checkout",
            UndoableAction::Discard { .. } | UndoableAction::DiscardHunk { .. } => "discard",
            UndoableAction::DeleteBranch { .. } => "branch deletion",
            UndoableAction::Reset { .. } => "reset",
            UndoableAction::RemoveRemote { .. } => "remote removal",
            UndoableAction::Rebase { .. } => "rebase",
        }
    }

    pub fn undo(self, repository: &Repository) -> GitResult<Self> {
        match &self {
            UndoableAction::Commit { before, after } => {
                expect_head(repository, after)?;
                match before {
                    Some(before) => repository.reset(before, ResetMode::Soft)?,
                    None => repository.undo_last_commit()?,
                }
            }
            UndoableAction::Checkout { from, .. } => checkout(repository, from)?,
            UndoableAction::Discard { changes, snapshots } => {
                repository.restore_snapshots(snapshots, changes.is_none())?;
            }
            UndoableAction::DiscardHunk { patch } => {
                repository.apply_patch(patch, PatchTarget::WorkingTree, false)?;
            }
            UndoableAction::DeleteBranch {
                name,
                target,
                upstream,
            } => {
                repository.create_branch(name, target, false)?;
                if let Some(upstream) = upstream {
                    let _ = repository.set_upstream(name, upstream);
                }
            }
            UndoableAction::Reset {
                from,
                to,
                mode,
                snapshots,
            } => {
                expect_head(repository, to)?;
                repository.reset(from, *mode)?;
                repository.restore_snapshots(snapshots, true)?;
            }
            UndoableAction::RemoveRemote { name, url } => repository.add_remote(name, url)?,
            UndoableAction::Rebase { from, to } => {
                expect_head(repository, to)?;
                repository.reset(from, ResetMode::Hard)?;
            }
        }
        Ok(self)
    }

    pub fn redo(self, repository: &Repository) -> GitResult<Self> {
        match self {
            UndoableAction::Commit { before, after } => {
                if repository.head_id() != before {
                    return Err(repository_changed());
                }
                repository.reset(&after, ResetMode::Soft)?;
                Ok(UndoableAction::Commit { before, after })
            }
            UndoableAction::Checkout { from, to } => {
                checkout(repository, &to)?;
                Ok(UndoableAction::Checkout { from, to })
            }
            UndoableAction::Discard { changes, .. } => {
                let snapshots = match &changes {
                    Some(changes) => repository.discard(changes)?,
                    None => repository.discard_all()?,
                };
                Ok(UndoableAction::Discard { changes, snapshots })
            }
            UndoableAction::DiscardHunk { patch } => {
                repository.apply_patch(&patch, PatchTarget::WorkingTree, true)?;
                Ok(UndoableAction::DiscardHunk { patch })
            }
            UndoableAction::DeleteBranch {
                name,
                target,
                upstream,
            } => {
                repository.delete_branch(&name, true)?;
                Ok(UndoableAction::DeleteBranch {
                    name,
                    target,
                    upstream,
                })
            }
            UndoableAction::Reset { from, to, mode, .. } => {
                expect_head(repository, &from)?;
                reset_with_snapshot(repository, &to, mode)
            }
            UndoableAction::RemoveRemote { name, url } => {
                repository.remove_remote(&name)?;
                Ok(UndoableAction::RemoveRemote { name, url })
            }
            UndoableAction::Rebase { from, to } => {
                expect_head(repository, &from)?;
                repository.reset(&to, ResetMode::Hard)?;
                Ok(UndoableAction::Rebase { from, to })
            }
        }
    }
}

pub fn reset_with_snapshot(
    repository: &Repository,
    target: &str,
    mode: ResetMode,
) -> GitResult<UndoableAction> {
    let from = repository.head_id().ok_or_else(repository_changed)?;
    let to = repository.resolve(target)?;
    let snapshots = match mode {
        ResetMode::Hard => repository.discard_all()?,
        ResetMode::Soft | ResetMode::Mixed => Vec::new(),
    };
    repository.reset(&to, mode)?;
    Ok(UndoableAction::Reset {
        from,
        to,
        mode,
        snapshots,
    })
}

fn checkout(repository: &Repository, target: &CheckoutTarget) -> GitResult<()> {
    match target {
        CheckoutTarget::Branch(name) => repository.checkout(name),
        CheckoutTarget::Commit(id) => repository.checkout_detached(id),
    }
}

fn expect_head(repository: &Repository, expected: &str) -> GitResult<()> {
    if repository.head_id().as_deref() == Some(expected) {
        Ok(())
    } else {
        Err(repository_changed())
    }
}

fn repository_changed() -> GitError {
    GitError::Io("The repository changed since then, this can no longer be undone".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Head;
    use crate::git::test_support::TestRepository;

    fn head(test: &TestRepository) -> Head {
        test.repository.status().unwrap().head
    }

    #[test]
    fn undoes_and_redoes_a_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        let action = UndoableAction::Commit {
            before: Some(first.clone()),
            after: second.clone(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
        assert_eq!(test.repository.status().unwrap().status.staged.len(), 1);

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert!(test.repository.status().unwrap().status.is_clean());
    }

    #[test]
    fn undoes_the_very_first_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let action = UndoableAction::Commit {
            before: None,
            after: first.clone(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), None);

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
    }

    #[test]
    fn refuses_to_undo_a_commit_once_the_history_moved() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.commit_file("a.txt", "c\n", "Third");
        let action = UndoableAction::Commit {
            before: Some(first),
            after: second,
        };

        assert!(action.undo(&test.repository).is_err());
        assert_eq!(test.read("a.txt"), "c\n");
    }

    #[test]
    fn undoes_and_redoes_a_checkout() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let action = UndoableAction::Checkout {
            from: CheckoutTarget::Commit(first.clone()),
            to: CheckoutTarget::Branch("feature".to_string()),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(head(&test), Head::Detached(first));

        action.redo(&test.repository).unwrap();
        assert_eq!(head(&test), Head::Branch("feature".to_string()));
    }

    #[test]
    fn undoes_and_redoes_a_discard() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("a.txt", "changed\n");
        test.write("new.txt", "new\n");
        let changes = test.repository.status().unwrap().status.unstaged;
        let snapshots = test.repository.discard(&changes).unwrap();
        let action = UndoableAction::Discard {
            changes: Some(changes),
            snapshots,
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.read("a.txt"), "changed\n");
        assert_eq!(test.read("new.txt"), "new\n");

        let action = action.redo(&test.repository).unwrap();
        assert!(test.repository.status().unwrap().status.is_clean());

        action.undo(&test.repository).unwrap();
        assert_eq!(test.read("a.txt"), "changed\n");
    }

    #[test]
    fn undoes_and_redoes_a_branch_deletion() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("feature", "HEAD", false)
            .unwrap();
        test.repository.delete_branch("feature", true).unwrap();
        let action = UndoableAction::DeleteBranch {
            name: "feature".to_string(),
            target: first.clone(),
            upstream: None,
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.resolve("feature").unwrap(), first);

        action.redo(&test.repository).unwrap();
        assert!(test.repository.resolve("feature").is_err());
    }

    #[test]
    fn undoes_and_redoes_a_hard_reset_with_local_changes() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.write("a.txt", "work in progress\n");

        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        assert_eq!(test.repository.head_id(), Some(first.clone()));
        assert_eq!(test.read("a.txt"), "a\n");

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("a.txt"), "work in progress\n");

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
        assert_eq!(test.read("a.txt"), "a\n");
    }

    #[test]
    fn undoes_and_redoes_an_interactive_rebase() {
        use crate::git::{RebaseAction, RebaseStep};

        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("b.txt", "b\n", "Second");
        let dropped = RebaseStep {
            commit: second.clone(),
            action: RebaseAction::Drop,
            message: String::new(),
        };
        test.repository
            .rebase_interactively(Some(&first), &[dropped])
            .unwrap();
        let action = UndoableAction::Rebase {
            from: second.clone(),
            to: first.clone(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("b.txt"), "b\n");

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
    }

    #[test]
    fn undoes_a_soft_reset() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");

        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Soft).unwrap();
        assert_eq!(test.repository.status().unwrap().status.staged.len(), 1);

        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert!(test.repository.status().unwrap().status.is_clean());
    }

    #[test]
    fn undoes_and_redoes_a_remote_removal() {
        let test = TestRepository::new();
        test.repository.add_remote("origin", "/some/where").unwrap();
        test.repository.remove_remote("origin").unwrap();
        let action = UndoableAction::RemoveRemote {
            name: "origin".to_string(),
            url: "/some/where".to_string(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.remotes().unwrap()[0].url, "/some/where");

        action.redo(&test.repository).unwrap();
        assert!(test.repository.remotes().unwrap().is_empty());
    }
}
