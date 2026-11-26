mod file_view;
mod search;

use std::collections::VecDeque;

use gpui_kit::{AppContext, Context, EventEmitter, SharedString};

use crate::git::{
    Branch, Commit, ConflictSide, FileChange, GitError, GitResult, Head, Hunk, PatchTarget,
    PullMode, RebaseStep, Remote, RemoteBranch, Repository, ResetMode,
};
use crate::history::{HistoryRow, RefFilter, Snapshot};
use crate::settings::SettingsStore;
use crate::undo::{CheckoutTarget, UndoableAction, reset_with_snapshot};

pub use file_view::{FileView, Loadable};
pub use search::CommitSearch;

use file_view::FileInspection;

const INITIAL_COMMIT_LIMIT: usize = 2000;
const COMMIT_PAGE: usize = 2000;
const DIFF_CONTEXT_LINES: usize = 50_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Nothing,
    WorkingTree,
    Commit(String),
}

pub enum StoreEvent {
    Failed(SharedString),
    Succeeded(SharedString),
    Revealed,
    Committed,
    UpstreamNeeded(String),
    PushRejected(PushTarget),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTarget {
    pub branch: String,
    pub remote: String,
    pub remote_branch: String,
}

enum Effect {
    Nothing,
    Recorded(UndoableAction),
    Undone(UndoableAction),
    Redone(UndoableAction),
    HistoryChanged,
}

type Work = Box<dyn FnOnce(&Repository) -> GitResult<Effect> + Send>;
type Completion = Box<dyn FnOnce(&mut RepositoryStore, &mut Context<RepositoryStore>)>;
type FailureHandler =
    Box<dyn FnOnce(&mut RepositoryStore, &GitError, &mut Context<RepositoryStore>)>;

struct Operation {
    label: &'static str,
    work: Work,
    on_success: Completion,
    on_failure: Option<FailureHandler>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSource {
    Commit(String),
    Unstaged,
    Staged,
    Conflict,
}

pub struct OpenedDiff {
    pub change: FileChange,
    pub source: DiffSource,
    pub patch: Option<String>,
    pub hunks: Vec<Hunk>,
}

struct CommitChanges {
    commit: String,
    changes: Vec<FileChange>,
}

pub struct RepositoryStore {
    repository: Repository,
    snapshot: Snapshot,
    selection: Selection,
    commit_limit: usize,
    loading: bool,
    generation: usize,
    commit_changes: Option<CommitChanges>,
    opened_diff: Option<OpenedDiff>,
    diff_revision: usize,
    operations: VecDeque<Operation>,
    activity: Option<&'static str>,
    select_head_after_refresh: bool,
    reveal_after_refresh: Option<String>,
    search: CommitSearch,
    inspection: FileInspection,
    ref_filter: RefFilter,
    undo_stack: Vec<UndoableAction>,
    redo_stack: Vec<UndoableAction>,
}

impl EventEmitter<StoreEvent> for RepositoryStore {}

impl RepositoryStore {
    pub fn new(repository: Repository, cx: &mut Context<Self>) -> Self {
        let mut store = Self {
            repository,
            snapshot: Snapshot::default(),
            selection: Selection::Nothing,
            commit_limit: INITIAL_COMMIT_LIMIT,
            loading: false,
            generation: 0,
            commit_changes: None,
            opened_diff: None,
            diff_revision: 0,
            operations: VecDeque::new(),
            activity: None,
            select_head_after_refresh: false,
            reveal_after_refresh: None,
            search: CommitSearch::default(),
            inspection: FileInspection::default(),
            ref_filter: RefFilter::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        store.refresh(cx);
        store
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.loading = true;
        let generation = self.generation;
        let repository = self.repository.clone();
        let limit = self.commit_limit;
        let filter = self.ref_filter.clone();
        cx.spawn(async move |store, cx| {
            let loaded = cx
                .background_spawn(async move { Snapshot::load(&repository, limit, filter) })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.generation != generation {
                        return;
                    }
                    store.loading = false;
                    match loaded {
                        Ok(snapshot) if snapshot == store.snapshot => {}
                        Ok(snapshot) => {
                            store.apply(snapshot);
                            store.load_commit_changes(cx);
                            store.follow_opened_file(cx);
                        }
                        Err(error) => cx.emit(StoreEvent::Failed(error.to_string().into())),
                    }
                    if let Some(id) = store.reveal_after_refresh.take() {
                        store.reveal(&id, cx);
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    pub fn ref_filter(&self) -> &RefFilter {
        &self.ref_filter
    }

    pub fn toggle_hidden_reference(&mut self, reference: &str, cx: &mut Context<Self>) {
        self.ref_filter.toggle_hidden(reference);
        self.refresh(cx);
    }

    pub fn toggle_solo_reference(&mut self, reference: &str, cx: &mut Context<Self>) {
        self.ref_filter.toggle_solo(reference);
        self.refresh(cx);
    }

    pub fn show_every_reference(&mut self, cx: &mut Context<Self>) {
        self.ref_filter.clear();
        self.refresh(cx);
    }

    pub fn refresh_when_idle(&mut self, cx: &mut Context<Self>) {
        if !self.loading {
            self.refresh(cx);
        }
    }

    pub fn activity(&self) -> Option<&'static str> {
        self.activity
    }

    pub fn stage(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.enqueue("Staging", cx, move |repository| repository.stage(&paths));
    }

    pub fn stage_all(&mut self, cx: &mut Context<Self>) {
        self.enqueue("Staging", cx, |repository| repository.stage_all());
    }

    pub fn unstage(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.enqueue("Unstaging", cx, move |repository| {
            repository.unstage(&paths)
        });
    }

    pub fn unstage_all(&mut self, cx: &mut Context<Self>) {
        self.enqueue("Unstaging", cx, |repository| repository.unstage_all());
    }

    pub fn ignore(&mut self, pattern: String, cx: &mut Context<Self>) {
        self.enqueue("Ignoring", cx, move |repository| {
            repository.ignore(&pattern)
        });
    }

    pub fn discard(&mut self, changes: Vec<FileChange>, cx: &mut Context<Self>) {
        self.enqueue_recorded("Discarding", cx, move |repository| {
            let snapshots = repository.discard(&changes)?;
            Ok(UndoableAction::Discard {
                changes: Some(changes),
                snapshots,
            })
        });
    }

    pub fn discard_all(&mut self, cx: &mut Context<Self>) {
        self.enqueue_recorded("Discarding", cx, |repository| {
            let snapshots = repository.discard_all()?;
            Ok(UndoableAction::Discard {
                changes: None,
                snapshots,
            })
        });
    }

    pub fn commit(
        &mut self,
        message: String,
        amend: bool,
        stage_everything: bool,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_operation(
            Operation {
                label: "Committing",
                work: Box::new(move |repository| {
                    let before = repository.head_id();
                    if stage_everything {
                        repository.stage_all()?;
                    }
                    repository.commit(&message, amend)?;
                    let after = repository.head_id().unwrap_or_default();
                    Ok(Effect::Recorded(UndoableAction::Commit { before, after }))
                }),
                on_success: Box::new(|_, cx| cx.emit(StoreEvent::Committed)),
                on_failure: None,
            },
            cx,
        );
    }

    pub fn update_message(&mut self, message: String, cx: &mut Context<Self>) {
        self.enqueue_operation(
            Operation {
                label: "Updating the message",
                work: Box::new(move |repository| {
                    repository.amend_message(&message)?;
                    Ok(Effect::HistoryChanged)
                }),
                on_success: Box::new(|store, _| store.select_head_after_refresh = true),
                on_failure: None,
            },
            cx,
        );
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo_stack.last().map(UndoableAction::label)
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo_stack.last().map(UndoableAction::label)
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = self.undo_stack.pop() {
            self.enqueue_effect("Undoing", cx, move |repository| {
                action.undo(repository).map(Effect::Undone)
            });
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = self.redo_stack.pop() {
            self.enqueue_effect("Redoing", cx, move |repository| {
                action.redo(repository).map(Effect::Redone)
            });
        }
    }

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

    pub fn pop_stash(&mut self, reference: String, cx: &mut Context<Self>) {
        self.enqueue("Applying the stash", cx, move |repository| {
            repository.stash_pop(&reference)
        });
    }

    pub fn apply_stash(&mut self, reference: String, cx: &mut Context<Self>) {
        self.enqueue("Applying the stash", cx, move |repository| {
            repository.stash_apply(&reference)
        });
    }

    pub fn drop_stash(&mut self, reference: String, cx: &mut Context<Self>) {
        self.enqueue("Deleting the stash", cx, move |repository| {
            repository.stash_drop(&reference)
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

    pub fn merge(&mut self, reference: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Merging", cx, move |repository| {
            repository.merge(&reference, true)
        });
    }

    pub fn rebase(&mut self, onto: String, cx: &mut Context<Self>) {
        self.enqueue_history_change("Rebasing", cx, move |repository| repository.rebase(&onto));
    }

    pub fn rebase_interactively(
        &mut self,
        base: Option<String>,
        steps: Vec<RebaseStep>,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_effect("Rebasing", cx, move |repository| {
            let from = repository.head_id();
            repository.rebase_interactively(base.as_deref(), &steps)?;
            Ok(match (from, repository.head_id()) {
                (Some(from), Some(to)) if from == to => Effect::Nothing,
                (Some(from), Some(to)) => Effect::Recorded(UndoableAction::Rebase { from, to }),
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
            repository.delete_branch(&branch.name, true)?;
            Ok(UndoableAction::DeleteBranch {
                name: branch.name,
                target: branch.target,
                upstream: branch.upstream.filter(|_| !branch.upstream_gone),
            })
        });
    }

    pub fn delete_remote_branch(&mut self, branch: RemoteBranch, cx: &mut Context<Self>) {
        self.enqueue("Deleting the remote branch", cx, move |repository| {
            repository.delete_remote_branch(&branch.remote, &branch.name)
        });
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

    pub fn delete_tag(&mut self, name: String, cx: &mut Context<Self>) {
        self.enqueue("Deleting the tag", cx, move |repository| {
            repository.delete_tag(&name)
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
            repository.remove_remote(&remote.name)?;
            Ok(UndoableAction::RemoveRemote {
                name: remote.name,
                url: remote.url,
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

    pub fn continue_operation(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.snapshot.pending {
            self.enqueue_history_change("Continuing", cx, move |repository| {
                repository.continue_operation(pending)
            });
        }
    }

    pub fn abort_operation(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.snapshot.pending {
            self.enqueue_history_change("Aborting", cx, move |repository| {
                repository.abort_operation(pending)
            });
        }
    }

    pub fn skip_operation(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.snapshot.pending {
            self.enqueue_history_change("Skipping", cx, move |repository| {
                repository.skip_operation(pending)
            });
        }
    }

    pub fn take_side(&mut self, path: String, side: ConflictSide, cx: &mut Context<Self>) {
        self.enqueue("Resolving", cx, move |repository| {
            repository.take_side(&path, side)
        });
    }

    pub fn resolve_with(&mut self, path: String, content: String, cx: &mut Context<Self>) {
        self.enqueue("Resolving", cx, move |repository| {
            repository.resolve_with(&path, &content)
        });
    }

    pub fn stage_hunk(&mut self, index: usize, cx: &mut Context<Self>) {
        self.apply_hunk("Staging", index, PatchTarget::Index, false, cx);
    }

    pub fn unstage_hunk(&mut self, index: usize, cx: &mut Context<Self>) {
        self.apply_hunk("Unstaging", index, PatchTarget::Index, true, cx);
    }

    pub fn discard_hunk(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(patch) = self.hunk_patch(index) else {
            return;
        };
        self.enqueue_recorded("Discarding", cx, move |repository| {
            repository.apply_patch(&patch, PatchTarget::WorkingTree, true)?;
            Ok(UndoableAction::DiscardHunk { patch })
        });
    }

    fn apply_hunk(
        &mut self,
        label: &'static str,
        index: usize,
        target: PatchTarget,
        reverse: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(patch) = self.hunk_patch(index) {
            self.enqueue(label, cx, move |repository| {
                repository.apply_patch(&patch, target, reverse)
            });
        }
    }

    fn hunk_patch(&self, index: usize) -> Option<String> {
        self.opened_diff
            .as_ref()
            .and_then(|opened| opened.hunks.get(index))
            .map(|hunk| hunk.patch.clone())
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

    fn checkout_target(&self) -> Option<CheckoutTarget> {
        match self.snapshot.head.as_ref()? {
            Head::Branch(name) | Head::Unborn(name) => Some(CheckoutTarget::Branch(name.clone())),
            Head::Detached(id) => Some(CheckoutTarget::Commit(id.clone())),
        }
    }

    fn enqueue(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<()> + Send + 'static,
    ) {
        self.enqueue_effect(label, cx, move |repository| {
            work(repository).map(|_| Effect::Nothing)
        });
    }

    fn enqueue_history_change(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<()> + Send + 'static,
    ) {
        self.enqueue_effect(label, cx, move |repository| {
            work(repository).map(|_| Effect::HistoryChanged)
        });
    }

    fn enqueue_recorded(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<UndoableAction> + Send + 'static,
    ) {
        self.enqueue_effect(label, cx, move |repository| {
            work(repository).map(Effect::Recorded)
        });
    }

    fn enqueue_announced(
        &mut self,
        label: &'static str,
        announcement: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<Effect> + Send + 'static,
    ) {
        self.enqueue_operation(
            Operation {
                label,
                work: Box::new(work),
                on_success: Box::new(move |_, cx| {
                    cx.emit(StoreEvent::Succeeded(announcement.into()))
                }),
                on_failure: None,
            },
            cx,
        );
    }

    fn enqueue_effect(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<Effect> + Send + 'static,
    ) {
        self.enqueue_operation(
            Operation {
                label,
                work: Box::new(work),
                on_success: Box::new(|_, _| {}),
                on_failure: None,
            },
            cx,
        );
    }

    fn enqueue_operation(&mut self, operation: Operation, cx: &mut Context<Self>) {
        self.operations.push_back(operation);
        self.run_next_operation(cx);
    }

    fn run_next_operation(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_some() {
            return;
        }
        let Some(operation) = self.operations.pop_front() else {
            self.refresh(cx);
            return;
        };
        self.activity = Some(operation.label);
        cx.notify();

        let identity = SettingsStore::active_profile(cx).map(|profile| profile.identity());
        let repository = self.repository.clone().with_identity(identity);
        let Operation {
            work,
            on_success,
            on_failure,
            ..
        } = operation;
        cx.spawn(async move |store, cx| {
            let outcome = cx.background_spawn(async move { work(&repository) }).await;
            store
                .update(cx, |store, cx| {
                    store.activity = None;
                    match outcome {
                        Ok(effect) => {
                            store.apply_effect(effect);
                            on_success(store, cx);
                        }
                        Err(error) => match on_failure {
                            Some(on_failure) => on_failure(store, &error, cx),
                            None => cx.emit(StoreEvent::Failed(error.to_string().into())),
                        },
                    }
                    store.run_next_operation(cx);
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    fn apply_effect(&mut self, effect: Effect) {
        match effect {
            Effect::Nothing => {}
            Effect::Recorded(action) => {
                self.undo_stack.push(action);
                self.redo_stack.clear();
            }
            Effect::Undone(action) => self.redo_stack.push(action),
            Effect::Redone(action) => self.undo_stack.push(action),
            Effect::HistoryChanged => {
                self.undo_stack.clear();
                self.redo_stack.clear();
            }
        }
    }

    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.has_more && !self.loading {
            self.commit_limit += COMMIT_PAGE;
            self.refresh(cx);
        }
    }

    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        if self.selection != selection {
            self.selection = selection;
            self.opened_diff = None;
            self.diff_revision += 1;
            self.load_commit_changes(cx);
            cx.notify();
        }
    }

    pub fn selected_commit(&self) -> Option<&Commit> {
        let Selection::Commit(id) = &self.selection else {
            return None;
        };
        self.find_commit(id)
    }

    pub fn selected_changes(&self) -> Option<&[FileChange]> {
        let Selection::Commit(id) = &self.selection else {
            return None;
        };
        self.commit_changes
            .as_ref()
            .filter(|loaded| &loaded.commit == id)
            .map(|loaded| loaded.changes.as_slice())
    }

    pub fn opened_diff(&self) -> Option<&OpenedDiff> {
        self.opened_diff.as_ref()
    }

    pub fn diff_revision(&self) -> usize {
        self.diff_revision
    }

    pub fn open_diff(&mut self, change: FileChange, source: DiffSource, cx: &mut Context<Self>) {
        self.opened_diff = Some(OpenedDiff {
            change,
            source,
            patch: None,
            hunks: Vec::new(),
        });
        self.reset_file_view();
        self.diff_revision += 1;
        self.load_patch(cx);
        cx.notify();
    }

    pub fn close_diff(&mut self, cx: &mut Context<Self>) {
        if self.opened_diff.take().is_some() {
            self.reset_file_view();
            self.diff_revision += 1;
            cx.notify();
        }
    }

    fn follow_opened_file(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened_diff else {
            return;
        };
        if matches!(opened.source, DiffSource::Commit(_)) {
            return;
        }
        let status = &self.snapshot.status;
        let find = |changes: &[FileChange], source: DiffSource| {
            changes
                .iter()
                .find(|change| change.path == opened.change.path)
                .map(|change| (change.clone(), source))
        };
        let conflicted = find(&status.conflicted, DiffSource::Conflict);
        let unstaged = find(&status.unstaged, DiffSource::Unstaged);
        let staged = find(&status.staged, DiffSource::Staged);
        let followed = match opened.source {
            DiffSource::Staged => conflicted.or(staged).or(unstaged),
            _ => conflicted.or(unstaged).or(staged),
        };
        match (followed, &mut self.opened_diff) {
            (Some((change, source)), Some(opened)) => {
                opened.change = change;
                opened.source = source;
                self.diff_revision += 1;
                self.load_patch(cx);
                self.reload_file_view(cx);
            }
            _ => self.close_diff(cx),
        }
    }

    fn find_commit(&self, id: &str) -> Option<&Commit> {
        self.snapshot
            .row_index(id)
            .and_then(|index| self.snapshot.rows.get(index))
            .and_then(HistoryRow::commit)
    }

    fn load_commit_changes(&mut self, cx: &mut Context<Self>) {
        let Some(commit) = self.selected_commit().cloned() else {
            return;
        };
        if self.selected_changes().is_some() {
            return;
        }
        let repository = self.repository.clone();
        cx.spawn(async move |store, cx| {
            let id = commit.id.clone();
            let loaded = cx
                .background_spawn(async move { repository.commit_changes(&commit) })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.selection != Selection::Commit(id.clone()) {
                        return;
                    }
                    match loaded {
                        Ok(changes) => {
                            store.commit_changes = Some(CommitChanges {
                                commit: id,
                                changes,
                            });
                        }
                        Err(error) => cx.emit(StoreEvent::Failed(error.to_string().into())),
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    fn load_patch(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened_diff else {
            return;
        };
        let revision = self.diff_revision;
        let repository = self.repository.clone();
        let change = opened.change.clone();
        let source = opened.source.clone();
        let commit = match &source {
            DiffSource::Commit(id) => self
                .find_commit(id)
                .or_else(|| self.history_revision(id).map(|revision| &revision.commit))
                .cloned(),
            _ => None,
        };
        cx.spawn(async move |store, cx| {
            let loaded: GitResult<(String, Vec<Hunk>)> = cx
                .background_spawn(async move {
                    match (&source, &commit) {
                        (DiffSource::Commit(_), Some(commit)) => repository
                            .commit_file_patch(commit, &change, DIFF_CONTEXT_LINES)
                            .map(|patch| (patch, Vec::new())),
                        (DiffSource::Conflict, _) => repository
                            .working_file(&change.path)
                            .map(|content| (content, Vec::new())),
                        _ => {
                            let staged = source == DiffSource::Staged;
                            let patch = repository.working_file_patch(
                                &change,
                                staged,
                                DIFF_CONTEXT_LINES,
                            )?;
                            let hunks = repository.working_hunks(&change, staged)?;
                            Ok((patch, hunks))
                        }
                    }
                })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.diff_revision != revision {
                        return;
                    }
                    match (loaded, &mut store.opened_diff) {
                        (Ok((patch, hunks)), Some(opened)) => {
                            opened.patch = Some(patch);
                            opened.hunks = hunks;
                            store.diff_revision += 1;
                        }
                        (Err(error), _) => {
                            store.opened_diff = None;
                            store.diff_revision += 1;
                            cx.emit(StoreEvent::Failed(error.to_string().into()));
                        }
                        _ => {}
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    pub fn reveal(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.snapshot.row_index(id).is_some() {
            self.select(Selection::Commit(id.to_string()), cx);
            cx.emit(StoreEvent::Revealed);
        }
    }

    pub fn select_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.snapshot.rows.get(index) {
            self.select(selection_for(row), cx);
        }
    }

    pub fn selected_index(&self) -> Option<usize> {
        match &self.selection {
            Selection::Nothing => None,
            Selection::WorkingTree => self.snapshot.has_working_tree_row().then_some(0),
            Selection::Commit(id) => self.snapshot.row_index(id),
        }
    }

    fn apply(&mut self, snapshot: Snapshot) {
        self.snapshot = snapshot;
        if std::mem::take(&mut self.select_head_after_refresh)
            && let Some(head) = self.snapshot.head_id.clone()
        {
            self.selection = Selection::Commit(head);
        }
        if self.selected_index().is_none() {
            let head_row = self
                .snapshot
                .head_id
                .as_deref()
                .and_then(|id| self.snapshot.row_index(id))
                .and_then(|index| self.snapshot.rows.get(index));
            self.selection = self
                .snapshot
                .rows
                .first()
                .filter(|row| matches!(row, HistoryRow::WorkingTree))
                .or(head_row)
                .or(self.snapshot.rows.first())
                .map_or(Selection::Nothing, selection_for);
            self.opened_diff = None;
            self.diff_revision += 1;
        }
    }
}

fn selection_for(row: &HistoryRow) -> Selection {
    match row.id() {
        Some(id) => Selection::Commit(id.to_string()),
        None => Selection::WorkingTree,
    }
}
