use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::git::{
    Branch, Commit, GitResult, Head, HistoryBoundary, PendingOperation, References, Remote,
    RemoteBranch, Repository, SharedStrings, Stash, Submodule, Tag, WorkingStatus,
};
use crate::graph::{GraphNode, GraphRow, LaneState, continue_layout, layout};

const HEAD_REVISION: &str = "HEAD";
const DETACHED_LABEL: &str = "HEAD";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefLabelKind {
    DetachedHead,
    Branch,
    RemoteBranch,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefLabelKind,
    pub is_current: bool,
    pub is_local: bool,
    pub remotes: Vec<String>,
}

impl RefLabel {
    pub fn reference(&self) -> Option<String> {
        let namespace = match self.kind {
            RefLabelKind::Branch => "refs/heads",
            RefLabelKind::RemoteBranch => "refs/remotes",
            RefLabelKind::Tag => "refs/tags",
            RefLabelKind::DetachedHead => return None,
        };
        Some(format!("{namespace}/{}", self.name))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefFilter {
    hidden: HashSet<String>,
    solo: HashSet<String>,
}

impl RefFilter {
    pub fn is_active(&self) -> bool {
        !self.hidden.is_empty() || !self.solo.is_empty()
    }

    pub fn shows(&self, reference: &str) -> bool {
        if self.solo.is_empty() {
            !self.hidden.contains(reference)
        } else {
            self.solo.contains(reference)
        }
    }

    pub fn is_solo(&self, reference: &str) -> bool {
        self.solo.contains(reference)
    }

    pub fn toggle_hidden(&mut self, reference: &str) {
        if !self.solo.is_empty() {
            if !self.solo.remove(reference) {
                self.solo.insert(reference.to_string());
            }
            return;
        }
        if !self.hidden.remove(reference) {
            self.hidden.insert(reference.to_string());
        }
    }

    pub fn toggle_solo(&mut self, reference: &str) {
        self.hidden.remove(reference);
        if !self.solo.remove(reference) {
            self.solo.insert(reference.to_string());
        }
    }

    pub fn clear(&mut self) {
        self.hidden.clear();
        self.solo.clear();
    }

    pub fn hide_all(&mut self, references: &[String]) {
        for reference in references {
            self.solo.remove(reference);
            self.hidden.insert(reference.clone());
        }
    }

    pub fn show_all(&mut self, references: &[String]) {
        for reference in references {
            self.hidden.remove(reference);
            if !self.solo.is_empty() {
                self.solo.insert(reference.clone());
            }
        }
    }

    fn visible_references(&self, references: &References) -> References {
        References {
            branches: references
                .branches
                .iter()
                .filter(|branch| branch.is_head || self.shows(&branch.reference()))
                .cloned()
                .collect(),
            remote_branches: references
                .remote_branches
                .iter()
                .filter(|branch| self.shows(&branch.reference()))
                .cloned()
                .collect(),
            tags: references
                .tags
                .iter()
                .filter(|tag| self.shows(&tag.reference()))
                .cloned()
                .collect(),
            replacements: Vec::new(),
        }
    }

    fn visible_stashes<'a>(&self, stashes: &'a [Stash]) -> &'a [Stash] {
        if self.solo.is_empty() { stashes } else { &[] }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryRow {
    WorkingTree,
    Commit {
        commit: Commit,
        labels: Box<[RefLabel]>,
    },
    Stash {
        commit: Commit,
        stash: Box<Stash>,
    },
}

impl HistoryRow {
    pub fn commit(&self) -> Option<&Commit> {
        match self {
            HistoryRow::WorkingTree => None,
            HistoryRow::Commit { commit, .. } | HistoryRow::Stash { commit, .. } => Some(commit),
        }
    }

    pub fn id(&self) -> Option<&str> {
        self.commit().map(|commit| &*commit.id)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub head: Option<Head>,
    pub head_id: Option<String>,
    pub references_containing_head: Option<HashSet<String>>,
    pub references: References,
    pub boundary: HistoryBoundary,
    pub remotes: Vec<Remote>,
    pub stashes: Vec<Stash>,
    pub submodules: Vec<Submodule>,
    pub status: WorkingStatus,
    pub pending: Option<PendingOperation>,
    pub filter: RefFilter,
    pub limit: usize,
    pub rows: Arc<Vec<HistoryRow>>,
    pub shared_strings: SharedStrings,
    pub graph: Arc<Vec<GraphRow>>,
    pub lanes: LaneState,
    pub head_line_tip: Option<String>,
    pub lane_count: usize,
    pub has_more: bool,
}

impl Snapshot {
    #[cfg(test)]
    pub fn load(repository: &Repository, limit: usize, filter: RefFilter) -> GitResult<Self> {
        Self::default().reload(repository, limit, filter)
    }

    #[cfg(test)]
    pub fn reload(
        &self,
        repository: &Repository,
        limit: usize,
        filter: RefFilter,
    ) -> GitResult<Self> {
        let never_cancelled = Cancellation::default();
        self.reload_unless_cancelled(repository, limit, filter, &never_cancelled)
            .map(Option::unwrap_or_default)
    }

    pub fn reload_unless_cancelled(
        &self,
        repository: &Repository,
        limit: usize,
        filter: RefFilter,
        cancellation: &Cancellation,
    ) -> GitResult<Option<Self>> {
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let report = repository.status()?;
        let remotes = repository.remotes()?;
        let references = repository.references(&remotes)?;
        let stashes = repository.stashes()?;
        let boundary = repository.history_boundary();
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let head_id = match &report.head {
            Head::Detached(id) => Some(id.clone()),
            Head::Branch(name) => references
                .branches
                .iter()
                .find(|branch| &branch.name == name)
                .map(|branch| branch.target.clone()),
            Head::Unborn(_) => None,
        };
        let unchanged = (self.head_id == head_id
            && self.references == references
            && self.boundary == boundary
            && self.stashes == stashes
            && self.filter == filter)
            .then_some(self);
        let same_head = unchanged.filter(|previous| previous.head.as_ref() == Some(&report.head));
        let same_history = same_head.filter(|previous| {
            previous.limit == limit || (previous.limit < limit && !previous.has_more)
        });
        let earlier_page = same_head.filter(|previous| previous.limit < limit);

        let visible_references = filter.visible_references(&references);
        let visible_stashes = filter.visible_stashes(&stashes);
        let revisions = revisions(&visible_references, visible_stashes, head_id.is_some());
        let has_changes = !report.status.is_clean();
        let load_page =
            |skip: usize, count: usize, has_changes: bool, shared: &mut SharedStrings| {
                let mut commits = repository.log(&revisions, skip, count + 1, shared)?;
                let has_more = commits.len() > count;
                for beyond_page in commits.drain(count.min(commits.len())..) {
                    shared.await_again(beyond_page.id);
                }
                let rows = build_rows(
                    commits,
                    &report.head,
                    &visible_references,
                    visible_stashes,
                    has_changes,
                );
                GitResult::Ok((rows, has_more))
            };
        let (rows, shared_strings, has_more, extended) = match (same_history, earlier_page) {
            (Some(previous), _) => (
                previous.rows_with_working_tree(has_changes),
                previous.shared_strings.clone(),
                previous.has_more,
                None,
            ),
            (None, Some(previous)) => {
                let mut shared = previous.shared_strings.clone();
                let (page, has_more) =
                    load_page(previous.limit, limit - previous.limit, false, &mut shared)?;
                let rows = previous.rows_followed_by(has_changes, page);
                (Arc::new(rows), shared, has_more, Some(previous))
            }
            (None, None) => {
                let mut shared = SharedStrings::default();
                let (rows, has_more) = load_page(0, limit, has_changes, &mut shared)?;
                (Arc::new(rows), shared, has_more, None)
            }
        };
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let head_line_tip =
            head_line_tip(repository, &rows, head_id.as_deref(), &revisions, unchanged)?;
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let same_graph = same_history.filter(|previous| {
            Arc::ptr_eq(&previous.rows, &rows) && previous.head_line_tip == head_line_tip
        });
        let (graph, lanes, lane_count) = match same_graph {
            Some(previous) => (
                previous.graph.clone(),
                previous.lanes.clone(),
                previous.lane_count,
            ),
            None => build_graph(
                &rows,
                head_id.as_deref(),
                head_line_tip.as_deref(),
                extended.filter(|previous| previous.has_working_tree_row() == has_changes),
            ),
        };
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let references_containing_head =
            references_containing_head(repository, &rows, head_id.as_deref(), &filter, unchanged)?;

        Ok(Some(Self {
            head: Some(report.head),
            head_id,
            references_containing_head,
            references,
            boundary,
            remotes,
            stashes,
            submodules: repository.submodules().unwrap_or_default(),
            status: report.status,
            pending: repository.pending_operation(),
            filter,
            limit,
            rows,
            shared_strings,
            graph,
            lanes,
            head_line_tip,
            lane_count,
            has_more,
        }))
    }

    pub fn revisions(&self) -> Vec<String> {
        revisions(
            &self.filter.visible_references(&self.references),
            self.filter.visible_stashes(&self.stashes),
            self.head_id.is_some(),
        )
    }

    pub fn is_stash_internal(&self, id: &str) -> bool {
        self.stashes
            .iter()
            .flat_map(|stash| stash.parents.iter().skip(1))
            .any(|parent| parent == id)
    }

    pub fn linear_commits_from(&self, id: &str) -> Option<Vec<Commit>> {
        let commits: HashMap<&str, &Commit> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                HistoryRow::Commit { commit, .. } => Some((&*commit.id, commit)),
                _ => None,
            })
            .collect();
        let mut current = commits.get(self.head_id.as_deref()?)?;
        let mut range = Vec::new();
        loop {
            if current.is_merge() {
                return None;
            }
            range.push((*current).clone());
            if *current.id == *id {
                range.reverse();
                return Some(range);
            }
            current = commits.get(&**current.parents.first()?)?;
        }
    }

    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        let parents: HashMap<&str, &[Arc<str>]> = self
            .rows
            .iter()
            .filter_map(HistoryRow::commit)
            .map(|commit| (&*commit.id, &*commit.parents))
            .collect();
        let mut pending = vec![descendant];
        let mut visited = HashSet::new();
        while let Some(id) = pending.pop() {
            if id == ancestor {
                return true;
            }
            if visited.insert(id)
                && let Some(parents) = parents.get(id)
            {
                pending.extend(parents.iter().map(|parent| &**parent));
            }
        }
        false
    }

