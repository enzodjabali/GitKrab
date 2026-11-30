use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use async_channel::Sender;
use notify::event::{CreateKind, ModifyKind, RenameMode};
use notify::{ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::git::Repository;

const MAX_WATCHED_DIRECTORIES: usize = 5000;
const REFS_FOLDER: &str = "refs";
const LOCK_EXTENSION: &str = "lock";
const INDEX_FILE: &str = "index";
const RELEVANT_GIT_FILES: [&str; 7] = [
    "HEAD",
    INDEX_FILE,
    "packed-refs",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
];
const RELEVANT_GIT_FOLDERS: [&str; 3] = [REFS_FOLDER, "rebase-merge", "rebase-apply"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkTreeWatch {
    Recursive,
    PerDirectory,
}

const PLATFORM_WATCH: WorkTreeWatch = if cfg!(any(target_os = "macos", target_os = "windows")) {
    WorkTreeWatch::Recursive
} else {
    WorkTreeWatch::PerDirectory
};

pub struct RepositoryWatcher {
    repository: Repository,
    paths: Arc<WatchedPaths>,
    watcher: RecommendedWatcher,
    can_watch_more: bool,
}

impl RepositoryWatcher {
    pub fn start(repository: Repository, changes: Sender<()>) -> Option<Self> {
        let directories = repository.watched_directories().ok()?;
        let paths = Arc::new(WatchedPaths::new(
            repository.root().to_path_buf(),
            repository.git_directory().to_path_buf(),
            directories,
        ));
        let noticing = Arc::clone(&paths);
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if let Ok(event) = result {
                noticing.record_new_directories(&event);
                noticing.record_index_change(&event);
                if noticing.should_refresh(&event) {
                    let _ = changes.try_send(());
                }
            }
        })
        .ok()?;
        let all_added = add_watches(&mut watcher, &planned_watches(&paths, PLATFORM_WATCH)).ok()?;
        let can_watch_more = all_added && paths.directory_count() <= MAX_WATCHED_DIRECTORIES;
        Some(Self {
            repository,
            paths,
            watcher,
            can_watch_more,
        })
    }

    pub fn has_new_directories(&self) -> bool {
        !lock(&self.paths.created).is_empty() || self.paths.index_changed.load(Ordering::Relaxed)
    }

    pub fn follow_new_directories(&mut self) {
        let created = std::mem::take(&mut *lock(&self.paths.created));
        if !created.is_empty()
            && let Ok(found) = self.repository.unignored_directories(created)
        {
            self.follow(found);
        }
        if self.paths.index_changed.swap(false, Ordering::Relaxed) {
            let tracked = self.unwatched_tracked_directories();
            self.follow(tracked);
        }
    }

    fn unwatched_tracked_directories(&self) -> Vec<PathBuf> {
        if !self.repository.hides_untracked_files() {
            return Vec::new();
        }
        let Ok(tracked) = self.repository.watched_directories() else {
            return Vec::new();
        };
        let directories = read(&self.paths.directories);
        tracked
            .into_iter()
            .filter(|directory| !directories.contains(directory))
            .collect()
    }

    fn follow(&mut self, found: Vec<PathBuf>) {
        for directory in found {
            let followed = match PLATFORM_WATCH {
                WorkTreeWatch::Recursive => true,
                WorkTreeWatch::PerDirectory => self.watch_directory(&directory),
            };
            if followed {
                write(&self.paths.directories).insert(directory);
            }
        }
    }

    fn watch_directory(&mut self, directory: &Path) -> bool {
        if self.paths.directory_count() >= MAX_WATCHED_DIRECTORIES {
            self.can_watch_more = false;
        }
        if !self.can_watch_more {
            return false;
        }
        match self.watcher.watch(directory, RecursiveMode::NonRecursive) {
            Ok(()) => true,
            Err(error) if is_missing(&error) => false,
            Err(_) => {
                self.can_watch_more = false;
                false
            }
        }
    }
}

struct WatchedPaths {
    root: PathBuf,
    git_directory: PathBuf,
    index: PathBuf,
    directories: RwLock<HashSet<PathBuf>>,
    created: Mutex<BTreeSet<PathBuf>>,
    index_changed: AtomicBool,
}

impl WatchedPaths {
    fn new(root: PathBuf, git_directory: PathBuf, directories: HashSet<PathBuf>) -> Self {
        Self {
            root,
            index: git_directory.join(INDEX_FILE),
            git_directory,
            directories: RwLock::new(directories),
            created: Mutex::new(BTreeSet::new()),
            index_changed: AtomicBool::new(false),
        }
    }

