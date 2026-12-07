use std::collections::{BTreeSet, HashSet};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::branch::ResetMode;
use super::command::{GitCommand, excluded_pathspec, literal_pathspec};
use super::error::{GitError, GitResult};
use super::model::{ChangeKind, FileChange, WorkingStatus};
use super::repository::Repository;
use super::status::parse_status;

const WHOLE_WORK_TREE: &str = ":/";
const DISCARD_STASH_MESSAGE: &str = "GitKrab discarded changes";
const KEPT_STASH_MESSAGE: &str = "Changes GitKrab could not put back";
const INDEX_FILE_VARIABLE: &str = "GIT_INDEX_FILE";
const SUBMODULE_MODE: &str = "160000 ";
const ADD_OR_REMOVE: [&str; 2] = ["--add", "--remove"];
const LINE_BREAKS: [char; 2] = ['\n', '\r'];
const PATTERN_SPECIAL_CHARACTERS: [char; 5] = ['\\', '*', '?', '[', ']'];

static NEXT_SNAPSHOT_INDEX: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscardSnapshot {
    pub tracked: Option<String>,
    pub tracked_after: Option<String>,
    pub untracked: Option<String>,
}

impl DiscardSnapshot {
    pub fn is_empty(&self) -> bool {
        self.tracked.is_none() && self.untracked.is_none()
    }
}

impl Repository {
    pub fn has_commits(&self) -> bool {
        self.git()
            .args(["rev-parse", "--quiet", "--verify", "HEAD"])
            .run()
            .is_ok()
    }

    pub fn has_staged_changes(&self) -> GitResult<bool> {
        let staged = self
            .git()
            .args(["diff", "--cached", "--name-only", "-z"])
            .output()?;
        Ok(!staged.is_empty())
    }

    pub fn stage(&self, paths: &[String]) -> GitResult<()> {
        self.add_shown_changes().literal_paths(paths).run()
    }

    pub fn stage_all(&self) -> GitResult<()> {
        self.add_shown_changes().run()
    }

    fn add_shown_changes(&self) -> GitCommand {
        let files = if self.hides_untracked_files() {
            "--update"
        } else {
            "--all"
        };
        self.git().args(["add", files])
    }