    pub fn commits_changed_by_rewording(&self, id: &str) -> Option<usize> {
        let head_id = self.head_id.as_deref()?;
        if self.pending.is_some() {
            return None;
        }
        if id == head_id {
            return Some(1);
        }
        if !matches!(self.head, Some(Head::Branch(_))) {
            return None;
        }
        let target = self.row_index(id)?;
        let mut descendants: HashMap<&str, &[Arc<str>]> = HashMap::new();
        for row in self.rows[..=target].iter().rev() {
            if let HistoryRow::Commit { commit, .. } = row
                && (*commit.id == *id
                    || commit
                        .parents
                        .iter()
                        .any(|parent| descendants.contains_key(&**parent)))
            {
                descendants.insert(&commit.id, &commit.parents);
            }
        }
        if !descendants.contains_key(head_id) {
            return None;
        }
        let mut pending = vec![head_id];
        let mut changed = HashSet::new();
        while let Some(commit) = pending.pop() {
            if let Some(parents) = descendants.get(commit)
                && changed.insert(commit)
            {
                pending.extend(parents.iter().map(|parent| &**parent));
            }
        }
        Some(changed.len())
    }

    pub fn row_index(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|row| row.id() == Some(id))
    }

    pub fn has_working_tree_row(&self) -> bool {
        matches!(self.rows.first(), Some(HistoryRow::WorkingTree))
    }

    fn rows_with_working_tree(&self, has_changes: bool) -> Arc<Vec<HistoryRow>> {
        if self.has_working_tree_row() == has_changes {
            return self.rows.clone();
        }
        Arc::new(self.rows_followed_by(has_changes, Vec::new()))
    }

    fn rows_followed_by(&self, has_changes: bool, page: Vec<HistoryRow>) -> Vec<HistoryRow> {
        let working_tree = has_changes.then_some(HistoryRow::WorkingTree);
        let commits = self.rows[usize::from(self.has_working_tree_row())..]
            .iter()
            .cloned();
        working_tree
            .into_iter()
            .chain(commits)
            .chain(page)
            .collect()
    }
}

fn revisions(references: &References, stashes: &[Stash], has_head: bool) -> Vec<String> {
    let mut revisions = Vec::new();
    if has_head {
        revisions.push(HEAD_REVISION.to_string());
    }
    revisions.extend(references.branches.iter().map(Branch::reference));
    revisions.extend(
        references
            .remote_branches
            .iter()
            .map(RemoteBranch::reference),
    );
    revisions.extend(references.tags.iter().map(Tag::reference));
    revisions.extend(stashes.iter().map(|stash| stash.id.clone()));
    revisions
}

fn references_containing_head(
    repository: &Repository,
    rows: &[HistoryRow],
    head_id: Option<&str>,
    filter: &RefFilter,
    unchanged: Option<&Snapshot>,
) -> GitResult<Option<HashSet<String>>> {
    let Some(head) = head_id.filter(|head| filter.is_active() || !has_row(rows, head)) else {
        return Ok(None);
    };
    match unchanged.and_then(|snapshot| snapshot.references_containing_head.clone()) {
        Some(references) => Ok(Some(references)),
        None => repository.references_containing(head).map(Some),
    }
}

pub fn build_rows(
    commits: Vec<Commit>,
    head: &Head,
    references: &References,
    stashes: &[Stash],
    has_changes: bool,
) -> Vec<HistoryRow> {
    let stash_by_id: HashMap<&str, &Stash> = stashes
        .iter()
        .map(|stash| (stash.id.as_str(), stash))
        .collect();
    let stash_internals: HashSet<&str> = stashes
        .iter()
        .flat_map(|stash| stash.parents.iter().skip(1))
        .map(String::as_str)
        .collect();
    let mut labels = labels_by_commit(head, references);

    let mut rows = Vec::with_capacity(commits.len() + 1);
    if has_changes {
        rows.push(HistoryRow::WorkingTree);
    }
    for mut commit in commits {
        if stash_internals.contains(&*commit.id) {
            continue;
        }
        if let Some(stash) = stash_by_id.get(&*commit.id) {
            commit.parents = commit.parents.iter().take(1).cloned().collect();
            rows.push(HistoryRow::Stash {
                commit,
                stash: Box::new((*stash).clone()),
            });
        } else {
            let labels = labels
                .remove(&*commit.id)
                .map(Vec::into_boxed_slice)
                .unwrap_or_default();
            rows.push(HistoryRow::Commit { commit, labels });
        }
    }
    rows
}

