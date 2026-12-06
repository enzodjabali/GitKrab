use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::diff::{DiffFile, DiffParseError};
use gpui_kit::{AppContext, Context};

use crate::file_kind::FileKind;
use crate::git::{ConflictSide, FileChange, GitResult, Hunk, Repository, WorkingFileStamp};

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
    pub(super) working: Option<WorkingStamps>,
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
            working: None,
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
    pub fn text(&self) -> &Arc<str> {
        &self.text
    }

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkingStamps {
    setting_files: Option<Arc<[PathBuf]>>,
    file: Option<WorkingFileStamp>,
    index: Option<WorkingFileStamp>,
    settings: Vec<Option<WorkingFileStamp>>,
    conclusive: bool,
}

impl WorkingStamps {
    fn read(repository: &Repository, path: &str) -> Self {
        let setting_files = WorkingFileStamp::TELLS_EVERY_REWRITE
            .then(|| repository.diff_setting_files(path).ok())
            .flatten()
            .map(Arc::from);
        Self::read_at(repository, path, setting_files, SystemTime::now())
    }

    fn reread(&self, repository: &Repository, path: &str) -> Self {
        Self::read_at(
            repository,
            path,
            self.setting_files.clone(),
            SystemTime::now(),
        )
    }

    fn read_at(
        repository: &Repository,
        path: &str,
        setting_files: Option<Arc<[PathBuf]>>,
        moment: SystemTime,
    ) -> Self {
        let file = repository.working_file_stamp(path);
        let index = repository.index_stamp();
        let settings: Vec<_> = setting_files
            .iter()
            .flat_map(|files| files.iter())
            .map(|setting_file| WorkingFileStamp::of(setting_file))
            .collect();
        let conclusive = WorkingFileStamp::TELLS_EVERY_REWRITE
            && setting_files.is_some()
            && [file, index]
                .into_iter()
                .chain(settings.iter().copied())
                .flatten()
                .all(|stamp| stamp.is_settled_at(moment) && !stamp.is_directory());
        Self {
            setting_files,
            file,
            index,
            settings,
            conclusive,
        }
    }

    fn prove_unchanged(&self, current: &Self) -> bool {
        self.conclusive && self == current
    }
}

