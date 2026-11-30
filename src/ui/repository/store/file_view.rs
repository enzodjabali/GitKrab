use gpui_kit::{AppContext, Context, SharedString};

use crate::git::{Blame, ChangeKind, FileRevision, GitResult};

use super::{DiffSource, OpenedDiff, RepositoryStore, StoreEvent};

const FILE_HISTORY_LIMIT: usize = 1000;
const HEAD_REVISION: &str = "HEAD";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileView {
    #[default]
    Diff,
    History,
    Blame,
}

pub enum Loadable<T> {
    Loading,
    Ready(T),
    Failed(SharedString),
}

impl<T> Loadable<T> {
    fn from_result(result: GitResult<T>) -> Self {
        match result {
            Ok(value) => Loadable::Ready(value),
            Err(error) => Loadable::Failed(error.to_string().into()),
        }
    }
}

#[derive(Default)]
pub struct FileInspection {
    view: FileView,
    history: Option<Loadable<Vec<FileRevision>>>,
    blame: Option<Loadable<Blame>>,
    history_generation: usize,
    blame_generation: usize,
}

impl FileInspection {
    fn forget_history(&mut self) {
        self.history = None;
        self.history_generation += 1;
    }

    fn forget_blame(&mut self) {
        self.blame = None;
        self.blame_generation += 1;
    }
}

impl RepositoryStore {
    pub fn file_view(&self) -> FileView {
        self.inspection.view
    }

    pub fn file_history(&self) -> Option<&Loadable<Vec<FileRevision>>> {
        self.inspection.history.as_ref()
    }

    pub fn blame(&self) -> Option<&Loadable<Blame>> {
        self.inspection.blame.as_ref()
    }

    pub fn show_file_view(&mut self, view: FileView, cx: &mut Context<Self>) {
        self.inspection.view = view;
        self.load_file_view(cx);
        cx.notify();
    }

    pub fn open_file_revision(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(Loadable::Ready(revisions)) = &self.inspection.history else {
            return;
        };
        let Some(revision) = revisions.get(index) else {
            return;
        };
        self.opened_diff = Some(OpenedDiff {
            change: revision.change.clone(),
            source: DiffSource::Commit(revision.commit.id.clone()),
            patch: None,
            hunks: Vec::new(),
            not_text: false,
            deleting_side: None,
            working_file: None,
        });
        self.inspection.forget_blame();
        self.diff_revision += 1;
        self.load_patch(cx);
        cx.emit(StoreEvent::DiffOpened);
        cx.notify();
    }

    pub(super) fn reset_file_view(&mut self) {
        self.inspection.view = FileView::default();
        self.inspection.forget_history();
        self.inspection.forget_blame();
    }

    pub(super) fn reload_file_view(&mut self, cx: &mut Context<Self>) {
        self.inspection.forget_history();
        self.inspection.forget_blame();
        self.load_file_view(cx);
    }

    pub(super) fn reload_file_history(&mut self, cx: &mut Context<Self>) {
        self.inspection.forget_history();
        self.load_file_view(cx);
    }

    pub(super) fn reload_blame(&mut self, cx: &mut Context<Self>) {
        self.inspection.forget_blame();
        self.load_file_view(cx);
    }

    pub(super) fn history_revision(&self, id: &str) -> Option<&FileRevision> {
        match &self.inspection.history {
            Some(Loadable::Ready(revisions)) => {
                revisions.iter().find(|revision| revision.commit.id == id)
            }
            _ => None,
        }
    }

    fn load_file_view(&mut self, cx: &mut Context<Self>) {
        match self.inspection.view {
            FileView::Diff => {}
            FileView::History => self.load_file_history(cx),
            FileView::Blame => self.load_blame(cx),
        }
    }

    fn load_file_history(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened_diff else {
            return;
        };
        if self.inspection.history.is_some() {
            return;
        }
        let mut revisions = Vec::new();
        if self.snapshot.head_id.is_some() {
            revisions.push(HEAD_REVISION.to_string());
        }
        if let DiffSource::Commit(id) = &opened.source {
            revisions.push(id.clone());
        }
        if revisions.is_empty() {
            self.inspection.history = Some(Loadable::Ready(Vec::new()));
            return;
        }
        self.inspection.history = Some(Loadable::Loading);
        let path = opened.change.path.clone();
        let repository = self.repository.clone();
        let generation = self.inspection.history_generation;
        cx.spawn(async move |store, cx| {
            let loaded = cx
                .background_spawn(async move {
                    repository.file_history(&revisions, &path, FILE_HISTORY_LIMIT)
                })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.inspection.history_generation == generation {
                        store.inspection.history = Some(Loadable::from_result(loaded));
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
    }

    fn load_blame(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened_diff else {
            return;
        };
        if self.inspection.blame.is_some() {
            return;
        }
        let is_deleted = opened.change.kind == ChangeKind::Deleted;
        let revision = match &opened.source {
            DiffSource::Commit(id) if is_deleted => Some(format!("{id}^")),
            DiffSource::Commit(id) => Some(id.clone()),
            _ if is_deleted => Some(HEAD_REVISION.to_string()),
            _ => None,
        };
        self.inspection.blame = Some(Loadable::Loading);
        let path = opened.change.path.clone();
        let repository = self.repository.clone();
        let generation = self.inspection.blame_generation;
        cx.spawn(async move |store, cx| {
            let loaded = cx
                .background_spawn(async move { repository.blame(revision.as_deref(), &path) })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.inspection.blame_generation == generation {
                        store.inspection.blame = Some(Loadable::from_result(loaded));
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
    }
}