fn labels_by_commit(head: &Head, references: &References) -> HashMap<String, Vec<RefLabel>> {
    let mut labels: HashMap<String, Vec<RefLabel>> = HashMap::new();
    if let Head::Detached(id) = head {
        labels.entry(id.clone()).or_default().push(RefLabel {
            name: DETACHED_LABEL.to_string(),
            kind: RefLabelKind::DetachedHead,
            is_current: true,
            is_local: true,
            remotes: Vec::new(),
        });
    }

    let mut branches: Vec<_> = references.branches.iter().collect();
    branches.sort_by_key(|branch| (!branch.is_head, branch.name.to_lowercase()));
    let mut merged_remote_branches = HashSet::new();
    for branch in branches {
        let remotes: Vec<String> = references
            .remote_branches
            .iter()
            .filter(|remote| remote.name == branch.name && remote.target == branch.target)
            .map(|remote| {
                merged_remote_branches.insert(remote.full_name());
                remote.remote.clone()
            })
            .collect();
        labels
            .entry(branch.target.clone())
            .or_default()
            .push(RefLabel {
                name: branch.name.clone(),
                kind: RefLabelKind::Branch,
                is_current: branch.is_head,
                is_local: true,
                remotes,
            });
    }

    for branch in &references.remote_branches {
        if merged_remote_branches.contains(&branch.full_name()) {
            continue;
        }
        labels
            .entry(branch.target.clone())
            .or_default()
            .push(RefLabel {
                name: branch.full_name(),
                kind: RefLabelKind::RemoteBranch,
                is_current: false,
                is_local: false,
                remotes: vec![branch.remote.clone()],
            });
    }

    for tag in &references.tags {
        labels
            .entry(tag.target.clone())
            .or_default()
            .push(RefLabel {
                name: tag.name.clone(),
                kind: RefLabelKind::Tag,
                is_current: false,
                is_local: true,
                remotes: Vec::new(),
            });
    }
    labels
}

fn build_graph(
    rows: &[HistoryRow],
    head_id: Option<&str>,
    head_line_tip: Option<&str>,
    extended: Option<&Snapshot>,
) -> (Arc<Vec<GraphRow>>, LaneState, usize) {
    const WORKING_TREE_ID: &str = "";
    let head_parents: Vec<Arc<str>> = head_id.map(Arc::from).into_iter().collect();
    let nodes: Vec<GraphNode> = rows
        .iter()
        .map(|row| match row.commit() {
            Some(commit) => GraphNode {
                id: &commit.id,
                parents: &commit.parents,
            },
            None => GraphNode {
                id: WORKING_TREE_ID,
                parents: &head_parents,
            },
        })
        .collect();
    let head = head_line_tip.or(head_id);
    let continued = extended.and_then(|previous| {
        let (page, lanes) = continue_layout(&previous.lanes, &nodes, previous.graph.len(), head)?;
        let lane_count = previous.lane_count.max(lane_count(&page));
        let graph = previous.graph.iter().cloned().chain(page).collect();
        Some((Arc::new(graph), lanes, lane_count))
    });
    continued.unwrap_or_else(|| {
        let (graph, lanes) = layout(&nodes, head);
        let lane_count = lane_count(&graph);
        (Arc::new(graph), lanes, lane_count)
    })
}

fn lane_count(graph: &[GraphRow]) -> usize {
    graph
        .iter()
        .map(|row| row.widest_lane() + 1)
        .max()
        .unwrap_or(0)
}

fn head_line_tip(
    repository: &Repository,
    rows: &[HistoryRow],
    head_id: Option<&str>,
    revisions: &[String],
    unchanged: Option<&Snapshot>,
) -> GitResult<Option<String>> {
    let has_working_tree = matches!(rows.first(), Some(HistoryRow::WorkingTree));
    let Some(head) = head_id.filter(|head| !has_working_tree && !has_row(rows, head)) else {
        return Ok(None);
    };
    match unchanged.and_then(|snapshot| snapshot.head_line_tip.clone()) {
        Some(tip) => Ok(Some(tip)),
        None => repository
            .newest_first_parent_descendant(revisions, head)
            .map(Some),
    }
}

