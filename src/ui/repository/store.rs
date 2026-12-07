mod branches;
mod changes;
mod commit_files;
mod diff;
mod file_view;
mod operations;
mod preview;
mod rejected_push;
mod remotes;
mod search;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::{AppContext, Context, EventEmitter, SharedString, Task};

use crate::git::{Commit, Repository, Stash, Tag};
use crate::history::{Cancellation, HistoryRow, RefFilter, Snapshot};
use crate::memory;
use crate::undo::UndoableAction;

pub use diff::{DiffSource, OpenedDiff};
pub use file_view::{FileView, Loadable};
pub use preview::{
    ClipboardForm, FilePreview, PreviewContent, PreviewImage, PreviewSide, VersionSide,
    copy_support, forget_opened_files,
};
pub use rejected_push::RejectedPush;
pub use search::CommitSearch;

use commit_files::CommitFiles;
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
    Informed(SharedString),
    Revealed,
    Committed,
    CommitRequested,
    SummaryChanged,
    DiffOpened,
    MessageEditRequested(String),
    UpstreamNeeded(String),
    Diverged(DivergedBranch),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DivergedBranch {
    pub local: String,
    pub remote: String,
    pub remote_tip: String,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTarget {
    pub branch: String,
    pub remote: String,
    pub remote_branch: String,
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

struct Reload {
    cancellation: Cancellation,
    _task: Task<()>,
}

impl Drop for Reload {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

pub struct RepositoryStore {
    repository: Repository,
    snapshot: Arc<Snapshot>,
    snapshot_revisions: SnapshotRevisions,
    selection: Selection,
    commit_limit: usize,
    loading: bool,
    reloading: Option<Reload>,
    commit_files: CommitFiles,
    commit_changes_revision: usize,
    opened_diff: Option<OpenedDiff>,
    diff_revision: usize,
    operations: VecDeque<Operation>,
    activity: Option<&'static str>,
    select_head_after_refresh: bool,
    reveal_after_refresh: Option<String>,
    search: CommitSearch,
    fetching_in_background: bool,
    last_background_fetch: Option<Instant>,
    background_fetch_failed: bool,
    inspection: FileInspection,
    ref_filter: RefFilter,
    undo_stack: Vec<UndoableAction>,
    redo_stack: Vec<UndoableAction>,
    commit_summary: String,
    rejected_push: Option<RejectedPush>,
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
            reloading: None,
            commit_files: CommitFiles::default(),
            commit_changes_revision: 0,
            opened_diff: None,
            diff_revision: 0,
            operations: VecDeque::new(),
            activity: None,
            select_head_after_refresh: false,
            reveal_after_refresh: None,
            search: CommitSearch::default(),
            fetching_in_background: false,
            last_background_fetch: None,
            background_fetch_failed: false,
            inspection: FileInspection::default(),
            ref_filter: RefFilter::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            commit_summary: String::new(),
            rejected_push: None,
        };
        store.refresh(cx);
        store
    }

    pub fn commit_summary(&self) -> &str {
        &self.commit_summary
    }

    pub fn set_commit_summary(&mut self, summary: String, cx: &mut Context<Self>) {
        if self.commit_summary != summary {
            self.commit_summary = summary;
            cx.emit(StoreEvent::SummaryChanged);
        }
    }

    pub fn request_commit(&mut self, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::CommitRequested);
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn shared_snapshot(&self) -> &Arc<Snapshot> {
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
        self.loading = true;
        let repository = self.repository.clone();
        let limit = self.commit_limit;
        let filter = self.ref_filter.clone();
        let previous = self.snapshot.clone();
        let cancellation = Cancellation::default();
        let reload_cancellation = cancellation.clone();
        let task = cx.spawn(async move |store, cx| {
            let loaded = cx
                .background_spawn(async move {
                    previous.reload_unless_cancelled(&repository, limit, filter, &cancellation)
                })
                .await;
            let Some(loaded) = loaded.transpose() else {
                return;
            };
            store
                .update(cx, |store, cx| {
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
                            memory::return_freed_memory(cx);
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
        });
        self.reloading = Some(Reload {
            cancellation: reload_cancellation,
            _task: task,
        });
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

    pub fn hide_references(&mut self, references: Vec<String>, cx: &mut Context<Self>) {
        self.ref_filter.hide_all(&references);
        self.refresh(cx);
    }

    pub fn show_references(&mut self, references: Vec<String>, cx: &mut Context<Self>) {
        self.ref_filter.show_all(&references);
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
            self.select_commit_changes(cx);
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

    pub(super) fn find_commit(&self, id: &str) -> Option<&Commit> {
        self.snapshot
            .row_index(id)
            .and_then(|index| self.snapshot.rows.get(index))
            .and_then(HistoryRow::commit)
    }

    pub(super) fn find_stash(&self, id: &str) -> Option<&Stash> {
        self.snapshot.stashes.iter().find(|stash| stash.id == id)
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
        if self
            .rejected_push
            .as_ref()
            .is_some_and(|rejected| rejected.is_settled_by(&self.snapshot))
        {
            self.rejected_push = None;
        }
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
    use std::cell::Cell;
    use std::path::Path;
    use std::rc::Rc;
    use std::time::{Duration, SystemTime};

    use gpui_kit::{Entity, TestAppContext};

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::git::{
        ChangeKind, FileChange, References, Remote, Submodule, SubmoduleState, WorkingFileStamp,
        WorkingStatus,
    };
    use crate::settings::{ProfileDraft, Settings, SettingsStore};
    use crate::{theme, ui};

    const SETTLED_AFTER: Duration = Duration::from_millis(2200);

    pub(super) fn open_store(
        test: &TestRepository,
        cx: &mut TestAppContext,
    ) -> Entity<RepositoryStore> {
        let mut settings = Settings::default();
        settings.add_profile(&ProfileDraft {
            name: "Work".to_string(),
            git_name: "Ada Lovelace".to_string(),
            git_email: "ada@example.com".to_string(),
        });
        let store = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx))
        });
        cx.run_until_parked();
        store
    }

    fn open_unstaged(store: &Entity<RepositoryStore>, path: &str, cx: &mut TestAppContext) {
        store.update(cx, |store, cx| {
            let change = store
                .snapshot()
                .status
                .unstaged
                .iter()
                .find(|change| change.path == path)
                .cloned()
                .unwrap();
            store.open_diff(change, DiffSource::Unstaged, cx);
        });
        cx.run_until_parked();
    }

    fn set_modified(path: &Path, moment: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(moment))
            .unwrap();
    }

    fn settle(test: &TestRepository, path: &str) {
        let past = SystemTime::now() - Duration::from_secs(60);
        set_modified(&test.repository.root().join(path), past);
        set_modified(&test.repository.git_directory().join("index"), past);
        std::thread::sleep(SETTLED_AFTER);
    }

    fn refresh(store: &Entity<RepositoryStore>, cx: &mut TestAppContext) {
        store.update(cx, |store, cx| store.refresh(cx));
        cx.run_until_parked();
    }

    fn shown_hunks(store: &Entity<RepositoryStore>, cx: &mut TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            let opened = store.read(cx).opened_diff().unwrap();
            opened
                .hunks
                .iter()
                .map(|hunk| String::from_utf8_lossy(&hunk.patch).into_owned())
                .collect()
        })
    }

    #[gpui_kit::test]
    fn an_idle_refresh_leaves_the_history_and_the_opened_diff_alone(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\ntwo\nthree\n", "First");
        test.write("a.txt", "one\n2\nthree\n");
        settle(&test, "a.txt");
        let store = open_store(&test, cx);
        open_unstaged(&store, "a.txt", cx);
        let rows = cx.read(|cx| store.read(cx).snapshot().rows.clone());
        let notifications = Rc::new(Cell::new(0));
        let counted = notifications.clone();
        let _subscription =
            cx.update(|cx| cx.observe(&store, move |_, _| counted.set(counted.get() + 1)));

        refresh(&store, cx);

        let diff_reloads = usize::from(!WorkingFileStamp::TELLS_EVERY_REWRITE);
        assert_eq!(notifications.get(), diff_reloads);
        assert!(cx.read(|cx| Arc::ptr_eq(&store.read(cx).snapshot().rows, &rows)));
        assert_eq!(shown_hunks(&store, cx).len(), 1);
    }

    #[gpui_kit::test]
    fn a_new_refresh_cancels_the_one_still_running(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "First");
        let store = open_store(&test, cx);
        let second = test.commit_file("a.txt", "two\n", "Second");
        let applied = Rc::new(Cell::new(0));
        let counted = applied.clone();
        let _subscription = cx.update(|cx| {
            cx.observe(&store, move |store, cx| {
                if store.read(cx).snapshot().head_id.is_some() {
                    counted.set(counted.get() + 1);
                }
            })
        });

        let first = store.update(cx, |store, cx| {
            store.refresh(cx);
            let first = store.reloading.as_ref().unwrap().cancellation.clone();
            store.refresh(cx);
            first
        });
        assert!(first.is_cancelled());
        cx.run_until_parked();

        assert_eq!(applied.get(), 1);
        cx.read(|cx| {
            let store = store.read(cx);
            assert_eq!(store.snapshot().head_id.as_deref(), Some(second.as_str()));
            assert!(!store.is_loading());
            assert!(
                !store
                    .reloading
                    .as_ref()
                    .unwrap()
                    .cancellation
                    .is_cancelled()
            );
        });
    }

    #[gpui_kit::test]
    fn the_opened_diff_follows_edits_made_elsewhere_and_staged_hunks(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let lines: String = (1..=30).map(|line| format!("line {line}\n")).collect();
        let edited = |changes: &[(&str, &str)]| {
            changes
                .iter()
                .fold(lines.clone(), |text, (from, to)| text.replace(from, to))
        };
        test.commit_file("a.txt", &lines, "First");
        test.write("a.txt", &edited(&[("line 2\n", "line two\n")]));
        settle(&test, "a.txt");
        let store = open_store(&test, cx);
        open_unstaged(&store, "a.txt", cx);
        assert_eq!(shown_hunks(&store, cx).len(), 1);

        test.write(
            "a.txt",
            &edited(&[
                ("line 2\n", "line two\n"),
                ("line 29\n", "line twenty-nine\n"),
            ]),
        );
        refresh(&store, cx);
        let hunks = shown_hunks(&store, cx);
        assert_eq!(hunks.len(), 2);
        assert!(hunks[1].contains("+line twenty-nine"));

        store.update(cx, |store, cx| store.stage_hunk(0, cx));
        cx.run_until_parked();
        let hunks = shown_hunks(&store, cx);
        assert_eq!(hunks.len(), 1);
        assert!(hunks[0].contains("+line twenty-nine"));
    }

    #[gpui_kit::test]
    fn the_opened_diff_follows_a_rewrite_that_keeps_the_size_and_the_time(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\ntwo\nthree\n", "First");
        test.write("a.txt", "one\n2\nthree\n");
        settle(&test, "a.txt");
        let store = open_store(&test, cx);
        open_unstaged(&store, "a.txt", cx);
        let path = test.repository.root().join("a.txt");
        let written = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .unwrap();

        test.write("a.txt", "one\n3\nthree\n");
        set_modified(&path, written);
        refresh(&store, cx);

        let hunks = shown_hunks(&store, cx);
        assert_eq!(hunks.len(), 1);
        assert!(hunks[0].contains("+3"));
    }

    #[gpui_kit::test]
    fn the_opened_diff_follows_an_attributes_edit_that_leaves_the_status_alone(
        cx: &mut TestAppContext,
    ) {
        let test = TestRepository::new();
        test.commit_file(".gitattributes", "*.md -diff\n", "Attributes");
        test.commit_file("a.txt", "one\ntwo\nthree\n", "First");
        test.write(".gitattributes", "*.rs -diff\n");
        test.write("a.txt", "one\n2\nthree\n");
        settle(&test, "a.txt");
        let store = open_store(&test, cx);
        open_unstaged(&store, "a.txt", cx);
        assert_eq!(shown_hunks(&store, cx).len(), 1);
        let status = cx.read(|cx| store.read(cx).snapshot().status.clone());

        test.write(".gitattributes", "*.txt -diff\n");
        std::thread::sleep(SETTLED_AFTER);
        refresh(&store, cx);

        assert_eq!(
            cx.read(|cx| store.read(cx).snapshot().status.clone()),
            status
        );
        assert!(shown_hunks(&store, cx).is_empty());
    }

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
            rows: Arc::new(vec![HistoryRow::WorkingTree]),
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
