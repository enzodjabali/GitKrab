use gpui_kit::Context;

use crate::git::{Branch, GitError, Head, RebaseStep, RemoteBranch, ResetMode};
use crate::undo::{CheckoutTarget, UndoableAction, reset_with_snapshot};

use super::operations::Effect;
use super::{RepositoryStore, StoreEvent};

impl RepositoryStore {
    pub fn create_branch(&mut self, name: String, start_point: String, cx: &mut Context<Self>) {
        self.enqueue("Creating the branch", cx, move |repository| {
            repository.create_branch(&name, &start_point, true)
        });
    }

    pub fn checkout_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(from) = self.checkout_target() else {
            return;
        };
        self.enqueue_recorded("Checking out", cx, move |repository| {
            repository.checkout(&name)?;
            Ok(UndoableAction::Checkout {
                from,
                to: CheckoutTarget::Branch(name),
            })
        });
    }

    pub fn stash(&mut self, cx: &mut Context<Self>) {
        self.enqueue("Stashing", cx, |repository| repository.stash_push(""));
    }

    pub fn pop_stash(&mut self, id: String, cx: &mut Context<Self>) {
        self.enqueue("Applying the stash", cx, move |repository| {
            repository.stash_pop(&repository.stash_reference(&id)?)
        });
    }

    pub fn apply_stash(&mut self, id: String, cx: &mut Context<Self>) {
        self.enqueue("Applying the stash", cx, move |repository| {
            repository.stash_apply(&repository.stash_reference(&id)?)
        });
    }

    pub fn drop_stash(&mut self, id: String, cx: &mut Context<Self>) {
        self.enqueue("Deleting the stash", cx, move |repository| {
            repository.stash_drop(&repository.stash_reference(&id)?)
        });
    }

    pub fn checkout_commit(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(from) = self.checkout_target() else {
            return;
        };
        self.enqueue_recorded("Checking out", cx, move |repository| {
            repository.checkout_detached(&id)?;
            Ok(UndoableAction::Checkout {
                from,
                to: CheckoutTarget::Commit(id),
            })
        });
    }

    pub fn checkout_remote_branch(&mut self, branch: RemoteBranch, cx: &mut Context<Self>) {
        let Some(from) = self.checkout_target() else {
            return;
        };
        self.enqueue_recorded("Checking out", cx, move |repository| {
            repository.checkout_remote_branch(&branch)?;
            Ok(UndoableAction::Checkout {
                from,
                to: CheckoutTarget::Branch(branch.name),
            })
        });
    }

    pub fn fast_forward(&mut self, reference: String, cx: &mut Context<Self>) {
        self.enqueue_effect("Fast-forwarding", cx, move |repository| {
            let branch = repository.current_branch();
            let from = repository.head_id();
            repository.fast_forward(&reference)?;
            Ok(match (from, repository.head_id()) {
                (Some(from), Some(to)) if from == to => Effect::Nothing,
                (Some(from), Some(to)) => {
                    Effect::Recorded(UndoableAction::FastForward { branch, from, to })
                }
                _ => Effect::HistoryChanged,
            })
        });
    }

    pub fn merge(&mut self, reference: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Merging", cx, move |repository| {
            repository.merge(&reference, true)
        });
    }

    pub fn rebase(&mut self, onto: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Rebasing", cx, move |repository| repository.rebase(&onto));
    }

    pub fn merge_into(&mut self, target: String, source: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Merging", cx, move |repository| {
            if repository.current_branch().as_deref() != Some(target.as_str()) {
                repository.checkout(&target)?;
            }
            repository.merge(&source, true)
        });
    }

    pub fn rebase_branch(&mut self, branch: String, onto: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Rebasing", cx, move |repository| {
            repository.rebase_branch(&branch, &onto)
        });
    }

    pub fn rebase_interactively(
        &mut self,
        base: Option<String>,
        steps: Vec<RebaseStep>,
        planned_head: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_effect("Rebasing", cx, move |repository| {
            let branch = repository.current_branch();
            let from = repository.head_id();
            if from != planned_head {
                return Err(GitError::Io(
                    "The branch moved since the rebase was planned, open the rebase again"
                        .to_string(),
                ));
            }
            repository.rebase_interactively(base.as_deref(), &steps)?;
            Ok(match (from, repository.head_id()) {
                (Some(from), Some(to)) if from == to => Effect::Nothing,
                (Some(from), Some(to)) => {
                    Effect::Recorded(UndoableAction::Rebase { branch, from, to })
                }
                _ => Effect::HistoryChanged,
            })
        });
    }

    pub fn cherry_pick(&mut self, commit: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Cherry picking", cx, move |repository| {
            repository.cherry_pick(&commit)
        });
    }

    pub fn revert(&mut self, commit: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Reverting", cx, move |repository| {
            repository.revert(&commit)
        });
    }

    pub fn reset(&mut self, commit: String, mode: ResetMode, cx: &mut Context<Self>) {
        self.enqueue_recorded("Resetting", cx, move |repository| {
            reset_with_snapshot(repository, &commit, mode)
        });
    }

    pub fn rename_branch(&mut self, branch: String, new_name: String, cx: &mut Context<Self>) {
        self.enqueue("Renaming the branch", cx, move |repository| {
            repository.rename_branch(&branch, &new_name)
        });
    }

    pub fn delete_branch(&mut self, branch: Branch, cx: &mut Context<Self>) {
        self.enqueue_recorded("Deleting the branch", cx, move |repository| {
            let target = repository.branch_tip(&branch.name)?;
            repository.delete_branch(&branch.name, true)?;
            Ok(UndoableAction::DeleteBranch {
                name: branch.name,
                target,
                upstream: branch.upstream.filter(|_| !branch.upstream_gone),
            })
        });
    }

    pub fn delete_branch_and_remote(
        &mut self,
        branch: Branch,
        remote: RemoteBranch,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_recorded("Deleting the branches", cx, move |repository| {
            let target = repository.branch_tip(&branch.name)?;
            repository.delete_remote_branch(&remote.remote, &remote.name)?;
            repository.delete_branch(&branch.name, true)?;
            Ok(UndoableAction::DeleteBranch {
                name: branch.name,
                target,
                upstream: branch.upstream.filter(|_| !branch.upstream_gone),
            })
        });
    }

    pub fn report_failure(&mut self, message: String, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::Failed(message.into()));
    }

    pub fn create_tag(
        &mut self,
        name: String,
        target: String,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.enqueue("Creating the tag", cx, move |repository| {
            repository.create_tag(&name, &target, &message)
        });
    }

    pub fn annotate_tag(&mut self, name: String, message: String, cx: &mut Context<Self>) {
        self.enqueue("Annotating the tag", cx, move |repository| {
            repository.annotate_tag(&name, &message)
        });
    }

    pub fn delete_tag(&mut self, name: String, cx: &mut Context<Self>) {
        self.enqueue_recorded("Deleting the tag", cx, move |repository| {
            let object = repository.tag_object(&name)?;
            repository.delete_tag(&name)?;
            Ok(UndoableAction::DeleteTag { name, object })
        });
    }

    pub fn current_branch(&self) -> Option<&Branch> {
        let Some(Head::Branch(name)) = &self.snapshot.head else {
            return None;
        };
        self.snapshot
            .references
            .branches
            .iter()
            .find(|branch| &branch.name == name)
    }

    pub(super) fn checkout_target(&self) -> Option<CheckoutTarget> {
        match self.snapshot.head.as_ref()? {
            Head::Branch(name) | Head::Unborn(name) => Some(CheckoutTarget::Branch(name.clone())),
            Head::Detached(id) => Some(CheckoutTarget::Commit(id.clone())),
        }
    }
}
