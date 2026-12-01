mod branches;
mod changes;
mod diff;
mod file_view;
mod operations;
mod remotes;
mod search;

use std::collections::VecDeque;
use std::sync::Arc;

use gpui_kit::{AppContext, Context, EventEmitter, SharedString};

use crate::git::{Commit, FileChange, Repository, Stash, Tag};
use crate::history::{HistoryRow, RefFilter, Snapshot};
use crate::undo::UndoableAction;

pub use diff::{DiffSource, OpenedDiff};
pub use file_view::{FileView, Loadable};
pub use search::CommitSearch;

use file_view::FileInspection;
use operations::Operation;

const INITIAL_COMMIT_LIMIT: usize = 2000;
const COMMIT_PAGE: usize = 2000;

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
    DiffOpened,
    MessageEditRequested(String),
    UpstreamNeeded(String),
    PushRejected {
        target: PushTarget,
        set_upstream: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTarget {
    pub branch: String,
    pub remote: String,
    pub remote_branch: String,
}

struct CommitChanges {
    commit: String,
    changes: Vec<FileChange>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotRevisions {
    pub references: usize,
    pub status: usize,
}

impl SnapshotRevisions {
    fn after(self, previous: &Snapshot, next: &Snapshot) -> Self {
        let references_changed = previous.references != next.references
            || previous.remotes != next.remotes
            || previous.stashes != next.stashes
            || previous.submodules != next.submodules;
        Self {
            references: self.references + usize::from(references_changed),
            status: self.status + usize::from(previous.status != next.status),
        }
    }
}

pub struct RepositoryStore {
    repository: Repository,
    snapshot: Arc<Snapshot>,
    snapshot_revisions: SnapshotRevisions,
    selection: Selection,
    commit_limit: usize,
    loading: bool,
    generation: usize,
    commit_changes: Option<CommitChanges>,
    commit_changes_revision: usize,
    opened_diff: Option<OpenedDiff>,
    diff_revision: usize,
    operations: VecDeque<Operation>,
    activity: Option<&'static str>,
    select_head_after_refresh: bool,
    reveal_after_refresh: Option<String>,
    search: CommitSearch,
    fetching_in_background: bool,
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
            snapshot: Arc::default(),
            snapshot_revisions: SnapshotRevisions::default(),
            selection: Selection::Nothing,
            commit_limit: INITIAL_COMMIT_LIMIT,
            loading: false,
            generation: 0,
            commit_changes: None,
            commit_changes_revision: 0,
            opened_diff: None,
            diff_revision: 0,
            operations: VecDeque::new(),
            activity: None,
            select_head_after_refresh: false,
            reveal_after_refresh: None,
            search: CommitSearch::default(),
            fetching_in_background: false,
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

    pub fn snapshot_revisions(&self) -> SnapshotRevisions {
        self.snapshot_revisions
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
        let previous = self.snapshot.clone();
        cx.spawn(async move |store, cx| {
            let loaded = cx
                .background_spawn(async move { previous.reload(&repository, limit, filter) })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.generation != generation {
                        return;
                    }
                    store.loading = false;
                    let changed = match loaded {
                        Ok(snapshot) if snapshot == *store.snapshot => {
                            let diff_revision = store.diff_revision;
                            store.follow_opened_file(false, cx);
                            let shows_loading = store.snapshot.rows.is_empty();
                            shows_loading || store.diff_revision != diff_revision
                        }
                        Ok(snapshot) => {
                            let head_moved = snapshot.head_id != store.snapshot.head_id;
                            store.apply(snapshot);
                            store.load_commit_changes(cx);
                            store.follow_opened_file(head_moved, cx);
                            true
                        }
                        Err(error) => {
                            cx.emit(StoreEvent::Failed(error.to_string().into()));
                            true
                        }
                    };
                    if let Some(id) = store.reveal_after_refresh.take() {
                        store.reveal(&id, cx);
                    }
                    if changed {
                        cx.notify();
                    }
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

    pub fn hide_all_tags(&mut self, cx: &mut Context<Self>) {
        let tags = self.tag_references();
        self.ref_filter.hide_all(&tags);
        self.refresh(cx);
    }

    pub fn show_all_tags(&mut self, cx: &mut Context<Self>) {
        let tags = self.tag_references();
        self.ref_filter.show_all(&tags);
        self.refresh(cx);
    }

    fn tag_references(&self) -> Vec<String> {
        let tags = &self.snapshot.references.tags;
        tags.iter().map(Tag::reference).collect()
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

    pub fn commit_changes_revision(&self) -> usize {
        self.commit_changes_revision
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

    pub(super) fn find_commit(&self, id: &str) -> Option<&Commit> {
        self.snapshot
            .row_index(id)
            .and_then(|index| self.snapshot.rows.get(index))
            .and_then(HistoryRow::commit)
    }

    pub(super) fn find_stash(&self, id: &str) -> Option<&Stash> {
        self.snapshot.stashes.iter().find(|stash| stash.id == id)
    }

    fn load_commit_changes(&mut self, cx: &mut Context<Self>) {
        let Some(commit) = self.selected_commit().cloned() else {
            return;
        };
        if self.selected_changes().is_some() {
            return;
        }
        let stash = self.find_stash(&commit.id).cloned();
        let repository = self.repository.clone();
        cx.spawn(async move |store, cx| {
            let id = commit.id.clone();
            let loaded = cx
                .background_spawn(async move {
                    match &stash {
                        Some(stash) => repository.stash_changes(stash),
                        None => repository.commit_changes(&commit),
                    }
                })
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
                            store.commit_changes_revision += 1;
                        }
                        Err(error) => cx.emit(StoreEvent::Failed(error.to_string().into())),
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
        self.snapshot_revisions = self.snapshot_revisions.after(&self.snapshot, &snapshot);
        self.snapshot = Arc::new(snapshot);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{ChangeKind, References, Remote, Submodule, SubmoduleState, WorkingStatus};

    fn tag(name: &str) -> Tag {
        Tag {
            name: name.to_string(),
            target: format!("{name}-id"),
            annotated: false,
        }
    }

    fn tagged(names: &[&str]) -> Snapshot {
        Snapshot {
            references: References {
                tags: names.iter().map(|name| tag(name)).collect(),
                ..References::default()
            },
            ..Snapshot::default()
        }
    }

    #[test]
    fn keeps_the_revisions_when_a_reload_changes_nothing_they_cover() {
        let previous = tagged(&["1.0"]);
        let start = SnapshotRevisions {
            references: 3,
            status: 5,
        };
        let moved = Snapshot {
            head_id: Some("head-id".to_string()),
            rows: vec![HistoryRow::WorkingTree],
            has_more: true,
            ..previous.clone()
        };

        assert_eq!(start.after(&previous, &previous.clone()), start);
        assert_eq!(start.after(&previous, &moved), start);
    }

    #[test]
    fn counts_a_new_references_revision_when_the_sidebar_content_changes() {
        let previous = tagged(&["1.0"]);
        let start = SnapshotRevisions::default();
        let next = SnapshotRevisions {
            references: 1,
            status: 0,
        };
        let with_tag = tagged(&["1.0", "1.1"]);
        let with_remote = Snapshot {
            remotes: vec![Remote {
                name: "origin".to_string(),
                url: String::new(),
            }],
            ..previous.clone()
        };
        let with_stash = Snapshot {
            stashes: vec![Stash {
                index: 0,
                id: "stash-id".to_string(),
                parents: Vec::new(),
                message: "On main: draft".to_string(),
                time: 0,
            }],
            ..previous.clone()
        };
        let with_submodule = Snapshot {
            submodules: vec![Submodule {
                path: "libs/dep".to_string(),
                commit: "submodule-id".to_string(),
                state: SubmoduleState::UpToDate,
            }],
            ..previous.clone()
        };

        for changed in [with_tag, with_remote, with_stash, with_submodule] {
            assert_eq!(start.after(&previous, &changed), next);
        }
    }

    #[test]
    fn counts_a_new_status_revision_when_the_working_tree_changes() {
        let previous = tagged(&["1.0"]);
        let edited = Snapshot {
            status: WorkingStatus {
                unstaged: vec![FileChange {
                    path: "a.txt".to_string(),
                    old_path: None,
                    kind: ChangeKind::Modified,
                }],
                ..WorkingStatus::default()
            },
            ..previous.clone()
        };

        assert_eq!(
            SnapshotRevisions::default().after(&previous, &edited),
            SnapshotRevisions {
                references: 0,
                status: 1,
            }
        );
    }
}