#[derive(Default)]
struct LoadedPatch {
    patch: String,
    hunks: Vec<Hunk>,
    not_text: bool,
    deleting_side: Option<ConflictSide>,
    working: Option<WorkingStamps>,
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
                if head_moved {
                    self.load_patch(cx);
                    self.reload_file_view(cx);
                } else {
                    self.reload_patch_if_touched(cx);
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

    fn reload_patch_if_touched(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened_diff else {
            return;
        };
        let Some(known) = opened.working.clone() else {
            self.load_patch(cx);
            return;
        };
        let repository = self.repository.clone();
        let path = opened.change.path.clone();
        let revision = self.diff_revision;
        cx.spawn(async move |store, cx| {
            let unchanged = cx
                .background_spawn(async move {
                    known.prove_unchanged(&known.reread(&repository, &path))
                })
                .await;
            store
                .update(cx, |store, cx| {
                    if store.diff_revision == revision && !unchanged {
                        store.load_patch(cx);
                    }
                })
                .ok();
        })
        .detach();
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
                            let working = WorkingStamps::read(&repository, &change.path);
                            let patch = repository.working_file_patch(
                                &change,
                                staged,
                                DIFF_CONTEXT_LINES,
                            )?;
                            let hunks = repository.working_hunks(&change, staged)?;
                            Ok(LoadedPatch {
                                patch,
                                hunks,
                                working: Some(working),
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
                            let working_file = |working: &Option<WorkingStamps>| {
                                working.as_ref().and_then(|working| working.file)
                            };
                            blame_outdated = opened.parsed.is_some()
                                && (changed
                                    || working_file(&opened.working)
                                        != working_file(&loaded.working));
                            opened.working = loaded.working;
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
    use std::time::Duration;

    use super::*;
    use crate::git::test_support::TestRepository;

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

    const CLOCK_TICK: Duration = Duration::from_millis(50);

    fn stamps_at(test: &TestRepository, path: &str, moment: SystemTime) -> WorkingStamps {
        let setting_files = test.repository.diff_setting_files(path).ok().map(Arc::from);
        WorkingStamps::read_at(&test.repository, path, setting_files, moment)
    }

    fn restamped_at(
        test: &TestRepository,
        path: &str,
        known: &WorkingStamps,
        moment: SystemTime,
    ) -> WorkingStamps {
        WorkingStamps::read_at(&test.repository, path, known.setting_files.clone(), moment)
    }

    #[test]
    fn settled_stamps_prove_nothing_changed_until_the_file_or_the_index_is_written() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "one\n", "Add the file");
        test.write("a.txt", "two\n");
        let past = SystemTime::now() - Duration::from_secs(300);
        let set_modified = |path: &str| {
            std::fs::File::options()
                .write(true)
                .open(test.repository.root().join(path))
                .and_then(|file| file.set_modified(past))
                .unwrap();
        };
        set_modified("a.txt");
        let later = SystemTime::now() + Duration::from_secs(60);
        let known = stamps_at(&test, "a.txt", later);
        let current = |known: &WorkingStamps| restamped_at(&test, "a.txt", known, later);

        assert_eq!(
            known.prove_unchanged(&current(&known)),
            WorkingFileStamp::TELLS_EVERY_REWRITE
        );
        let unsettled = stamps_at(&test, "a.txt", SystemTime::now());
        assert!(!unsettled.prove_unchanged(&current(&unsettled)));
        std::thread::sleep(CLOCK_TICK);
        test.write("a.txt", "six\n");
        set_modified("a.txt");
        assert!(!known.prove_unchanged(&current(&known)));

        let rewritten = current(&known);
        test.git(&["add", "a.txt"]);
        assert!(!rewritten.prove_unchanged(&current(&rewritten)));
    }

    #[test]
    fn stamps_stop_proving_nothing_changed_when_attributes_or_config_change() {
        let test = TestRepository::new();
        test.commit_file("lib/a.txt", "one\n", "Add the file");
        test.write("lib/a.txt", "two\n");
        let later = SystemTime::now() + Duration::from_secs(60);
        let current = |known: &WorkingStamps| restamped_at(&test, "lib/a.txt", known, later);
        let git_directory = test.repository.git_directory().to_path_buf();
        let custom = test.repository.root().join("custom-attributes");
        test.git(&[
            "config",
            "core.attributesFile",
            &custom.display().to_string(),
        ]);
        let changes: [Box<dyn Fn()>; 6] = [
            Box::new(|| test.write(".gitattributes", "*.txt -diff\n")),
            Box::new(|| test.write("lib/.gitattributes", "*.txt -diff\n")),
            Box::new(|| test.write(".gitattributes", "*.txt  diff\n")),
            Box::new(|| {
                std::fs::create_dir_all(git_directory.join("info")).unwrap();
                std::fs::write(git_directory.join("info/attributes"), "*.txt -diff\n").unwrap();
            }),
            Box::new(|| std::fs::write(&custom, "*.txt -diff\n").unwrap()),
            Box::new(|| {
                test.git(&["config", "core.autocrlf", "true"]);
            }),
        ];

        for change in changes {
            let known = stamps_at(&test, "lib/a.txt", later);
            assert_eq!(
                known.prove_unchanged(&current(&known)),
                WorkingFileStamp::TELLS_EVERY_REWRITE
            );
            std::thread::sleep(CLOCK_TICK);
            change();
            assert!(!known.prove_unchanged(&current(&known)));
        }
    }

    #[test]
    fn stamps_of_a_folder_never_prove_nothing_changed() {
        let test = TestRepository::new();
        test.commit_file("lib/a.txt", "one\n", "Add the file");
        let later = SystemTime::now() + Duration::from_secs(60);
        let known = stamps_at(&test, "lib", later);

        assert!(!known.prove_unchanged(&restamped_at(&test, "lib", &known, later)));
    }
}
