use gpui_kit::{AppContext, Context, EventEmitter, SharedString};

use crate::git::{Commit, FileChange, GitResult, Repository};
use crate::history::{HistoryRow, Snapshot};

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
    Revealed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSource {
    Commit(String),
    Unstaged,
    Staged,
}

pub struct OpenedDiff {
    pub change: FileChange,
    pub source: DiffSource,
    pub patch: Option<String>,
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
        cx.spawn(async move |store, cx| {
            let loaded = cx
                .background_spawn(async move { Snapshot::load(&repository, limit) })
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
                        }
                        Err(error) => cx.emit(StoreEvent::Failed(error.to_string().into())),
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    pub fn refresh_when_idle(&mut self, cx: &mut Context<Self>) {
        if !self.loading {
            self.refresh(cx);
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
        self.commit(id)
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
        });
        self.diff_revision += 1;
        self.load_patch(cx);
        cx.notify();
    }

    pub fn close_diff(&mut self, cx: &mut Context<Self>) {
        if self.opened_diff.take().is_some() {
            self.diff_revision += 1;
            cx.notify();
        }
    }

    fn commit(&self, id: &str) -> Option<&Commit> {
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
            DiffSource::Commit(id) => self.commit(id).cloned(),
            _ => None,
        };
        cx.spawn(async move |store, cx| {
            let loaded: GitResult<String> = cx
                .background_spawn(async move {
                    match (&source, &commit) {
                        (DiffSource::Commit(_), Some(commit)) => {
                            repository.commit_file_patch(commit, &change, DIFF_CONTEXT_LINES)
                        }
                        (DiffSource::Staged, _) => {
                            repository.working_file_patch(&change, true, DIFF_CONTEXT_LINES)
                        }
                        _ => repository.working_file_patch(&change, false, DIFF_CONTEXT_LINES),
                    }
                })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.diff_revision != revision {
                        return;
                    }
                    match (loaded, &mut store.opened_diff) {
                        (Ok(patch), Some(opened)) => {
                            opened.patch = Some(patch);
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
