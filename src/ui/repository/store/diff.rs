use gpui_kit::{AppContext, Context};

use crate::git::{ConflictSide, FileChange, GitResult, Hunk, WorkingFileStamp};

use super::{RepositoryStore, StoreEvent};

const DIFF_CONTEXT_LINES: usize = 50_000;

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
    pub not_text: bool,
    pub deleting_side: Option<ConflictSide>,
    pub(super) working_file: Option<WorkingFileStamp>,
}

#[derive(Default)]
struct LoadedPatch {
    patch: String,
    hunks: Vec<Hunk>,
    not_text: bool,
    deleting_side: Option<ConflictSide>,
    working_file: Option<WorkingFileStamp>,
}

impl RepositoryStore {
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
            not_text: false,
            deleting_side: None,
            working_file: None,
        });
        self.reset_file_view();
        self.diff_revision += 1;
        self.load_patch(cx);
        cx.emit(StoreEvent::DiffOpened);
        cx.notify();
    }

    pub fn close_diff(&mut self, cx: &mut Context<Self>) {
        if self.opened_diff.take().is_some() {
            self.reset_file_view();
            self.diff_revision += 1;
            cx.notify();
        }
    }

    pub(super) fn follow_opened_file(&mut self, head_moved: bool, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened_diff else {
            return;
        };
        if matches!(opened.source, DiffSource::Commit(_)) {
            if head_moved {
                self.reload_file_history(cx);
            }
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
            (Some((change, source)), Some(opened))
                if opened.change == change && opened.source == source =>
            {
                self.load_patch(cx);
                if head_moved {
                    self.reload_file_view(cx);
                }
            }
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

    pub(super) fn load_patch(&mut self, cx: &mut Context<Self>) {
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
        let stash = match &source {
            DiffSource::Commit(id) => self.find_stash(id).cloned(),
            _ => None,
        };
        cx.spawn(async move |store, cx| {
            let loaded: GitResult<LoadedPatch> = cx
                .background_spawn(async move {
                    match (&source, &commit) {
                        (DiffSource::Commit(_), Some(commit)) => match &stash {
                            Some(stash) => {
                                repository.stash_file_patch(stash, &change, DIFF_CONTEXT_LINES)
                            }
                            None => {
                                repository.commit_file_patch(commit, &change, DIFF_CONTEXT_LINES)
                            }
                        }
                        .map(|patch| LoadedPatch {
                            patch,
                            ..LoadedPatch::default()
                        }),
                        (DiffSource::Conflict, _) => {
                            let deleting_side = repository.deleting_side(&change.path)?;
                            let content = repository.working_file(&change.path)?;
                            Ok(LoadedPatch {
                                not_text: content.is_none(),
                                patch: content.unwrap_or_default(),
                                deleting_side,
                                ..LoadedPatch::default()
                            })
                        }
                        _ => {
                            let staged = source == DiffSource::Staged;
                            let working_file = repository.working_file_stamp(&change.path);
                            let patch = repository.working_file_patch(
                                &change,
                                staged,
                                DIFF_CONTEXT_LINES,
                            )?;
                            let hunks = repository.working_hunks(&change, staged)?;
                            Ok(LoadedPatch {
                                patch,
                                hunks,
                                working_file,
                                ..LoadedPatch::default()
                            })
                        }
                    }
                })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.diff_revision != revision {
                        return;
                    }
                    let mut blame_outdated = false;
                    match (loaded, &mut store.opened_diff) {
                        (Ok(loaded), Some(opened)) => {
                            let changed = opened.patch.as_ref() != Some(&loaded.patch)
                                || opened.hunks != loaded.hunks
                                || opened.not_text != loaded.not_text
                                || opened.deleting_side != loaded.deleting_side;
                            blame_outdated = opened.patch.is_some()
                                && (changed || opened.working_file != loaded.working_file);
                            opened.working_file = loaded.working_file;
                            if changed {
                                opened.patch = Some(loaded.patch);
                                opened.hunks = loaded.hunks;
                                opened.not_text = loaded.not_text;
                                opened.deleting_side = loaded.deleting_side;
                                store.diff_revision += 1;
                            }
                        }
                        (Err(error), _) => {
                            store.opened_diff = None;
                            store.diff_revision += 1;
                            cx.emit(StoreEvent::Failed(error.to_string().into()));
                        }
                        _ => {}
                    }
                    if blame_outdated {
                        store.reload_blame(cx);
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }
}
