use gpui_kit::Context;

use crate::git::{ConflictSide, FileChange, GitError, PatchTarget};
use crate::undo::UndoableAction;

use super::operations::{Effect, Operation};
use super::{RepositoryStore, Selection, StoreEvent};

impl RepositoryStore {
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

    pub fn ignore(&mut self, path: String, cx: &mut Context<Self>) {
        self.enqueue("Ignoring", cx, move |repository| repository.ignore(&path));
    }

    pub fn discard(&mut self, changes: Vec<FileChange>, cx: &mut Context<Self>) {
        self.enqueue_effect("Discarding", cx, move |repository| {
            let snapshot = repository.discard(&changes)?;
            Ok(if snapshot.is_empty() {
                Effect::Nothing
            } else {
                Effect::Recorded(UndoableAction::Discard { changes, snapshot })
            })
        });
    }

    pub fn discard_all(&mut self, cx: &mut Context<Self>) {
        self.enqueue_effect("Discarding", cx, |repository| {
            Ok(match repository.discard_all()? {
                Some(snapshot) => Effect::Recorded(UndoableAction::DiscardAll {
                    snapshot: Some(snapshot),
                }),
                None => Effect::Nothing,
            })
        });
    }

    pub fn commit(
        &mut self,
        message: String,
        amended: Option<String>,
        stage_everything: bool,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_operation(
            Operation {
                label: "Committing",
                uses_remote: false,
                work: Box::new(move |repository| {
                    let branch = repository.current_branch();
                    let before = repository.head_id();
                    let concludes_operation = repository.pending_operation().is_some();
                    if stage_everything && !repository.has_staged_changes()? {
                        repository.stage_all()?;
                    }
                    repository.commit(&message, amended.as_deref())?;
                    if concludes_operation {
                        return Ok(Effect::HistoryChanged);
                    }
                    let after = repository.head_id().unwrap_or_default();
                    Ok(Effect::Recorded(UndoableAction::Commit {
                        branch,
                        before,
                        after,
                    }))
                }),
                on_success: Box::new(|_, cx| cx.emit(StoreEvent::Committed)),
                on_failure: None,
            },
            cx,
        );
    }

    pub fn edit_message(&mut self, commit: String, cx: &mut Context<Self>) {
        self.select(Selection::Commit(commit.clone()), cx);
        cx.emit(StoreEvent::MessageEditRequested(commit));
    }

    pub fn update_message(&mut self, commit: String, message: String, cx: &mut Context<Self>) {
        let planned_head = self.snapshot.head_id.clone();
        self.enqueue_operation(
            Operation {
                label: "Updating the message",
                uses_remote: false,
                work: Box::new(move |repository| {
                    let branch = repository.current_branch();
                    let from = repository
                        .head_id()
                        .filter(|head| Some(head) == planned_head.as_ref());
                    let Some(from) = from else {
                        return Err(GitError::Io(
                            "The branch moved since the message was edited, it was not changed"
                                .to_string(),
                        ));
                    };
                    repository.ensure_no_operation_before_rewording()?;
                    match &branch {
                        _ if from == commit => repository.amend_message(&message)?,
                        Some(name) => {
                            repository.reword_commit(name, &commit, &message)?;
                        }
                        None => {
                            return Err(GitError::Io(
                                "Check out a branch to change the message of an older commit"
                                    .to_string(),
                            ));
                        }
                    }
                    Ok(match repository.head_id() {
                        Some(to) if to != from => {
                            Effect::Recorded(UndoableAction::Reword { branch, from, to })
                        }
                        _ => Effect::Nothing,
                    })
                }),
                on_success: Box::new(|store, _| store.select_head_after_refresh = true),
                on_failure: None,
            },
            cx,
        );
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

    fn hunk_patch(&self, index: usize) -> Option<Vec<u8>> {
        self.opened_diff
            .as_ref()
            .and_then(|opened| opened.hunks.get(index))
            .map(|hunk| hunk.patch.clone())
    }
}
