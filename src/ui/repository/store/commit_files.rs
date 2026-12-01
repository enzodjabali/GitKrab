use std::collections::VecDeque;

use gpui_kit::{AppContext, Context};

use crate::git::FileChange;
use crate::history::HistoryRow;

use super::{RepositoryStore, Selection, StoreEvent};

const CACHED_COMMITS: usize = 64;

#[derive(Default)]
pub(super) struct CommitFiles {
    cached: VecDeque<(String, Vec<FileChange>)>,
    loading: Option<String>,
}

impl CommitFiles {
    fn get(&self, commit: &str) -> Option<&[FileChange]> {
        self.cached
            .iter()
            .find(|(id, _)| id == commit)
            .map(|(_, changes)| changes.as_slice())
    }

    fn insert(&mut self, commit: String, changes: Vec<FileChange>) {
        self.cached.retain(|(id, _)| *id != commit);
        if self.cached.len() == CACHED_COMMITS {
            self.cached.pop_front();
        }
        self.cached.push_back((commit, changes));
    }

    fn touch(&mut self, commit: &str) {
        if let Some(index) = self.cached.iter().position(|(id, _)| id == commit)
            && let Some(entry) = self.cached.remove(index)
        {
            self.cached.push_back(entry);
        }
    }

    fn next_to_load<'a>(&self, wanted: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
        if self.loading.is_some() {
            return None;
        }
        wanted.into_iter().find(|commit| self.get(commit).is_none())
    }
}

impl RepositoryStore {
    pub fn selected_changes(&self) -> Option<&[FileChange]> {
        let Selection::Commit(id) = &self.selection else {
            return None;
        };
        self.commit_files.get(id)
    }

    pub(super) fn select_commit_changes(&mut self, cx: &mut Context<Self>) {
        if self.selected_changes().is_some() {
            self.commit_changes_revision += 1;
        }
        self.load_commit_changes(cx);
    }

    pub(super) fn load_commit_changes(&mut self, cx: &mut Context<Self>) {
        if let Selection::Commit(id) = &self.selection {
            self.commit_files.touch(id);
        }
        self.load_next_commit_changes(true, cx);
    }

    fn load_next_commit_changes(&mut self, with_neighbours: bool, cx: &mut Context<Self>) {
        let wanted = self.wanted_commits(with_neighbours);
        let Some(commit) = self
            .commit_files
            .next_to_load(wanted)
            .and_then(|id| self.find_commit(id))
            .cloned()
        else {
            return;
        };
        let stash = self.find_stash(&commit.id).cloned();
        let repository = self.repository.clone();
        let id = commit.id.clone();
        self.commit_files.loading = Some(id.clone());
        cx.spawn(async move |store, cx| {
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
                    store.commit_files.loading = None;
                    let selected = store.selection == Selection::Commit(id.clone());
                    match loaded {
                        Ok(changes) => {
                            store.commit_files.insert(id, changes);
                            if selected {
                                store.commit_changes_revision += 1;
                            }
                            store.load_next_commit_changes(true, cx);
                        }
                        Err(error) if selected => {
                            cx.emit(StoreEvent::Failed(error.to_string().into()));
                        }
                        Err(_) => store.load_next_commit_changes(false, cx),
                    }
                    if selected {
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
    }

    fn wanted_commits(&self, with_neighbours: bool) -> Vec<&str> {
        let selected = self.selected_commit().map(|commit| commit.id.as_str());
        let neighbours = self
            .selected_index()
            .filter(|_| with_neighbours)
            .into_iter()
            .flat_map(|index| [Some(index + 1), index.checked_sub(1)])
            .flatten()
            .filter_map(|index| self.snapshot.rows.get(index))
            .filter_map(HistoryRow::id);
        selected.into_iter().chain(neighbours).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::ChangeKind;

    fn changes(path: &str) -> Vec<FileChange> {
        vec![FileChange {
            path: path.to_string(),
            old_path: None,
            kind: ChangeKind::Modified,
        }]
    }

    fn ids(files: &CommitFiles) -> Vec<&str> {
        files.cached.iter().map(|(id, _)| id.as_str()).collect()
    }

    #[test]
    fn keeps_the_file_lists_of_the_most_recently_used_commits() {
        let mut files = CommitFiles::default();
        for index in 0..CACHED_COMMITS {
            files.insert(format!("c{index}"), changes(&format!("file{index}.txt")));
        }
        files.touch("c0");

        files.insert("new".to_string(), changes("new.txt"));

        assert_eq!(files.cached.len(), CACHED_COMMITS);
        assert!(files.get("c1").is_none());
        assert_eq!(files.get("c0"), Some(changes("file0.txt").as_slice()));
        assert_eq!(files.get("new"), Some(changes("new.txt").as_slice()));
        assert_eq!(ids(&files)[CACHED_COMMITS - 2..], ["c0", "new"]);
    }

    #[test]
    fn replaces_the_file_list_of_a_commit_loaded_again() {
        let mut files = CommitFiles::default();
        files.insert("a".to_string(), changes("old.txt"));
        files.insert("b".to_string(), changes("b.txt"));

        files.insert("a".to_string(), changes("new.txt"));

        assert_eq!(ids(&files), ["b", "a"]);
        assert_eq!(files.get("a"), Some(changes("new.txt").as_slice()));
    }

    #[test]
    fn loads_the_first_wanted_commit_missing_once_nothing_else_loads() {
        let mut files = CommitFiles::default();
        files.insert("selected".to_string(), changes("a.txt"));

        assert_eq!(
            files.next_to_load(["selected", "below", "above"]),
            Some("below")
        );
        assert_eq!(files.next_to_load(["selected"]), None);

        files.loading = Some("elsewhere".to_string());
        assert_eq!(files.next_to_load(["below"]), None);
    }
}
