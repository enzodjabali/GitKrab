use crate::git::{
    DiscardSnapshot, FileChange, GitError, GitResult, PatchTarget, RemoteBranch,
    RemoteBranchCheckout, RemoteState, Repository, ResetMode,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckoutTarget {
    Branch(String),
    Commit(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoableAction {
    Commit {
        branch: Option<String>,
        before: Option<String>,
        after: String,
    },
    Checkout {
        from: CheckoutTarget,
        to: CheckoutTarget,
    },
    Discard {
        changes: Vec<FileChange>,
        snapshot: DiscardSnapshot,
    },
    DiscardAll {
        snapshot: Option<String>,
    },
    DiscardHunk {
        patch: Vec<u8>,
    },
    DeleteBranch {
        name: String,
        target: String,
        settings: Vec<(String, String)>,
    },
    DeleteTag {
        name: String,
        object: String,
    },
    Reset {
        branch: Option<String>,
        from: String,
        to: String,
        mode: ResetMode,
        snapshot: DiscardSnapshot,
    },
    RemoveRemote {
        name: String,
        state: RemoteState,
    },
    Rebase {
        branch: Option<String>,
        from: String,
        to: String,
    },
    Reword {
        branch: Option<String>,
        from: String,
        to: String,
    },
    FastForward {
        branch: Option<String>,
        from: String,
        to: String,
    },
    CheckoutAndFastForward {
        from: CheckoutTarget,
        branch: String,
        before: String,
        after: String,
    },
    Group(Vec<UndoableAction>),
}

impl UndoableAction {
    pub fn label(&self) -> &'static str {
        match self {
            UndoableAction::Commit { .. } => "commit",
            UndoableAction::Checkout { .. } => "checkout",
            UndoableAction::Discard { .. }
            | UndoableAction::DiscardAll { .. }
            | UndoableAction::DiscardHunk { .. } => "discard",
            UndoableAction::DeleteBranch { .. } => "branch deletion",
            UndoableAction::DeleteTag { .. } => "tag deletion",
            UndoableAction::Reset { .. } => "reset",
            UndoableAction::RemoveRemote { .. } => "remote removal",
            UndoableAction::Rebase { .. } => "rebase",
            UndoableAction::Reword { .. } => "message change",
            UndoableAction::FastForward { .. } => "fast-forward",
            UndoableAction::CheckoutAndFastForward { .. } => "checkout and fast-forward",
            UndoableAction::Group(actions) => actions.first().map_or("changes", Self::label),
        }
    }

    pub fn undo(self, repository: &Repository) -> GitResult<Self> {
        match &self {
            UndoableAction::Commit {
                branch,
                before,
                after,
            } => {
                expect_head(repository, branch, Some(after))?;
                match before {
                    Some(before) => repository.reset(before, ResetMode::Soft)?,
                    None => repository.undo_last_commit()?,
                }
            }
            UndoableAction::Checkout { from, .. } => checkout(repository, from)?,
            UndoableAction::Discard { changes, snapshot } => {
                repository.restore_discarded(snapshot, changes)?;
            }
            UndoableAction::DiscardAll { snapshot } => {
                if let Some(snapshot) = snapshot {
                    repository.restore_snapshot(snapshot)?;
                }
            }
            UndoableAction::DiscardHunk { patch } => {
                repository.apply_patch(patch, PatchTarget::WorkingTree, false)?;
            }
            UndoableAction::DeleteBranch {
                name,
                target,
                settings,
            } => {
                repository.create_branch(name, target, false)?;
                let _ = repository.restore_settings(settings);
            }
            UndoableAction::DeleteTag { name, object } => repository.restore_tag(name, object)?,
            UndoableAction::Reset {
                branch,
                from,
                to,
                mode,
                snapshot,
            } => {
                expect_head(repository, branch, Some(to))?;
                match mode {
                    ResetMode::Hard => {
                        repository.reset_keeping_changes(from)?;
                        repository.put_back_after_undoing_hard_reset(to, snapshot)?;
                    }
                    ResetMode::Soft | ResetMode::Mixed => repository.reset(from, *mode)?,
                }
            }
            UndoableAction::RemoveRemote { name, state } => {
                repository.restore_remote(name, state)?;
            }
            UndoableAction::Rebase { branch, from, to }
            | UndoableAction::Reword { branch, from, to }
            | UndoableAction::FastForward { branch, from, to } => {
                expect_head(repository, branch, Some(to))?;
                repository.switch_keeping_changes(branch.as_deref(), from)?;
            }
            UndoableAction::CheckoutAndFastForward {
                from,
                branch,
                before,
                after,
            } => {
                expect_head(repository, &Some(branch.clone()), Some(after))?;
                checkout(repository, from)?;
                if let Err(error) = repository.move_branch(branch, before, after) {
                    return Err(match repository.checkout(branch) {
                        Ok(()) => error,
                        Err(kept) => GitError::Io(format!("{error}\n{kept}")),
                    });
                }
            }
            UndoableAction::Group(actions) => {
                return undo_all(repository, actions.clone()).map(UndoableAction::Group);
            }
        }
        Ok(self)
    }

    pub fn redo(self, repository: &Repository) -> GitResult<Self> {
        match self {
            UndoableAction::Commit {
                branch,
                before,
                after,
            } => {
                expect_head(repository, &branch, before.as_deref())?;
                repository.reset(&after, ResetMode::Soft)?;
                Ok(UndoableAction::Commit {
                    branch,
                    before,
                    after,
                })
            }
            UndoableAction::Checkout { from, to } => {
                checkout(repository, &to)?;
                Ok(UndoableAction::Checkout { from, to })
            }
            UndoableAction::Discard { changes, .. } => {
                let snapshot = repository.discard(&changes)?;
                Ok(UndoableAction::Discard { changes, snapshot })
            }
            UndoableAction::DiscardAll { .. } => {
                let snapshot = repository.discard_all()?;
                Ok(UndoableAction::DiscardAll { snapshot })
            }
            UndoableAction::DiscardHunk { patch } => {
                repository.apply_patch(&patch, PatchTarget::WorkingTree, true)?;
                Ok(UndoableAction::DiscardHunk { patch })
            }
            UndoableAction::DeleteBranch { name, target, .. } => {
                if repository.branch_tip(&name).ok().as_deref() != Some(target.as_str()) {
                    return Err(repository_changed());
                }
                delete_branch(repository, &name)
            }
            UndoableAction::DeleteTag { name, object } => {
                if repository.tag_object(&name).ok().as_deref() != Some(object.as_str()) {
                    return Err(repository_changed());
                }
                repository.delete_tag(&name)?;
                Ok(UndoableAction::DeleteTag { name, object })
            }
            UndoableAction::Reset {
                branch,
                from,
                to,
                mode,
                ..
            } => {
                expect_head(repository, &branch, Some(&from))?;
                reset_with_snapshot(repository, &to, mode)
            }
            UndoableAction::RemoveRemote { name, .. } => {
                let state = repository.remote_state(&name)?;
                repository.remove_remote(&name)?;
                Ok(UndoableAction::RemoveRemote { name, state })
            }
            UndoableAction::Rebase {
                ref branch,
                ref from,
                ref to,
            }
            | UndoableAction::Reword {
                ref branch,
                ref from,
                ref to,
            }
            | UndoableAction::FastForward {
                ref branch,
                ref from,
                ref to,
            } => {
                expect_head(repository, branch, Some(from))?;
                repository.switch_keeping_changes(branch.as_deref(), to)?;
                Ok(self)
            }
            UndoableAction::CheckoutAndFastForward {
                ref branch,
                ref before,
                ref after,
                ..
            } => {
                if repository.branch_tip(branch).ok().as_deref() != Some(before.as_str()) {
                    return Err(repository_changed());
                }
                repository.switch_keeping_changes(Some(branch), after)?;
                Ok(self)
            }
            UndoableAction::Group(actions) => {
                redo_all(repository, actions).map(UndoableAction::Group)
            }
        }
    }
}

pub fn remote_checkout_action(
    from: CheckoutTarget,
    branch: &str,
    checkout: RemoteBranchCheckout,
) -> Option<UndoableAction> {
    let branch = branch.to_string();
    match (checkout.switched, checkout.fast_forward) {
        (false, None) => None,
        (true, None) => Some(UndoableAction::Checkout {
            from,
            to: CheckoutTarget::Branch(branch),
        }),
        (false, Some(moved)) => Some(UndoableAction::FastForward {
            branch: Some(branch),
            from: moved.from,
            to: moved.to,
        }),
        (true, Some(moved)) => Some(UndoableAction::CheckoutAndFastForward {
            from,
            branch,
            before: moved.from,
            after: moved.to,
        }),
    }
}

pub fn reset_with_snapshot(
    repository: &Repository,
    target: &str,
    mode: ResetMode,
) -> GitResult<UndoableAction> {
    let branch = repository.current_branch();
    let from = repository.head_id().ok_or_else(repository_changed)?;
    let to = repository.resolve(target)?;
    let snapshot = match mode {
        ResetMode::Hard => repository.snapshot_changes_overwritten_by(&to)?,
        ResetMode::Soft | ResetMode::Mixed => DiscardSnapshot::default(),
    };
    if let Err(error) = repository.reset(&to, mode) {
        let put_back = match mode {
            ResetMode::Hard => repository.put_back_after_failed_hard_reset(&from, &snapshot),
            ResetMode::Soft | ResetMode::Mixed => Ok(()),
        };
        return Err(match put_back {
            Ok(()) => error,
            Err(kept) => GitError::Io(format!("{error}\n{kept}")),
        });
    }
    Ok(UndoableAction::Reset {
        branch,
        from,
        to,
        mode,
        snapshot,
    })
}

pub fn delete_branch(repository: &Repository, name: &str) -> GitResult<UndoableAction> {
    let action = UndoableAction::DeleteBranch {
        name: name.to_string(),
        target: repository.branch_tip(name)?,
        settings: repository.branch_settings(name)?,
    };
    repository.delete_branch(name, true)?;
    Ok(action)
}

pub fn delete_branches(repository: &Repository, names: &[String]) -> GitResult<UndoableAction> {
    each_undoable(repository, names, |name| delete_branch(repository, name))
}

pub fn delete_tags(repository: &Repository, names: &[String]) -> GitResult<UndoableAction> {
    each_undoable(repository, names, |name| {
        let object = repository.tag_object(name)?;
        repository.delete_tag(name)?;
        Ok(UndoableAction::DeleteTag {
            name: name.clone(),
            object,
        })
    })
}

fn each_undoable(
    repository: &Repository,
    names: &[String],
    mut act: impl FnMut(&String) -> GitResult<UndoableAction>,
) -> GitResult<UndoableAction> {
    let mut done = Vec::new();
    for name in names {
        match act(name) {
            Ok(action) => done.push(action),
            Err(error) => {
                let rolled_back = undo_all(repository, done).map(drop);
                return Err(joined(error, rolled_back));
            }
        }
    }
    Ok(UndoableAction::Group(done))
}

fn undo_all(
    repository: &Repository,
    actions: Vec<UndoableAction>,
) -> GitResult<Vec<UndoableAction>> {
    let mut undone = Vec::new();
    for action in actions.into_iter().rev() {
        match action.undo(repository) {
            Ok(action) => undone.push(action),
            Err(error) => {
                let restored = undone
                    .into_iter()
                    .rev()
                    .try_for_each(|action| action.redo(repository).map(drop));
                return Err(joined(error, restored));
            }
        }
    }
    undone.reverse();
    Ok(undone)
}

fn redo_all(
    repository: &Repository,
    actions: Vec<UndoableAction>,
) -> GitResult<Vec<UndoableAction>> {
    let mut redone = Vec::new();
    for action in actions {
        match action.redo(repository) {
            Ok(action) => redone.push(action),
            Err(error) => {
                let restored = undo_all(repository, redone).map(drop);
                return Err(joined(error, restored));
            }
        }
    }
    Ok(redone)
}

fn joined(error: GitError, cleanup: GitResult<()>) -> GitError {
    match cleanup {
        Ok(()) => error,
        Err(kept) => GitError::Io(format!("{error}\n{kept}")),
    }
}

pub fn delete_branch_and_remote(
    repository: &Repository,
    name: &str,
    remote: &RemoteBranch,
) -> GitResult<UndoableAction> {
    let action = delete_branch(repository, name)?;
    match repository.delete_remote_branch(&remote.remote, &remote.name) {
        Ok(()) => Ok(action),
        Err(error) => Err(match action.undo(repository) {
            Ok(_) => error,
            Err(kept) => GitError::Io(format!("{error}\n{kept}")),
        }),
    }
}

fn checkout(repository: &Repository, target: &CheckoutTarget) -> GitResult<()> {
    match target {
        CheckoutTarget::Branch(name) => repository.checkout(name),
        CheckoutTarget::Commit(id) => repository.checkout_detached(id),
    }
}

fn expect_head(
    repository: &Repository,
    branch: &Option<String>,
    commit: Option<&str>,
) -> GitResult<()> {
    let same_branch = repository.current_branch() == *branch;
    let same_commit = repository.head_id().as_deref() == commit;
    if same_branch && same_commit {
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
            branch: Some("main".to_string()),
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
    fn undoes_and_redoes_a_reword_in_one_step_while_the_branch_stays_where_it_left_it() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("b.txt", "b\n", "Second");
        let tip = test.commit_file("c.txt", "c\n", "Third");
        test.write("a.txt", "local\n");
        let reworded = test
            .repository
            .reword_commit("main", &second, "Second, reworded")
            .unwrap();
        let action = UndoableAction::Reword {
            branch: Some("main".to_string()),
            from: tip.clone(),
            to: reworded.clone(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(tip.clone()));
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.read("a.txt"), "local\n");

        let action = action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(reworded));
        assert_eq!(
            test.git(&["log", "-1", "--format=%s", "HEAD~1"]).trim(),
            "Second, reworded"
        );
        assert_eq!(test.read("a.txt"), "local\n");

        let moved = test.commit_file("d.txt", "d\n", "Fourth");
        assert!(action.undo(&test.repository).is_err());
        assert_eq!(test.repository.head_id(), Some(moved));
    }

    #[test]
    fn undoes_and_redoes_an_amend_that_left_no_changes() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.write("a.txt", "a\n");
        test.repository.stage(&["a.txt".to_string()]).unwrap();
        test.repository
            .commit("Second, amended", Some(&second))
            .unwrap();
        let amended = test.repository.head_id().unwrap();
        let action = UndoableAction::Commit {
            branch: Some("main".to_string()),
            before: Some(second.clone()),
            after: amended.clone(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        let status = test.repository.status().unwrap().status;
        assert_eq!(status.staged.len(), 1);
        assert_eq!(status.staged[0].path, "a.txt");
        assert_eq!(test.read("a.txt"), "a\n");

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(amended));
        assert!(test.repository.status().unwrap().status.is_clean());
    }

    #[test]
    fn undoes_the_very_first_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let action = UndoableAction::Commit {
            branch: Some("main".to_string()),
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
            branch: Some("main".to_string()),
            before: Some(first),
            after: second,
        };

        assert!(action.undo(&test.repository).is_err());
        assert_eq!(test.read("a.txt"), "c\n");
    }

    #[test]
    fn refuses_to_undo_a_commit_from_another_branch() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let action = UndoableAction::Commit {
            branch: Some("main".to_string()),
            before: Some(first),
            after: second.clone(),
        };

        assert!(action.undo(&test.repository).is_err());
        assert_eq!(test.repository.resolve("feature").unwrap(), second);
        assert_eq!(test.repository.resolve("main").unwrap(), second);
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
    fn refuses_to_switch_branches_while_a_rebase_is_stopped() {
        use crate::git::{ConflictSide, PendingOperation};

        let test = TestRepository::new();
        test.commit_file("a.txt", "base\n", "Base");
        test.repository
            .create_branch("topic", "HEAD", false)
            .unwrap();
        test.repository
            .create_branch("feature", "HEAD", true)
            .unwrap();
        let feature = test.commit_file("a.txt", "feature\n", "Feature edits a");
        test.repository.checkout("topic").unwrap();
        test.commit_file("a.txt", "topic\n", "Topic edits a");
        let action = UndoableAction::Checkout {
            from: CheckoutTarget::Branch("feature".to_string()),
            to: CheckoutTarget::Branch("topic".to_string()),
        };
        assert!(test.repository.rebase("feature").is_err());
        test.repository
            .take_side("a.txt", ConflictSide::Incoming)
            .unwrap();

        assert!(action.clone().undo(&test.repository).is_err());
        assert!(action.redo(&test.repository).is_err());
        assert!(test.repository.checkout_detached(&feature).is_err());
        assert!(
            test.repository
                .create_branch("other", "HEAD", true)
                .is_err()
        );
        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::Rebase)
        );

        test.repository
            .continue_operation(PendingOperation::Rebase)
            .unwrap();
        assert_eq!(test.repository.resolve("feature").unwrap(), feature);
        assert_eq!(head(&test), Head::Branch("topic".to_string()));
    }

    #[test]
    fn undoes_and_redoes_a_discard() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("a.txt", "changed\n");
        test.write("new.txt", "new\n");
        let changes = test.repository.status().unwrap().status.unstaged;
        let snapshot = test.repository.discard(&changes).unwrap();
        let action = UndoableAction::Discard { changes, snapshot };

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
            settings: Vec::new(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.resolve("feature").unwrap(), first);

        action.redo(&test.repository).unwrap();
        assert!(test.repository.resolve("feature").is_err());
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn deletes_several_branches_as_one_undoable_step() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        for branch in ["one", "two", "three"] {
            test.repository
                .create_branch(branch, "HEAD", false)
                .unwrap();
        }

        let action = delete_branches(&test.repository, &names(&["one", "two", "three"])).unwrap();
        assert_eq!(action.label(), "branch deletion");
        assert!(test.repository.resolve("two").is_err());

        let action = action.undo(&test.repository).unwrap();
        for branch in ["one", "two", "three"] {
            assert_eq!(test.repository.resolve(branch).unwrap(), first);
        }
        action.redo(&test.repository).unwrap();
        assert!(test.repository.resolve("one").is_err());
        assert!(test.repository.resolve("three").is_err());
    }

    #[test]
    fn keeps_every_branch_when_one_of_them_cannot_be_deleted() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository.create_branch("one", "HEAD", false).unwrap();

        assert!(delete_branches(&test.repository, &names(&["one", "missing"])).is_err());
        assert_eq!(test.repository.resolve("one").unwrap(), first);
    }

    #[test]
    fn deletes_several_tags_as_one_undoable_step() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_tag("1.0.0", "HEAD", "First release")
            .unwrap();
        test.repository.create_tag("1.0.1", "HEAD", "").unwrap();
        let annotated = test.repository.tag_object("1.0.0").unwrap();

        let action = delete_tags(&test.repository, &names(&["1.0.0", "1.0.1"])).unwrap();
        assert!(test.repository.tag_object("1.0.1").is_err());

        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.tag_object("1.0.0").unwrap(), annotated);
        assert!(test.repository.tag_object("1.0.1").is_ok());
    }

    #[test]
    fn refuses_to_redo_a_branch_deletion_once_the_branch_moved() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_branch("feature", "HEAD", false)
            .unwrap();
        test.repository.delete_branch("feature", true).unwrap();
        let action = UndoableAction::DeleteBranch {
            name: "feature".to_string(),
            target: first,
            settings: Vec::new(),
        };
        let action = action.undo(&test.repository).unwrap();
        test.git(&["checkout", "--quiet", "feature"]);
        let important = test.commit_file("b.txt", "b\n", "Important work");
        test.git(&["checkout", "--quiet", "main"]);

        assert!(action.redo(&test.repository).is_err());
        assert_eq!(test.repository.resolve("feature").unwrap(), important);
    }

    fn publish_dev(test: &TestRepository) -> RemoteBranch {
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        test.git(&["switch", "--quiet", "--create", "dev"]);
        let tip = test.commit_file("b.txt", "b\n", "Dev work");
        test.repository
            .push_branch("origin", "dev", "dev", true, false)
            .unwrap();
        test.git(&["switch", "--quiet", "main"]);
        RemoteBranch {
            remote: "origin".to_string(),
            name: "dev".to_string(),
            target: tip,
        }
    }

    fn dev_on_origin(test: &TestRepository) -> String {
        test.git(&["ls-remote", "origin", "refs/heads/dev"])
    }

    fn dev_upstream(test: &TestRepository) -> (String, String) {
        let setting = |key: &str| test.git(&["config", key]).trim().to_string();
        (setting("branch.dev.remote"), setting("branch.dev.merge"))
    }

    #[test]
    fn undoes_deleting_a_branch_and_its_remote_branch_with_the_upstream() {
        let test = TestRepository::with_remote();
        let remote = publish_dev(&test);

        let action = delete_branch_and_remote(&test.repository, "dev", &remote).unwrap();
        assert!(test.repository.branch_tip("dev").is_err());
        assert_eq!(dev_on_origin(&test), "");

        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.branch_tip("dev").unwrap(), remote.target);
        assert_eq!(
            dev_upstream(&test),
            ("origin".to_string(), "refs/heads/dev".to_string())
        );
        assert_eq!(
            test.repository.push_destination("dev").unwrap(),
            Some(("origin".to_string(), "dev".to_string()))
        );
    }

    #[test]
    fn deletes_neither_branch_when_the_local_one_is_checked_out_in_another_work_tree() {
        let test = TestRepository::with_remote();
        let remote = publish_dev(&test);
        test.repository
            .git()
            .args(["worktree", "add", "--quiet"])
            .arg(test.repository.root().join("linked"))
            .arg("dev")
            .run()
            .unwrap();

        assert!(delete_branch_and_remote(&test.repository, "dev", &remote).is_err());
        assert_ne!(dev_on_origin(&test), "");
        assert_eq!(test.repository.branch_tip("dev").unwrap(), remote.target);
    }

    #[test]
    fn puts_the_branch_back_when_the_remote_branch_cannot_be_deleted() {
        let test = TestRepository::with_remote();
        let remote = publish_dev(&test);
        test.git(&["config", "branch.dev.rebase", "true"]);
        test.git(&["config", "branch.dev.pushRemote", "origin"]);
        let missing = test.repository.root().join("missing.git");
        test.git(&[
            "config",
            "remote.origin.pushurl",
            &missing.display().to_string(),
        ]);

        assert!(delete_branch_and_remote(&test.repository, "dev", &remote).is_err());
        assert_ne!(dev_on_origin(&test), "");
        assert_eq!(test.repository.branch_tip("dev").unwrap(), remote.target);
        assert_eq!(
            test.git(&["config", "--get-regexp", r"^branch\.dev\."]),
            "branch.dev.remote origin\nbranch.dev.merge refs/heads/dev\n\
             branch.dev.rebase true\nbranch.dev.pushremote origin\n"
        );
    }

    #[test]
    fn undoing_a_branch_deletion_restores_an_upstream_that_is_gone() {
        let test = TestRepository::with_remote();
        let remote = publish_dev(&test);
        test.repository
            .delete_remote_branch("origin", "dev")
            .unwrap();

        let action = delete_branch(&test.repository, "dev").unwrap();
        action.undo(&test.repository).unwrap();

        assert_eq!(test.repository.branch_tip("dev").unwrap(), remote.target);
        assert_eq!(
            dev_upstream(&test),
            ("origin".to_string(), "refs/heads/dev".to_string())
        );
    }

    #[test]
    fn undoes_and_redoes_an_annotated_tag_deletion() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_tag("1.0.0", "HEAD", "First release")
            .unwrap();
        let object = test.repository.tag_object("1.0.0").unwrap();
        test.repository.delete_tag("1.0.0").unwrap();
        let action = UndoableAction::DeleteTag {
            name: "1.0.0".to_string(),
            object: object.clone(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.tag_object("1.0.0").unwrap(), object);
        assert_eq!(
            test.git(&["tag", "--list", "--format=%(contents:subject)", "1.0.0"])
                .trim(),
            "First release"
        );

        let action = action.redo(&test.repository).unwrap();
        assert!(test.repository.tag_object("1.0.0").is_err());

        test.repository.create_tag("1.0.0", "HEAD", "").unwrap();
        let replacement = test.repository.tag_object("1.0.0").unwrap();
        assert!(action.undo(&test.repository).is_err());
        assert_eq!(test.repository.tag_object("1.0.0").unwrap(), replacement);
    }

    #[test]
    fn refuses_to_redo_a_tag_deletion_once_the_tag_moved() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_tag("1.0.0", "HEAD", "First release")
            .unwrap();
        let object = test.repository.tag_object("1.0.0").unwrap();
        test.repository.delete_tag("1.0.0").unwrap();
        let action = UndoableAction::DeleteTag {
            name: "1.0.0".to_string(),
            object,
        };
        let action = action.undo(&test.repository).unwrap();
        test.commit_file("b.txt", "b\n", "Second");
        test.git(&[
            "tag",
            "--force",
            "--annotate",
            "--message",
            "New release",
            "1.0.0",
            "HEAD",
        ]);
        let moved = test.repository.tag_object("1.0.0").unwrap();

        assert!(action.clone().redo(&test.repository).is_err());
        assert_eq!(test.repository.tag_object("1.0.0").unwrap(), moved);

        test.repository.delete_tag("1.0.0").unwrap();
        assert!(action.redo(&test.repository).is_err());
        assert!(test.repository.tag_object("1.0.0").is_err());
    }

    #[test]
    fn undoes_and_redoes_a_hard_reset_with_local_changes() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.write("a.txt", "work in progress\n");

        test.write("notes.txt", "untracked notes\n");

        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        assert_eq!(test.repository.head_id(), Some(first.clone()));
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("notes.txt"), "untracked notes\n");

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("a.txt"), "work in progress\n");
        assert_eq!(test.read("notes.txt"), "untracked notes\n");

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("notes.txt"), "untracked notes\n");
    }

    #[test]
    fn undoing_a_hard_reset_restores_the_untracked_files_it_replaced() {
        let test = TestRepository::new();
        test.write(".env", "API_KEY=placeholder\n");
        test.write("cache/index", "tracked cache\n");
        test.write("logs", "tracked log\n");
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["rm", "--quiet", "-r", "--", "cache", "logs"]);
        test.git(&["rm", "--quiet", "--cached", "--", ".env"]);
        let second = test.commit_file(".gitignore", ".env\n", "Keep local files out");
        test.write(".env", "API_KEY=secret\n");
        test.write("cache", "local cache\n");
        test.write("logs/today.txt", "local log\n");
        test.write("notes.txt", "untracked notes\n");
        let assert_local_files = |test: &TestRepository| {
            assert_eq!(test.read(".env"), "API_KEY=secret\n");
            assert_eq!(test.read("cache"), "local cache\n");
            assert_eq!(test.read("logs/today.txt"), "local log\n");
            assert_eq!(test.read("notes.txt"), "untracked notes\n");
        };
        let assert_first_files = |test: &TestRepository| {
            assert_eq!(test.read(".env"), "API_KEY=placeholder\n");
            assert_eq!(test.read("cache/index"), "tracked cache\n");
            assert_eq!(test.read("logs"), "tracked log\n");
            assert_eq!(test.read("notes.txt"), "untracked notes\n");
            assert!(test.repository.stashes().unwrap().is_empty());
        };

        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        assert_first_files(&test);

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second.clone()));
        assert_local_files(&test);

        let action = action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
        assert_first_files(&test);

        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert_local_files(&test);
    }

    #[test]
    fn undoing_a_hard_reset_restores_what_stands_where_tracked_files_were_deleted() {
        let test = TestRepository::new();
        test.write("docs/guide.txt", "guide\n");
        test.write("tool", "tool\n");
        test.write(".env", "API_KEY=placeholder\n");
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("notes/todo.txt", "todo\n", "Second");
        std::fs::remove_dir_all(test.repository.root().join("docs")).unwrap();
        test.write("docs", "local docs\n");
        std::fs::remove_file(test.repository.root().join("tool")).unwrap();
        test.write("tool/output.txt", "local output\n");
        std::fs::remove_dir_all(test.repository.root().join("notes")).unwrap();
        test.write("notes", "local notes\n");
        test.git(&["rm", "--quiet", "--cached", "--", ".env"]);
        test.write(".env", "API_KEY=secret\n");
        let status = |test: &TestRepository| {
            test.git(&["status", "--porcelain=v2", "--untracked-files=all"])
        };
        let local_status = status(&test);
        let assert_local_files = |test: &TestRepository| {
            assert_eq!(test.read("docs"), "local docs\n");
            assert_eq!(test.read("tool/output.txt"), "local output\n");
            assert_eq!(test.read("notes"), "local notes\n");
            assert_eq!(test.read(".env"), "API_KEY=secret\n");
            assert_eq!(status(test), local_status);
            assert!(test.repository.stashes().unwrap().is_empty());
        };
        let assert_first_files = |test: &TestRepository| {
            assert_eq!(test.read("docs/guide.txt"), "guide\n");
            assert_eq!(test.read("tool"), "tool\n");
            assert_eq!(test.read(".env"), "API_KEY=placeholder\n");
            assert!(!test.repository.root().join("notes").exists());
        };

        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        assert_first_files(&test);

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second.clone()));
        assert_local_files(&test);

        let action = action.redo(&test.repository).unwrap();
        assert_first_files(&test);

        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert_local_files(&test);
    }

    #[test]
    fn undoing_a_hard_reset_restores_what_stands_where_staged_deletions_were() {
        let test = TestRepository::new();
        test.write("docs/guide.txt", "guide\n");
        test.write("tool", "tool\n");
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("b.txt", "b\n", "Second");
        test.git(&["rm", "--quiet", "-r", "--", "docs", "tool"]);
        test.write("docs", "local docs\n");
        test.write("tool/output.txt", "local output\n");
        let local_status = test.git(&["status", "--porcelain=v2", "--untracked-files=all"]);

        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        assert_eq!(test.read("docs/guide.txt"), "guide\n");
        assert_eq!(test.read("tool"), "tool\n");

        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("docs"), "local docs\n");
        assert_eq!(test.read("tool/output.txt"), "local output\n");
        assert_eq!(
            test.git(&["status", "--porcelain=v2", "--untracked-files=all"]),
            local_status
        );
        assert!(test.repository.stashes().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn undoes_a_hard_reset_over_more_untracked_files_than_a_command_line_holds() {
        let test = TestRepository::new();
        let long_folders = vec!["f".repeat(250); 14].join("/");
        let files: Vec<String> = (0..600)
            .map(|number| format!("vendor/{number}/{long_folders}/lib.js"))
            .collect();
        for file in &files {
            test.write(file, "committed\n");
        }
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["rm", "--quiet", "-r", "--cached", "--", "vendor"]);
        let second = test.commit_file(".gitignore", "/vendor/\n", "Keep vendor local");
        for file in &files {
            test.write(file, "local\n");
        }

        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        assert!(files.iter().all(|file| test.read(file) == "committed\n"));

        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert!(files.iter().all(|file| test.read(file) == "local\n"));
        assert!(test.repository.stashes().unwrap().is_empty());
    }

    #[cfg(unix)]
    fn lock_directory(test: &TestRepository, directory: &str, locked: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if locked { 0o555 } else { 0o755 };
        let permissions = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(test.repository.root().join(directory), permissions).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_reset_that_fails_midway_puts_the_local_changes_back() {
        let test = TestRepository::new();
        test.write("locked/b.txt", "b\n");
        let first = test.commit_file("a.txt", "a\n", "First");
        test.write("locked/b.txt", "b changed\n");
        let second = test.commit_file("a.txt", "a changed\n", "Second");
        test.write("a.txt", "work in progress\n");

        lock_directory(&test, "locked", true);
        let reset = reset_with_snapshot(&test.repository, &first, ResetMode::Hard);
        lock_directory(&test, "locked", false);

        assert!(reset.is_err());
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("a.txt"), "work in progress\n");
        assert_eq!(test.read("locked/b.txt"), "b changed\n");
        assert!(test.repository.stashes().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_reset_that_cannot_put_the_local_changes_back_keeps_them_in_the_stash_list() {
        let test = TestRepository::new();
        test.write("locked/b.txt", "b\n");
        test.write("notes.txt", "tracked notes\n");
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["rm", "--quiet", "--", "notes.txt"]);
        test.write("locked/b.txt", "b changed\n");
        let second = test.commit_file("a.txt", "a changed\n", "Second");
        test.write("a.txt", "work in progress\n");
        test.write("notes.txt", "untracked notes\n");

        lock_directory(&test, "locked", true);
        let reset = reset_with_snapshot(&test.repository, &first, ResetMode::Hard);
        lock_directory(&test, "locked", false);

        assert!(reset.unwrap_err().to_string().contains("stash list"));
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("a.txt"), "work in progress\n");
        let stashes = test.repository.stashes().unwrap();
        assert_eq!(stashes.len(), 1);
        std::fs::remove_file(test.repository.root().join("notes.txt")).unwrap();
        test.repository
            .stash_apply(&stashes[0].reference())
            .unwrap();
        assert_eq!(test.read("notes.txt"), "untracked notes\n");
    }

    #[test]
    fn undoing_a_hard_reset_blocked_by_later_edits_can_be_retried() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("b.txt", "b\n", "Second");
        test.write("a.txt", "work in progress\n");
        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        test.write("a.txt", "edited after the reset\n");

        assert!(action.clone().undo(&test.repository).is_err());
        assert_eq!(test.repository.head_id(), Some(first));
        assert_eq!(test.read("a.txt"), "edited after the reset\n");
        assert!(test.repository.stashes().unwrap().is_empty());

        test.git(&["checkout", "--quiet", "--", "a.txt"]);
        action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("a.txt"), "work in progress\n");
        assert_eq!(test.read("b.txt"), "b\n");
    }

    #[test]
    fn undoing_a_hard_reset_keeps_later_edits() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("b.txt", "b\n", "Second");
        let action = reset_with_snapshot(&test.repository, &first, ResetMode::Hard).unwrap();
        test.write("a.txt", "edited after the reset\n");

        action.undo(&test.repository).unwrap();

        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("a.txt"), "edited after the reset\n");
        assert_eq!(test.read("b.txt"), "b\n");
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
        test.write("a.txt", "local edit\n");
        let action = UndoableAction::Rebase {
            branch: Some("main".to_string()),
            from: second.clone(),
            to: first.clone(),
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(second.clone()));
        assert_eq!(test.read("b.txt"), "b\n");
        assert_eq!(test.read("a.txt"), "local edit\n");

        test.write("b.txt", "edited\n");
        let blocked = action.clone().redo(&test.repository);
        assert!(blocked.is_err());
        assert_eq!(test.repository.head_id(), Some(second));
        assert_eq!(test.read("b.txt"), "edited\n");

        test.write("b.txt", "b\n");
        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
        assert_eq!(test.read("a.txt"), "local edit\n");
    }

    #[test]
    fn undoes_and_redoes_a_fast_forward_keeping_local_changes() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let tip = test.commit_file("b.txt", "b\n", "Feature");
        test.git(&["switch", "--quiet", "main"]);
        test.repository.fast_forward("refs/heads/feature").unwrap();
        test.write("a.txt", "local edit\n");
        let action = UndoableAction::FastForward {
            branch: Some("main".to_string()),
            from: first.clone(),
            to: tip.clone(),
        };
        assert_eq!(action.label(), "fast-forward");

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
        assert_eq!(test.read("a.txt"), "local edit\n");

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(test.read("a.txt"), "local edit\n");
    }

    #[test]
    fn undoes_and_redoes_a_fast_forward_keeping_staged_changes() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let tip = test.commit_file("b.txt", "b\n", "Feature");
        test.git(&["switch", "--quiet", "main"]);
        test.write("a.txt", "staged\n");
        test.write("new.txt", "new\n");
        test.git(&["add", "--", "a.txt", "new.txt"]);
        test.write("a.txt", "working\n");
        test.repository.fast_forward("refs/heads/feature").unwrap();
        let action = UndoableAction::FastForward {
            branch: Some("main".to_string()),
            from: first.clone(),
            to: tip.clone(),
        };
        let assert_changes_kept = |test: &TestRepository| {
            assert_eq!(head(test), Head::Branch("main".to_string()));
            assert_eq!(test.git(&["show", ":a.txt"]), "staged\n");
            assert_eq!(test.read("a.txt"), "working\n");
            assert_eq!(
                test.git(&["status", "--porcelain"]),
                "MM a.txt\nA  new.txt\n"
            );
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(first));
        assert!(!test.repository.root().join("b.txt").exists());
        assert_changes_kept(&test);

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(test.read("b.txt"), "b\n");
        assert_changes_kept(&test);
    }

    #[test]
    fn refuses_to_undo_a_fast_forward_over_edits_to_the_files_it_brought() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let tip = test.commit_file("b.txt", "b\n", "Feature");
        test.git(&["switch", "--quiet", "main"]);
        test.repository.fast_forward("refs/heads/feature").unwrap();
        test.write("b.txt", "edited\n");
        let action = UndoableAction::FastForward {
            branch: Some("main".to_string()),
            from: first,
            to: tip.clone(),
        };

        assert!(action.undo(&test.repository).is_err());
        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.read("b.txt"), "edited\n");
    }

    #[test]
    fn refuses_to_undo_a_fast_forward_while_a_merge_is_in_progress() {
        use crate::git::PendingOperation;

        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let tip = test.commit_file("b.txt", "b\n", "Feature");
        test.git(&["switch", "--quiet", "--create", "topic", &first]);
        test.commit_file("c.txt", "c\n", "Topic");
        test.git(&["switch", "--quiet", "main"]);
        test.repository.fast_forward("refs/heads/feature").unwrap();
        test.git(&["merge", "--quiet", "--no-ff", "--no-commit", "topic"]);
        let action = UndoableAction::FastForward {
            branch: Some("main".to_string()),
            from: first,
            to: tip.clone(),
        };

        assert!(action.undo(&test.repository).is_err());
        assert_eq!(test.repository.head_id(), Some(tip));
        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::Merge)
        );
    }

    #[test]
    fn undoes_and_redoes_a_fast_forward_of_a_branch_named_like_a_tag() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["tag", "main"]);
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let tip = test.commit_file("b.txt", "b\n", "Feature");
        test.git(&["switch", "--quiet", "main"]);
        test.repository.fast_forward("refs/heads/feature").unwrap();
        let action = UndoableAction::FastForward {
            branch: test.repository.current_branch(),
            from: first.clone(),
            to: tip.clone(),
        };
        let checked_out = |test: &TestRepository| test.git(&["symbolic-ref", "HEAD"]);

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(checked_out(&test), "refs/heads/main\n");
        assert_eq!(test.repository.branch_tip("main").unwrap(), first);

        action.redo(&test.repository).unwrap();
        assert_eq!(checked_out(&test), "refs/heads/main\n");
        assert_eq!(test.repository.branch_tip("main").unwrap(), tip);
        assert_eq!(test.git(&["branch", "--list", "heads/*"]), "");
    }

    fn main_behind_origin() -> (TestRepository, RemoteBranch, String, String) {
        let test = TestRepository::with_remote();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let elsewhere = test.clone_remote();
        let tip = elsewhere.commit_file("b.txt", "b\n", "Pushed from elsewhere");
        elsewhere
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        test.repository.fetch_all().unwrap();
        let origin_main = RemoteBranch {
            remote: "origin".to_string(),
            name: "main".to_string(),
            target: tip.clone(),
        };
        (test, origin_main, first, tip)
    }

    fn checkout_from_feature(test: &TestRepository, origin_main: &RemoteBranch) -> UndoableAction {
        let checkout = test.repository.checkout_remote_branch(origin_main).unwrap();
        let from = CheckoutTarget::Branch("feature".to_string());
        remote_checkout_action(from, &origin_main.name, checkout).unwrap()
    }

    #[test]
    fn undoes_and_redoes_checking_out_and_fast_forwarding_a_branch_in_one_step() {
        let (test, origin_main, first, tip) = main_behind_origin();
        test.git(&["switch", "--quiet", "--create", "feature"]);
        test.write("a.txt", "local edit\n");

        let action = checkout_from_feature(&test, &origin_main);
        assert_eq!(
            action,
            UndoableAction::CheckoutAndFastForward {
                from: CheckoutTarget::Branch("feature".to_string()),
                branch: "main".to_string(),
                before: first.clone(),
                after: tip.clone(),
            }
        );
        assert_eq!(action.label(), "checkout and fast-forward");

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(head(&test), Head::Branch("feature".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), first);
        assert!(!test.repository.root().join("b.txt").exists());
        assert_eq!(test.read("a.txt"), "local edit\n");

        let action = action.redo(&test.repository).unwrap();
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), tip);
        assert_eq!(test.read("b.txt"), "b\n");
        assert_eq!(test.read("a.txt"), "local edit\n");

        action.undo(&test.repository).unwrap();
        assert_eq!(head(&test), Head::Branch("feature".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), first);
    }

    #[test]
    fn refuses_to_undo_a_checkout_and_fast_forward_once_the_branch_moved() {
        let (test, origin_main, _, _) = main_behind_origin();
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let action = checkout_from_feature(&test, &origin_main);
        let later = test.commit_file("c.txt", "c\n", "Later work");

        assert!(action.clone().undo(&test.repository).is_err());
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), later);
    }

    #[test]
    fn refuses_to_undo_a_checkout_and_fast_forward_over_conflicting_edits() {
        let (test, origin_main, _, tip) = main_behind_origin();
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let action = checkout_from_feature(&test, &origin_main);
        test.write("b.txt", "edited\n");

        assert!(action.undo(&test.repository).is_err());
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), tip);
        assert_eq!(test.read("b.txt"), "edited\n");
    }

    #[test]
    fn refuses_to_redo_a_checkout_and_fast_forward_once_the_branch_moved() {
        let (test, origin_main, _, _) = main_behind_origin();
        test.git(&["switch", "--quiet", "--create", "feature"]);
        let action = checkout_from_feature(&test, &origin_main);
        let action = action.undo(&test.repository).unwrap();
        test.git(&["switch", "--quiet", "main"]);
        let later = test.commit_file("c.txt", "c\n", "Later work");
        test.git(&["switch", "--quiet", "feature"]);

        assert!(action.redo(&test.repository).is_err());
        assert_eq!(head(&test), Head::Branch("feature".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), later);
    }

    #[test]
    fn undoes_the_fast_forward_of_the_checked_out_branch_to_its_remote_branch() {
        let (test, origin_main, first, tip) = main_behind_origin();
        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main)
            .unwrap();
        let from = CheckoutTarget::Branch("main".to_string());
        let action = remote_checkout_action(from, "main", checkout).unwrap();
        assert_eq!(
            action,
            UndoableAction::FastForward {
                branch: Some("main".to_string()),
                from: first.clone(),
                to: tip.clone(),
            }
        );

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(head(&test), Head::Branch("main".to_string()));
        assert_eq!(test.repository.head_id(), Some(first));

        action.redo(&test.repository).unwrap();
        assert_eq!(test.repository.head_id(), Some(tip));
    }

    #[test]
    fn undoing_the_checkout_of_a_diverged_branch_only_switches_back() {
        let (test, origin_main, _, _) = main_behind_origin();
        let local = test.commit_file("c.txt", "c\n", "Local work");
        test.git(&["switch", "--quiet", "--create", "feature"]);

        let action = checkout_from_feature(&test, &origin_main);
        assert_eq!(
            action,
            UndoableAction::Checkout {
                from: CheckoutTarget::Branch("feature".to_string()),
                to: CheckoutTarget::Branch("main".to_string()),
            }
        );

        action.undo(&test.repository).unwrap();
        assert_eq!(head(&test), Head::Branch("feature".to_string()));
        assert_eq!(test.repository.branch_tip("main").unwrap(), local);
    }

    #[test]
    fn records_nothing_when_the_checked_out_branch_already_matches_its_remote_branch() {
        let (test, origin_main, _, _) = main_behind_origin();
        test.repository
            .fast_forward("refs/remotes/origin/main")
            .unwrap();

        let checkout = test
            .repository
            .checkout_remote_branch(&origin_main)
            .unwrap();
        let from = CheckoutTarget::Branch("main".to_string());

        assert_eq!(remote_checkout_action(from, "main", checkout), None);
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
        let test = TestRepository::with_remote();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        test.git(&["remote", "add", "origin.mirror", "/some/where/else"]);
        test.git(&["config", "remote.origin.pushurl", "/push/here"]);
        let upstream = |test: &TestRepository| {
            test.git(&[
                "for-each-ref",
                "--format=%(upstream:short)",
                "refs/heads/main",
            ])
            .trim()
            .to_string()
        };
        assert_eq!(upstream(&test), "origin/main");
        let state = test.repository.remote_state("origin").unwrap();
        test.repository.remove_remote("origin").unwrap();
        assert_eq!(upstream(&test), "");
        let action = UndoableAction::RemoveRemote {
            name: "origin".to_string(),
            state,
        };

        let action = action.undo(&test.repository).unwrap();
        assert_eq!(upstream(&test), "origin/main");
        assert_eq!(test.repository.resolve("origin/main").unwrap(), first);
        assert_eq!(
            test.git(&["config", "remote.origin.pushurl"]).trim(),
            "/push/here"
        );
        assert_eq!(
            test.git(&["config", "remote.origin.mirror.url"]).trim(),
            "/some/where/else"
        );

        action.redo(&test.repository).unwrap();
        let names: Vec<String> = test
            .repository
            .remotes()
            .unwrap()
            .into_iter()
            .map(|remote| remote.name)
            .collect();
        assert_eq!(names, vec!["origin.mirror"]);
    }
}