    fn directory_count(&self) -> usize {
        read(&self.directories).len()
    }

    fn should_refresh(&self, event: &Event) -> bool {
        if event.kind.is_access() {
            return false;
        }
        let directories = read(&self.directories);
        event
            .paths
            .iter()
            .any(|path| self.is_relevant(path, &directories))
    }

    fn record_new_directories(&self, event: &Event) {
        let candidates = possibly_new_directories(event);
        if candidates.is_empty() {
            return;
        }
        let created: Vec<PathBuf> = {
            let directories = read(&self.directories);
            candidates
                .iter()
                .filter(|path| self.has_watched_parent(path, &directories))
                .cloned()
                .collect()
        };
        lock(&self.created).extend(created);
    }

    fn record_index_change(&self, event: &Event) {
        if !event.kind.is_access() && event.paths.contains(&self.index) {
            self.index_changed.store(true, Ordering::Relaxed);
        }
    }

    fn is_relevant(&self, path: &Path, directories: &HashSet<PathBuf>) -> bool {
        match path.strip_prefix(&self.git_directory) {
            Ok(inside_git_directory) => is_relevant_git_path(inside_git_directory),
            Err(_) => directories.contains(path) || self.has_watched_parent(path, directories),
        }
    }

    fn has_watched_parent(&self, path: &Path, directories: &HashSet<PathBuf>) -> bool {
        !path.starts_with(&self.git_directory)
            && path
                .parent()
                .is_some_and(|parent| directories.contains(parent))
    }
}

fn is_relevant_git_path(path: &Path) -> bool {
    if path.extension() == Some(OsStr::new(LOCK_EXTENSION)) {
        return false;
    }
    let mut components = path.iter();
    let Some(first) = components.next() else {
        return false;
    };
    let is_top_level = components.next().is_none();
    let is_named = |names: &[&str]| names.iter().any(|name| first == OsStr::new(name));
    is_named(&RELEVANT_GIT_FOLDERS) || (is_top_level && is_named(&RELEVANT_GIT_FILES))
}

fn possibly_new_directories(event: &Event) -> &[PathBuf] {
    match event.kind {
        EventKind::Create(CreateKind::File) => &[],
        EventKind::Create(_) => &event.paths,
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => &[],
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            event.paths.get(1..).unwrap_or_default()
        }
        EventKind::Modify(ModifyKind::Name(_)) => &event.paths,
        _ => &[],
    }
}

fn planned_watches(paths: &WatchedPaths, mode: WorkTreeWatch) -> Vec<(PathBuf, RecursiveMode)> {
    let mut watches = Vec::new();
    if mode == WorkTreeWatch::Recursive {
        watches.push((paths.root.clone(), RecursiveMode::Recursive));
    }
    let root_covers_git_directory =
        mode == WorkTreeWatch::Recursive && paths.git_directory.starts_with(&paths.root);
    if !root_covers_git_directory {
        watches.push((paths.git_directory.clone(), RecursiveMode::NonRecursive));
        watches.push((
            paths.git_directory.join(REFS_FOLDER),
            RecursiveMode::Recursive,
        ));
    }
    let directories = read(&paths.directories);
    if mode == WorkTreeWatch::PerDirectory && directories.len() <= MAX_WATCHED_DIRECTORIES {
        let mut sorted: Vec<&PathBuf> = directories.iter().collect();
        sorted.sort_by_key(|directory| (directory.components().count(), *directory));
        watches.extend(
            sorted
                .into_iter()
                .map(|directory| (directory.clone(), RecursiveMode::NonRecursive)),
        );
    }
    watches
}

fn add_watches(
    watcher: &mut RecommendedWatcher,
    watches: &[(PathBuf, RecursiveMode)],
) -> notify::Result<bool> {
    let mut paths = watcher.paths_mut();
    let mut all_added = true;
    for (path, mode) in watches {
        if !path.is_dir() {
            continue;
        }
        match paths.add(path, *mode) {
            Ok(()) => {}
            Err(error) if is_missing(&error) => {}
            Err(_) => {
                all_added = false;
                break;
            }
        }
    }
    paths.commit()?;
    Ok(all_added)
}

fn is_missing(error: &notify::Error) -> bool {
    matches!(error.kind, ErrorKind::PathNotFound)
}

