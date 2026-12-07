use gpui_kit::Context;

use crate::git::{
    Branch, GitError, Head, RebaseStep, RemoteBranch, RemoteBranchCheckout, ResetMode,
};
use crate::undo::{
    CheckoutTarget, UndoableAction, delete_branch, delete_branch_and_remote, delete_branches,
    delete_tags, remote_checkout_action, reset_with_snapshot,
};

use super::operations::Effect;
use super::{DivergedBranch, RepositoryStore, StoreEvent};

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
        self.enqueue_effect("Checking out", cx, move |repository| {
            let checkout = repository.checkout_remote_branch(&branch)?;
            let event = match standing_notice(&branch, &checkout) {
                Some(StoreEvent::Diverged(diverged)) => {
                    let remote_tip = repository.resolve(&branch.reference())?;
                    Some(StoreEvent::Diverged(DivergedBranch {
                        remote_tip,
                        ..diverged
                    }))
                }
                notice => notice,
            };
            let recorded = remote_checkout_action(from, &branch.name, checkout);
            Ok(match (event, recorded) {
                (Some(event), recorded) => Effect::Noticed { recorded, event },
                (None, Some(action)) => Effect::Recorded(action),
                (None, None) => Effect::Nothing,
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
            delete_branch(repository, &branch.name)
        });
    }

    pub fn delete_branches(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        self.enqueue_recorded("Deleting the branches", cx, move |repository| {
            delete_branches(repository, &names)
        });
    }

    pub fn delete_tags(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        self.enqueue_recorded("Deleting the tags", cx, move |repository| {
            delete_tags(repository, &names)
        });
    }

    pub fn drop_stashes(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        self.enqueue("Deleting the stashes", cx, move |repository| {
            ids.iter()
                .try_for_each(|id| repository.stash_drop(&repository.stash_reference(id)?))
        });
    }

    pub fn delete_branch_and_remote(
        &mut self,
        branch: Branch,
        remote: RemoteBranch,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_remote("Deleting the branches", cx, move |repository| {
            delete_branch_and_remote(repository, &branch.name, &remote).map(Effect::Recorded)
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

fn standing_notice(branch: &RemoteBranch, checkout: &RemoteBranchCheckout) -> Option<StoreEvent> {
    let local = &branch.name;
    let remote = branch.full_name();
    match (checkout.ahead, checkout.behind) {
        (0, _) => None,
        (ahead, 0) => {
            let them = if ahead == 1 { "it" } else { "them" };
            Some(StoreEvent::Informed(
                format!(
                    "{local} is {ahead} {} ahead of {remote}. Push to publish {them}.",
                    commits(ahead)
                )
                .into(),
            ))
        }
        (ahead, behind) => Some(StoreEvent::Diverged(DivergedBranch {
            local: local.clone(),
            remote,
            remote_tip: branch.target.clone(),
            ahead,
            behind,
        })),
    }
}

fn commits(count: usize) -> &'static str {
    if count == 1 { "commit" } else { "commits" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(ahead: usize, behind: usize) -> Option<String> {
        let branch = RemoteBranch {
            remote: "origin".to_string(),
            name: "main".to_string(),
            target: String::new(),
        };
        let checkout = RemoteBranchCheckout {
            ahead,
            behind,
            ..RemoteBranchCheckout::default()
        };
        standing_notice(&branch, &checkout).map(|event| match event {
            StoreEvent::Informed(message) => format!("info: {message}"),
            StoreEvent::Diverged(diverged) => format!(
                "diverged: {} from {} by {} and {}",
                diverged.local, diverged.remote, diverged.ahead, diverged.behind
            ),
            _ => "other".to_string(),
        })
    }

    #[test]
    fn tells_when_a_branch_is_ahead_of_or_diverged_from_its_remote_branch() {
        assert_eq!(notice(0, 0), None);
        assert_eq!(
            notice(1, 0).as_deref(),
            Some("info: main is 1 commit ahead of origin/main. Push to publish it.")
        );
        assert_eq!(
            notice(3, 0).as_deref(),
            Some("info: main is 3 commits ahead of origin/main. Push to publish them.")
        );
        assert_eq!(
            notice(2, 1).as_deref(),
            Some("diverged: main from origin/main by 2 and 1")
        );
    }
}