    pub fn unstage(&self, paths: &[String]) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let tracked = self.tracked_changes()?;
        let rename_sources = tracked.staged.iter().filter_map(|change| {
            let old_path = change
                .old_path
                .as_deref()
                .filter(|_| change.kind == ChangeKind::Renamed)?;
            Some(if is_within(&change.path, paths) {
                literal_pathspec(old_path)
            } else {
                excluded_pathspec(old_path)
            })
        });
        let pathspecs = paths
            .iter()
            .map(|path| literal_pathspec(path))
            .chain(rename_sources)
            .collect();
        self.unstage_pathspecs(pathspecs, &tracked.conflicted)
    }

    pub fn unstage_all(&self) -> GitResult<()> {
        let conflicted = self.tracked_changes()?.conflicted;
        self.unstage_pathspecs(vec![WHOLE_WORK_TREE.to_string()], &conflicted)
    }

    fn unstage_pathspecs(
        &self,
        mut pathspecs: Vec<String>,
        conflicted: &[FileChange],
    ) -> GitResult<()> {
        pathspecs.extend(
            conflicted
                .iter()
                .map(|change| excluded_pathspec(&change.path)),
        );
        self.git()
            .args(["reset", "--quiet"])
            .pathspecs_from_input(&pathspecs)
            .run()
    }

    fn tracked_changes(&self) -> GitResult<WorkingStatus> {
        let output = self
            .git()
            .args(["status", "--porcelain=v2", "-z", "--untracked-files=no"])
            .text()?;
        Ok(parse_status(&output).status)
    }

    pub fn discard(&self, changes: &[FileChange]) -> GitResult<DiscardSnapshot> {
        if !self.has_commits() {
            self.discard_without_snapshot(changes)?;
            return Ok(DiscardSnapshot::default());
        }
        let (new_entries, tracked) = new_and_tracked_paths(changes);
        let new_files: Vec<&str> = new_entries
            .iter()
            .copied()
            .filter(|path| !is_folder_entry(path))
            .collect();
        if let Some(parent) = tracked
            .iter()
            .find_map(|path| self.non_folder_parent_of(path))
        {
            return Err(GitError::Io(format!(
                "Discarding these changes would delete {parent}, which now stands where a folder was"
            )));
        }
        if let Some(submodule) = self.first_submodule_among(&tracked)? {
            return Err(GitError::Io(format!(
                "{submodule} is a submodule, use Update in the Submodules section to bring it back to its recorded commit"
            )));
        }
        let before = self.snapshot_into_tree(&ADD_OR_REMOVE, &tracked)?;
        let untracked = self.snapshot_into_tree(&["--add"], &new_files)?;
        if !tracked.is_empty() {
            self.git()
                .args(["restore", "--worktree"])
                .literal_paths(&tracked)
                .run()?;
        }
        let after = self.snapshot_into_tree(&ADD_OR_REMOVE, &tracked)?;
        let tracked_changed = before != after;
        let snapshot = DiscardSnapshot {
            tracked: before.filter(|_| tracked_changed),
            tracked_after: after.filter(|_| tracked_changed),
            untracked,
        };
        let intent_to_add = intent_to_add_paths(changes);
        if !intent_to_add.is_empty() {
            self.git()
                .args(["update-index", "--force-remove", "--"])
                .args(&intent_to_add)
                .run()?;
        }
        for path in new_entries {
            self.delete_with_emptied_folders(path)?;
        }
        Ok(snapshot)
    }

    pub fn restore_discarded(
        &self,
        snapshot: &DiscardSnapshot,
        changes: &[FileChange],
    ) -> GitResult<()> {
        let (mut new_files, tracked) = new_and_tracked_paths(changes);
        new_files.retain(|path| !is_folder_entry(path));
        let nothing_tracked = HashSet::new();
        let tracked_edited = snapshot.tracked.is_some()
            && self.snapshot_into_tree(&ADD_OR_REMOVE, &tracked)? != snapshot.tracked_after;
        let new_files_replaced = snapshot.untracked.is_some()
            && new_files
                .iter()
                .any(|path| self.untracked_entry_at(path, &nothing_tracked).is_some());
        if tracked_edited || new_files_replaced {
            return Err(GitError::Io(
                "These files changed since they were discarded, undoing would overwrite them"
                    .to_string(),
            ));
        }
        if let (Some(before), Some(after)) = (&snapshot.tracked, &snapshot.tracked_after) {
            let changed = self
                .git()
                .args(["diff-tree", "-r", "-z", "--name-only", before, after])
                .text()?;
            let changed: Vec<&str> = changed.split_terminator('\0').collect();
            self.restore_paths_from(before, &changed)?;
        }
        if let Some(new_files_tree) = &snapshot.untracked {
            self.restore_paths_from(new_files_tree, &new_files)?;
        }
        let intent_to_add = intent_to_add_paths(changes);
        if !intent_to_add.is_empty() {
            self.git()
                .args(["add", "--intent-to-add"])
                .literal_paths(&intent_to_add)
                .run()?;
        }
        Ok(())
    }

    fn first_submodule_among<'a>(&self, paths: &[&'a str]) -> GitResult<Option<&'a str>> {
        if paths.is_empty() {
            return Ok(None);
        }
        let entries = self
            .git()
            .args(["ls-files", "--stage", "-z"])
            .literal_paths(paths)
            .text()?;
        let submodules: HashSet<&str> = entries
            .split('\0')
            .filter_map(|entry| {
                let (description, path) = entry.split_once('\t')?;
                description.starts_with(SUBMODULE_MODE).then_some(path)
            })
            .collect();
        Ok(paths.iter().copied().find(|path| submodules.contains(path)))
    }

    fn restore_paths_from(&self, source: &str, paths: &[&str]) -> GitResult<()> {
        self.git()
            .args(["restore", "--worktree"])
            .arg(format!("--source={source}"))
            .literal_paths(paths)
            .run()
    }

    pub fn discard_all(&self) -> GitResult<Option<String>> {
        let hides_untracked_files = self.hides_untracked_files();
        if !self.has_commits() {
            if hides_untracked_files {
                self.git()
                    .args(["rm", "-r", "--force", "--quiet", "--ignore-unmatch"])
                    .args(["--", WHOLE_WORK_TREE])
                    .run()?;
            } else {
                self.unstage_all()?;
                self.delete_untracked_entries()?;
            }
            return Ok(None);
        }
        let options: &[&str] = if hides_untracked_files {
            &[]
        } else {
            &["--include-untracked"]
        };
        let snapshot = self.snapshot_into_dropped_stash(options)?;
        if !hides_untracked_files {
            self.delete_untracked_entries()?;
        }
        Ok(snapshot)
    }

    fn delete_untracked_entries(&self) -> GitResult<()> {
        self.git()
            .args(["clean", "--force", "--force", "-d", "--quiet"])
            .run()
    }

    pub fn snapshot_changes_overwritten_by(&self, commit: &str) -> GitResult<DiscardSnapshot> {
        let untracked = self.snapshot_untracked_files_in_the_way_of(commit)?;
        let stash_before = self.stash_tip();
        match self.snapshot_into_dropped_stash(&[]) {
            Ok(tracked) => Ok(DiscardSnapshot {
                tracked,
                tracked_after: None,
                untracked,
            }),
            Err(error) if self.stash_tip() == stash_before => Err(error),
            Err(error) => Err(
                match self.keep_in_stash_list(&DiscardSnapshot {
                    tracked: None,
                    tracked_after: None,
                    untracked,
                }) {
                    Ok(()) => error,
                    Err(kept) => GitError::Io(format!("{error}\n{kept}")),
                },
            ),
        }
    }

    pub fn put_back_after_failed_hard_reset(
        &self,
        head: &str,
        snapshot: &DiscardSnapshot,
    ) -> GitResult<()> {
        if self.reset(head, ResetMode::Hard).is_err() {
            return self.keep_in_stash_list(snapshot);
        }
        let unrestored = DiscardSnapshot {
            tracked: snapshot
                .tracked
                .clone()
                .filter(|tracked| self.restore_snapshot(tracked).is_err()),
            tracked_after: None,
            untracked: snapshot
                .untracked
                .clone()
                .filter(|untracked| self.apply_snapshot(untracked, false).is_err()),
        };
        self.keep_in_stash_list(&unrestored)
    }

    pub fn put_back_after_undoing_hard_reset(
        &self,
        reset_to: &str,
        snapshot: &DiscardSnapshot,
    ) -> GitResult<()> {
        if let Some(tracked) = &snapshot.tracked
            && let Err(error) = self.restore_snapshot(tracked)
        {
            return match self.reset_keeping_changes(reset_to) {
                Ok(()) => Err(error),
                Err(_) => self.keep_in_stash_list(snapshot),
            };
        }
        self.keep_in_stash_list(&DiscardSnapshot {
            tracked: None,
            tracked_after: None,
            untracked: snapshot
                .untracked
                .clone()
                .filter(|untracked| self.apply_snapshot(untracked, false).is_err()),
        })
    }

    fn keep_in_stash_list(&self, snapshot: &DiscardSnapshot) -> GitResult<()> {
        for part in snapshot.tracked.iter().chain(&snapshot.untracked) {
            self.git()
                .args(["stash", "store", "--quiet", "--message", KEPT_STASH_MESSAGE])
                .arg(part)
                .run()?;
        }
        if snapshot.is_empty() {
            Ok(())
        } else {
            Err(GitError::Io(
                "The local changes that could not be put back are kept in the stash list"
                    .to_string(),
            ))
        }
    }

    pub fn restore_snapshot(&self, snapshot: &str) -> GitResult<()> {
        self.apply_snapshot(snapshot, true)
    }

    fn apply_snapshot(&self, snapshot: &str, with_index: bool) -> GitResult<()> {
        let command = self.git().args(["stash", "apply", "--quiet"]);
        let command = if with_index {
            command.arg("--index")
        } else {
            command
        };
        command.arg(snapshot).run()
    }

    pub fn commit(&self, message: &str, amended: Option<&str>) -> GitResult<()> {
        let command = self.git().args(["commit", "--quiet", "--file", "-"]);
        let command = match amended {
            Some(amended) if self.head_id().as_deref() != Some(amended) => {
                return Err(GitError::Io(
                    "The last commit changed since Amend was ticked, so nothing was amended"
                        .to_string(),
                ));
            }
            Some(_) => command.args(["--amend", "--allow-empty"]),
            None => command,
        };
        command.input(message).run()
    }

    pub fn head_message(&self) -> GitResult<String> {
        let message = self.git().args(["log", "-1", "--format=%B"]).text()?;
        Ok(message.trim_end().to_string())
    }

    pub fn amend_message(&self, message: &str) -> GitResult<()> {
        self.git()
            .args([
                "commit",
                "--quiet",
                "--amend",
                "--only",
                "--allow-empty",
                "--file",
                "-",
            ])
            .input(message)
            .run()
    }

    pub fn ignore(&self, path: &str) -> GitResult<()> {
        let pattern = ignore_pattern(path)?;
        let ignore_file = self.root().join(".gitignore");
        let content = match std::fs::read(&ignore_file) {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let mut addition = String::new();
        if content.last().is_some_and(|last| *last != b'\n') {
            addition.push('\n');
        }
        addition.push_str(&pattern);
        addition.push('\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(ignore_file)?
            .write_all(addition.as_bytes())?;
        Ok(())
    }

    fn discard_without_snapshot(&self, changes: &[FileChange]) -> GitResult<()> {
        for change in changes {
            if change.kind == ChangeKind::Untracked {
                self.delete_with_emptied_folders(&change.path)?;
            } else {
                self.git()
                    .args(["checkout", "--quiet"])
                    .literal_paths([&change.path])
                    .run()?;
            }
        }
        Ok(())
    }

    fn untracked_paths_in_the_way_of(
        &self,
        head: &str,
        commit: &str,
        tracked: &HashSet<&str>,
    ) -> GitResult<Vec<String>> {
        let changed = self.git().args(["ls-files", "-z", "--modified"]).text()?;
        let changed: HashSet<&str> = changed.split('\0').collect();
        let head_listing = self.git().args(["ls-tree", "-r", "-z", head]).text()?;
        let head_files: HashSet<&str> = blob_paths(&head_listing).collect();
        let commit_listing = self.git().args(["ls-tree", "-r", "-z", commit]).text()?;
        let mut in_the_way = BTreeSet::new();
        for path in head_files
            .iter()
            .copied()
            .chain(blob_paths(&commit_listing))
        {
            if tracked.contains(path) && !changed.contains(path) {
                continue;
            }
            let kept_by_the_tracked_snapshot = head_files.contains(path)
                && !tracked.contains(path)
                && std::fs::symlink_metadata(self.root().join(path))
                    .is_ok_and(|metadata| !metadata.is_dir());
            if kept_by_the_tracked_snapshot {
                continue;
            }
            if let Some(occupied) = self.untracked_entry_at(path, tracked) {
                in_the_way.insert(occupied);
            }
        }
        Ok(in_the_way.into_iter().collect())
    }

    fn untracked_entry_at(&self, path: &str, tracked: &HashSet<&str>) -> Option<String> {
        if let Some(parent) = self.non_folder_parent_of(path) {
            return (!tracked.contains(parent)).then(|| parent.to_string());
        }
        let metadata = std::fs::symlink_metadata(self.root().join(path)).ok()?;
        (metadata.is_dir() || !tracked.contains(path)).then(|| path.to_string())
    }

    fn non_folder_parent_of<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.match_indices('/')
            .map(|(end, _)| &path[..end])
            .find(|parent| {
                std::fs::symlink_metadata(self.root().join(parent))
                    .is_ok_and(|metadata| !metadata.is_dir())
            })
    }

    fn temporary_index(&self) -> PathBuf {
        self.git_directory().join(format!(
            "gitkrab-snapshot-{}-{}.index",
            std::process::id(),
            NEXT_SNAPSHOT_INDEX.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn snapshot_into_tree(&self, options: &[&str], paths: &[&str]) -> GitResult<Option<String>> {
        if paths.is_empty() {
            return Ok(None);
        }
        let index = self.temporary_index();
        let index_file = index.to_string_lossy();
        let tree = self
            .git()
            .env(INDEX_FILE_VARIABLE, &index_file)
            .arg("update-index")
            .args(options)
            .arg("--")
            .args(paths)
            .run()
            .and_then(|()| {
                self.git()
                    .env(INDEX_FILE_VARIABLE, &index_file)
                    .arg("write-tree")
                    .text()
            });
        let _ = std::fs::remove_file(&index);
        Ok(Some(tree?.trim().to_string()))
    }

    fn snapshot_untracked_files_in_the_way_of(&self, commit: &str) -> GitResult<Option<String>> {
        let head = self.head_id().ok_or_else(|| {
            GitError::Io("The branch has no commit to keep the untracked files on".to_string())
        })?;
        let index = self.git().args(["ls-files", "-z"]).text()?;
        let tracked: HashSet<&str> = index.split('\0').collect();
        let in_the_way = self.untracked_paths_in_the_way_of(&head, commit, &tracked)?;
        if in_the_way.is_empty() {
            return Ok(None);
        }
        let snapshot_index = self.temporary_index();
        let trees = self.write_untracked_trees(
            &snapshot_index.to_string_lossy(),
            &head,
            &in_the_way,
            &tracked,
        );
        let _ = std::fs::remove_file(&snapshot_index);
        match trees? {
            Some((untracked_tree, work_tree)) => self
                .untracked_stash(&head, &untracked_tree, &work_tree)
                .map(Some),
            None => Ok(None),
        }
    }

    fn write_untracked_trees(
        &self,
        index_file: &str,
        head: &str,
        paths: &[String],
        tracked: &HashSet<&str>,
    ) -> GitResult<Option<(String, String)>> {
        let in_snapshot = || self.git().env(INDEX_FILE_VARIABLE, index_file);
        let pathspecs: Vec<String> = paths.iter().map(|path| literal_pathspec(path)).collect();
        in_snapshot()
            .args(["add", "--force"])
            .pathspecs_from_input(&pathspecs)
            .run()?;
        let added = in_snapshot().args(["ls-files", "-z"]).text()?;
        let (already_tracked, untracked): (Vec<&str>, Vec<&str>) = added
            .split('\0')
            .filter(|path| !path.is_empty())
            .partition(|path| tracked.contains(path));
        if untracked.is_empty() {
            return Ok(None);
        }
        if !already_tracked.is_empty() {
            in_snapshot()
                .args(["update-index", "--force-remove", "-z", "--stdin"])
                .input(already_tracked.join("\0"))
                .run()?;
        }
        let untracked_tree = in_snapshot().arg("write-tree").text()?.trim().to_string();
        let replaced_by_folders: BTreeSet<&str> = untracked
            .iter()
            .flat_map(|path| path.match_indices('/').map(|(end, _)| &path[..end]))
            .filter(|folder| tracked.contains(folder))
            .collect();
        if replaced_by_folders.is_empty() {
            return Ok(Some((untracked_tree, format!("{head}^{{tree}}"))));
        }
        in_snapshot().args(["read-tree", head]).run()?;
        in_snapshot()
            .args(["update-index", "--force-remove", "-z", "--stdin"])
            .input(Vec::from_iter(replaced_by_folders).join("\0"))
            .run()?;
        let work_tree = in_snapshot().arg("write-tree").text()?.trim().to_string();
        Ok(Some((untracked_tree, work_tree)))
    }

    fn untracked_stash(
        &self,
        head: &str,
        untracked_tree: &str,
        work_tree: &str,
    ) -> GitResult<String> {
        let head_tree = format!("{head}^{{tree}}");
        let index = self.snapshot_commit(&head_tree, &[head])?;
        let untracked = self.snapshot_commit(untracked_tree, &[])?;
        self.snapshot_commit(work_tree, &[head, &index, &untracked])
    }

    fn snapshot_commit(&self, tree: &str, parents: &[&str]) -> GitResult<String> {
        let command = self
            .git()
            .args(["commit-tree", "-m", DISCARD_STASH_MESSAGE]);
        let command = parents
            .iter()
            .fold(command, |command, parent| command.args(["-p", parent]));
        Ok(command.arg(tree).text()?.trim().to_string())
    }

    fn delete_with_emptied_folders(&self, path: &str) -> GitResult<()> {
        let entry = path.trim_end_matches('/');
        let location = self.root().join(entry);
        if std::fs::symlink_metadata(&location).is_ok_and(|metadata| metadata.is_dir()) {
            std::fs::remove_dir_all(&location)?;
        } else {
            std::fs::remove_file(&location)?;
        }
        for (end, _) in entry.rmatch_indices('/') {
            if std::fs::remove_dir(self.root().join(&entry[..end])).is_err() {
                break;
            }
        }
        Ok(())
    }

    fn snapshot_into_dropped_stash(&self, options: &[&str]) -> GitResult<Option<String>> {
        let before = self.stash_tip();
        self.git()
            .args(["stash", "push", "--quiet"])
            .args(options)
            .args(["--message", DISCARD_STASH_MESSAGE])
            .run()?;
        let after = self.stash_tip();
        if after == before {
            return Ok(None);
        }
        self.git().args(["stash", "drop", "--quiet"]).run()?;
        Ok(after)
    }

    fn stash_tip(&self) -> Option<String> {
        self.git()
            .args(["rev-parse", "--quiet", "--verify", "refs/stash"])
            .text()
            .ok()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
    }
}

fn blob_paths(listing: &str) -> impl Iterator<Item = &str> {
    listing.split('\0').filter_map(|entry| {
        let (description, path) = entry.split_once('\t')?;
        (description.split(' ').nth(1) == Some("blob")).then_some(path)
    })
}

fn is_within(path: &str, chosen: &[String]) -> bool {
    chosen.iter().any(|chosen| {
        path.strip_prefix(chosen.trim_end_matches('/'))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

pub fn is_folder_entry(path: &str) -> bool {
    path.ends_with('/')
}

fn is_intent_to_add(change: &FileChange) -> bool {
    matches!(
        change.kind,
        ChangeKind::Added | ChangeKind::Renamed | ChangeKind::Copied
    )
}

fn is_new_file(change: &FileChange) -> bool {
    change.kind == ChangeKind::Untracked || is_intent_to_add(change)
}

fn new_and_tracked_paths(changes: &[FileChange]) -> (Vec<&str>, Vec<&str>) {
    let mut new_files = Vec::new();
    let mut tracked = Vec::new();
    for change in changes {
        if is_new_file(change) {
            new_files.push(change.path.as_str());
        } else {
            tracked.push(change.path.as_str());
        }
    }
    (new_files, tracked)
}

fn intent_to_add_paths(changes: &[FileChange]) -> Vec<&str> {
    changes
        .iter()
        .filter(|change| is_intent_to_add(change))
        .map(|change| change.path.as_str())
        .collect()
}

fn ignore_pattern(path: &str) -> GitResult<String> {
    if path.contains(LINE_BREAKS) {
        return Err(GitError::Io(
            "A file with a line break in its name cannot be added to .gitignore".to_string(),
        ));
    }
    let name = path.trim_end_matches(' ');
    let mut pattern = String::from("/");
    for character in name.chars() {
        if PATTERN_SPECIAL_CHARACTERS.contains(&character) {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern.push_str(&"\\ ".repeat(path.len() - name.len()));
    Ok(pattern)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::git::{PendingOperation, StatusReport};

    fn status(test: &TestRepository) -> WorkingStatus {
        let StatusReport { status, .. } = test.repository.status().unwrap();
        status
    }

    fn paths(changes: &[FileChange]) -> Vec<&str> {
        changes.iter().map(|change| change.path.as_str()).collect()
    }

    fn repository_with_changes() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.commit_file("b.txt", "b\n", "Second");
        test.write("a.txt", "a changed\n");
        test.write("b.txt", "b changed\n");
        test.write("new.txt", "new\n");
        test
    }

    #[test]
    fn stages_and_unstages_files() {
        let test = repository_with_changes();

        test.repository
            .stage(&["a.txt".to_string(), "new.txt".to_string()])
            .unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["a.txt", "new.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["b.txt"]);

        test.repository.unstage(&["new.txt".to_string()]).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);

        test.repository.stage_all().unwrap();
        assert_eq!(status(&test).staged.len(), 3);
        test.repository.unstage_all().unwrap();
        assert!(status(&test).staged.is_empty());
        assert_eq!(status(&test).unstaged.len(), 3);
    }

    fn repository_with_a_staged_rename() -> TestRepository {
        let test = TestRepository::new();
        test.write("old/a.txt", "a\n");
        test.commit_file("old/b.txt", "b\n", "First");
        std::fs::create_dir(test.repository.root().join("new")).unwrap();
        test.git(&["mv", "old/a.txt", "new/a.txt"]);
        test.write("old/b.txt", "b changed\n");
        test.repository.stage(&["old/b.txt".to_string()]).unwrap();
        let staged = status(&test).staged;
        assert_eq!(staged[0].kind, ChangeKind::Renamed);
        assert_eq!(staged[0].old_path.as_deref(), Some("old/a.txt"));
        test
    }

    #[test]
    fn unstages_both_paths_of_a_renamed_file() {
        for unstaged in ["new/a.txt", "new"] {
            let test = repository_with_a_staged_rename();

            test.repository.unstage(&[unstaged.to_string()]).unwrap();

            assert_eq!(paths(&status(&test).staged), vec!["old/b.txt"]);
            let kinds: Vec<(String, ChangeKind)> = status(&test)
                .unstaged
                .into_iter()
                .map(|change| (change.path, change.kind))
                .collect();
            assert_eq!(
                kinds,
                vec![
                    ("new/a.txt".to_string(), ChangeKind::Untracked),
                    ("old/a.txt".to_string(), ChangeKind::Deleted),
                ]
            );
        }
    }

    #[test]
    fn unstaging_the_former_folder_of_a_renamed_file_keeps_the_rename_staged() {
        let test = repository_with_a_staged_rename();
        let rename = status(&test).staged[0].clone();

        test.repository.unstage(&["old".to_string()]).unwrap();

        assert_eq!(status(&test).staged, vec![rename]);
        assert_eq!(paths(&status(&test).unstaged), vec!["old/b.txt"]);
    }

    fn merge_with_conflicts_next_to_merged_files() -> TestRepository {
        let test = TestRepository::new();
        let feature_files = ["merged.txt", "src/merged.txt", "src/conflict.txt"];
        for path in feature_files {
            test.write(path, "base\n");
        }
        test.commit_file("conflict.txt", "base\n", "Base");
        test.git(&["checkout", "--quiet", "-b", "feature"]);
        for path in feature_files {
            test.write(path, "incoming\n");
        }
        test.commit_file("conflict.txt", "incoming\n", "Incoming");
        test.git(&["checkout", "--quiet", "main"]);
        test.write("src/conflict.txt", "current\n");
        test.commit_file("conflict.txt", "current\n", "Current");
        assert!(test.repository.merge("feature", true).is_err());
        test
    }

    #[test]
    fn unstaging_everything_keeps_the_pending_merge_and_its_conflicts() {
        let test = merge_with_conflicts_next_to_merged_files();
        let conflicted = status(&test).conflicted;
        assert_eq!(paths(&conflicted), vec!["conflict.txt", "src/conflict.txt"]);
        assert_eq!(
            paths(&status(&test).staged),
            vec!["merged.txt", "src/merged.txt"]
        );

        test.repository.unstage_all().unwrap();

        assert_eq!(
            test.repository.pending_operation(),
            Some(PendingOperation::Merge)
        );
        assert_eq!(status(&test).conflicted, conflicted);
        assert!(status(&test).staged.is_empty());
        assert_eq!(
            paths(&status(&test).unstaged),
            vec!["merged.txt", "src/merged.txt"]
        );
    }

    #[test]
    fn unstaging_a_folder_keeps_the_conflicts_inside_it() {
        let test = merge_with_conflicts_next_to_merged_files();
        let conflicted = status(&test).conflicted;

        test.repository.unstage(&["src".to_string()]).unwrap();

        assert_eq!(status(&test).conflicted, conflicted);
        assert_eq!(paths(&status(&test).staged), vec!["merged.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["src/merged.txt"]);
    }

    #[test]
    fn stages_and_unstages_before_the_first_commit() {
        let test = TestRepository::new();
        test.write("first.txt", "one\n");
        test.write("second.txt", "two\n");

        test.repository.stage_all().unwrap();
        assert_eq!(status(&test).staged.len(), 2);
        test.repository.unstage(&["first.txt".to_string()]).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["second.txt"]);
        test.repository.unstage_all().unwrap();
        assert!(status(&test).staged.is_empty());
        assert_eq!(test.read("first.txt"), "one\n");
    }

    #[test]
    fn unstages_files_edited_after_staging_before_the_first_commit() {
        let test = TestRepository::new();
        test.write("first.txt", "one\n");
        test.write("second.txt", "two\n");
        test.write("notes/third.txt", "three\n");
        test.repository.stage_all().unwrap();
        test.write("first.txt", "one, fixed\n");
        test.write("notes/third.txt", "three, fixed\n");

        test.repository.unstage(&["first.txt".to_string()]).unwrap();
        assert_eq!(
            paths(&status(&test).staged),
            vec!["notes/third.txt", "second.txt"]
        );
        assert_eq!(test.read("first.txt"), "one, fixed\n");

        test.repository.unstage_all().unwrap();
        assert!(status(&test).staged.is_empty());
        assert_eq!(status(&test).unstaged.len(), 3);
        assert_eq!(test.read("notes/third.txt"), "three, fixed\n");
    }

    #[test]
    fn discards_only_the_chosen_files_and_can_restore_them() {
        let test = repository_with_changes();
        let unstaged = status(&test).unstaged;
        let chosen: Vec<FileChange> = unstaged
            .into_iter()
            .filter(|change| change.path != "b.txt")
            .collect();

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert!(snapshot.tracked.is_some() && snapshot.untracked.is_some());
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("b.txt"), "b changed\n");
        assert!(!test.repository.root().join("new.txt").exists());
        assert!(test.repository.stashes().unwrap().is_empty());

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("a.txt"), "a changed\n");
        assert_eq!(test.read("new.txt"), "new\n");
        assert_eq!(test.read("b.txt"), "b changed\n");
    }

    #[test]
    fn restores_a_discard_next_to_staged_lines_without_a_conflict() {
        let test = TestRepository::new();
        test.commit_file("f.txt", "1\n2\n3\n4\n", "First");
        test.commit_file("gone.txt", "keep\n", "Second");
        test.write("f.txt", "1\ntwo\n3\n4\n");
        test.repository.stage(&["f.txt".to_string()]).unwrap();
        test.write("f.txt", "1\ntwo\nthree\n4\n");
        std::fs::remove_file(test.repository.root().join("gone.txt")).unwrap();
        let chosen = status(&test).unstaged;

        let snapshot = test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("f.txt"), "1\ntwo\n3\n4\n");
        assert_eq!(test.read("gone.txt"), "keep\n");

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("f.txt"), "1\ntwo\nthree\n4\n");
        assert!(!test.repository.root().join("gone.txt").exists());
        assert!(status(&test).conflicted.is_empty());
        assert_eq!(paths(&status(&test).staged), vec!["f.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["f.txt", "gone.txt"]);
    }

    #[test]
    fn refuses_to_restore_over_later_edits() {
        let test = repository_with_changes();
        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path == "a.txt")
            .collect();
        let snapshot = test.repository.discard(&chosen).unwrap();
        test.write("a.txt", "edited again\n");

        assert!(
            test.repository
                .restore_discarded(&snapshot, &chosen)
                .is_err()
        );
        assert_eq!(test.read("a.txt"), "edited again\n");
    }

    fn repository_with_line_endings_git_would_normalize() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("windows.txt", "one\r\ntwo\r\n", "Keep Windows line endings");
        test.write(".gitattributes", "*.txt text\n");
        test.git(&["add", ".gitattributes"]);
        test.git(&["commit", "--quiet", "--message", "Normalize text files"]);
        test
    }

    #[test]
    fn records_nothing_to_undo_when_a_discard_leaves_the_file_as_it_was() {
        let test = repository_with_line_endings_git_would_normalize();
        test.write("windows.txt", "one\r\ntwo\r\n");
        let chosen = status(&test).unstaged;
        assert_eq!(paths(&chosen), vec!["windows.txt"]);

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert!(snapshot.is_empty());
        assert_eq!(test.read("windows.txt"), "one\r\ntwo\r\n");
    }

    #[test]
    fn restores_a_discard_that_leaves_the_file_listed_as_changed() {
        let test = repository_with_line_endings_git_would_normalize();
        test.write("windows.txt", "one\ntwo\nthree\n");
        let chosen = status(&test).unstaged;

        let snapshot = test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("windows.txt"), "one\r\ntwo\r\n");
        assert_eq!(paths(&status(&test).unstaged), vec!["windows.txt"]);

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("windows.txt"), "one\ntwo\nthree\n");
    }

    #[test]
    fn undoing_a_discard_leaves_alone_the_files_it_did_not_change() {
        let test = repository_with_line_endings_git_would_normalize();
        test.write("notes.txt", "draft\n");
        test.git(&["add", "notes.txt"]);
        test.git(&["commit", "--quiet", "--message", "Add notes"]);
        test.write("windows.txt", "one\r\ntwo\r\n");
        test.write("notes.txt", "final\n");
        let chosen = status(&test).unstaged;
        assert_eq!(paths(&chosen), vec!["notes.txt", "windows.txt"]);

        let snapshot = test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("notes.txt"), "draft\n");

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("notes.txt"), "final\n");
        assert_eq!(test.read("windows.txt"), "one\r\ntwo\r\n");
    }

    #[test]
    fn discards_an_edit_that_brings_a_staged_file_back_to_its_last_commit() {
        let test = TestRepository::new();
        test.commit_file("f.txt", "original\n", "First");
        test.write("f.txt", "staged edit\n");
        test.repository.stage(&["f.txt".to_string()]).unwrap();
        test.write("f.txt", "original\n");
        let chosen = status(&test).unstaged;

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert_eq!(test.read("f.txt"), "staged edit\n");
        assert_eq!(test.git(&["show", ":f.txt"]), "staged edit\n");
        assert!(test.repository.stashes().unwrap().is_empty());
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("f.txt"), "original\n");
        assert_eq!(test.git(&["show", ":f.txt"]), "staged edit\n");
    }

    #[test]
    fn brings_back_a_staged_new_file_deleted_from_disk() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("build/new.txt", "new\n");
        test.repository
            .stage(&["build/new.txt".to_string()])
            .unwrap();
        std::fs::remove_dir_all(test.repository.root().join("build")).unwrap();
        let chosen = status(&test).unstaged;

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert_eq!(test.read("build/new.txt"), "new\n");
        assert_eq!(paths(&status(&test).staged), vec!["build/new.txt"]);
        assert!(status(&test).unstaged.is_empty());
        assert!(test.repository.stashes().unwrap().is_empty());
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert!(!test.repository.root().join("build").exists());
        assert_eq!(paths(&status(&test).staged), vec!["build/new.txt"]);
        assert_eq!(status(&test).unstaged, chosen);
    }

    #[test]
    fn discarding_an_untracked_copy_keeps_the_staged_deletion_of_its_path() {
        let test = TestRepository::new();
        test.write("secrets.env", "committed\n");
        test.commit_file("config.local", "committed\n", "First");
        test.git(&[
            "rm",
            "--quiet",
            "--cached",
            "--",
            "config.local",
            "secrets.env",
        ]);
        test.write("config.local", "local\n");
        let deletions = status(&test).staged;
        let chosen = status(&test).unstaged;

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert!(!test.repository.root().join("config.local").exists());
        assert!(!test.repository.root().join("secrets.env").exists());
        assert_eq!(status(&test).staged, deletions);
        assert!(status(&test).unstaged.is_empty());
        assert!(test.repository.stashes().unwrap().is_empty());
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("config.local"), "local\n");
        assert_eq!(test.read("secrets.env"), "committed\n");
        assert_eq!(status(&test).staged, deletions);
        assert_eq!(status(&test).unstaged, chosen);
    }

    #[test]
    fn discards_a_file_marked_as_intent_to_add() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("drafts/today/plan.txt", "plan\n");
        test.git(&["add", "--intent-to-add", "--", "drafts/today/plan.txt"]);
        let chosen = status(&test).unstaged;
        assert_eq!(chosen[0].kind, ChangeKind::Added);

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert!(!test.repository.root().join("drafts").exists());
        assert!(status(&test).is_clean());
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("drafts/today/plan.txt"), "plan\n");
        assert_eq!(status(&test).unstaged, chosen);
    }

    #[test]
    fn discards_a_file_marked_as_intent_to_add_that_git_pairs_with_a_deleted_file() {
        let test = TestRepository::new();
        test.commit_file("old.txt", "one\ntwo\nthree\n", "First");
        std::fs::remove_file(test.repository.root().join("old.txt")).unwrap();
        test.write("new.txt", "one\ntwo\nthree\nfour\n");
        test.git(&["add", "--intent-to-add", "--", "new.txt"]);
        let chosen = status(&test).unstaged;
        assert_eq!(paths(&chosen), vec!["new.txt"]);
        assert_eq!(chosen[0].kind, ChangeKind::Renamed);

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert!(!test.repository.root().join("new.txt").exists());
        assert_eq!(paths(&status(&test).unstaged), vec!["old.txt"]);
        assert!(status(&test).staged.is_empty());
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("new.txt"), "one\ntwo\nthree\nfour\n");
        assert_eq!(status(&test).unstaged, chosen);
    }

    #[test]
    fn refuses_to_discard_over_what_stands_in_the_way_of_a_deleted_file() {
        let test = TestRepository::new();
        test.write("docs/guide.txt", "guide\n");
        test.commit_file("tool", "tool\n", "First");
        std::fs::remove_dir_all(test.repository.root().join("docs")).unwrap();
        test.write("docs", "notes\n");
        std::fs::remove_file(test.repository.root().join("tool")).unwrap();
        test.write("tool/output.txt", "output\n");
        let deleted: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.kind == ChangeKind::Deleted)
            .collect();
        assert_eq!(paths(&deleted), vec!["docs/guide.txt", "tool"]);

        for change in deleted {
            assert!(test.repository.discard(&[change]).is_err());
        }

        assert_eq!(test.read("docs"), "notes\n");
        assert_eq!(test.read("tool/output.txt"), "output\n");
        assert!(test.repository.stashes().unwrap().is_empty());
    }

    #[test]
    fn refuses_to_discard_the_new_commits_of_a_submodule() {
        let dependency = TestRepository::new();
        let first = dependency.commit_file("lib.txt", "one\n", "First");
        dependency.commit_file("lib.txt", "two\n", "Second");
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let url = dependency.repository.root().display().to_string();
        test.git(&[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "--quiet",
            &url,
            "libs/dep",
        ]);
        test.git(&["-C", "libs/dep", "checkout", "--quiet", "--detach", &first]);
        test.git(&["add", "libs/dep"]);
        test.git(&["commit", "--quiet", "-m", "Add the dependency"]);
        test.git(&["-C", "libs/dep", "checkout", "--quiet", "--detach", "main"]);
        let changes = status(&test).unstaged;
        assert_eq!(paths(&changes), vec!["libs/dep"]);

        let error = test.repository.discard(&changes).unwrap_err();

        assert!(error.to_string().contains("libs/dep"), "{error}");
        assert_eq!(status(&test).unstaged, changes);
        assert_eq!(test.read("libs/dep/lib.txt"), "two\n");
    }

    #[test]
    fn undoing_the_discard_of_a_new_file_leaves_the_other_files_alone() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a1\n", "First");
        test.write("a.txt", "a2\n");
        test.repository.stage(&["a.txt".to_string()]).unwrap();
        test.write("junk.txt", "junk\n");
        let chosen = status(&test).unstaged;
        let snapshot = test.repository.discard(&chosen).unwrap();
        assert!(!test.repository.root().join("junk.txt").exists());
        test.write("a.txt", "a3\n");
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();

        assert_eq!(test.read("junk.txt"), "junk\n");
        assert_eq!(test.read("a.txt"), "a3\n");
        assert_eq!(test.git(&["show", ":a.txt"]), "a3\n");
        assert!(status(&test).conflicted.is_empty());
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["junk.txt"]);
    }

    #[test]
    fn refuses_to_restore_anything_over_files_created_since_the_discard() {
        let test = repository_with_changes();
        test.write("drafts/plan.txt", "plan\n");
        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path != "b.txt")
            .collect();
        let snapshot = test.repository.discard(&chosen).unwrap();
        test.write("drafts", "now a file\n");

        assert!(
            test.repository
                .restore_discarded(&snapshot, &chosen)
                .is_err()
        );
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("drafts"), "now a file\n");
        assert!(!test.repository.root().join("new.txt").exists());

        std::fs::remove_file(test.repository.root().join("drafts")).unwrap();
        test.write("new.txt", "written again\n");

        assert!(
            test.repository
                .restore_discarded(&snapshot, &chosen)
                .is_err()
        );
        assert_eq!(test.read("a.txt"), "a\n");
        assert_eq!(test.read("new.txt"), "written again\n");
        assert!(!test.repository.root().join("drafts").exists());
    }

    #[test]
    fn acts_only_on_the_named_file_when_its_name_looks_like_a_pattern() {
        let test = TestRepository::new();
        test.commit_file("file[1].txt", "one\n", "First");
        test.commit_file("file1.txt", "one\n", "Second");
        test.write("file[1].txt", "two\n");
        test.write("file1.txt", "two\n");
        let named = vec!["file[1].txt".to_string()];

        test.repository.stage(&named).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["file[1].txt"]);
        test.repository.stage_all().unwrap();
        test.repository.unstage(&named).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["file1.txt"]);
        test.repository.unstage_all().unwrap();

        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path == "file[1].txt")
            .collect();
        let snapshot = test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("file[1].txt"), "one\n");
        assert_eq!(test.read("file1.txt"), "two\n");

        test.write("file1.txt", "three\n");
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("file[1].txt"), "two\n");
        assert_eq!(test.read("file1.txt"), "three\n");
    }

    #[test]
    fn acts_only_on_the_named_file_before_the_first_commit() {
        let test = TestRepository::new();
        test.write("file[1].txt", "one\n");
        test.write("file1.txt", "one\n");
        test.repository.stage_all().unwrap();
        test.write("file[1].txt", "two\n");
        test.write("file1.txt", "two\n");
        let chosen: Vec<FileChange> = status(&test)
            .unstaged
            .into_iter()
            .filter(|change| change.path == "file[1].txt")
            .collect();

        test.repository.discard(&chosen).unwrap();
        assert_eq!(test.read("file[1].txt"), "one\n");
        assert_eq!(test.read("file1.txt"), "two\n");

        test.repository
            .unstage(&["file[1].txt".to_string()])
            .unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["file1.txt"]);
    }

    #[test]
    fn tells_whether_something_is_staged() {
        let test = TestRepository::new();
        test.write("first.txt", "first\n");
        assert!(!test.repository.has_staged_changes().unwrap());
        test.repository.stage(&["first.txt".to_string()]).unwrap();
        assert!(test.repository.has_staged_changes().unwrap());
        test.repository.commit("First", None).unwrap();
        assert!(!test.repository.has_staged_changes().unwrap());
    }

    fn add_nested_repository(test: &TestRepository, folder: &str) {
        let nested = test.repository.root().join(folder);
        std::fs::create_dir_all(&nested).unwrap();
        test.git(&["-C", folder, "init", "--quiet"]);
        test.write(&format!("{folder}/notes.txt"), "nested\n");
    }

    #[test]
    fn discards_a_folder_holding_its_own_repository() {
        let test = repository_with_changes();
        add_nested_repository(&test, "tools/chk");
        let chosen = status(&test).unstaged;
        assert!(paths(&chosen).contains(&"tools/chk/"));

        let snapshot = test.repository.discard(&chosen).unwrap();

        assert!(!test.repository.root().join("tools").exists());
        assert!(!test.repository.root().join("new.txt").exists());
        assert!(status(&test).is_clean());
        test.repository
            .restore_discarded(&snapshot, &chosen)
            .unwrap();
        assert_eq!(test.read("new.txt"), "new\n");
        assert_eq!(test.read("a.txt"), "a changed\n");
    }

    #[test]
    fn discards_everything_with_a_folder_holding_its_own_repository() {
        let test = repository_with_changes();
        add_nested_repository(&test, "chk");

        let snapshot = test.repository.discard_all().unwrap().unwrap();

        assert!(!test.repository.root().join("chk").exists());
        assert!(status(&test).is_clean());
        test.repository.restore_snapshot(&snapshot).unwrap();
        assert_eq!(test.read("new.txt"), "new\n");
        assert_eq!(test.read("b.txt"), "b changed\n");
    }

    #[test]
    fn discards_a_folder_holding_its_own_repository_before_the_first_commit() {
        let test = TestRepository::new();
        add_nested_repository(&test, "chk");
        test.write("draft.txt", "draft\n");

        test.repository.discard(&status(&test).unstaged).unwrap();
        assert!(!test.repository.root().join("chk").exists());

        add_nested_repository(&test, "chk");
        assert_eq!(test.repository.discard_all().unwrap(), None);
        assert!(!test.repository.root().join("chk").exists());
        assert!(status(&test).is_clean());
    }

    #[test]
    fn discarding_without_commits_leaves_no_snapshot() {
        let test = TestRepository::new();
        test.write("draft.txt", "draft\n");
        let chosen = status(&test).unstaged;

        assert!(test.repository.discard(&chosen).unwrap().is_empty());
        assert!(!test.repository.root().join("draft.txt").exists());
        test.write("again.txt", "again\n");
        assert_eq!(test.repository.discard_all().unwrap(), None);
    }

    #[test]
    fn discards_everything_without_commits_after_staged_files_changed() {
        let test = TestRepository::new();
        test.write("notes/plan.txt", "staged\n");
        test.git(&["add", "notes/plan.txt"]);
        test.write("notes/plan.txt", "edited after staging\n");
        test.write("draft.txt", "draft\n");

        assert_eq!(test.repository.discard_all().unwrap(), None);

        assert!(test.git(&["status", "--porcelain"]).is_empty());
        assert!(test.git(&["ls-files"]).is_empty());
        assert!(!test.repository.root().join("notes").exists());
        assert!(!test.repository.root().join("draft.txt").exists());
    }

    fn repository_hiding_untracked_files() -> TestRepository {
        let test = TestRepository::new();
        test.commit_file("config/app.toml", "debug = false\n", "Track the settings");
        test.git(&["config", "status.showUntrackedFiles", "no"]);
        test.write("config/app.toml", "debug = true\n");
        test.write("config/local.key", "private\n");
        test.write(".ssh/id_ed25519", "private\n");
        test
    }

    fn untracked_files(test: &TestRepository) -> Vec<String> {
        test.git(&["ls-files", "--others", "-z"])
            .split_terminator('\0')
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn stages_only_tracked_files_when_the_repository_hides_untracked_ones() {
        let test = repository_hiding_untracked_files();

        test.repository.stage(&["config".to_string()]).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["config/app.toml"]);
        test.repository.unstage_all().unwrap();
        test.repository.stage_all().unwrap();

        assert_eq!(paths(&status(&test).staged), vec!["config/app.toml"]);
        assert_eq!(
            untracked_files(&test),
            vec![".ssh/id_ed25519", "config/local.key"]
        );
    }

    #[test]
    fn discarding_everything_keeps_the_untracked_files_the_repository_hides() {
        let test = repository_hiding_untracked_files();

        let snapshot = test.repository.discard_all().unwrap().unwrap();

        assert_eq!(test.read("config/app.toml"), "debug = false\n");
        assert_eq!(
            untracked_files(&test),
            vec![".ssh/id_ed25519", "config/local.key"]
        );
        test.repository.restore_snapshot(&snapshot).unwrap();
        assert_eq!(test.read("config/app.toml"), "debug = true\n");
    }

    #[test]
    fn discarding_everything_without_commits_keeps_the_untracked_files_the_repository_hides() {
        let test = TestRepository::new();
        test.git(&["config", "status.showUntrackedFiles", "no"]);
        test.write("notes/plan.txt", "staged\n");
        test.git(&["add", "notes/plan.txt"]);
        test.write("notes/plan.txt", "edited after staging\n");
        test.write(".ssh/id_ed25519", "private\n");

        assert_eq!(test.repository.discard_all().unwrap(), None);

        assert!(test.git(&["ls-files"]).is_empty());
        assert!(!test.repository.root().join("notes").exists());
        assert_eq!(untracked_files(&test), vec![".ssh/id_ed25519"]);
    }

    #[test]
    fn discarding_keeps_what_is_staged() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();
        test.write("a.txt", "a changed twice\n");
        test.repository.stage(&["b.txt".to_string()]).unwrap();
        let unstaged = status(&test).unstaged;
        let chosen: Vec<FileChange> = unstaged
            .into_iter()
            .filter(|change| change.path == "a.txt")
            .collect();

        test.repository.discard(&chosen).unwrap();

        assert_eq!(test.read("a.txt"), "a changed\n");
        assert_eq!(paths(&status(&test).staged), vec!["a.txt", "b.txt"]);
        assert_eq!(paths(&status(&test).unstaged), vec!["new.txt"]);
    }

    #[test]
    fn discards_everything_and_can_restore_it() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();
        test.git(&["stash", "push", "--quiet", "--", "b.txt"]);
        test.write("b.txt", "b again\n");

        let snapshot = test.repository.discard_all().unwrap().unwrap();

        assert!(status(&test).is_clean());
        assert_eq!(test.repository.stashes().unwrap().len(), 1);

        test.repository.restore_snapshot(&snapshot).unwrap();
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
        assert_eq!(test.read("b.txt"), "b again\n");
        assert_eq!(test.read("new.txt"), "new\n");
    }

    #[test]
    fn discarding_nothing_leaves_existing_stashes_alone() {
        let test = repository_with_changes();
        test.git(&["stash", "push", "--quiet", "--include-untracked"]);

        let snapshot = test.repository.discard_all().unwrap();

        assert_eq!(snapshot, None);
        assert_eq!(test.repository.stashes().unwrap().len(), 1);
    }

    #[test]
    fn commits_with_the_identity_of_the_repository() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository
            .commit("Change a\n\nWith a longer explanation.", None)
            .unwrap();

        assert_eq!(
            test.git(&["log", "-1", "--format=%an <%ae>|%s|%b"]).trim(),
            "Ada Lovelace <ada@example.com>|Change a|With a longer explanation."
        );
        assert_eq!(paths(&status(&test).unstaged), vec!["b.txt", "new.txt"]);
        assert_eq!(
            test.repository.head_message().unwrap(),
            "Change a\n\nWith a longer explanation."
        );
    }

    #[test]
    fn amends_the_last_commit() {
        let test = repository_with_changes();
        let before = test.git(&["rev-list", "--count", "HEAD"]);
        let amended = test.git(&["rev-parse", "HEAD"]).trim().to_string();
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository
            .commit("Second, amended", Some(&amended))
            .unwrap();

        assert_eq!(test.git(&["rev-list", "--count", "HEAD"]), before);
        assert_eq!(test.repository.head_message().unwrap(), "Second, amended");
        assert!(test.git(&["show", "--stat", "--format="]).contains("a.txt"));
    }

    #[test]
    fn amends_nothing_once_another_commit_is_the_last_one() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let amended = test.commit_file("b.txt", "b\n", "Second");
        test.git(&["checkout", "--quiet", "-b", "other", &first]);
        test.write("a.txt", "a changed\n");
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        let error = test
            .repository
            .commit("Second, reworded", Some(&amended))
            .unwrap_err();

        assert!(error.to_string().contains("nothing was amended"), "{error}");
        assert_eq!(test.git(&["rev-parse", "HEAD"]).trim(), first);
        assert_eq!(test.repository.head_message().unwrap(), "First");
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
    }

    #[test]
    fn amends_a_commit_whose_changes_were_all_taken_back() {
        let test = TestRepository::new();
        let first = test.commit_file("all/ong-tcs.yaml", "replicas: 1\n", "First");
        let amended = test.commit_file("all/ong-tcs.yaml", "replicas: 2\n", "Update");
        test.write("all/ong-tcs.yaml", "replicas: 1\n");
        test.repository
            .stage(&["all/ong-tcs.yaml".to_string()])
            .unwrap();

        test.repository
            .commit("Update, amended", Some(&amended))
            .unwrap();

        let head = test.repository.head_id().unwrap();
        assert_ne!(head, amended);
        assert_eq!(test.git(&["rev-parse", "HEAD~1"]).trim(), first);
        assert_eq!(test.repository.head_message().unwrap(), "Update, amended");
        assert!(
            test.git(&["diff", "--name-only", "HEAD~1", "HEAD"])
                .is_empty()
        );
        assert!(status(&test).is_clean());
    }

    #[test]
    fn amends_a_commit_without_changes() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["commit", "--quiet", "--allow-empty", "--message", "Empty"]);
        let amended = test.repository.head_id().unwrap();

        test.repository
            .commit("Empty, reworded", Some(&amended))
            .unwrap();

        assert_eq!(test.repository.head_message().unwrap(), "Empty, reworded");
        assert_eq!(test.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    }

    #[test]
    fn refuses_a_new_commit_without_changes() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");

        assert!(test.repository.commit("Nothing", None).is_err());
        assert_eq!(test.repository.head_id(), Some(first));
    }

    #[test]
    fn updates_the_message_of_a_commit_without_changes() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["commit", "--quiet", "--allow-empty", "--message", "Empty"]);
        test.write("a.txt", "a changed\n");
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository.amend_message("Empty, reworded").unwrap();

        assert_eq!(test.repository.head_message().unwrap(), "Empty, reworded");
        assert!(
            test.git(&["diff", "--name-only", "HEAD~1", "HEAD"])
                .is_empty()
        );
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
    }

    #[test]
    fn updates_the_message_without_taking_staged_changes() {
        let test = repository_with_changes();
        test.repository.stage(&["a.txt".to_string()]).unwrap();

        test.repository.amend_message("Second, reworded").unwrap();

        assert_eq!(test.repository.head_message().unwrap(), "Second, reworded");
        assert_eq!(paths(&status(&test).staged), vec!["a.txt"]);
        assert!(!test.git(&["show", "--stat", "--format="]).contains("a.txt"));
    }

    #[test]
    fn adds_patterns_to_the_ignore_file() {
        let test = repository_with_changes();
        test.write(".gitignore", "target");
        test.write("sub/new.txt", "new\n");

        test.repository.ignore("new.txt").unwrap();

        assert_eq!(test.read(".gitignore"), "target\n/new.txt\n");
        assert_eq!(
            paths(&status(&test).unstaged),
            vec![".gitignore", "a.txt", "b.txt", "sub/new.txt"]
        );
    }

    #[test]
    fn keeps_the_rules_of_an_ignore_file_that_is_not_utf8() {
        let test = repository_with_changes();
        let ignore_file = test.repository.root().join(".gitignore");
        std::fs::write(&ignore_file, b"# r\xe9pertoires de build\nbuild/").unwrap();
        test.write("build/out.o", "binary\n");

        test.repository.ignore("new.txt").unwrap();

        assert_eq!(
            std::fs::read(&ignore_file).unwrap(),
            b"# r\xe9pertoires de build\nbuild/\n/new.txt\n"
        );
        assert_eq!(
            paths(&status(&test).unstaged),
            vec![".gitignore", "a.txt", "b.txt"]
        );
    }

    #[test]
    fn ignores_only_the_chosen_file_when_its_name_has_brackets() {
        let test = repository_with_changes();
        let chosen = ["app/[id]/page.js", "notes[1].txt", "#notes", "!notes"];
        let others = ["app/d/page.js", "notes1.txt", "notes"];
        for path in chosen.iter().chain(&others) {
            test.write(path, "content\n");
        }

        for path in chosen {
            test.repository.ignore(path).unwrap();
        }

        assert_eq!(
            test.read(".gitignore"),
            "/app/\\[id\\]/page.js\n/notes\\[1\\].txt\n/#notes\n/!notes\n"
        );
        assert_eq!(
            paths(&status(&test).unstaged),
            vec![
                ".gitignore",
                "a.txt",
                "app/d/page.js",
                "b.txt",
                "new.txt",
                "notes",
                "notes1.txt"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn ignores_only_the_chosen_file_when_its_name_has_wildcards_or_trailing_spaces() {
        let test = repository_with_changes();
        let chosen = ["star*x", "q?x", "back\\slash", "trail  "];
        let others = ["starAx", "qAx", "backXslash", "trail"];
        for path in chosen.iter().chain(&others) {
            test.write(path, "content\n");
        }

        for path in chosen {
            test.repository.ignore(path).unwrap();
        }

        assert_eq!(
            test.read(".gitignore"),
            "/star\\*x\n/q\\?x\n/back\\\\slash\n/trail\\ \\ \n"
        );
        assert_eq!(
            paths(&status(&test).unstaged),
            vec![
                ".gitignore",
                "a.txt",
                "b.txt",
                "backXslash",
                "new.txt",
                "qAx",
                "starAx",
                "trail"
            ]
        );
    }

    #[test]
    fn refuses_to_ignore_a_name_with_a_line_break() {
        let test = repository_with_changes();
        test.write("break", "content\n");

        assert!(test.repository.ignore("line\nbreak").is_err());

        assert!(!test.repository.root().join(".gitignore").exists());
        assert_eq!(
            paths(&status(&test).unstaged),
            vec!["a.txt", "b.txt", "break", "new.txt"]
        );
    }
}
