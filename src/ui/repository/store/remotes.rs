use std::time::{Duration, Instant};

use gpui_kit::{AppContext, Context, SharedString};

use crate::git::{PullMode, Remote, RemoteBranch, rejected_as_non_fast_forward};
use crate::undo::UndoableAction;

use super::operations::{Effect, Operation};
use super::{PushTarget, RejectedPush, RepositoryStore, StoreEvent};

impl RepositoryStore {
    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        self.enqueue_remote_announced("Fetching", "Fetched every remote", cx, |repository| {
            repository.fetch_all()?;
            Ok(Effect::Nothing)
        });
    }

    pub fn fetch_unless_fetched_within(&mut self, age: Duration, cx: &mut Context<Self>) -> bool {
        let fetched_recently = self
            .last_background_fetch
            .is_some_and(|started| started.elapsed() < age);
        if fetched_recently
            || self.fetching_in_background
            || !self.is_idle()
            || self.snapshot.remotes.is_empty()
        {
            return false;
        }
        self.fetching_in_background = true;
        self.last_background_fetch = Some(Instant::now());
        let repository = self.repository.clone();
        cx.spawn(async move |store, cx| {
            let fetched = cx
                .background_spawn(async move { repository.fetch_all_without_prompts() })
                .await;
            store
                .update(cx, |store, cx| {
                    store.fetching_in_background = false;
                    match fetched {
                        Ok(()) => {
                            store.background_fetch_failed = false;
                            store.refresh_when_idle(cx);
                        }
                        Err(error) if !store.background_fetch_failed => {
                            store.background_fetch_failed = true;
                            let message = format!(
                                "The automatic fetch of {} failed: {error}",
                                store.repository.name()
                            );
                            cx.emit(StoreEvent::Failed(message.into()));
                        }
                        Err(_) => {}
                    }
                    if !store.operations.is_empty() {
                        store.run_next_operation(cx);
                    }
                })
                .ok();
        })
        .detach();
        true
    }

    pub fn update_submodules(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.enqueue_remote_announced(
            "Updating the submodules",
            "Updated the submodules",
            cx,
            move |repository| {
                repository.update_submodules(path.as_deref())?;
                Ok(Effect::Nothing)
            },
        );
    }

    pub fn pull(&mut self, mode: PullMode, cx: &mut Context<Self>) {
        self.enqueue_remote_announced(
            "Pulling",
            "Pulled the latest changes",
            cx,
            move |repository| {
                repository.pull(mode)?;
                Ok(Effect::HistoryChanged)
            },
        );
    }

    pub fn push(&mut self, cx: &mut Context<Self>) {
        let Some(branch) = self.current_branch().map(|branch| branch.name.clone()) else {
            cx.emit(StoreEvent::Failed(
                "Check out a branch before pushing".into(),
            ));
            return;
        };
        self.push_branch(branch, cx);
    }

    pub fn push_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.snapshot.remotes.is_empty() {
            cx.emit(StoreEvent::Failed("Add a remote before pushing".into()));
            return;
        }
        let repository = self.repository.clone();
        let looked_up = branch.clone();
        cx.spawn(async move |store, cx| {
            let destination = cx
                .background_spawn(async move { repository.push_destination(&looked_up) })
                .await;
            store
                .update(cx, |store, cx| match destination {
                    Ok(Some((remote, remote_branch))) => {
                        let target = PushTarget {
                            branch,
                            remote,
                            remote_branch,
                        };
                        store.push_to(target, false, false, cx);
                    }
                    Ok(None) => cx.emit(StoreEvent::UpstreamNeeded(branch)),
                    Err(error) => cx.emit(StoreEvent::Failed(error.to_string().into())),
                })
                .ok();
        })
        .detach();
    }

    pub fn push_to(
        &mut self,
        target: PushTarget,
        set_upstream: bool,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let message: SharedString = format!(
            "Pushed {} to {}/{}",
            target.branch, target.remote, target.remote_branch
        )
        .into();
        self.enqueue_operation(
            Operation {
                label: "Pushing",
                uses_remote: true,
                work: Box::new(move |repository| {
                    let pushed = repository.push_branch(
                        &target.remote,
                        &target.branch,
                        &target.remote_branch,
                        set_upstream,
                        force,
                    );
                    match pushed {
                        Ok(()) => Ok(Effect::Noticed {
                            recorded: None,
                            event: StoreEvent::Succeeded(message),
                        }),
                        Err(error) if !force && rejected_as_non_fast_forward(&error) => {
                            Ok(Effect::PushRejected(RejectedPush::after_rejection(
                                repository,
                                target,
                                set_upstream,
                            )))
                        }
                        Err(error) => Err(error),
                    }
                }),
                on_success: Box::new(|_, _| {}),
                on_failure: None,
            },
            cx,
        );
    }

    pub fn rejected_push(&self) -> Option<&RejectedPush> {
        self.rejected_push.as_ref()
    }

    pub fn dismiss_rejected_push(&mut self, cx: &mut Context<Self>) {
        if self.rejected_push.take().is_some() {
            cx.notify();
        }
    }

    pub fn pull_after_rejected_push(&mut self, cx: &mut Context<Self>) {
        if self
            .rejected_push
            .take()
            .is_some_and(|rejected| rejected.can_pull())
        {
            self.pull(PullMode::FastForwardIfPossible, cx);
        }
        cx.notify();
    }

    pub fn force_rejected_push(&mut self, cx: &mut Context<Self>) {
        if let Some(rejected) = self.rejected_push.take() {
            self.push_to(rejected.target, rejected.set_upstream, true, cx);
        }
        cx.notify();
    }

    pub fn set_upstream(
        &mut self,
        branch: String,
        remote: String,
        remote_branch: String,
        cx: &mut Context<Self>,
    ) {
        self.enqueue("Setting the upstream", cx, move |repository| {
            repository.set_upstream_branch(&branch, &remote, &remote_branch)
        });
    }

    pub fn delete_remote_branch(&mut self, branch: RemoteBranch, cx: &mut Context<Self>) {
        self.enqueue_remote("Deleting the remote branch", cx, move |repository| {
            repository.delete_remote_branch(&branch.remote, &branch.name)?;
            Ok(Effect::Nothing)
        });
    }

    pub fn delete_remote_branches(&mut self, branches: Vec<RemoteBranch>, cx: &mut Context<Self>) {
        self.enqueue_remote("Deleting the remote branches", cx, move |repository| {
            let mut remotes: Vec<&str> = branches
                .iter()
                .map(|branch| branch.remote.as_str())
                .collect();
            remotes.sort_unstable();
            remotes.dedup();
            for remote in remotes {
                let names: Vec<&str> = branches
                    .iter()
                    .filter(|branch| branch.remote == remote)
                    .map(|branch| branch.name.as_str())
                    .collect();
                repository.delete_remote_branches(remote, &names)?;
            }
            Ok(Effect::Nothing)
        });
    }

    pub fn push_tag(&mut self, remote: String, name: String, cx: &mut Context<Self>) {
        self.enqueue_remote_announced("Pushing the tag", "Pushed the tag", cx, move |repository| {
            repository.push_tag(&remote, &name)?;
            Ok(Effect::Nothing)
        });
    }

    pub fn delete_remote_tag(&mut self, remote: String, name: String, cx: &mut Context<Self>) {
        self.enqueue_remote("Deleting the remote tag", cx, move |repository| {
            repository.delete_remote_tag(&remote, &name)?;
            Ok(Effect::Nothing)
        });
    }

    pub fn add_remote(&mut self, name: String, url: String, cx: &mut Context<Self>) {
        self.enqueue_remote("Adding the remote", cx, move |repository| {
            repository.add_remote(&name, &url)?;
            let _ = repository.fetch_remote(&name);
            Ok(Effect::Nothing)
        });
    }

    pub fn remove_remote(&mut self, remote: Remote, cx: &mut Context<Self>) {
        self.enqueue_remote("Removing the remote", cx, move |repository| {
            let state = repository.remote_state(&remote.name)?;
            repository.remove_remote(&remote.name)?;
            Ok(Effect::Recorded(UndoableAction::RemoveRemote {
                name: remote.name,
                state,
            }))
        });
    }

    pub fn rename_remote(&mut self, remote: String, new_name: String, cx: &mut Context<Self>) {
        self.enqueue_remote("Renaming the remote", cx, move |repository| {
            repository.rename_remote(&remote, &new_name)?;
            Ok(Effect::Nothing)
        });
    }

    pub fn set_remote_url(&mut self, remote: String, url: String, cx: &mut Context<Self>) {
        self.enqueue("Updating the remote", cx, move |repository| {
            repository.set_remote_url(&remote, &url)
        });
    }

    pub fn fetch_remote(&mut self, remote: String, cx: &mut Context<Self>) {
        self.enqueue_remote_announced("Fetching", "Fetched the remote", cx, move |repository| {
            repository.fetch_remote(&remote)?;
            Ok(Effect::Nothing)
        });
    }
}
