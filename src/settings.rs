use std::path::{Path, PathBuf};

use gpui_kit::{App, BorrowAppContext, Global};
use serde::{Deserialize, Serialize};

const SETTINGS_DIRECTORY: &str = "gitrsui";
const SETTINGS_FILE: &str = "settings.json";
const CONFIG_DIRECTORY_VARIABLE: &str = "GITRSUI_CONFIG_DIR";

pub type ProfileId = u64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub profiles: Vec<Profile>,
    pub active_profile: Option<ProfileId>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub git_name: String,
    pub git_email: String,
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

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|content| serde_json::from_str(&content).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let content = serde_json::to_string_pretty(self)?;
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, content)?;
        std::fs::rename(temporary, path)
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        let id = self.active_profile?;
        self.profiles.iter().find(|profile| profile.id == id)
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

    pub fn remove_profile(&mut self, id: ProfileId) {
        self.profiles.retain(|profile| profile.id != id);
        if self.active_profile == Some(id) {
            self.active_profile = self.profiles.first().map(|profile| profile.id);
        }
    }
}

pub struct SettingsStore {
    settings: Settings,
    path: PathBuf,
}

impl Global for SettingsStore {}

impl SettingsStore {
    pub fn init(cx: &mut App) {
        let path = settings_path();
        let settings = Settings::load(&path);
        cx.set_global(Self { settings, path });
    }

    pub fn get(cx: &App) -> &Settings {
        &cx.global::<Self>().settings
    }

    pub fn update<R>(cx: &mut App, change: impl FnOnce(&mut Settings) -> R) -> R {
        let result = cx.update_global::<Self, R>(|store, _| {
            let result = change(&mut store.settings);
            if let Err(error) = store.settings.save(&store.path) {
                eprintln!("failed to save the settings: {error}");
            }
            result
        });
        cx.refresh_windows();
        result
    }
}

fn settings_path() -> PathBuf {
    let directory = std::env::var_os(CONFIG_DIRECTORY_VARIABLE)
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|directory| directory.join(SETTINGS_DIRECTORY)))
        .unwrap_or_else(|| PathBuf::from("."));
    directory.join(SETTINGS_FILE)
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

    #[test]
    fn saves_and_loads_settings() {
        let directory =
            std::env::temp_dir().join(format!("gitrsui-settings-{}", std::process::id()));
        let path = directory.join("settings.json");
        let mut settings = Settings::default();
        settings.add_profile(&draft("Work"));

        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        std::fs::remove_dir_all(&directory).unwrap();

        assert_eq!(loaded, settings);
        assert_eq!(Settings::load(&path), Settings::default());
    }
}
