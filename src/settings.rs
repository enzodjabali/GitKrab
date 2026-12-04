mod writer;

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use gpui_kit::component::ThemeMode;
use gpui_kit::{App, BorrowAppContext, Global};
use serde::{Deserialize, Serialize};

use crate::git::Identity;
use writer::SettingsWriter;

const SETTINGS_DIRECTORY: &str = "gitkrab";
const PREVIOUS_SETTINGS_DIRECTORY: &str = "gitrsui";
const SETTINGS_FILE: &str = "settings.json";
const CONFIG_DIRECTORY_VARIABLE: &str = "GITKRAB_CONFIG_DIR";
const RECENT_REPOSITORIES_LIMIT: usize = 12;
const SETTINGS_VERSION: u32 = 1;
const PREVIOUS_AUTO_FETCH_MINUTES: u32 = 5;

pub type ProfileId = u64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(default)]
    pub version: u32,
    pub profiles: Vec<Profile>,
    pub active_profile: Option<ProfileId>,
    pub preferences: Preferences,
    #[serde(deserialize_with = "readable_window_or_none")]
    pub window: Option<WindowPlacement>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            profiles: Vec::new(),
            active_profile: None,
            preferences: Preferences::default(),
            window: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlacement {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    pub fullscreen: bool,
    pub display: Option<String>,
}

fn readable_window_or_none<'de, D>(deserializer: D) -> Result<Option<WindowPlacement>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(Option::<WindowPlacement>::deserialize(value).ok().flatten())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub appearance: Appearance,
    pub system_appearance: Option<ThemeMode>,
    pub auto_fetch_minutes: u32,
    pub show_sidebar: bool,
    pub show_details: bool,
    pub sidebar_width: Option<u32>,
    pub details_width: Option<u32>,
    pub labels_column_width: Option<u32>,
    pub graph_column_width: Option<u32>,
    pub show_remote_avatars: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Appearance::default(),
            system_appearance: None,
            auto_fetch_minutes: 1,
            show_sidebar: true,
            show_details: true,
            sidebar_width: None,
            details_width: None,
            labels_column_width: None,
            graph_column_width: None,
            show_remote_avatars: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub git_name: String,
    pub git_email: String,
    pub tabs: Vec<TabEntry>,
    pub active_repository: Option<PathBuf>,
    pub recent_repositories: Vec<PathBuf>,
    pub avatar: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TabEntry {
    Repository {
        path: PathBuf,
    },
    Folder {
        name: String,
        repositories: Vec<PathBuf>,
    },
}

impl TabEntry {
    fn contains(&self, repository: &Path) -> bool {
        match self {
            TabEntry::Repository { path } => path == repository,
            TabEntry::Folder { repositories, .. } => {
                repositories.iter().any(|path| path == repository)
            }
        }
    }

    fn is_folder_named(&self, folder: &str) -> bool {
        matches!(self, TabEntry::Folder { name, .. } if name == folder)
    }

