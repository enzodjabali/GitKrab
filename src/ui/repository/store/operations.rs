use gpui_kit::{AppContext, Context};

use crate::git::{GitError, GitResult, Repository};
use crate::settings::SettingsStore;
use crate::undo::UndoableAction;

use super::{RejectedPush, RepositoryStore, StoreEvent};

pub(super) enum Effect {
    Nothing,
    Recorded(UndoableAction),
    Undone(UndoableAction),
    Redone(UndoableAction),
    HistoryChanged,
    Noticed {
        recorded: Option<UndoableAction>,
        event: StoreEvent,
    },
    PushRejected(RejectedPush),
}

pub(super) type Work = Box<dyn FnOnce(&Repository) -> GitResult<Effect> + Send>;
pub(super) type Completion = Box<dyn FnOnce(&mut RepositoryStore, &mut Context<RepositoryStore>)>;
pub(super) type FailureHandler =
    Box<dyn FnOnce(&mut RepositoryStore, &GitError, &mut Context<RepositoryStore>)>;

pub(super) struct Operation {
    pub(super) label: &'static str,
    pub(super) uses_remote: bool,
    pub(super) work: Work,
    pub(super) on_success: Completion,
    pub(super) on_failure: Option<FailureHandler>,
}

impl RepositoryStore {
    pub fn activity(&self) -> Option<&'static str> {
        self.activity
            .or_else(|| self.operations.front().map(|operation| operation.label))
    }

    pub fn can_undo(&self) -> bool {
        self.is_idle() && !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.is_idle() && !self.redo_stack.is_empty()
    }

    pub(super) fn is_idle(&self) -> bool {
        self.activity.is_none() && self.operations.is_empty()
    }

    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo_stack.last().map(UndoableAction::label)
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo_stack.last().map(UndoableAction::label)
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if !self.can_undo() {
            return;
        }
        if let Some(action) = self.undo_stack.pop() {
            let kept = action.clone();
            self.enqueue_operation(
                Operation {
                    label: "Undoing",
                    uses_remote: false,
                    work: Box::new(move |repository| action.undo(repository).map(Effect::Undone)),
                    on_success: Box::new(|_, _| {}),
                    on_failure: Some(Box::new(move |store, error, cx| {
                        store.undo_stack.push(kept);
                        cx.emit(StoreEvent::Failed(error.to_string().into()));
                    })),
                },
                cx,
            );
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if !self.can_redo() {
            return;
        }
        if let Some(action) = self.redo_stack.pop() {
            let kept = action.clone();
            self.enqueue_operation(
                Operation {
                    label: "Redoing",
                    uses_remote: false,
                    work: Box::new(move |repository| action.redo(repository).map(Effect::Redone)),
                    on_success: Box::new(|_, _| {}),
                    on_failure: Some(Box::new(move |store, error, cx| {
                        store.redo_stack.push(kept);
                        cx.emit(StoreEvent::Failed(error.to_string().into()));
                    })),
                },
                cx,
            );
        }
    }

    pub(super) fn enqueue(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<()> + Send + 'static,
    ) {
        self.enqueue_effect(label, cx, move |repository| {
            work(repository).map(|_| Effect::Nothing)
        });
    }

    pub(super) fn enqueue_history_change(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<()> + Send + 'static,
    ) {
        self.enqueue_effect(label, cx, move |repository| {
            work(repository).map(|_| Effect::HistoryChanged)
        });
    }

    pub(super) fn enqueue_recorded(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<UndoableAction> + Send + 'static,
    ) {
        self.enqueue_effect(label, cx, move |repository| {
            work(repository).map(Effect::Recorded)
        });
    }

    pub(super) fn enqueue_remote_announced(
        &mut self,
        label: &'static str,
        announcement: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<Effect> + Send + 'static,
    ) {
        self.enqueue_operation(
            Operation {
                label,
                uses_remote: true,
                work: Box::new(work),
                on_success: Box::new(move |_, cx| {
                    cx.emit(StoreEvent::Succeeded(announcement.into()))
                }),
                on_failure: None,
            },
            cx,
        );
    }

    pub(super) fn enqueue_effect(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<Effect> + Send + 'static,
    ) {
        self.enqueue_silently(label, false, cx, work);
    }

    pub(super) fn enqueue_remote(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<Effect> + Send + 'static,
    ) {
        self.enqueue_silently(label, true, cx, work);
    }

    fn enqueue_silently(
        &mut self,
        label: &'static str,
        uses_remote: bool,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Repository) -> GitResult<Effect> + Send + 'static,
    ) {
        self.enqueue_operation(
            Operation {
                label,
                uses_remote,
                work: Box::new(work),
                on_success: Box::new(|_, _| {}),
                on_failure: None,
            },
            cx,
        );
    }

    pub(super) fn enqueue_operation(&mut self, operation: Operation, cx: &mut Context<Self>) {
        self.operations.push_back(operation);
        self.run_next_operation(cx);
    }

    pub(super) fn run_next_operation(&mut self, cx: &mut Context<Self>) {
        if self.activity.is_some() {
            return;
        }
        let waits_for_fetch = self
            .operations
            .front()
            .is_some_and(|operation| operation.uses_remote && self.fetching_in_background);
        if waits_for_fetch {
            cx.notify();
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
                            store.apply_effect(effect, cx);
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

    fn apply_effect(&mut self, effect: Effect, cx: &mut Context<Self>) {
        match effect {
            Effect::Nothing => {}
            Effect::Recorded(action) => self.record(action),
            Effect::Noticed { recorded, event } => {
                if let Some(action) = recorded {
                    self.record(action);
                }
                cx.emit(event);
            }
            Effect::Undone(action) => self.redo_stack.push(action),
            Effect::Redone(action) => self.undo_stack.push(action),
            Effect::HistoryChanged => {
                self.undo_stack.clear();
                self.redo_stack.clear();
            }
            Effect::PushRejected(rejected) => self.rejected_push = Some(rejected),
        }
    }

    fn record(&mut self, action: UndoableAction) {
        self.undo_stack.push(action);
        self.redo_stack.clear();
    }
}
