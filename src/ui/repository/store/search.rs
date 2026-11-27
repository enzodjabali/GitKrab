use std::collections::HashSet;

use gpui_kit::{AppContext, Context};

use crate::git::SearchMatch;

use super::{COMMIT_PAGE, RepositoryStore, StoreEvent};

#[derive(Default)]
pub struct CommitSearch {
    query: String,
    matches: Vec<SearchMatch>,
    matched_ids: HashSet<String>,
    current: Option<usize>,
    is_running: bool,
    generation: usize,
}

impl CommitSearch {
    pub fn is_active(&self) -> bool {
        !self.query.is_empty()
    }

    pub fn is_running(&self) -> bool {
        self.is_running
    }

    pub fn count(&self) -> usize {
        self.matches.len()
    }

    pub fn current(&self) -> Option<usize> {
        self.current
    }

    pub fn contains(&self, id: &str) -> bool {
        self.matched_ids.contains(id)
    }
}

impl RepositoryStore {
    pub fn search(&self) -> &CommitSearch {
        &self.search
    }

    pub fn search_commits(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_string();
        if query == self.search.query {
            return;
        }
        let generation = self.search.generation + 1;
        self.search = CommitSearch {
            query: query.clone(),
            is_running: !query.is_empty(),
            generation,
            ..CommitSearch::default()
        };
        cx.notify();
        if query.is_empty() {
            return;
        }
        let repository = self.repository.clone();
        let revisions = self.snapshot.revisions();
        cx.spawn(async move |store, cx| {
            let found = cx
                .background_spawn(async move { repository.search_commits(&revisions, &query) })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.search.generation != generation {
                        return;
                    }
                    store.search.is_running = false;
                    match found {
                        Ok(matches) => {
                            store.show_matches(matches);
                            store.select_match(0, cx);
                        }
                        Err(error) => cx.emit(StoreEvent::Failed(error.to_string().into())),
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search = CommitSearch {
            generation: self.search.generation + 1,
            ..CommitSearch::default()
        };
        cx.notify();
    }

    pub fn select_next_match(&mut self, cx: &mut Context<Self>) {
        let count = self.search.matches.len();
        if count > 0 {
            let next = self
                .search
                .current
                .map_or(0, |current| (current + 1) % count);
            self.select_match(next, cx);
        }
    }

    pub fn select_previous_match(&mut self, cx: &mut Context<Self>) {
        let count = self.search.matches.len();
        if count > 0 {
            let previous = self
                .search
                .current
                .map_or(count - 1, |current| (current + count - 1) % count);
            self.select_match(previous, cx);
        }
    }

    fn show_matches(&mut self, matches: Vec<SearchMatch>) {
        let matches: Vec<SearchMatch> = matches
            .into_iter()
            .filter(|found| !self.snapshot.is_stash_internal(&found.id))
            .collect();
        self.search.matched_ids = matches.iter().map(|found| found.id.clone()).collect();
        self.search.matches = matches;
        self.search.current = None;
    }

    fn select_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(found) = self.search.matches.get(index).cloned() else {
            return;
        };
        self.search.current = Some(index);
        self.load_and_reveal(found, cx);
        cx.notify();
    }

    pub fn reveal_commit(&mut self, id: String, cx: &mut Context<Self>) {
        self.close_diff(cx);
        if self.snapshot.row_index(&id).is_some() {
            self.reveal(&id, cx);
            return;
        }
        let repository = self.repository.clone();
        let revisions = self.snapshot.revisions();
        cx.spawn(async move |store, cx| {
            let query = id.clone();
            let found = cx
                .background_spawn(async move { repository.search_commits(&revisions, &query) })
                .await;
            store
                .update(cx, |store, cx| {
                    let found = found
                        .ok()
                        .and_then(|matches| matches.into_iter().find(|found| found.id == id));
                    match found {
                        Some(found) => store.load_and_reveal(found, cx),
                        None => cx.emit(StoreEvent::Failed(
                            "This commit is not in the graph, it may be on a hidden branch".into(),
                        )),
                    }
                })
                .ok();
        })
        .detach();
    }

    fn load_and_reveal(&mut self, found: SearchMatch, cx: &mut Context<Self>) {
        if self.snapshot.row_index(&found.id).is_some() {
            self.reveal(&found.id, cx);
        } else {
            self.commit_limit = self.commit_limit.max(found.position + COMMIT_PAGE);
            self.reveal_after_refresh = Some(found.id);
            self.refresh(cx);
        }
    }
}