    fn is_at(&self, spot: TabSpot) -> bool {
        match spot {
            TabSpot::Repository(repository) => self.contains(repository),
            TabSpot::Folder(folder) => self.is_folder_named(folder),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabSpot<'a> {
    Repository(&'a Path),
    Folder(&'a str),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDraft {
    pub name: String,
    pub git_name: String,
    pub git_email: String,
}

impl ProfileDraft {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.name.trim().is_empty() {
            return Err("Give the profile a name");
        }
        if self.git_name.trim().is_empty() {
            return Err("Enter the name used for your commits");
        }
        let email = self.git_email.trim();
        let has_both_sides = email
            .split_once('@')
            .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty());
        if !has_both_sides || email.contains(char::is_whitespace) {
            return Err("Enter a valid email address");
        }
        Ok(())
    }
}

impl Profile {
    pub fn identity(&self) -> Identity {
        Identity {
            name: self.git_name.clone(),
            email: self.git_email.clone(),
        }
    }

    pub fn repositories(&self) -> Vec<&PathBuf> {
        self.tabs
            .iter()
            .flat_map(|entry| match entry {
                TabEntry::Repository { path } => std::slice::from_ref(path).iter(),
                TabEntry::Folder { repositories, .. } => repositories.iter(),
            })
            .collect()
    }

    pub fn has_repository(&self, repository: &Path) -> bool {
        self.tab_of(repository).is_some()
    }

    pub fn tab_of(&self, repository: &Path) -> Option<usize> {
        self.tabs
            .iter()
            .position(|entry| entry.contains(repository))
    }

    pub fn folder_repositories(&self, folder: &str) -> &[PathBuf] {
        self.tabs
            .iter()
            .find_map(|entry| match entry {
                TabEntry::Folder { name, repositories } if name == folder => {
                    Some(repositories.as_slice())
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    pub fn folder_names(&self) -> Vec<String> {
        self.tabs
            .iter()
            .filter_map(|entry| match entry {
                TabEntry::Folder { name, .. } => Some(name.clone()),
                TabEntry::Repository { .. } => None,
            })
            .collect()
    }

    pub fn folder_of(&self, repository: &Path) -> Option<&str> {
        self.tabs.iter().find_map(|entry| match entry {
            TabEntry::Folder { name, .. } if entry.contains(repository) => Some(name.as_str()),
            _ => None,
        })
    }

    pub fn open_repository(&mut self, repository: &Path) {
        if !self.has_repository(repository) {
            self.tabs.push(TabEntry::Repository {
                path: repository.to_path_buf(),
            });
        }
        self.active_repository = Some(repository.to_path_buf());
        self.recent_repositories
            .retain(|recent| recent != repository);
        self.recent_repositories.insert(0, repository.to_path_buf());
        self.recent_repositories.truncate(RECENT_REPOSITORIES_LIMIT);
    }

    pub fn close_repository(&mut self, repository: &Path) {
        if self.active_repository.as_deref() == Some(repository) {
            let open = self.repositories();
            let position = open.iter().position(|path| path.as_path() == repository);
            self.active_repository = position.and_then(|position| {
                open.get(position + 1)
                    .or_else(|| {
                        position
                            .checked_sub(1)
                            .and_then(|previous| open.get(previous))
                    })
                    .map(|path| path.to_path_buf())
            });
        }
        self.detach(repository);
    }

    pub fn cycle_repository(&mut self, forward: bool) {
        let open = self.repositories();
        if open.is_empty() {
            return;
        }
        let current = self
            .active_repository
            .as_ref()
            .and_then(|active| open.iter().position(|path| *path == active));
        let next = match (current, forward) {
            (Some(index), true) => (index + 1) % open.len(),
            (Some(index), false) => (index + open.len() - 1) % open.len(),
            (None, true) => 0,
            (None, false) => open.len() - 1,
        };
        self.active_repository = Some(open[next].clone());
    }

    pub fn close_other_repositories(&mut self, repository: &Path) {
        let others: Vec<PathBuf> = self
            .repositories()
            .into_iter()
            .filter(|path| path.as_path() != repository)
            .cloned()
            .collect();
        let emptied: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|entry| match entry {
                TabEntry::Folder { name, repositories } if !repositories.is_empty() => {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
        for other in others {
            self.detach(&other);
        }
        for folder in emptied {
            self.delete_folder(&folder);
        }
        self.active_repository = Some(repository.to_path_buf());
    }

    pub fn move_repository(&mut self, repository: &Path, before: Option<&Path>) {
        if before == Some(repository) || !self.has_repository(repository) {
            return;
        }
        self.detach(repository);
        let index = before
            .and_then(|before| self.tab_of(before))
            .unwrap_or(self.tabs.len());
        self.tabs.insert(
            index,
            TabEntry::Repository {
                path: repository.to_path_buf(),
            },
        );
    }

    pub fn move_to_folder(&mut self, repository: &Path, folder: &str) {
        let folder = folder.trim();
        if folder.is_empty() || !self.has_repository(repository) {
            return;
        }
        if self.folder_of(repository) == Some(folder) {
            return;
        }
        let position = self.tab_of(repository).unwrap_or(self.tabs.len());
        self.detach(repository);
        let exists = self.tabs.iter().any(|entry| entry.is_folder_named(folder));
        if !exists {
            self.tabs.insert(
                position.min(self.tabs.len()),
                TabEntry::Folder {
                    name: folder.to_string(),
                    repositories: Vec::new(),
                },
            );
        }
        for entry in &mut self.tabs {
            if let TabEntry::Folder { name, repositories } = entry
                && name == folder
            {
                repositories.push(repository.to_path_buf());
            }
        }
    }

    pub fn remove_from_folder(&mut self, repository: &Path) {
        let Some(position) = self.tabs.iter().position(|entry| {
            matches!(entry, TabEntry::Folder { .. }) && entry.contains(repository)
        }) else {
            return;
        };
        self.tabs.insert(
            position + 1,
            TabEntry::Repository {
                path: repository.to_path_buf(),
            },
        );
        if let TabEntry::Folder { repositories, .. } = &mut self.tabs[position] {
            repositories.retain(|path| path != repository);
        }
    }

    pub fn has_folder(&self, folder: &str) -> bool {
        self.tabs.iter().any(|entry| entry.is_folder_named(folder))
    }

    pub fn create_folder(&mut self, folder: &str) -> bool {
        let folder = folder.trim();
        if folder.is_empty() || self.has_folder(folder) {
            return false;
        }
        self.tabs.push(TabEntry::Folder {
            name: folder.to_string(),
            repositories: Vec::new(),
        });
        true
    }

    pub fn delete_folder(&mut self, folder: &str) {
        self.tabs.retain(|entry| {
            !matches!(entry, TabEntry::Folder { name, repositories } if name == folder && repositories.is_empty())
        });
    }

    pub fn move_into_folder(&mut self, repository: &Path, folder: &str, before: Option<&Path>) {
        if before == Some(repository)
            || !self.has_repository(repository)
            || !self.has_folder(folder)
        {
            return;
        }
        self.detach(repository);
        for entry in &mut self.tabs {
            if let TabEntry::Folder { name, repositories } = entry
                && name == folder
            {
                let index = before
                    .and_then(|before| repositories.iter().position(|path| path == before))
                    .unwrap_or(repositories.len());
                repositories.insert(index, repository.to_path_buf());
            }
        }
    }

    pub fn move_folder(&mut self, folder: &str, before: Option<TabSpot>) {
        if before == Some(TabSpot::Folder(folder)) {
            return;
        }
        let Some(position) = self
            .tabs
            .iter()
            .position(|entry| entry.is_folder_named(folder))
        else {
            return;
        };
        if let Some(TabSpot::Repository(repository)) = before
            && self.tabs[position].contains(repository)
        {
            return;
        }
        let entry = self.tabs.remove(position);
        let index = before
            .and_then(|before| self.tabs.iter().position(|entry| entry.is_at(before)))
            .unwrap_or(self.tabs.len());
        self.tabs.insert(index, entry);
    }

    pub fn rename_folder(&mut self, folder: &str, new_name: &str) {
        let new_name = new_name.trim();
        let taken = self
            .tabs
            .iter()
            .any(|entry| entry.is_folder_named(new_name));
        if new_name.is_empty() || taken {
            return;
        }
        for entry in &mut self.tabs {
            if let TabEntry::Folder { name, .. } = entry
                && name == folder
            {
                *name = new_name.to_string();
            }
        }
    }

    pub fn ungroup_folder(&mut self, folder: &str) {
        let Some(position) = self
            .tabs
            .iter()
            .position(|entry| entry.is_folder_named(folder))
        else {
            return;
        };
        if let TabEntry::Folder { repositories, .. } = self.tabs.remove(position) {
            let entries = repositories
                .into_iter()
                .map(|path| TabEntry::Repository { path });
            self.tabs.splice(position..position, entries);
        }
    }

    pub fn close_folder(&mut self, folder: &str) {
        let closed: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|entry| entry.is_folder_named(folder))
            .flat_map(|entry| match entry {
                TabEntry::Folder { repositories, .. } => repositories.clone(),
                TabEntry::Repository { .. } => Vec::new(),
            })
            .collect();
        for repository in closed {
            self.close_repository(&repository);
        }
        self.delete_folder(folder);
    }

    fn detach(&mut self, repository: &Path) {
        self.tabs
            .retain(|entry| !matches!(entry, TabEntry::Repository { path } if path == repository));
        for entry in &mut self.tabs {
            if let TabEntry::Folder { repositories, .. } = entry {
                repositories.retain(|path| path != repository);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoadProblem {
    SetAside(PathBuf),
    Unreadable(String),
}

impl LoadProblem {
    fn message(&self) -> String {
        match self {
            LoadProblem::SetAside(kept) => format!(
                "The settings could not be read. They were kept in {} and the application started with empty settings.",
                kept.display()
            ),
            LoadProblem::Unreadable(error) => format!(
                "The settings could not be read and will not be changed during this session: {error}"
            ),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> (Self, Option<LoadProblem>) {
        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Err(error) => return (Self::default(), Some(set_aside(path, error.to_string()))),
        };
        match serde_json::from_str::<Self>(&content) {
            Ok(settings) => (settings.upgraded(), None),
            Err(error) => (Self::default(), Some(set_aside(path, error.to_string()))),
        }
    }

    fn upgraded(mut self) -> Self {
        if self.version < SETTINGS_VERSION
            && self.preferences.auto_fetch_minutes == PREVIOUS_AUTO_FETCH_MINUTES
        {
            self.preferences.auto_fetch_minutes = Preferences::default().auto_fetch_minutes;
        }
        self.version = SETTINGS_VERSION;
        self
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let content = serde_json::to_string_pretty(self)?;
        let temporary = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(temporary, path)
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        let id = self.active_profile?;
        self.profiles.iter().find(|profile| profile.id == id)
    }

    pub fn active_profile_mut(&mut self) -> Option<&mut Profile> {
        let id = self.active_profile?;
        self.profiles.iter_mut().find(|profile| profile.id == id)
    }

    pub fn profile_mut(&mut self, id: ProfileId) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|profile| profile.id == id)
    }

    pub fn add_profile(&mut self, draft: &ProfileDraft) -> ProfileId {
        let id = self
            .profiles
            .iter()
            .map(|profile| profile.id)
            .max()
            .map_or(1, |highest| highest + 1);
        self.profiles.push(Profile {
            id,
            name: draft.name.trim().to_string(),
            git_name: draft.git_name.trim().to_string(),
            git_email: draft.git_email.trim().to_string(),
            ..Profile::default()
        });
        if self.active_profile.is_none() {
            self.active_profile = Some(id);
        }
        id
    }

    pub fn update_profile(&mut self, id: ProfileId, draft: &ProfileDraft) {
        if let Some(profile) = self.profile_mut(id) {
            profile.name = draft.name.trim().to_string();
            profile.git_name = draft.git_name.trim().to_string();
            profile.git_email = draft.git_email.trim().to_string();
        }
    }

    pub fn set_profile_avatar(&mut self, id: ProfileId, avatar: Option<String>) -> Option<String> {
        let profile = self.profile_mut(id)?;
        if profile.avatar == avatar {
            return None;
        }
        std::mem::replace(&mut profile.avatar, avatar)
    }

    pub fn remove_profile(&mut self, id: ProfileId) {
        self.profiles.retain(|profile| profile.id != id);
        if self.active_profile == Some(id) {
            self.active_profile = self.profiles.first().map(|profile| profile.id);
        }
    }
}

pub struct SettingsStore {
    settings: Settings,
    writer: Option<SettingsWriter>,
    load_problem: Option<String>,
    save_problem: Option<String>,
}

impl Global for SettingsStore {}

impl SettingsStore {
    pub fn init(cx: &mut App) {
        let path = prepare_config_directory().join(SETTINGS_FILE);
        let (settings, problem) = Settings::load(&path);
        let writable = !matches!(problem, Some(LoadProblem::Unreadable(_)));
        let writer = writable.then(|| Self::start_writer(path, cx));
        cx.set_global(Self {
            settings,
            writer,
            load_problem: problem.as_ref().map(LoadProblem::message),
            save_problem: None,
        });
        cx.on_app_quit(|cx| {
            Self::flush(cx);
            async {}
        })
        .detach();
    }

    fn start_writer(path: PathBuf, cx: &mut App) -> SettingsWriter {
        let (outcomes, received) = async_channel::unbounded();
        cx.spawn(async move |cx| {
            while let Ok(outcome) = received.recv().await {
                cx.update(|cx| Self::show_save_outcome(outcome, cx));
            }
        })
        .detach();
        SettingsWriter::start(
            move |settings| settings.save(&path),
            move |outcome| {
                outcomes.send_blocking(outcome).ok();
            },
        )
    }

    fn show_save_outcome(outcome: std::io::Result<()>, cx: &mut App) {
        let problem = outcome
            .err()
            .map(|error| format!("The settings could not be saved: {error}"));
        let store = cx.global_mut::<Self>();
        if store.save_problem != problem {
            store.save_problem = problem;
            cx.refresh_windows();
        }
    }

    pub fn flush(cx: &App) {
        if let Some(writer) = &cx.global::<Self>().writer {
            writer.flush();
        }
    }

    #[cfg(test)]
    pub fn keep_in_memory(settings: Settings, cx: &mut App) {
        cx.set_global(Self {
            settings,
            writer: None,
            load_problem: None,
            save_problem: None,
        });
    }

    pub fn problem(cx: &App) -> Option<&str> {
        let store = cx.global::<Self>();
        store
            .save_problem
            .as_deref()
            .or(store.load_problem.as_deref())
    }

    pub fn get(cx: &App) -> &Settings {
        &cx.global::<Self>().settings
    }

    pub fn active_profile(cx: &App) -> Option<&Profile> {
        Self::get(cx).active_profile()
    }

    pub fn preferences(cx: &App) -> &Preferences {
        &Self::get(cx).preferences
    }

    pub fn update_preferences(cx: &mut App, change: impl FnOnce(&mut Preferences)) {
        Self::update(cx, |settings| change(&mut settings.preferences));
    }

    pub fn update_profile(cx: &mut App, change: impl FnOnce(&mut Profile)) {
        Self::update(cx, |settings| {
            if let Some(profile) = settings.active_profile_mut() {
                change(profile);
            }
        });
    }

    pub fn remember_window(cx: &mut App, placement: WindowPlacement) {
        if Self::get(cx).window.as_ref() != Some(&placement) {
            Self::update(cx, |settings| settings.window = Some(placement));
        }
    }

    pub fn update<R>(cx: &mut App, change: impl FnOnce(&mut Settings) -> R) -> R {
        let result = cx.update_global::<Self, R>(|store, _| {
            let result = change(&mut store.settings);
            if let Some(writer) = &store.writer {
                writer.save(store.settings.clone());
            }
            result
        });
        cx.refresh_windows();
        result
    }
}

fn set_aside(path: &Path, reason: String) -> LoadProblem {
    let Some(name) = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
    else {
        return LoadProblem::Unreadable(reason);
    };
    for attempt in 1..100 {
        let kept_name = if attempt == 1 {
            format!("{name}.invalid")
        } else {
            format!("{name}.invalid-{attempt}")
        };
        let kept = path.with_file_name(kept_name);
        if kept.exists() {
            continue;
        }
        return match std::fs::rename(path, &kept) {
            Ok(()) => LoadProblem::SetAside(kept),
            Err(error) => LoadProblem::Unreadable(format!("{reason} ({error})")),
        };
    }
    LoadProblem::Unreadable(reason)
}

pub fn config_directory() -> PathBuf {
    directory_from(
        std::env::var_os(CONFIG_DIRECTORY_VARIABLE),
        dirs::config_dir(),
    )
}

fn directory_from(chosen: Option<OsString>, config_parent: Option<PathBuf>) -> PathBuf {
    chosen
        .map(PathBuf::from)
        .or_else(|| config_parent.map(|parent| parent.join(SETTINGS_DIRECTORY)))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn prepare_config_directory() -> PathBuf {
    prepared_directory(
        std::env::var_os(CONFIG_DIRECTORY_VARIABLE),
        dirs::config_dir(),
    )
}

fn prepared_directory(chosen: Option<OsString>, config_parent: Option<PathBuf>) -> PathBuf {
    if chosen.is_none()
        && let Some(parent) = &config_parent
    {
        carry_over(
            &parent.join(PREVIOUS_SETTINGS_DIRECTORY),
            &parent.join(SETTINGS_DIRECTORY),
        )
        .ok();
    }
    directory_from(chosen, config_parent)
}

fn carry_over(previous: &Path, current: &Path) -> std::io::Result<bool> {
    if current.exists() || !previous.is_dir() {
        return Ok(false);
    }
    let mut staging_name = current.file_name().unwrap_or_default().to_os_string();
    staging_name.push(format!(".partial-{}", std::process::id()));
    let staging = current.with_file_name(staging_name);
    let copied = copy_folder(previous, &staging).and_then(|_| std::fs::rename(&staging, current));
    if copied.is_err() {
        std::fs::remove_dir_all(&staging).ok();
    }
    copied.map(|_| true)
}

fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&source, &target)?;
        } else if source.is_file() {
            std::fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(name: &str) -> ProfileDraft {
        ProfileDraft {
            name: name.to_string(),
            git_name: "Ada Lovelace".to_string(),
            git_email: "ada@example.com".to_string(),
        }
    }

    #[test]
    fn first_profile_becomes_active() {
        let mut settings = Settings::default();
        let work = settings.add_profile(&draft("Work"));
        let personal = settings.add_profile(&draft("Personal"));

        assert_ne!(work, personal);
        assert_eq!(settings.active_profile, Some(work));
        assert_eq!(settings.active_profile().unwrap().name, "Work");
    }

    #[test]
    fn removing_the_active_profile_falls_back_to_another() {
        let mut settings = Settings::default();
        let work = settings.add_profile(&draft("Work"));
        let personal = settings.add_profile(&draft("Personal"));

        settings.remove_profile(work);

        assert_eq!(settings.active_profile, Some(personal));
        settings.remove_profile(personal);
        assert_eq!(settings.active_profile, None);
    }

    #[test]
    fn validates_profile_drafts() {
        assert!(draft("Work").validate().is_ok());
        assert!(draft("  ").validate().is_err());
        let mut without_email = draft("Work");
        without_email.git_email = "ada.example.com".to_string();
        assert!(without_email.validate().is_err());
        let mut without_name = draft("Work");
        without_name.git_name = String::new();
        assert!(without_name.validate().is_err());
    }

    fn path(name: &str) -> PathBuf {
        PathBuf::from(format!("/code/{name}"))
    }

    fn profile_with(names: &[&str]) -> Profile {
        let mut profile = Profile::default();
        for name in names {
            profile.open_repository(&path(name));
        }
        profile
    }

    fn layout(profile: &Profile) -> Vec<String> {
        profile
            .tabs
            .iter()
            .map(|entry| match entry {
                TabEntry::Repository { path } => {
                    path.file_name().unwrap().to_string_lossy().into_owned()
                }
                TabEntry::Folder { name, repositories } => {
                    let names: Vec<_> = repositories
                        .iter()
                        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                        .collect();
                    format!("{name}[{}]", names.join(","))
                }
            })
            .collect()
    }

    #[test]
    fn opening_a_repository_activates_it_once() {
        let mut profile = profile_with(&["alpha", "beta"]);
        profile.open_repository(&path("alpha"));

        assert_eq!(layout(&profile), vec!["alpha", "beta"]);
        assert_eq!(profile.active_repository, Some(path("alpha")));
        assert_eq!(
            profile.recent_repositories,
            vec![path("alpha"), path("beta")]
        );
    }

    #[test]
    fn closing_the_active_repository_activates_a_neighbour() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);
        profile.active_repository = Some(path("beta"));

        profile.close_repository(&path("beta"));
        assert_eq!(profile.active_repository, Some(path("gamma")));
        profile.close_repository(&path("gamma"));
        assert_eq!(profile.active_repository, Some(path("alpha")));
        profile.close_repository(&path("alpha"));
        assert_eq!(profile.active_repository, None);
        assert!(profile.tabs.is_empty());
    }

    #[test]
    fn closing_another_repository_keeps_the_active_one() {
        let mut profile = profile_with(&["alpha", "beta"]);

        profile.close_repository(&path("alpha"));

        assert_eq!(profile.active_repository, Some(path("beta")));
        assert_eq!(layout(&profile), vec!["beta"]);
    }

    #[test]
    fn groups_repositories_into_folders() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);

        profile.move_to_folder(&path("beta"), "Client");
        profile.move_to_folder(&path("alpha"), "Client");

        assert_eq!(layout(&profile), vec!["Client[beta,alpha]", "gamma"]);
        assert_eq!(profile.folder_of(&path("alpha")), Some("Client"));
        assert_eq!(profile.folder_names(), vec!["Client"]);
        assert_eq!(profile.repositories().len(), 3);
    }

    #[test]
    fn finds_the_tab_of_a_repository_and_the_content_of_a_folder() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);
        profile.move_to_folder(&path("gamma"), "Client");
        profile.move_to_folder(&path("alpha"), "Client");

        assert_eq!(profile.tab_of(&path("beta")), Some(0));
        assert_eq!(profile.tab_of(&path("alpha")), Some(1));
        assert_eq!(profile.tab_of(&path("delta")), None);
        assert_eq!(
            profile.folder_repositories("Client"),
            [path("gamma"), path("alpha")]
        );
        assert!(profile.folder_repositories("Archive").is_empty());
    }

    #[test]
    fn keeps_folders_once_they_are_empty_until_they_are_deleted() {
        let mut profile = profile_with(&["alpha", "beta"]);
        profile.move_to_folder(&path("alpha"), "Client");

        profile.remove_from_folder(&path("alpha"));
        assert_eq!(layout(&profile), vec!["Client[]", "alpha", "beta"]);

        profile.move_to_folder(&path("beta"), "Client");
        profile.delete_folder("Client");
        assert_eq!(layout(&profile), vec!["Client[beta]", "alpha"]);

        profile.remove_from_folder(&path("beta"));
        profile.delete_folder("Client");
        assert_eq!(layout(&profile), vec!["beta", "alpha"]);
    }

    #[test]
    fn creates_empty_folders_with_unique_names_at_the_end() {
        let mut profile = profile_with(&["alpha"]);

        assert!(profile.create_folder(" Client "));
        assert!(!profile.create_folder("Client"));
        assert!(!profile.create_folder("  "));

        assert_eq!(layout(&profile), vec!["alpha", "Client[]"]);
        assert!(profile.has_folder("Client"));
    }

    #[test]
    fn drags_repositories_into_and_out_of_folders() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);
        profile.create_folder("Client");

        profile.move_into_folder(&path("gamma"), "Client", None);
        profile.move_into_folder(&path("alpha"), "Client", Some(&path("gamma")));
        assert_eq!(layout(&profile), vec!["beta", "Client[alpha,gamma]"]);

        profile.move_into_folder(&path("gamma"), "Client", Some(&path("alpha")));
        assert_eq!(layout(&profile), vec!["beta", "Client[gamma,alpha]"]);

        profile.move_repository(&path("alpha"), Some(&path("beta")));
        assert_eq!(layout(&profile), vec!["alpha", "beta", "Client[gamma]"]);

        profile.move_into_folder(&path("beta"), "Archive", None);
        assert_eq!(layout(&profile), vec!["alpha", "beta", "Client[gamma]"]);
    }

    #[test]
    fn reorders_folders_between_tabs() {
        let mut profile = profile_with(&["alpha", "beta"]);
        profile.create_folder("Client");
        profile.create_folder("Archive");

        profile.move_folder("Archive", Some(TabSpot::Repository(&path("alpha"))));
        assert_eq!(
            layout(&profile),
            vec!["Archive[]", "alpha", "beta", "Client[]"]
        );

        profile.move_folder("Client", Some(TabSpot::Folder("Archive")));
        assert_eq!(
            layout(&profile),
            vec!["Client[]", "Archive[]", "alpha", "beta"]
        );

        profile.move_folder("Client", None);
        assert_eq!(
            layout(&profile),
            vec!["Archive[]", "alpha", "beta", "Client[]"]
        );

        profile.move_folder("Client", Some(TabSpot::Folder("Client")));
        assert_eq!(
            layout(&profile),
            vec!["Archive[]", "alpha", "beta", "Client[]"]
        );
    }

    #[test]
    fn renames_ungroups_and_closes_folders() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);
        profile.move_to_folder(&path("alpha"), "Client");
        profile.move_to_folder(&path("beta"), "Client");