fn has_row(rows: &[HistoryRow], id: &str) -> bool {
    rows.iter().any(|row| row.id() == Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    fn commit(id: &str, parents: &[&str]) -> Commit {
        Commit {
            id: id.into(),
            parents: parents.iter().map(|parent| Arc::from(*parent)).collect(),
            author_name: "Ada".into(),
            author_email: "ada@example.com".into(),
            author_time: 0,
            committer_name: "Ada".into(),
            committer_email: "ada@example.com".into(),
            commit_time: 0,
            summary: id.into(),
            body: Box::default(),
        }
    }

    fn branch(name: &str, target: &str, is_head: bool) -> Branch {
        Branch {
            name: name.to_string(),
            target: target.to_string(),
            upstream: None,
            upstream_gone: false,
            ahead: 0,
            behind: 0,
            is_head,
        }
    }

    fn snapshot_of(commits: Vec<Commit>, head: &str) -> Snapshot {
        Snapshot {
            head_id: Some(head.to_string()),
            rows: Arc::new(
                commits
                    .into_iter()
                    .map(|commit| HistoryRow::Commit {
                        commit,
                        labels: Box::default(),
                    })
                    .collect(),
            ),
            ..Snapshot::default()
        }
    }

    #[test]
    fn lists_the_commits_between_a_commit_and_the_head() {
        let snapshot = snapshot_of(
            vec![
                commit("d", &["c"]),
                commit("x", &["b"]),
                commit("c", &["b"]),
                commit("b", &["a"]),
                commit("a", &[]),
            ],
            "d",
        );
        let ids = |range: Option<Vec<Commit>>| {
            range.map(|commits| {
                commits
                    .into_iter()
                    .map(|commit| commit.id.to_string())
                    .collect::<Vec<_>>()
            })
        };

        assert_eq!(
            ids(snapshot.linear_commits_from("b")),
            Some(vec!["b".to_string(), "c".to_string(), "d".to_string()])
        );
        assert_eq!(
            ids(snapshot.linear_commits_from("d")),
            Some(vec!["d".to_string()])
        );
        assert_eq!(
            ids(snapshot.linear_commits_from("a")).map(|ids| ids.len()),
            Some(4)
        );
        assert_eq!(ids(snapshot.linear_commits_from("x")), None);
        assert_eq!(ids(snapshot.linear_commits_from("missing")), None);
    }

    #[test]
    fn refuses_ranges_that_contain_a_merge() {
        let snapshot = snapshot_of(
            vec![
                commit("d", &["c"]),
                commit("c", &["b", "x"]),
                commit("x", &["a"]),
                commit("b", &["a"]),
                commit("a", &[]),
            ],
            "d",
        );

        assert!(snapshot.linear_commits_from("d").is_some());
        assert!(snapshot.linear_commits_from("c").is_none());
        assert!(snapshot.linear_commits_from("b").is_none());
    }

    fn on_branch(snapshot: Snapshot) -> Snapshot {
        Snapshot {
            head: Some(Head::Branch("main".to_string())),
            ..snapshot
        }
    }

    #[test]
    fn counts_the_reworded_commit_and_every_later_commit_of_the_branch() {
        let snapshot = on_branch(snapshot_of(
            vec![
                commit("d", &["c"]),
                commit("x", &["b"]),
                commit("c", &["b"]),
                commit("b", &["a"]),
                commit("a", &[]),
            ],
            "d",
        ));

        assert_eq!(snapshot.commits_changed_by_rewording("d"), Some(1));
        assert_eq!(snapshot.commits_changed_by_rewording("c"), Some(2));
        assert_eq!(snapshot.commits_changed_by_rewording("b"), Some(3));
        assert_eq!(snapshot.commits_changed_by_rewording("a"), Some(4));
        assert_eq!(snapshot.commits_changed_by_rewording("x"), None);
        assert_eq!(snapshot.commits_changed_by_rewording("missing"), None);
    }

    #[test]
    fn counts_only_the_merged_commits_that_come_after_the_reworded_one() {
        let snapshot = on_branch(snapshot_of(
            vec![
                commit("e", &["m"]),
                commit("m", &["c", "s"]),
                commit("s", &["a"]),
                commit("c", &["b"]),
                commit("b", &["a"]),
                commit("a", &[]),
            ],
            "e",
        ));

        assert_eq!(snapshot.commits_changed_by_rewording("b"), Some(4));
        assert_eq!(snapshot.commits_changed_by_rewording("s"), Some(3));
        assert_eq!(snapshot.commits_changed_by_rewording("m"), Some(2));
        assert_eq!(snapshot.commits_changed_by_rewording("a"), Some(6));
    }

    #[test]
    fn rewords_only_the_head_when_detached_and_nothing_during_another_operation() {
        let commits = vec![commit("b", &["a"]), commit("a", &[])];
        let detached = Snapshot {
            head: Some(Head::Detached("b".to_string())),
            ..snapshot_of(commits.clone(), "b")
        };
        let busy = Snapshot {
            pending: Some(PendingOperation::Merge),
            ..on_branch(snapshot_of(commits.clone(), "b"))
        };
        let unborn = Snapshot {
            head: Some(Head::Unborn("main".to_string())),
            head_id: None,
            ..snapshot_of(commits, "b")
        };

        assert_eq!(detached.commits_changed_by_rewording("b"), Some(1));
        assert_eq!(detached.commits_changed_by_rewording("a"), None);
        assert_eq!(busy.commits_changed_by_rewording("b"), None);
        assert_eq!(busy.commits_changed_by_rewording("a"), None);
        assert_eq!(unborn.commits_changed_by_rewording("a"), None);
    }

    #[test]
    fn counts_as_many_commits_as_a_reword_changes() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "side"]);
        test.commit_file("b.txt", "b\n", "Side");
        test.git(&["switch", "--quiet", "main"]);
        let target = test.commit_file("c.txt", "c\n", "Target");
        test.commit_file("d.txt", "d\n", "Main");
        test.git(&["merge", "--quiet", "--no-ff", "--no-edit", "side"]);
        test.commit_file("e.txt", "e\n", "Last");
        test.write("f.txt", "f\n");
        test.git(&["stash", "--quiet", "--include-untracked"]);
        let snapshot = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();
        let stash = snapshot.stashes[0].id.clone();
        let ids = |test: &TestRepository| -> HashSet<String> {
            test.git(&["rev-list", "main"])
                .lines()
                .map(str::to_string)
                .collect()
        };
        let before = ids(&test);

        let counted = snapshot.commits_changed_by_rewording(&target);
        test.repository
            .reword_commit("main", &target, "Target, reworded")
            .unwrap();

        assert_eq!(counted, Some(4));
        assert_eq!(Some(before.difference(&ids(&test)).count()), counted);
        assert_eq!(snapshot.commits_changed_by_rewording(&stash), None);
    }

    fn label_names(row: &HistoryRow) -> Vec<&str> {
        match row {
            HistoryRow::Commit { labels, .. } => {
                labels.iter().map(|label| label.name.as_str()).collect()
            }
            _ => Vec::new(),
        }
    }

    #[test]
    fn merges_local_and_remote_labels_of_the_same_branch() {
        let references = References {
            branches: vec![branch("feature", "b", false), branch("main", "b", true)],
            remote_branches: vec![
                RemoteBranch {
                    remote: "origin".to_string(),
                    name: "main".to_string(),
                    target: "b".to_string(),
                },
                RemoteBranch {
                    remote: "origin".to_string(),
                    name: "feature".to_string(),
                    target: "a".to_string(),
                },
            ],
            tags: vec![Tag {
                name: "1.0.0".to_string(),
                target: "a".to_string(),
                annotated: true,
            }],
            replacements: Vec::new(),
        };
        let rows = build_rows(
            vec![commit("b", &["a"]), commit("a", &[])],
            &Head::Branch("main".to_string()),
            &references,
            &[],
            false,
        );

        assert_eq!(label_names(&rows[0]), vec!["main", "feature"]);
        assert_eq!(label_names(&rows[1]), vec!["origin/feature", "1.0.0"]);
        let HistoryRow::Commit { labels, .. } = &rows[0] else {
            panic!("expected a commit row");
        };
        assert!(labels[0].is_current);
        assert_eq!(labels[0].remotes, vec!["origin"]);
        assert!(labels[1].remotes.is_empty());
    }

    #[test]
    fn lists_every_reference_of_a_commit_with_where_it_lives() {
        let remote = |remote: &str, name: &str, target: &str| RemoteBranch {
            remote: remote.to_string(),
            name: name.to_string(),
            target: target.to_string(),
        };
        let tag = |name: &str, annotated: bool| Tag {
            name: name.to_string(),
            target: "b".to_string(),
            annotated,
        };
        let references = References {
            branches: vec![
                branch("feature", "c", false),
                branch("main", "b", true),
                branch("wip", "b", false),
            ],
            remote_branches: vec![
                remote("backup", "main", "b"),
                remote("origin", "feature", "b"),
                remote("origin", "main", "b"),
                remote("origin", "review", "b"),
            ],
            tags: vec![tag("1.0.0", true), tag("nightly", false)],
            replacements: Vec::new(),
        };
        let rows = build_rows(
            vec![commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])],
            &Head::Branch("main".to_string()),
            &references,
            &[],
            false,
        );
        let places = |row: &HistoryRow| match row {
            HistoryRow::Commit { labels, .. } => labels
                .iter()
                .map(|label| {
                    let mut place = vec![label.name.clone(), format!("{:?}", label.kind)];
                    if label.is_current {
                        place.push("current".to_string());
                    }
                    if label.is_local {
                        place.push("local".to_string());
                    }
                    place.extend(label.remotes.iter().cloned());
                    place.join(" ")
                })
                .collect::<Vec<_>>(),
            _ => panic!("expected a commit row"),
        };

        assert_eq!(places(&rows[0]), ["feature Branch local"]);
        assert_eq!(
            places(&rows[1]),
            [
                "main Branch current local backup origin",
                "wip Branch local",
                "origin/feature RemoteBranch origin",
                "origin/review RemoteBranch origin",
                "1.0.0 Tag local",
                "nightly Tag local",
            ]
        );
    }

    #[test]
    fn labels_name_their_full_reference() {
        let references = References {
            branches: vec![branch("release", "b", false)],
            remote_branches: vec![RemoteBranch {
                remote: "origin".to_string(),
                name: "release".to_string(),
                target: "a".to_string(),
            }],
            tags: vec![Tag {
                name: "release".to_string(),
                target: "a".to_string(),
                annotated: false,
            }],
            replacements: Vec::new(),
        };
        let rows = build_rows(
            vec![commit("b", &["a"]), commit("a", &[])],
            &Head::Detached("a".to_string()),
            &references,
            &[],
            false,
        );

        let label_references = |row: &HistoryRow| match row {
            HistoryRow::Commit { labels, .. } => {
                labels.iter().map(RefLabel::reference).collect::<Vec<_>>()
            }
            _ => panic!("expected a commit row"),
        };
        assert_eq!(
            label_references(&rows[0]),
            vec![Some("refs/heads/release".to_string())]
        );
        assert_eq!(
            label_references(&rows[1]),
            vec![
                None,
                Some("refs/remotes/origin/release".to_string()),
                Some("refs/tags/release".to_string()),
            ]
        );
    }

    #[test]
    fn hides_the_internal_commits_of_a_stash() {
        let stash = Stash {
            index: 0,
            id: "stash".to_string(),
            parents: vec![
                "a".to_string(),
                "index".to_string(),
                "untracked".to_string(),
            ],
            message: "WIP on main".to_string(),
            time: 0,
        };
        let rows = build_rows(
            vec![
                commit("stash", &["a", "index", "untracked"]),
                commit("index", &["a"]),
                commit("untracked", &[]),
                commit("a", &[]),
            ],
            &Head::Branch("main".to_string()),
            &References::default(),
            &[stash],
            true,
        );

        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], HistoryRow::WorkingTree);
        assert!(
            matches!(&rows[1], HistoryRow::Stash { commit, .. } if *commit.parents == [Arc::from("a")])
        );
        assert_eq!(rows[2].id(), Some("a"));
    }

    #[test]
    fn labels_a_detached_head() {
        let rows = build_rows(
            vec![commit("a", &[])],
            &Head::Detached("a".to_string()),
            &References::default(),
            &[],
            false,
        );

        let HistoryRow::Commit { labels, .. } = &rows[0] else {
            panic!("expected a commit row");
        };
        assert_eq!(labels[0].kind, RefLabelKind::DetachedHead);
    }

    #[test]
    fn loads_a_snapshot_from_a_repository() {
        let test = TestRepository::new();
        test.commit_file("README.md", "one", "First commit");
        test.git(&["tag", "1.0.0"]);
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        test.commit_file("feature.txt", "feature", "Add the feature");
        test.git(&["checkout", "--quiet", "main"]);
        test.commit_file("README.md", "two", "Second commit");
        test.git(&[
            "merge",
            "--quiet",
            "--no-ff",
            "feature",
            "-m",
            "Merge feature",
        ]);
        test.write("notes.txt", "draft");

        let snapshot = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();

        assert_eq!(snapshot.head, Some(Head::Branch("main".to_string())));
        assert!(snapshot.has_working_tree_row());
        assert_eq!(snapshot.rows.len(), 5);
        assert_eq!(snapshot.graph.len(), 5);
        assert_eq!(snapshot.lane_count, 2);
        assert!(!snapshot.has_more);
        assert_eq!(snapshot.status.unstaged.len(), 1);
        let merge = snapshot.rows[1].commit().unwrap();
        assert_eq!(&*merge.summary, "Merge feature");
        assert_eq!(snapshot.head_id.as_deref(), Some(&*merge.id));
        assert_eq!(snapshot.references_containing_head, None);
        assert_eq!(label_names(&snapshot.rows[1]), vec!["main"]);
        assert_eq!(snapshot.row_index(&merge.id), Some(1));
        let first = snapshot.rows.last().unwrap();
        assert_eq!(label_names(first), vec!["1.0.0"]);
    }

    fn git_at(test: &TestRepository, time: &str, arguments: &[&str]) {
        test.repository
            .git()
            .args(arguments)
            .env("GIT_AUTHOR_DATE", time)
            .env("GIT_COMMITTER_DATE", time)
            .run()
            .unwrap();
    }

    fn commit_at(test: &TestRepository, path: &str, message: &str, time: &str) {
        test.write(path, message);
        test.git(&["add", "--all"]);
        git_at(test, time, &["commit", "--quiet", "--message", message]);
    }

    #[test]
    fn keeps_the_checked_out_branch_in_the_first_lane() {
        let test = TestRepository::new();
        commit_at(&test, "a.txt", "First", "2026-01-01T10:00:00");
        test.git(&["checkout", "--quiet", "-b", "topic"]);
        commit_at(&test, "topic.txt", "Topic work", "2026-01-01T12:00:00");
        test.git(&["checkout", "--quiet", "main"]);
        commit_at(&test, "b.txt", "Second", "2026-01-01T11:00:00");
        let lanes = |snapshot: &Snapshot| -> Vec<usize> {
            snapshot.graph.iter().map(GraphRow::lane).collect()
        };

        let clean = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();
        assert_eq!(&*clean.rows[0].commit().unwrap().summary, "Topic work");
        assert_eq!(lanes(&clean), vec![1, 0, 0]);
        assert_eq!(clean.graph[1].incoming().count(), 0);
        assert!(clean.graph[2].incoming().eq([0, 1]));

        test.write("notes.txt", "draft");
        let changed = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();
        assert!(changed.has_working_tree_row());
        assert_eq!(lanes(&changed), vec![0, 1, 0, 0]);
        assert!(changed.graph[1].passing().eq([0]));
        assert_eq!(changed.lane_count, 2);
    }

    #[test]
    fn keeps_the_lanes_of_the_first_page_when_the_checked_out_commit_is_not_loaded() {
        let test = TestRepository::new();
        commit_at(&test, "a.txt", "First", "2026-01-01T10:00:00");
        let first = test.repository.head_id().unwrap();
        test.git(&["checkout", "--quiet", "-b", "old"]);
        commit_at(&test, "old.txt", "Old work", "2026-01-01T10:30:00");
        test.git(&["checkout", "--quiet", "main"]);
        commit_at(&test, "b.txt", "Main two", "2026-01-01T11:00:00");
        test.git(&["branch", "topic"]);
        commit_at(&test, "c.txt", "Main three", "2026-01-01T12:00:00");
        commit_at(&test, "d.txt", "Main four", "2026-01-01T12:30:00");
        test.git(&["checkout", "--quiet", "topic"]);
        commit_at(&test, "topic.txt", "Topic", "2026-01-01T13:00:00");
        let first_page_lanes = |checkout: &[&str]| -> Vec<usize> {
            test.git(checkout);
            let page = Snapshot::load(&test.repository, 3, RefFilter::default()).unwrap();
            let loaded = Snapshot::load(&test.repository, 6, RefFilter::default()).unwrap();
            assert!(page.has_more && !loaded.has_more);
            assert_eq!(page.rows[..], loaded.rows[..3]);
            assert_eq!(page.graph[..], loaded.graph[..3]);
            page.graph.iter().map(GraphRow::lane).collect()
        };

        assert_eq!(first_page_lanes(&["checkout", "--quiet", "old"]), [1, 2, 2]);
        let detached = ["checkout", "--quiet", "--detach", first.as_str()];
        assert_eq!(first_page_lanes(&detached), [0, 1, 1]);
    }

    #[test]
    fn keeps_the_lanes_of_the_first_page_when_a_merged_branch_leads_to_the_checked_out_commit() {
        let test = TestRepository::new();
        commit_at(&test, "a.txt", "A", "2026-01-01T10:00:00");
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        commit_at(&test, "x.txt", "X", "2026-01-01T10:10:00");
        let x = test.repository.head_id().unwrap();
        commit_at(&test, "y.txt", "Y", "2026-01-01T10:20:00");
        commit_at(&test, "z.txt", "Z", "2026-01-01T10:30:00");
        test.git(&["checkout", "--quiet", "main"]);
        commit_at(&test, "b.txt", "B", "2026-01-01T11:00:00");
        commit_at(&test, "c.txt", "C", "2026-01-01T12:00:00");
        let merge = ["merge", "--quiet", "--no-ff", "--no-edit", "feature"];
        git_at(&test, "2026-01-01T13:00:00", &merge);
        commit_at(&test, "d.txt", "D", "2026-01-01T14:00:00");
        test.git(&["branch", "-D", "feature"]);
        test.git(&["checkout", "--quiet", "--detach", &x]);

        let page = Snapshot::load(&test.repository, 3, RefFilter::default()).unwrap();
        let loaded = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();

        assert_eq!(page.graph[..], loaded.graph[..3]);
        assert!(page.graph[1].outgoing().eq([1, 0]));
        assert!(page.graph[2].passing().eq([0]));
    }

    #[test]
    fn reuses_the_line_of_a_checked_out_commit_that_is_not_loaded_until_a_reference_moves() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.git(&["checkout", "--quiet", "--detach", &first]);
        let reload = |snapshot: &Snapshot| {
            snapshot
                .reload(&test.repository, 1, RefFilter::default())
                .unwrap()
        };
        let mut snapshot = Snapshot::load(&test.repository, 1, RefFilter::default()).unwrap();
        assert_eq!(snapshot.head_line_tip, Some(second.clone()));
        snapshot.head_line_tip = Some("known".to_string());

        assert_eq!(reload(&snapshot).head_line_tip.as_deref(), Some("known"));
        test.git(&["branch", "other"]);
        assert_eq!(reload(&snapshot).head_line_tip, Some(second));
    }

    fn shares_the_history(previous: &Snapshot, next: &Snapshot) -> bool {
        Arc::ptr_eq(&previous.rows, &next.rows) && Arc::ptr_eq(&previous.graph, &next.graph)
    }

    #[test]
    fn reuses_the_history_while_only_the_working_tree_changes() {
        let test = TestRepository::new();
        commit_at(&test, "a.txt", "First", "2026-01-01T10:00:00");
        test.git(&["checkout", "--quiet", "-b", "topic"]);
        commit_at(&test, "topic.txt", "Topic work", "2026-01-01T12:00:00");
        test.git(&["checkout", "--quiet", "main"]);
        commit_at(&test, "b.txt", "Second", "2026-01-01T11:00:00");
        let reload = |snapshot: &Snapshot| {
            snapshot
                .reload(&test.repository, 100, RefFilter::default())
                .unwrap()
        };
        let fresh = || Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();
        let lanes = |snapshot: &Snapshot| -> Vec<usize> {
            snapshot.graph.iter().map(GraphRow::lane).collect()
        };

        let clean = fresh();
        let idle = reload(&clean);
        assert!(shares_the_history(&clean, &idle));
        assert_eq!(idle, clean);

        test.write("notes.txt", "draft");
        let edited = reload(&idle);
        assert!(!shares_the_history(&idle, &edited));
        assert_eq!(edited, fresh());
        assert!(edited.has_working_tree_row());
        assert_eq!(edited.rows[1..], clean.rows[..]);
        assert_eq!(lanes(&clean), vec![1, 0, 0]);
        assert_eq!(lanes(&edited), vec![0, 1, 0, 0]);

        test.write("a.txt", "changed");
        let edited_again = reload(&edited);
        assert!(shares_the_history(&edited, &edited_again));
        assert_ne!(edited_again.status, edited.status);
        assert_eq!(edited_again, fresh());

        test.git(&["checkout", "--quiet", "--", "a.txt"]);
        std::fs::remove_file(test.repository.root().join("notes.txt")).unwrap();
        let discarded = reload(&edited_again);
        assert!(!discarded.has_working_tree_row());
        assert_eq!(discarded, fresh());
        assert_eq!(discarded.rows, clean.rows);
        assert_eq!(discarded.graph, clean.graph);
    }

    #[test]
    fn rebuilds_the_history_when_the_head_a_reference_a_stash_the_filter_or_the_limit_changes() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.commit_file("a.txt", "b\n", "Second");
        test.git(&["remote", "add", "origin", "/nowhere"]);
        let first = first.as_str();
        let rebuilt = |previous: Snapshot, change: &[&[&str]], limit: usize, filter: &RefFilter| {
            for arguments in change {
                test.git(arguments);
            }
            let reloaded = previous
                .reload(&test.repository, limit, filter.clone())
                .unwrap();
            let fresh = Snapshot::load(&test.repository, limit, filter.clone()).unwrap();
            assert!(!shares_the_history(&previous, &reloaded), "{change:?}");
            assert_eq!(reloaded, fresh, "{change:?}");
            reloaded
        };
        let all = RefFilter::default();
        let mut hidden = RefFilter::default();
        hidden.toggle_hidden("refs/heads/topic");
        let mut snapshot = Snapshot::load(&test.repository, 100, all.clone()).unwrap();

        snapshot = rebuilt(
            snapshot,
            &[&["commit", "--quiet", "--allow-empty", "-m", "Third"]],
            100,
            &all,
        );
        snapshot = rebuilt(
            snapshot,
            &[&[
                "commit",
                "--quiet",
                "--amend",
                "--allow-empty",
                "-m",
                "Amended",
            ]],
            100,
            &all,
        );
        snapshot = rebuilt(snapshot, &[&["branch", "topic", first]], 100, &all);
        snapshot = rebuilt(
            snapshot,
            &[&["branch", "--force", "topic", "HEAD"]],
            100,
            &all,
        );
        snapshot = rebuilt(snapshot, &[], 100, &hidden);
        snapshot = rebuilt(snapshot, &[], 100, &all);
        snapshot = rebuilt(
            snapshot,
            &[&["branch", "--delete", "--force", "topic"]],
            100,
            &all,
        );
        snapshot = rebuilt(snapshot, &[&["tag", "1.0.0", first]], 100, &all);
        snapshot = rebuilt(snapshot, &[&["tag", "--force", "1.0.0", "HEAD"]], 100, &all);
        snapshot = rebuilt(snapshot, &[&["tag", "--delete", "1.0.0"]], 100, &all);
        snapshot = rebuilt(
            snapshot,
            &[&["update-ref", "refs/remotes/origin/main", first]],
            100,
            &all,
        );
        snapshot = rebuilt(
            snapshot,
            &[&["update-ref", "refs/remotes/origin/main", "HEAD"]],
            100,
            &all,
        );
        snapshot = rebuilt(snapshot, &[&["checkout", "--quiet", "--detach"]], 100, &all);
        snapshot = rebuilt(snapshot, &[&["checkout", "--quiet", first]], 100, &all);
        snapshot = rebuilt(snapshot, &[&["checkout", "--quiet", "main"]], 100, &all);
        snapshot = rebuilt(snapshot, &[], 2, &all);
        assert!(snapshot.has_more);
        snapshot = rebuilt(snapshot, &[], 100, &all);
        test.write("a.txt", "draft\n");
        snapshot = rebuilt(snapshot, &[&["stash", "push", "--quiet"]], 100, &all);
        assert!(matches!(snapshot.rows[0], HistoryRow::Stash { .. }));
        test.write("a.txt", "second draft\n");
        snapshot = rebuilt(snapshot, &[&["stash", "push", "--quiet"]], 100, &all);
        snapshot = rebuilt(snapshot, &[&["stash", "drop", "--quiet"]], 100, &all);
        snapshot = rebuilt(snapshot, &[&["stash", "pop", "--quiet"]], 100, &all);
        assert!(snapshot.has_working_tree_row());
        assert!(snapshot.stashes.is_empty());
    }

    #[test]
    fn rebuilds_the_history_when_the_shallow_boundary_or_a_replacement_changes() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.commit_file("a.txt", "c\n", "Third");
        let shallow_file = test.repository.git_directory().join("shallow");
        let rebuilt = |previous: &Snapshot| {
            let reloaded = previous
                .reload(&test.repository, 100, RefFilter::default())
                .unwrap();
            let fresh = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();
            assert!(!shares_the_history(previous, &reloaded));
            assert_eq!(reloaded, fresh);
            reloaded
        };

        std::fs::write(&shallow_file, format!("{second}\n")).unwrap();
        let shallow = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();
        assert_eq!(shallow.rows.len(), 2);
        std::fs::remove_file(&shallow_file).unwrap();
        let deepened = rebuilt(&shallow);
        assert_eq!(deepened.rows.len(), 3);
        assert_eq!(deepened.references, shallow.references);
        assert_eq!(deepened.head_id, shallow.head_id);

        test.git(&["replace", "--graft", &second]);
        let grafted = rebuilt(&deepened);
        assert_eq!(grafted.rows.len(), 2);
        test.git(&["replace", "--delete", &second]);
        let restored = rebuilt(&grafted);
        assert_eq!(restored.rows.len(), 3);
    }

    #[test]
    fn a_cancelled_reload_stops_before_it_runs_git() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let cancellation = Cancellation::default();
        let running = Snapshot::default()
            .reload_unless_cancelled(&test.repository, 100, RefFilter::default(), &cancellation)
            .unwrap();
        assert!(running.is_some());

        cancellation.cancel();
        std::fs::remove_dir_all(test.repository.git_directory()).unwrap();
        let cancelled = Snapshot::default().reload_unless_cancelled(
            &test.repository,
            100,
            RefFilter::default(),
            &cancellation,
        );

        assert!(matches!(cancelled, Ok(None)));
    }

    #[test]
    fn reuses_the_references_containing_the_checked_out_commit_until_a_reference_moves() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let mut filter = RefFilter::default();
        filter.hide_all(&["refs/heads/hidden".to_string()]);
        let reload = |snapshot: &Snapshot| {
            snapshot
                .reload(&test.repository, 100, filter.clone())
                .unwrap()
                .references_containing_head
        };
        let names = |names: &[&str]| Some(names.iter().map(|name| name.to_string()).collect());
        let mut snapshot = Snapshot::load(&test.repository, 100, filter.clone()).unwrap();
        assert_eq!(
            snapshot.references_containing_head,
            names(&["refs/heads/main"])
        );
        snapshot.references_containing_head = names(&[]);

        assert_eq!(reload(&snapshot), names(&[]));
        test.git(&["branch", "hidden"]);
        assert_eq!(
            reload(&snapshot),
            names(&["refs/heads/hidden", "refs/heads/main"])
        );
    }

    #[test]
    fn hides_and_solos_references() {
        let mut filter = RefFilter::default();
        assert!(!filter.is_active());
        assert!(filter.shows("refs/heads/topic"));

        filter.toggle_hidden("refs/heads/topic");
        assert!(filter.is_active());
        assert!(!filter.shows("refs/heads/topic"));
        assert!(filter.shows("refs/heads/main"));

        filter.toggle_solo("refs/heads/topic");
        assert!(filter.is_solo("refs/heads/topic"));
        assert!(filter.shows("refs/heads/topic"));
        assert!(!filter.shows("refs/heads/main"));

        filter.toggle_hidden("refs/heads/main");
        assert!(filter.shows("refs/heads/main"));
        assert!(filter.shows("refs/heads/topic"));
        filter.toggle_hidden("refs/heads/main");
        assert!(!filter.shows("refs/heads/main"));
        assert!(filter.shows("refs/heads/topic"));

        filter.toggle_solo("refs/heads/topic");
        assert!(!filter.is_active());

        filter.toggle_hidden("refs/tags/1.0.0");
        filter.clear();
        assert!(filter.shows("refs/tags/1.0.0"));
    }

    #[test]
    fn hides_and_shows_a_set_of_references_at_once_even_while_soloing() {
        let tags = vec!["refs/tags/1.0.0".to_string(), "refs/tags/2.0.0".to_string()];
        let mut filter = RefFilter::default();

        filter.hide_all(&tags);
        assert!(!filter.shows("refs/tags/1.0.0"));
        assert!(!filter.shows("refs/tags/2.0.0"));
        assert!(filter.shows("refs/heads/main"));

        filter.show_all(&tags);
        assert!(!filter.is_active());

        filter.toggle_solo("refs/heads/main");
        filter.toggle_solo("refs/tags/1.0.0");
        filter.hide_all(&tags);
        assert!(!filter.shows("refs/tags/1.0.0"));
        assert!(filter.shows("refs/heads/main"));

        filter.show_all(&tags);
        assert!(filter.shows("refs/tags/1.0.0"));
        assert!(filter.shows("refs/tags/2.0.0"));
        assert!(filter.shows("refs/heads/main"));
        assert!(!filter.shows("refs/heads/topic"));

        filter.toggle_solo("refs/heads/main");
        filter.hide_all(&tags);
        assert!(filter.solo.is_empty());
        assert!(!filter.shows("refs/tags/1.0.0"));
        assert!(filter.shows("refs/heads/main"));
    }

    #[test]
    fn leaves_hidden_branches_out_of_the_history() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a", "First");
        test.git(&["checkout", "--quiet", "-b", "topic"]);
        test.commit_file("b.txt", "b", "Topic work");
        test.git(&["checkout", "--quiet", "main"]);
        let summaries = |snapshot: &Snapshot| -> Vec<String> {
            snapshot
                .rows
                .iter()
                .filter_map(HistoryRow::commit)
                .map(|commit| commit.summary.to_string())
                .collect()
        };
        let mut filter = RefFilter::default();

        filter.toggle_hidden("refs/heads/topic");
        let hidden = Snapshot::load(&test.repository, 100, filter.clone()).unwrap();
        assert_eq!(summaries(&hidden), vec!["First"]);
        assert_eq!(hidden.references.branches.len(), 2);
        assert_eq!(hidden.revisions(), vec!["HEAD", "refs/heads/main"]);

        filter.toggle_solo("refs/heads/topic");
        let solo = Snapshot::load(&test.repository, 100, filter.clone()).unwrap();
        assert_eq!(summaries(&solo), vec!["Topic work", "First"]);
        assert_eq!(label_names(&solo.rows[1]), vec!["main"]);

        filter.toggle_hidden("refs/heads/main");
        let current = Snapshot::load(&test.repository, 100, filter).unwrap();
        assert_eq!(label_names(&current.rows[1]), vec!["main"]);
    }

    #[test]
    fn tells_whether_a_commit_is_an_ancestor_of_another_through_every_parent() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a", "First");
        test.git(&["checkout", "--quiet", "-b", "topic"]);
        let topic = test.commit_file("b.txt", "b", "Topic work");
        test.git(&["checkout", "--quiet", "main"]);
        let main = test.commit_file("c.txt", "c", "Main work");
        test.git(&["merge", "--quiet", "--no-ff", "--no-edit", "topic"]);
        let merge = test.repository.head_id().unwrap();

        let snapshot = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();

        assert!(snapshot.is_ancestor(&topic, &merge));
        assert!(snapshot.is_ancestor(&first, &merge));
        assert!(snapshot.is_ancestor(&merge, &merge));
        assert!(!snapshot.is_ancestor(&main, &topic));
        assert!(!snapshot.is_ancestor(&merge, &first));
    }

    #[test]
    fn limits_the_number_of_commits() {
        let test = TestRepository::new();
        for index in 0..5 {
            test.commit_file("file.txt", &index.to_string(), &format!("Commit {index}"));
        }

        let snapshot = Snapshot::load(&test.repository, 3, RefFilter::default()).unwrap();

        assert_eq!(snapshot.rows.len(), 3);
        assert!(snapshot.has_more);
    }

    #[test]
    fn loads_an_empty_repository() {
        let test = TestRepository::new();

        let snapshot = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();

        assert_eq!(snapshot.head, Some(Head::Unborn("main".to_string())));
        assert!(snapshot.rows.is_empty());
        assert_eq!(snapshot.head_id, None);
    }

    #[test]
    fn shows_stashes_as_single_rows() {
        let test = TestRepository::new();
        test.commit_file("README.md", "one", "First commit");
        test.write("README.md", "changed");
        test.write("untracked.txt", "new");
        test.git(&[
            "stash",
            "push",
            "--quiet",
            "--include-untracked",
            "-m",
            "Work in progress",
        ]);

        let snapshot = Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();

        assert_eq!(snapshot.rows.len(), 2);
        assert!(matches!(
            &snapshot.rows[0],
            HistoryRow::Stash { stash, .. } if stash.message.ends_with("Work in progress")
        ));
        assert_eq!(snapshot.lane_count, 1);
    }

    fn generate_history(test: &TestRepository) -> Vec<String> {
        let branches = ["main", "one", "two", "three", "four"];
        let mut seed: u64 = 7;
        let mut pick = |bound: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % bound
        };
        let mut ids = Vec::new();
        commit_at(test, "main.txt", "Base", "1767225600 +0000");
        for branch in &branches[1..] {
            test.git(&["branch", branch]);
        }
        for step in 0..48 {
            let skew = if pick(4) == 0 { 5400 } else { 0 };
            let time = format!("{} +0000", 1_767_229_200 + step * 60 - skew);
            let branch = branches[pick(branches.len())];
            let other = branches[pick(branches.len())];
            let third = branches[pick(branches.len())];
            test.git(&["checkout", "--quiet", branch]);
            match pick(6) {
                0 if other != branch => {
                    let merge = ["merge", "--quiet", "--no-ff", "--no-edit", other];
                    git_at(test, &time, &merge);
                }
                1 if other != branch && third != branch && third != other => {
                    let octopus = ["merge", "--quiet", "--no-ff", "--no-edit", other, third];
                    git_at(test, &time, &octopus);
                }
                _ => commit_at(
                    test,
                    &format!("{branch}.txt"),
                    &format!("{branch} {step}"),
                    &time,
                ),
            }
            ids.push(test.repository.head_id().unwrap());
        }
        test.git(&["checkout", "--quiet", "main"]);
        test.git(&["tag", "1.0.0", &ids[20]]);
        test.write("main.txt", "draft");
        test.write("untracked.txt", "new");
        test.git(&["stash", "push", "--quiet", "--include-untracked"]);
        ids
    }

    fn assert_pages_match_full_loads(test: &TestRepository, filter: &RefFilter) -> usize {
        let full = |limit| Snapshot::load(&test.repository, limit, filter.clone()).unwrap();
        let mut deepest = 0;
        for page in [2, 5, 13] {
            let mut limit = page;
            let mut snapshot = full(limit);
            while snapshot.has_more {
                limit += page;
                snapshot = snapshot
                    .reload(&test.repository, limit, filter.clone())
                    .unwrap();
                assert_eq!(snapshot, full(limit), "page {page}, limit {limit}");
            }
            let beyond = snapshot
                .reload(&test.repository, limit + page, filter.clone())
                .unwrap();
            assert!(Arc::ptr_eq(&beyond.rows, &snapshot.rows));
            assert_eq!(beyond, full(limit + page));
            deepest = deepest.max(snapshot.rows.len());
        }
        deepest
    }

    #[test]
    fn loads_the_history_page_by_page_as_a_full_load_would() {
        let test = TestRepository::new();
        let ids = generate_history(&test);
        let all = RefFilter::default();
        let mut hidden = RefFilter::default();
        hidden.toggle_hidden("refs/heads/two");
        let mut solo = RefFilter::default();
        solo.toggle_solo("refs/heads/three");

        let loaded = Snapshot::load(&test.repository, 1000, all.clone()).unwrap();
        assert!(loaded.graph.iter().any(|row| row.outgoing().count() > 2));
        assert!(loaded.lane_count > 2);
        assert!(matches!(loaded.rows[0], HistoryRow::Stash { .. }));

        assert_eq!(
            assert_pages_match_full_loads(&test, &all),
            loaded.rows.len()
        );
        assert_pages_match_full_loads(&test, &hidden);
        assert_pages_match_full_loads(&test, &solo);
        test.write("notes.txt", "draft");
        assert_pages_match_full_loads(&test, &all);
        test.git(&["checkout", "--quiet", "--detach", &ids[3]]);
        assert_pages_match_full_loads(&test, &all);
        test.git(&["checkout", "--quiet", "--detach", &ids[40]]);
        assert_pages_match_full_loads(&test, &hidden);
    }

    #[test]
    fn shares_each_id_and_identity_across_the_loaded_pages() {
        let test = TestRepository::new();
        generate_history(&test);
        let all = RefFilter::default();
        let mut limit = 3;
        let mut snapshot = Snapshot::load(&test.repository, limit, all.clone()).unwrap();
        while snapshot.has_more {
            limit += 3;
            snapshot = snapshot
                .reload(&test.repository, limit, all.clone())
                .unwrap();
        }
        let commits: Vec<&Commit> = snapshot
            .rows
            .iter()
            .filter_map(HistoryRow::commit)
            .collect();
        let ids: HashMap<&str, &Arc<str>> = commits
            .iter()
            .map(|commit| (&*commit.id, &commit.id))
            .collect();
        let mut identities: HashMap<&str, &Arc<str>> = HashMap::new();
        let mut shared_parents = 0;

        assert!(commits.len() > 40);
        for commit in &commits {
            for parent in &commit.parents {
                if let Some(id) = ids.get(&**parent) {
                    assert!(Arc::ptr_eq(parent, id), "parent {parent}");
                    shared_parents += 1;
                }
            }
            for identity in [
                &commit.author_name,
                &commit.author_email,
                &commit.committer_name,
                &commit.committer_email,
            ] {
                let first = *identities.entry(identity).or_insert(identity);
                assert!(Arc::ptr_eq(identity, first), "identity {identity}");
            }
        }
        assert!(shared_parents >= commits.len() - 1);
    }

    #[test]
    fn appends_the_next_page_until_the_history_or_the_working_tree_changes() {
        let test = TestRepository::new();
        let ids = generate_history(&test);
        let all = RefFilter::default();
        let summary = |snapshot: &Snapshot, index: usize| -> String {
            snapshot.rows[index].commit().unwrap().summary.to_string()
        };
        let mut first = Snapshot::load(&test.repository, 4, all.clone()).unwrap();
        let fresh = |limit| Snapshot::load(&test.repository, limit, all.clone()).unwrap();
        let original = summary(&first, 1);
        if let HistoryRow::Commit { commit, .. } = &mut Arc::make_mut(&mut first.rows)[1] {
            commit.summary = "known".into();
        }
        let row = &mut Arc::make_mut(&mut first.graph)[1];
        *row = GraphRow::new(row.lane(), &[42], &[], &[]);

        let next = first.reload(&test.repository, 8, all.clone()).unwrap();
        assert_eq!(summary(&next, 1), "known");
        assert!(next.graph[1].passing().eq([42]));
        assert_eq!(next.rows[2..], fresh(8).rows[2..]);
        assert_eq!(next.graph[2..], fresh(8).graph[2..]);
        assert_eq!(next.lanes, fresh(8).lanes);

        test.write("main.txt", "edited");
        let edited = next.reload(&test.repository, 12, all.clone()).unwrap();
        assert!(edited.has_working_tree_row());
        assert_eq!(summary(&edited, 2), "known");
        assert_eq!(edited.graph, fresh(12).graph);

        test.git(&["branch", "moved", &ids[0]]);
        let moved = edited.reload(&test.repository, 16, all.clone()).unwrap();
        assert_eq!(summary(&moved, 2), original);
        assert_eq!(moved, fresh(16));
    }
}