fn read<T>(guarded: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    guarded.read().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(guarded: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    guarded.write().unwrap_or_else(PoisonError::into_inner)
}

fn lock<T>(guarded: &Mutex<T>) -> MutexGuard<'_, T> {
    guarded.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant, SystemTime};

    use async_channel::Receiver;
    use notify::event::{AccessKind, AccessMode, DataChange, Flag, RemoveKind};

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::git::{ChangeKind, FileChange};
    use crate::history::{RefFilter, Snapshot};

    const MODIFIED: EventKind = EventKind::Modify(ModifyKind::Data(DataChange::Any));
    const QUIET: Duration = Duration::from_millis(400);
    const PATIENCE: Duration = Duration::from_secs(10);

    fn sample_paths(git_directory: &str) -> WatchedPaths {
        let root = PathBuf::from("/work/app");
        let directories = HashSet::from([
            root.clone(),
            root.join("src"),
            root.join("src/ui"),
            root.join("docs"),
        ]);
        WatchedPaths::new(root, PathBuf::from(git_directory), directories)
    }

    fn event(kind: EventKind, paths: &[&str]) -> Event {
        paths.iter().fold(Event::new(kind), |event, path| {
            event.add_path(PathBuf::from(path))
        })
    }

    fn watches(entries: &[(&str, RecursiveMode)]) -> Vec<(PathBuf, RecursiveMode)> {
        entries
            .iter()
            .map(|(path, mode)| (PathBuf::from(path), *mode))
            .collect()
    }

    #[test]
    fn ignores_files_being_opened_or_read() {
        let paths = sample_paths("/work/app/.git");

        for kind in [
            EventKind::Access(AccessKind::Open(AccessMode::Any)),
            EventKind::Access(AccessKind::Close(AccessMode::Read)),
            EventKind::Access(AccessKind::Close(AccessMode::Write)),
        ] {
            assert!(!paths.should_refresh(&event(kind, &["/work/app/src/main.rs"])));
            assert!(!paths.should_refresh(&event(kind, &["/work/app/.git/index"])));
        }
    }

    #[test]
    fn keeps_changes_in_watched_folders_only() {
        let paths = sample_paths("/work/app/.git");

        assert!(paths.should_refresh(&event(MODIFIED, &["/work/app/src/main.rs"])));
        assert!(paths.should_refresh(&event(MODIFIED, &["/work/app/README.md"])));
        assert!(paths.should_refresh(&event(
            EventKind::Remove(RemoveKind::Folder),
            &["/work/app/src/ui"]
        )));
        assert!(!paths.should_refresh(&event(MODIFIED, &["/work/app/target/debug/app"])));
        assert!(!paths.should_refresh(&event(MODIFIED, &["/elsewhere/notes.txt"])));
    }

    #[test]
    fn keeps_only_the_git_files_that_change_what_is_shown() {
        let paths = sample_paths("/work/app/.git");

        for kept in [
            "HEAD",
            "index",
            "packed-refs",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "REBASE_HEAD",
            "refs/heads/main",
            "refs/remotes/origin/feature/login",
            "rebase-merge",
            "rebase-merge/done",
            "rebase-apply/next",
        ] {
            let path = format!("/work/app/.git/{kept}");
            assert!(paths.should_refresh(&event(MODIFIED, &[&path])), "{kept}");
        }
        for dropped in [
            "",
            "index.lock",
            "HEAD.lock",
            "refs/heads/main.lock",
            "packed-refs.lock",
            "objects/4b/825dc642cb6eb9a060e54bf8d69288fbee4904",
            "logs/HEAD",
            "FETCH_HEAD",
            "ORIG_HEAD",
            "COMMIT_EDITMSG",
            "config",
            "modules/dep/HEAD",
        ] {
            let path = format!("/work/app/.git/{dropped}");
            assert!(
                !paths.should_refresh(&event(MODIFIED, &[&path])),
                "{dropped}"
            );
        }
    }

    #[test]
    fn reads_a_git_directory_kept_outside_the_work_tree() {
        let paths = sample_paths("/srv/git/app.git");

        assert!(paths.should_refresh(&event(MODIFIED, &["/srv/git/app.git/HEAD"])));
        assert!(paths.should_refresh(&event(MODIFIED, &["/srv/git/app.git/refs/tags/v1"])));
        assert!(!paths.should_refresh(&event(
            MODIFIED,
            &["/srv/git/app.git/objects/pack/pack-1.idx"]
        )));
    }

    #[test]
    fn judges_lost_events_by_their_folder_like_any_other_event() {
        let paths = sample_paths("/work/app/.git");
        let lost = || Event::new(EventKind::Other).set_flag(Flag::Rescan);

        assert!(!paths.should_refresh(&lost()));
        assert!(paths.should_refresh(&lost().add_path(PathBuf::from("/work/app/src"))));
        assert!(!paths.should_refresh(&lost().add_path(PathBuf::from("/work/app/target/debug"))));
    }

    #[test]
    fn records_folders_created_or_moved_into_watched_folders() {
        let paths = sample_paths("/work/app/.git");

        for (kind, moved) in [
            (
                EventKind::Create(CreateKind::Folder),
                vec!["/work/app/src/feature"],
            ),
            (EventKind::Create(CreateKind::Any), vec!["/work/app/assets"]),
            (
                EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
                vec!["/work/app/old", "/work/app/docs/moved"],
            ),
            (
                EventKind::Modify(ModifyKind::Name(RenameMode::To)),
                vec!["/work/app/src/ui/imported"],
            ),
            (
                EventKind::Create(CreateKind::File),
                vec!["/work/app/src/lib.rs"],
            ),
            (
                EventKind::Modify(ModifyKind::Name(RenameMode::From)),
                vec!["/work/app/src/old"],
            ),
            (MODIFIED, vec!["/work/app/src/main.rs"]),
            (
                EventKind::Create(CreateKind::Folder),
                vec!["/work/app/target/release"],
            ),
            (
                EventKind::Create(CreateKind::Folder),
                vec!["/work/app/.git/refs/heads/feature"],
            ),
        ] {
            paths.record_new_directories(&event(kind, &moved));
        }

        let created: Vec<PathBuf> = lock(&paths.created).iter().cloned().collect();
        assert_eq!(
            created,
            [
                "/work/app/assets",
                "/work/app/docs/moved",
                "/work/app/src/feature",
                "/work/app/src/ui/imported",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn watches_every_folder_and_the_git_directory_one_by_one() {
        let planned = planned_watches(&sample_paths("/work/app/.git"), WorkTreeWatch::PerDirectory);

        assert_eq!(
            planned,
            watches(&[
                ("/work/app/.git", RecursiveMode::NonRecursive),
                ("/work/app/.git/refs", RecursiveMode::Recursive),
                ("/work/app", RecursiveMode::NonRecursive),
                ("/work/app/docs", RecursiveMode::NonRecursive),
                ("/work/app/src", RecursiveMode::NonRecursive),
                ("/work/app/src/ui", RecursiveMode::NonRecursive),
            ])
        );
    }

    #[test]
    fn leaves_a_huge_work_tree_to_polling() {
        let root = PathBuf::from("/work/app");
        let directories = (0..=MAX_WATCHED_DIRECTORIES)
            .map(|index| root.join(format!("packages/{index}")))
            .collect();
        let paths = WatchedPaths::new(root, PathBuf::from("/work/app/.git"), directories);

        assert_eq!(
            planned_watches(&paths, WorkTreeWatch::PerDirectory),
            watches(&[
                ("/work/app/.git", RecursiveMode::NonRecursive),
                ("/work/app/.git/refs", RecursiveMode::Recursive),
            ])
        );
        assert_eq!(
            planned_watches(&paths, WorkTreeWatch::Recursive),
            watches(&[("/work/app", RecursiveMode::Recursive)])
        );
    }

    #[test]
    fn watches_the_whole_tree_at_once_where_the_platform_allows_it() {
        assert_eq!(
            planned_watches(&sample_paths("/work/app/.git"), WorkTreeWatch::Recursive),
            watches(&[("/work/app", RecursiveMode::Recursive)])
        );
        assert_eq!(
            planned_watches(&sample_paths("/srv/git/app.git"), WorkTreeWatch::Recursive),
            watches(&[
                ("/work/app", RecursiveMode::Recursive),
                ("/srv/git/app.git", RecursiveMode::NonRecursive),
                ("/srv/git/app.git/refs", RecursiveMode::Recursive),
            ])
        );
    }

    fn start(test: &TestRepository) -> (RepositoryWatcher, Receiver<()>) {
        let (sender, changes) = async_channel::bounded(1);
        let watcher = RepositoryWatcher::start(test.repository.clone(), sender)
            .expect("the repository can be watched");
        settle(&changes);
        (watcher, changes)
    }

    fn settle(changes: &Receiver<()>) {
        std::thread::sleep(QUIET);
        while changes.try_recv().is_ok() {}
    }

    fn signalled(changes: &Receiver<()>, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if changes.try_recv().is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn signals_saved_files_and_new_references_but_not_ignored_output() {
        let test = TestRepository::new();
        test.commit_file(".gitignore", "target/\n", "Ignore the build output");
        test.commit_file("src/main.rs", "fn main() {}\n", "Add the program");
        test.write("target/debug/app", "binary\n");
        let (_watcher, changes) = start(&test);

        test.write("target/debug/app", "rebuilt\n");
        assert!(!signalled(&changes, QUIET));

        test.write("src/main.rs", "fn main() { run() }\n");
        assert!(signalled(&changes, PATIENCE));

        settle(&changes);
        test.git(&["branch", "topic"]);
        assert!(signalled(&changes, PATIENCE));
    }

    #[test]
    fn reading_the_repository_like_a_refresh_does_not_signal_a_change() {
        let test = TestRepository::new();
        test.commit_file("src/main.rs", "fn main() {}\n", "Add the program");
        std::fs::File::options()
            .write(true)
            .open(test.repository.root().join("src/main.rs"))
            .and_then(|file| file.set_modified(SystemTime::now() - Duration::from_secs(3600)))
            .unwrap();
        test.write("notes.txt", "untracked\n");
        let (_watcher, changes) = start(&test);

        Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap();
        let change = FileChange {
            path: "src/main.rs".to_string(),
            old_path: None,
            kind: ChangeKind::Modified,
        };
        test.repository
            .working_file_patch(&change, false, 3)
            .unwrap();

        assert!(!signalled(&changes, QUIET));
    }

    #[test]
    fn follows_folders_created_while_watching() {
        let test = TestRepository::new();
        test.commit_file(".gitignore", "build/\n", "Ignore the build output");
        test.commit_file("src/main.rs", "fn main() {}\n", "Add the program");
        let root = test.repository.root();
        let (mut watcher, changes) = start(&test);

        std::fs::create_dir_all(root.join("src/feature/api")).unwrap();
        std::fs::create_dir_all(root.join("build/cache")).unwrap();
        assert!(signalled(&changes, PATIENCE));
        settle(&changes);
        assert!(watcher.has_new_directories());
        watcher.follow_new_directories();
        assert!(!watcher.has_new_directories());
        {
            let directories = read(&watcher.paths.directories);
            assert!(directories.contains(&root.join("src/feature")));
            assert!(directories.contains(&root.join("src/feature/api")));
            assert!(!directories.contains(&root.join("build")));
        }

        test.write("src/feature/api/handler.rs", "fn handle() {}\n");
        assert!(signalled(&changes, PATIENCE));
        settle(&changes);
        test.write("build/cache/entry", "cached\n");
        assert!(!signalled(&changes, QUIET));
    }

    #[test]
    fn follows_folders_whose_files_become_tracked_when_untracked_files_are_hidden() {
        let test = TestRepository::new();
        test.commit_file(".bashrc", "alias ll='ls -l'\n", "Track the shell settings");
        test.git(&["config", "status.showUntrackedFiles", "no"]);
        test.write(".config/kitty/kitty.conf", "font_size 11\n");
        test.write("downloads/archive.zip", "untracked\n");
        let root = test.repository.root();
        let (mut watcher, changes) = start(&test);
        assert!(!read(&watcher.paths.directories).contains(&root.join(".config/kitty")));

        test.git(&["add", ".config/kitty/kitty.conf"]);
        assert!(signalled(&changes, PATIENCE));
        settle(&changes);
        assert!(watcher.has_new_directories());
        watcher.follow_new_directories();
        assert!(!watcher.has_new_directories());
        {
            let directories = read(&watcher.paths.directories);
            assert!(directories.contains(&root.join(".config")));
            assert!(directories.contains(&root.join(".config/kitty")));
            assert!(!directories.contains(&root.join("downloads")));
        }

        test.write(".config/kitty/kitty.conf", "font_size 12\n");
        assert!(signalled(&changes, PATIENCE));
    }

    #[test]
    fn notes_writes_of_the_index_only() {
        let paths = sample_paths("/work/app/.git");

        for (kind, written) in [
            (
                EventKind::Access(AccessKind::Close(AccessMode::Read)),
                "/work/app/.git/index",
            ),
            (MODIFIED, "/work/app/.git/index.lock"),
            (MODIFIED, "/work/app/.git/HEAD"),
            (MODIFIED, "/work/app/src/index"),
        ] {
            paths.record_index_change(&event(kind, &[written]));
            assert!(!paths.index_changed.load(Ordering::Relaxed), "{written}");
        }

        paths.record_index_change(&event(
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            &["/work/app/.git/index.lock", "/work/app/.git/index"],
        ));
        assert!(paths.index_changed.load(Ordering::Relaxed));
    }
}
