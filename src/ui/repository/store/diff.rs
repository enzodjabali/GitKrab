use std::sync::Arc;

use gpui_kit::component::diff::{DiffFile, DiffParseError};
use gpui_kit::{AppContext, Context};

use crate::file_kind::FileKind;
use crate::git::{ConflictSide, FileChange, GitResult, Hunk, WorkingFileStamp};

use super::preview::{FilePreview, PreviewLimits, PreviewVersions};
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
    pub parsed: Option<ParsedPatch>,
    pub hunks: Vec<Hunk>,
    pub not_text: bool,
    pub deleting_side: Option<ConflictSide>,
    pub preview: Option<Arc<FilePreview>>,
    pub versions: Option<PreviewVersions>,
    pub(super) working_file: Option<WorkingFileStamp>,
}

impl OpenedDiff {
    pub(super) fn new(change: FileChange, source: DiffSource) -> Self {
        Self {
            change,
            source,
            parsed: None,
            hunks: Vec::new(),
            not_text: false,
            deleting_side: None,
            preview: None,
            versions: None,
            working_file: None,
        }
    }

    pub fn is_binary(&self) -> bool {
        self.not_text
            || self
                .parsed
                .as_ref()
                .is_some_and(|parsed| parsed.is_binary())
    }
}

#[derive(Clone)]
pub struct ParsedPatch {
    text: Arc<str>,
    conflicted_path: Option<String>,
    pub files: Result<Vec<DiffFile>, DiffParseError>,
}

impl ParsedPatch {
    fn parse(text: String, conflicted_path: Option<String>) -> Self {
        let files = match &conflicted_path {
            Some(path) => DiffFile::parse_conflicts(path.clone(), &text).map(|file| vec![file]),
            None => DiffFile::parse(&text),
        };
        Self {
            text: text.into(),
            conflicted_path,
            files,
        }
    }

    fn reads(&self, text: &str, conflicted_path: Option<&str>) -> bool {
        self.conflicted_path.as_deref() == conflicted_path && *self.text == *text
    }

    fn is_binary(&self) -> bool {
        self.files
            .as_ref()
            .is_ok_and(|files| files.iter().any(DiffFile::is_binary))
    }

    fn wants_preview(&self, path: &str) -> bool {
        self.is_binary() || matches!(FileKind::from_path(path), FileKind::Svg | FileKind::Pdf)
    }
}

enum PreviewUpdate {
    Keep,
    Replace(Option<Arc<FilePreview>>),
}

fn parse_if_changed(
    previous: Option<&ParsedPatch>,
    text: String,
    conflicted_path: Option<String>,
) -> Option<ParsedPatch> {
    if previous.is_some_and(|previous| previous.reads(&text, conflicted_path.as_deref())) {
        None
    } else {
        Some(ParsedPatch::parse(text, conflicted_path))
    }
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
        self.opened_diff = Some(OpenedDiff::new(change, source));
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
        let versions = PreviewVersions::of(
            &change,
            &source,
            commit.as_ref(),
            stash.as_ref(),
            self.snapshot.head_id.as_deref(),
        );
        let shown_versions = opened.preview.as_ref().map(|preview| preview.versions());
        let svg_renderer = cx.svg_renderer();
        let previous = opened.parsed.clone();
        let conflicted_path = (source == DiffSource::Conflict).then(|| change.path.clone());
        if let Some(opened) = &mut self.opened_diff {
            opened.versions = versions.clone();
        }
        cx.spawn(async move |store, cx| {
            let loaded: GitResult<(LoadedPatch, Option<ParsedPatch>, PreviewUpdate)> = cx
                .background_spawn(async move {
                    let mut loaded = match (&source, &commit) {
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
                    }?;
                    let text = std::mem::take(&mut loaded.patch);
                    let parsed = parse_if_changed(previous.as_ref(), text, conflicted_path);
                    let wanted = parsed
                        .as_ref()
                        .or(previous.as_ref())
                        .is_some_and(|patch| patch.wants_preview(&change.path));
                    let preview = match versions.filter(|_| wanted) {
                        Some(versions)
                            if parsed.is_some() || shown_versions.as_ref() != Some(&versions) =>
                        {
                            PreviewUpdate::Replace(Some(Arc::new(FilePreview::load(
                                &repository,
                                versions,
                                &svg_renderer,
                                PreviewLimits::DEFAULT,
                            ))))
                        }
                        Some(_) => PreviewUpdate::Keep,
                        None if shown_versions.is_some() => PreviewUpdate::Replace(None),
                        None => PreviewUpdate::Keep,
                    };
                    Ok((loaded, parsed, preview))
                })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.diff_revision != revision {
                        return;
                    }
                    let mut blame_outdated = false;
                    match (loaded, &mut store.opened_diff) {
                        (Ok((loaded, parsed, preview)), Some(opened)) => {
                            let preview_replaced = matches!(preview, PreviewUpdate::Replace(_));
                            let changed = parsed.is_some()
                                || preview_replaced
                                || opened.hunks != loaded.hunks
                                || opened.not_text != loaded.not_text
                                || opened.deleting_side != loaded.deleting_side;
                            blame_outdated = opened.parsed.is_some()
                                && (changed || opened.working_file != loaded.working_file);
                            opened.working_file = loaded.working_file;
                            if changed {
                                if let Some(parsed) = parsed {
                                    opened.parsed = Some(parsed);
                                }
                                if let PreviewUpdate::Replace(preview) = preview {
                                    opened.preview = preview;
                                }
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

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/file.txt b/file.txt\nindex 111..222 100644\n--- a/file.txt\n+++ b/file.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n";
    const CONFLICTED: &str = "one\n<<<<<<< HEAD\ntwo\n=======\n2\n>>>>>>> topic\nthree\n";

    fn changed_lines(parsed: &ParsedPatch) -> Option<(usize, usize)> {
        let files = parsed.files.as_ref().ok()?;
        let file = files.first()?;
        Some((file.additions(), file.deletions()))
    }

    #[test]
    fn parses_a_patch_only_when_its_text_changes() {
        let first = parse_if_changed(None, PATCH.to_string(), None).expect("a first patch");
        assert_eq!(changed_lines(&first), Some((1, 1)));

        assert!(parse_if_changed(Some(&first), PATCH.to_string(), None).is_none());

        let edited = parse_if_changed(Some(&first), PATCH.replace("+2", "+3"), None)
            .expect("an edited patch");
        assert_eq!(changed_lines(&edited), Some((1, 1)));
        assert!(edited.reads(&PATCH.replace("+2", "+3"), None));
    }

    #[test]
    fn parses_the_same_text_again_when_it_switches_to_conflict_markers() {
        let patch = parse_if_changed(None, CONFLICTED.to_string(), None).expect("a patch");
        let path = Some("file.txt".to_string());

        let conflict = parse_if_changed(Some(&patch), CONFLICTED.to_string(), path.clone())
            .expect("the same text read for its conflicts");
        let conflicts = conflict.files.as_ref().map(|files| {
            files
                .iter()
                .map(|file| file.conflicts().len())
                .sum::<usize>()
        });

        assert_eq!(conflicts, Ok(1));
        assert!(parse_if_changed(Some(&conflict), CONFLICTED.to_string(), path).is_none());
    }
}