        profile.rename_folder("Client", "Customer");
        assert_eq!(layout(&profile), vec!["Customer[alpha,beta]", "gamma"]);

        profile.ungroup_folder("Customer");
        assert_eq!(layout(&profile), vec!["alpha", "beta", "gamma"]);

        profile.move_to_folder(&path("gamma"), "Archive");
        profile.close_folder("Archive");
        assert_eq!(layout(&profile), vec!["alpha", "beta"]);
        assert_eq!(profile.active_repository, Some(path("beta")));
    }

    #[test]
    fn reorders_repositories() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);

        profile.move_repository(&path("gamma"), Some(&path("alpha")));
        assert_eq!(layout(&profile), vec!["gamma", "alpha", "beta"]);

        profile.move_repository(&path("gamma"), None);
        assert_eq!(layout(&profile), vec!["alpha", "beta", "gamma"]);
    }

    #[test]
    fn closes_every_other_repository() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);
        profile.move_to_folder(&path("alpha"), "Client");

        profile.close_other_repositories(&path("beta"));

        assert_eq!(layout(&profile), vec!["beta"]);
        assert_eq!(profile.active_repository, Some(path("beta")));
    }

    #[test]
    fn cycles_through_repositories_in_both_directions() {
        let mut profile = profile_with(&["alpha", "beta", "gamma"]);
        profile.move_to_folder(&path("beta"), "Client");

        profile.cycle_repository(true);
        assert_eq!(profile.active_repository, Some(path("alpha")));
        profile.cycle_repository(false);
        assert_eq!(profile.active_repository, Some(path("gamma")));
        profile.active_repository = None;
        profile.cycle_repository(true);
        assert_eq!(profile.active_repository, Some(path("alpha")));
        profile.cycle_repository(true);
        assert_eq!(profile.active_repository, Some(path("beta")));
    }

    #[test]
    fn keeps_a_limited_list_of_recent_repositories() {
        let mut profile = Profile::default();
        for index in 0..20 {
            profile.open_repository(&path(&format!("repo{index}")));
        }

        assert_eq!(profile.recent_repositories.len(), RECENT_REPOSITORIES_LIMIT);
        assert_eq!(profile.recent_repositories[0], path("repo19"));
    }

    #[test]
    fn reads_settings_written_before_preferences_existed() {
        let settings: Settings =
            serde_json::from_str(r#"{"profiles":[],"active_profile":null}"#).unwrap();

        assert_eq!(settings.preferences, Preferences::default());
        assert_eq!(settings.preferences.auto_fetch_minutes, 1);
    }

    fn upgraded(content: &str) -> Settings {
        serde_json::from_str::<Settings>(content)
            .unwrap()
            .upgraded()
    }

    #[test]
    fn settings_saved_with_the_previous_default_fetch_every_minute() {
        let settings = upgraded(r#"{"preferences":{"auto_fetch_minutes":5}}"#);

        assert_eq!(settings.preferences.auto_fetch_minutes, 1);
        assert_eq!(settings.version, SETTINGS_VERSION);
    }

    #[test]
    fn settings_saved_before_the_upgrade_keep_any_other_fetch_interval() {
        for minutes in [0, 1, 15, 30] {
            let settings = upgraded(&format!(
                r#"{{"preferences":{{"auto_fetch_minutes":{minutes}}}}}"#
            ));
            assert_eq!(settings.preferences.auto_fetch_minutes, minutes);
        }
    }

    #[test]
    fn settings_saved_after_the_upgrade_keep_five_minutes_when_chosen() {
        let mut settings = Settings::default();
        settings.preferences.auto_fetch_minutes = 5;
        let saved = serde_json::to_string(&settings).unwrap();

        assert!(saved.contains(r#""version":1"#));
        assert_eq!(upgraded(&saved).preferences.auto_fetch_minutes, 5);
    }

    #[test]
    fn upgrades_the_fetch_interval_once_when_loading_older_settings() {
        let directory =
            std::env::temp_dir().join(format!("gitkrab-upgraded-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        std::fs::write(&path, r#"{"preferences":{"auto_fetch_minutes":5}}"#).unwrap();

        let (mut settings, problem) = Settings::load(&path);
        assert_eq!(problem, None);
        assert_eq!(settings.preferences.auto_fetch_minutes, 1);

        settings.preferences.auto_fetch_minutes = 5;
        settings.save(&path).unwrap();
        let (reloaded, _) = Settings::load(&path);
        std::fs::remove_dir_all(&directory).unwrap();

        assert_eq!(reloaded.preferences.auto_fetch_minutes, 5);
    }

    #[test]
    fn keeps_the_side_panel_widths_across_restarts() {
        let settings: Settings =
            serde_json::from_str(r#"{"preferences":{"appearance":"dark","show_sidebar":true}}"#)
                .unwrap();
        assert_eq!(settings.preferences.sidebar_width, None);
        assert_eq!(settings.preferences.details_width, None);

        let mut settings = settings;
        settings.preferences.sidebar_width = Some(214);
        settings.preferences.details_width = Some(402);
        let saved = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.preferences.sidebar_width, Some(214));
        assert_eq!(loaded.preferences.details_width, Some(402));
    }

    #[test]
    fn keeps_the_graph_column_widths_across_restarts() {
        let mut settings: Settings =
            serde_json::from_str(r#"{"preferences":{"sidebar_width":250}}"#).unwrap();
        assert_eq!(settings.preferences.labels_column_width, None);
        assert_eq!(settings.preferences.graph_column_width, None);

        settings.preferences.labels_column_width = Some(164);
        settings.preferences.graph_column_width = Some(520);
        let saved = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.preferences.labels_column_width, Some(164));
        assert_eq!(loaded.preferences.graph_column_width, Some(520));
        assert_eq!(loaded.preferences.sidebar_width, Some(250));
    }

    #[test]
    fn shows_remote_avatars_unless_turned_off() {
        let settings: Settings =
            serde_json::from_str(r#"{"preferences":{"appearance":"light"}}"#).unwrap();
        assert!(settings.preferences.show_remote_avatars);

        let mut settings = settings;
        settings.preferences.show_remote_avatars = false;
        let saved = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!loaded.preferences.show_remote_avatars);
    }

    #[test]
    fn new_settings_follow_the_system_appearance() {
        let preferences = Settings::default().preferences;

        assert_eq!(preferences.appearance, Appearance::System);
        assert_eq!(preferences.system_appearance, None);
    }

    #[test]
    fn follows_the_system_appearance_when_none_was_stored() {
        let settings: Settings =
            serde_json::from_str(r#"{"version":1,"preferences":{"auto_fetch_minutes":0}}"#)
                .unwrap();

        assert_eq!(settings.preferences.appearance, Appearance::System);
        assert_eq!(settings.preferences.system_appearance, None);
        assert_eq!(settings.preferences.auto_fetch_minutes, 0);
    }

    #[test]
    fn keeps_the_appearance_chosen_before_the_system_one_was_offered() {
        for (stored, appearance) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let settings: Settings = serde_json::from_str(&format!(
                r#"{{"version":1,"preferences":{{"appearance":"{stored}","auto_fetch_minutes":0,"show_remote_avatars":false}}}}"#
            ))
            .unwrap();

            assert_eq!(settings.preferences.appearance, appearance);
            assert_eq!(settings.preferences.system_appearance, None);
            assert_eq!(settings.preferences.auto_fetch_minutes, 0);
        }
    }

    #[test]
    fn saves_and_reads_back_every_appearance() {
        for (appearance, stored) in [
            (Appearance::System, "system"),
            (Appearance::Dark, "dark"),
            (Appearance::Light, "light"),
        ] {
            let mut settings = Settings::default();
            settings.preferences.appearance = appearance;
            settings.preferences.system_appearance = Some(ThemeMode::Dark);
            let saved = serde_json::to_string(&settings).unwrap();
            let loaded: Settings = serde_json::from_str(&saved).unwrap();

            assert!(saved.contains(&format!(r#""appearance":"{stored}""#)));
            assert!(saved.contains(r#""system_appearance":"dark""#));
            assert_eq!(loaded, settings);
        }
    }

    #[test]
    fn keeps_a_profile_avatar_and_hands_back_the_one_it_replaces() {
        let mut settings: Settings =
            serde_json::from_str(r#"{"profiles":[{"id":1,"name":"Work"}]}"#).unwrap();
        assert_eq!(settings.profiles[0].avatar, None);

        assert_eq!(
            settings.set_profile_avatar(1, Some("a.png".to_string())),
            None
        );
        assert_eq!(
            settings.set_profile_avatar(1, Some("a.png".to_string())),
            None
        );
        assert_eq!(
            settings.set_profile_avatar(1, Some("b.png".to_string())),
            Some("a.png".to_string())
        );
        assert_eq!(settings.set_profile_avatar(2, None), None);
        let saved = serde_json::to_string(&settings).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.profiles[0].avatar.as_deref(), Some("b.png"));
        assert_eq!(
            settings.set_profile_avatar(1, None),
            Some("b.png".to_string())
        );
    }

    #[test]
    fn reads_settings_saved_before_the_window_was_remembered() {
        let settings: Settings = serde_json::from_str(
            r#"{"version":1,"profiles":[],"active_profile":null,"preferences":{"appearance":"dark"}}"#,
        )
        .unwrap();

        assert_eq!(settings.window, None);
        assert_eq!(settings.preferences.appearance, Appearance::Dark);
    }

    #[test]
    fn saves_and_reads_back_the_window_placement() {
        let settings = Settings {
            window: Some(WindowPlacement {
                x: Some(-1280),
                y: Some(40),
                width: 1600,
                height: 1000,
                maximized: true,
                fullscreen: false,
                display: Some("2c5a9f9e-0d1b-4c7e-9a43-1f00c2b7d5e1".to_string()),
            }),
            ..Settings::default()
        };
        let saved = serde_json::to_string(&settings).unwrap();

        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), settings);
    }

    #[test]
    fn fills_in_the_window_fields_missing_from_the_file() {
        let settings: Settings =
            serde_json::from_str(r#"{"window":{"width":1200,"height":800,"fullscreen":true}}"#)
                .unwrap();

        assert_eq!(
            settings.window,
            Some(WindowPlacement {
                width: 1200,
                height: 800,
                fullscreen: true,
                ..WindowPlacement::default()
            })
        );
    }

    #[test]
    fn forgets_an_unreadable_window_placement_and_keeps_everything_else() {
        let directory =
            std::env::temp_dir().join(format!("gitkrab-window-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        let windows = [
            r#""wide""#,
            "null",
            r#"{"display":5}"#,
            r#"{"width":-5}"#,
            r#"{"x":1e12}"#,
            r#"{"maximized":"yes"}"#,
        ];
        let mut outcomes = Vec::new();
        for window in windows {
            std::fs::write(
                &path,
                format!(r#"{{"profiles":[{{"id":3,"name":"Work"}}],"active_profile":3,"window":{window}}}"#),
            )
            .unwrap();
            let (settings, problem) = Settings::load(&path);
            outcomes.push((settings.window, settings.active_profile, problem));
        }
        std::fs::remove_dir_all(&directory).unwrap();

        for (window, outcome) in windows.iter().zip(outcomes) {
            assert_eq!(outcome, (None, Some(3), None), "{window}");
        }
    }

    #[test]
    fn saves_and_loads_settings() {
        let directory =
            std::env::temp_dir().join(format!("gitkrab-settings-{}", std::process::id()));
        let path = directory.join("settings.json");
        let mut settings = Settings::default();
        settings.add_profile(&draft("Work"));

        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        std::fs::remove_dir_all(&directory).unwrap();

        assert_eq!(loaded, (settings, None));
        assert_eq!(Settings::load(&path), (Settings::default(), None));
    }

    #[test]
    fn keeps_an_unreadable_file_aside_instead_of_replacing_it() {
        let directory =
            std::env::temp_dir().join(format!("gitkrab-broken-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        std::fs::write(&path, r#"{"profiles":[{"id":1,"name":"Wo"#).unwrap();

        let (settings, problem) = Settings::load(&path);
        let kept = directory.join("settings.json.invalid");
        assert_eq!(settings, Settings::default());
        assert_eq!(problem, Some(LoadProblem::SetAside(kept.clone())));
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_to_string(&kept).unwrap(),
            r#"{"profiles":[{"id":1,"name":"Wo"#
        );

        std::fs::write(&path, "not json").unwrap();
        let (_, second) = Settings::load(&path);
        assert_eq!(
            second,
            Some(LoadProblem::SetAside(
                directory.join("settings.json.invalid-2")
            ))
        );
        assert_eq!(
            std::fs::read_to_string(&kept).unwrap(),
            r#"{"profiles":[{"id":1,"name":"Wo"#
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    fn config_parent(name: &str) -> PathBuf {
        let parent = std::env::temp_dir().join(format!("gitkrab-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        std::fs::create_dir_all(&parent).unwrap();
        parent
    }

    #[test]
    fn carries_the_previous_settings_profiles_and_avatars_over_to_the_new_folder() {
        let parent = config_parent("carried-over-settings");
        let previous = parent.join(PREVIOUS_SETTINGS_DIRECTORY);
        let current = parent.join(SETTINGS_DIRECTORY);
        let mut settings = Settings::default();
        let work = settings.add_profile(&draft("Work"));
        settings.set_profile_avatar(work, Some("avatar-1-100.png".to_string()));
        settings.save(&previous.join(SETTINGS_FILE)).unwrap();
        std::fs::write(previous.join("avatar-1-100.png"), b"profile picture").unwrap();
        std::fs::create_dir_all(previous.join("avatar-cache")).unwrap();
        std::fs::write(previous.join("avatar-cache").join("ada.png"), b"cached").unwrap();

        assert!(carry_over(&previous, &current).unwrap());

        assert_eq!(
            Settings::load(&current.join(SETTINGS_FILE)),
            (settings.clone(), None)
        );
        assert_eq!(
            std::fs::read(current.join("avatar-1-100.png")).unwrap(),
            b"profile picture"
        );
        assert_eq!(
            std::fs::read(current.join("avatar-cache").join("ada.png")).unwrap(),
            b"cached"
        );
        assert_eq!(
            Settings::load(&previous.join(SETTINGS_FILE)),
            (settings, None)
        );
        let mut names: Vec<_> = std::fs::read_dir(&parent)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, [SETTINGS_DIRECTORY, PREVIOUS_SETTINGS_DIRECTORY]);
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn claiming_the_running_instance_keeps_the_settings_carried_over_from_the_previous_folder() {
        use crate::command_line::OpenRequest;
        use crate::instance::{Channel, Claim};

        let parent = config_parent("carried-over-before-claiming");
        let mut settings = Settings::default();
        settings.add_profile(&draft("Work"));
        settings
            .save(&parent.join(PREVIOUS_SETTINGS_DIRECTORY).join(SETTINGS_FILE))
            .unwrap();

        let directory = prepared_directory(None, Some(parent.clone()));
        let claimed = Channel::for_config_directory(&directory).claim(&OpenRequest::default());
        let next_start = prepared_directory(None, Some(parent.clone()));

        assert!(matches!(claimed, Ok(Claim::Owned(_))));
        assert_eq!(directory, parent.join(SETTINGS_DIRECTORY));
        assert_eq!(next_start, directory);
        assert_eq!(
            Settings::load(&directory.join(SETTINGS_FILE)),
            (settings, None)
        );
        drop(claimed);
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn leaves_the_previous_settings_alone_for_a_chosen_settings_folder() {
        let parent = config_parent("chosen-settings-folder");
        let chosen = parent.join("chosen");
        Settings::default()
            .save(&parent.join(PREVIOUS_SETTINGS_DIRECTORY).join(SETTINGS_FILE))
            .unwrap();

        let directory = prepared_directory(Some(chosen.clone().into()), Some(parent.clone()));

        assert_eq!(directory, chosen);
        assert!(!parent.join(SETTINGS_DIRECTORY).exists());
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn never_replaces_settings_already_in_the_new_folder() {
        let parent = config_parent("kept-settings");
        let previous = parent.join(PREVIOUS_SETTINGS_DIRECTORY);
        let current = parent.join(SETTINGS_DIRECTORY);
        std::fs::create_dir_all(&previous).unwrap();
        std::fs::write(previous.join(SETTINGS_FILE), "{\"profiles\":[]}").unwrap();
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join(SETTINGS_FILE), "{}").unwrap();

        assert!(!carry_over(&previous, &current).unwrap());

        assert_eq!(
            std::fs::read_to_string(current.join(SETTINGS_FILE)).unwrap(),
            "{}"
        );
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn starts_fresh_when_there_were_no_previous_settings() {
        let parent = config_parent("fresh-settings");
        let current = parent.join(SETTINGS_DIRECTORY);

        assert!(!carry_over(&parent.join(PREVIOUS_SETTINGS_DIRECTORY), &current).unwrap());

        assert!(!current.exists());
        std::fs::remove_dir_all(&parent).unwrap();
    }
}
