use gpui_kit::{Context, SharedString};

use crate::git::{PullMode, Remote, RemoteBranch};
use crate::undo::UndoableAction;

use super::operations::{Effect, Operation};
use super::{PushTarget, RepositoryStore, StoreEvent};

impl RepositoryStore {
    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        self.enqueue_announced("Fetching", "Fetched every remote", cx, |repository| {
            repository.fetch_all()?;
            Ok(Effect::Nothing)
        });
    }

    pub fn fetch_in_background(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_some() || self.snapshot.remotes.is_empty() {
            return;
        }
        self.enqueue_operation(
            Operation {
                label: "Fetching",
                work: Box::new(|repository| {
                    repository.fetch_all_without_prompts()?;
                    Ok(Effect::Nothing)
                }),
                on_success: Box::new(|_, _| {}),
                on_failure: Some(Box::new(|_, _, _| {})),
            },
            cx,
        );
    }

    pub fn update_submodules(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.enqueue_announced(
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
        self.enqueue_announced(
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
        let Some(branch) = self.current_branch() else {
            cx.emit(StoreEvent::Failed(
                "Check out a branch before pushing".into(),
            ));
            return;
        };
        let remotes: Vec<&str> = self
            .snapshot
            .remotes
            .iter()
            .map(|remote| remote.name.as_str())
            .collect();
        if remotes.is_empty() {
            cx.emit(StoreEvent::Failed("Add a remote before pushing".into()));
            return;
        }
        let upstream = branch.upstream.as_deref().and_then(|upstream| {
            remotes
                .iter()
                .filter(|remote| {
                    upstream
                        .strip_prefix(**remote)
                        .is_some_and(|rest| rest.starts_with('/'))
                })
                .max_by_key(|remote| remote.len())
                .map(|remote| (remote.to_string(), upstream[remote.len() + 1..].to_string()))
        });
        match upstream {
            Some((remote, remote_branch)) => {
                let target = PushTarget {
                    branch: branch.name.clone(),
                    remote,
                    remote_branch,
                };
                self.push_to(target, false, false, cx);
            }
            None => cx.emit(StoreEvent::UpstreamNeeded(branch.name.clone())),
        }
    }

    pub fn push_to(
        &mut self,
        target: PushTarget,
        set_upstream: bool,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let message: SharedString = format!("Pushed {} to {}", target.branch, target.remote).into();
        let pushed = target.clone();
        self.enqueue_operation(
            Operation {
                label: "Pushing",
                work: Box::new(move |repository| {
                    repository.push_branch(
                        &pushed.remote,
                        &pushed.branch,
                        &pushed.remote_branch,
                        set_upstream,
                        force,
                    )?;
                    Ok(Effect::Nothing)
                }),
                on_success: Box::new(move |_, cx| cx.emit(StoreEvent::Succeeded(message))),
                on_failure: Some(Box::new(move |_, error, cx| {
                    let text = error.to_string();
                    let rejected = ["rejected", "non-fast-forward", "fetch first"]
                        .iter()
                        .any(|hint| text.contains(hint));
                    if rejected && !force {
                        cx.emit(StoreEvent::PushRejected(target));
                    } else {
                        cx.emit(StoreEvent::Failed(text.into()));
                    }
                })),
            },
            cx,
        );
    }

    pub fn delete_remote_branch(&mut self, branch: RemoteBranch, cx: &mut Context<Self>) {
        self.enqueue("Deleting the remote branch", cx, move |repository| {
            repository.delete_remote_branch(&branch.remote, &branch.name)
        });
    }

    pub fn push_tag(&mut self, remote: String, name: String, cx: &mut Context<Self>) {
        self.enqueue_announced("Pushing the tag", "Pushed the tag", cx, move |repository| {
            repository.push_tag(&remote, &name)?;
            Ok(Effect::Nothing)
        });
    }

    pub fn delete_remote_tag(&mut self, remote: String, name: String, cx: &mut Context<Self>) {
        self.enqueue("Deleting the remote tag", cx, move |repository| {
            repository.delete_remote_tag(&remote, &name)
        });
    }

    pub fn add_remote(&mut self, name: String, url: String, cx: &mut Context<Self>) {
        self.enqueue("Adding the remote", cx, move |repository| {
            repository.add_remote(&name, &url)?;
            let _ = repository.fetch_remote(&name);
            Ok(())
        });
    }

    pub fn remove_remote(&mut self, remote: Remote, cx: &mut Context<Self>) {
        self.enqueue_recorded("Removing the remote", cx, move |repository| {
            let state = repository.remote_state(&remote.name)?;
            repository.remove_remote(&remote.name)?;
            Ok(UndoableAction::RemoveRemote {
                name: remote.name,
                state,
            })
        });
    }

    pub fn rename_remote(&mut self, remote: String, new_name: String, cx: &mut Context<Self>) {
        self.enqueue("Renaming the remote", cx, move |repository| {
            repository.rename_remote(&remote, &new_name)
        });
    }

    pub fn set_remote_url(&mut self, remote: String, url: String, cx: &mut Context<Self>) {
        self.enqueue("Updating the remote", cx, move |repository| {
            repository.set_remote_url(&remote, &url)
        });
    }

    pub fn fetch_remote(&mut self, remote: String, cx: &mut Context<Self>) {
        self.enqueue_announced("Fetching", "Fetched the remote", cx, move |repository| {
            repository.fetch_remote(&remote)?;
            Ok(Effect::Nothing)
        });
    }
}
