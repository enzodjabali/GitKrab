use gpui_kit::{AppContext, Context, EventEmitter, SharedString};

use crate::git::Repository;
use crate::history::{HistoryRow, Snapshot};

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
    Revealed,
}

pub struct RepositoryStore {
    repository: Repository,
    snapshot: Snapshot,
    selection: Selection,
    commit_limit: usize,
    loading: bool,
    generation: usize,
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
                        Ok(snapshot) => store.apply(snapshot),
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
            cx.notify();
        }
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
        }
    }
}

fn selection_for(row: &HistoryRow) -> Selection {
    match row.id() {
        Some(id) => Selection::Commit(id.to_string()),
        None => Selection::WorkingTree,
    }
}
