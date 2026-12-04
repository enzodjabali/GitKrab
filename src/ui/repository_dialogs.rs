use std::cell::Cell;
use std::path::{Path, PathBuf};

use gpui_kit::base::Root;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div, px,
};

use crate::git::Repository;
use crate::settings::{ProfileId, SettingsStore};
use crate::theme::Palette;
use crate::ui::dialog::{TitleWithClose, confirm_footer, open_dialog};
use crate::ui::folder_browser::pick_folder;
use crate::ui::spinner::Spinner;
use crate::ui::workspace::Workspace;

const DIALOG_WIDTH: f32 = 520.;
const DEFAULT_BRANCH: &str = "main";

pub fn open_repository(path: &Path, window: &mut Window, cx: &mut App) {
    let path = path.to_path_buf();
    window
        .spawn(cx, async move |cx| {
            let opened = cx
                .background_spawn(async move { Repository::open(&path) })
                .await;
            cx.update(|window, cx| match opened {
                Ok(repository) => show_repository(repository, window, cx),
                Err(error) => window.push_notification(Notification::error(error.to_string()), cx),
            })
            .ok();
        })
        .detach();
}

fn show_repository(repository: Repository, window: &mut Window, cx: &mut App) {
    if let Some(profile) = SettingsStore::get(cx).active_profile {
        show_repository_in_profile(profile, repository, window, cx);
    }
}

pub fn show_repository_in_profile(
    profile: ProfileId,
    repository: Repository,
    window: &mut Window,
    cx: &mut App,
) {
    let location = repository.location().to_path_buf();
    let found = SettingsStore::update(cx, |settings| {
        let found = settings
            .profile_mut(profile)
            .map(|chosen| chosen.open_repository(&location))
            .is_some();
        if found {
            settings.active_profile = Some(profile);
        }
        found
    });
    if !found {
        return;
    }
    let workspace = Root::read(window, cx)
        .view()
        .clone()
        .downcast::<Workspace>();
    if let Ok(workspace) = workspace {
        workspace.update(cx, |workspace, cx| {
            workspace.add_opened(repository, window, cx)
        });
    }
}

pub fn browse_for_repository(window: &mut Window, cx: &mut App) {
    pick_folder(window, cx, |path, window, cx| {
        open_repository(&path, window, cx)
    });
}

pub fn open_clone_dialog(window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| CloneForm::new(window, cx));
    let needs_focus = Cell::new(true);
    open_dialog(window, cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            form.read(cx).url.focus_handle(cx).focus(window, cx);
        }
        let submitted_form = form.clone();
        dialog
            .title_with_close("Clone a repo")
            .width(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, window, cx| {
                submitted_form.update(cx, |form, cx| form.start(window, cx));
                false
            })
            .footer(confirm_footer("Clone the repo"))
    });
}

pub fn open_init_dialog(window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| InitForm::new(window, cx));
    let needs_focus = Cell::new(true);
    open_dialog(window, cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            form.read(cx).name.focus_handle(cx).focus(window, cx);
        }
        let submitted_form = form.clone();
        dialog
            .title_with_close("Start a local repo")
            .width(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, window, cx| {
                submitted_form.update(cx, |form, cx| form.create(window, cx))
            })
            .footer(confirm_footer("Create repository"))
    });
}

pub fn repository_name_from_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    url.rsplit(['/', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

fn default_parent_folder() -> String {
    dirs::home_dir()
        .map(|home| home.display().to_string())
        .unwrap_or_default()
}

fn target_folder(parent: &str, name: &str) -> Result<PathBuf, &'static str> {
    let parent = parent.trim();
    let name = name.trim();
    if parent.is_empty() || !Path::new(parent).is_dir() {
        return Err("Choose an existing folder");
    }
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err("Enter a name for the repository");
    }
    let target = Path::new(parent).join(name);
    let is_free = match std::fs::read_dir(&target) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => !target.exists(),
    };
    if is_free {
        Ok(target)
    } else {
        Err("The target folder already exists and is not empty")
    }
}

fn remove_created(target: &Path, existed: bool) {
    if !existed {
        let _ = std::fs::remove_dir_all(target);
        return;
    }
    if let Ok(entries) = std::fs::read_dir(target) {
        for entry in entries.flatten() {
            let path = entry.path();
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
        }
    }
}

fn folder_field(
    input: &Entity<InputState>,
    on_browse: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .gap_2()
        .child(div().flex_1().child(Input::new(input)))
        .child(
            Button::new("browse")
                .cursor_pointer()
                .label("Browse")
                .on_click(move |_, window, cx| on_browse(window, cx)),
        )
}

fn error_line(error: &Option<SharedString>, cx: &App) -> Option<impl IntoElement + use<>> {
    let color = Palette::of(cx).danger;
    error
        .clone()
        .map(|error| div().text_sm().text_color(color).child(error))
}

fn browse_into(input: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    let input = input.downgrade();
    pick_folder(window, cx, move |path, window, cx| {
        let text = path.display().to_string();
        input
            .update(cx, |input, cx| input.set_value(text, window, cx))
            .ok();
    });
}

pub struct CloneForm {
    url: Entity<InputState>,
    parent_folder: Entity<InputState>,
    name: Entity<InputState>,
    derived_name: String,
    cloning: bool,
    error: Option<SharedString>,
    _subscription: Subscription,
}

impl CloneForm {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://example.com/team/project.git")
        });
        let parent_folder =
            cx.new(|cx| InputState::new(window, cx).default_value(default_parent_folder()));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("project"));
        let subscription = cx.subscribe_in(&url, window, Self::on_url_event);
        Self {
            url,
            parent_folder,
            name,
            derived_name: String::new(),
            cloning: false,
            error: None,
            _subscription: subscription,
        }
    }

    fn on_url_event(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let name_was_derived = self.name.read(cx).value().as_ref() == self.derived_name;
        self.derived_name = repository_name_from_url(&self.url.read(cx).value());
        if name_was_derived {
            let name = self.derived_name.clone();
            self.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cloning {
            return;
        }
        let url = self.url.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.fail("Enter the URL of the repository", cx);
            return;
        }
        let parent = self.parent_folder.read(cx).value();
        let name = self.name.read(cx).value();
        let target = match target_folder(&parent, &name) {
            Ok(target) => target,
            Err(message) => {
                self.fail(message, cx);
                return;
            }
        };

        self.cloning = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |form, cx| {
            let result = cx
                .background_spawn(async move { Repository::clone_from(&url, &target) })
                .await;
            let form_is_shown = form
                .update(cx, |form, cx| {
                    form.cloning = false;
                    cx.notify();
                })
                .is_ok();
            cx.update(|window, cx| match result {
                Ok(repository) => {
                    if form_is_shown {
                        window.close_dialog(cx);
                    }
                    show_repository(repository, window, cx);
                }
                Err(error) if form_is_shown => {
                    form.update(cx, |form, cx| form.fail(error.to_string(), cx))
                        .ok();
                }
                Err(error) => {
                    window.push_notification(
                        Notification::error(format!("The clone failed: {error}")),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }
}

impl Render for CloneForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let parent_folder = self.parent_folder.clone();
        v_flex()
            .gap_3()
            .child(
                v_form()
                    .child(field().label("URL").child(Input::new(&self.url)))
                    .child(
                        field()
                            .label("Where to clone to")
                            .child(folder_field(&self.parent_folder, move |window, cx| {
                                browse_into(&parent_folder, window, cx)
                            })),
                    )
                    .child(field().label("Folder name").child(Input::new(&self.name))),
            )
            .children(self.cloning.then(|| {
                h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child(Spinner::new())
                    .child("Cloning, closing this dialog does not stop it")
            }))
            .children(error_line(&self.error, cx))
    }
}

pub struct InitForm {
    name: Entity<InputState>,
    parent_folder: Entity<InputState>,
    branch: Entity<InputState>,
    first_commit: bool,
    error: Option<SharedString>,
}

impl InitForm {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("project"));
        let parent_folder =
            cx.new(|cx| InputState::new(window, cx).default_value(default_parent_folder()));
        let branch = cx.new(|cx| InputState::new(window, cx).default_value(DEFAULT_BRANCH));
        Self {
            name,
            parent_folder,
            branch,
            first_commit: true,
            error: None,
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let parent = self.parent_folder.read(cx).value();
        let name = self.name.read(cx).value();
        let branch = self.branch.read(cx).value().trim().to_string();
        let target = match target_folder(&parent, &name) {
            Ok(target) => target,
            Err(message) => return self.fail(message, cx),
        };
        if branch.is_empty() {
            return self.fail("Enter the name of the first branch", cx);
        }
        if !Repository::is_valid_branch_name(&branch) {
            return self.fail("This is not a valid branch name", cx);
        }

        let existed = target.exists();
        let identity = SettingsStore::active_profile(cx).map(|profile| profile.identity());
        let created = Repository::init(&target, &branch).and_then(|repository| {
            let repository = repository.with_identity(identity);
            if self.first_commit {
                repository.create_first_commit()?;
            }
            Ok(repository)
        });
        match created {
            Ok(repository) => {
                show_repository(repository, window, cx);
                true
            }
            Err(error) => {
                remove_created(&target, existed);
                self.fail(error.to_string(), cx)
            }
        }
    }

    fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) -> bool {
        self.error = Some(message.into());
        cx.notify();
        false
    }
}

impl Render for InitForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parent_folder = self.parent_folder.clone();
        v_flex()
            .gap_3()
            .child(
                v_form()
                    .child(field().label("Name").child(Input::new(&self.name)))
                    .child(
                        field()
                            .label("Initialize in")
                            .child(folder_field(&self.parent_folder, move |window, cx| {
                                browse_into(&parent_folder, window, cx)
                            })),
                    )
                    .child(
                        field()
                            .label("First branch")
                            .child(Input::new(&self.branch)),
                    ),
            )
            .child(
                Checkbox::new("first-commit")
                    .cursor_pointer()
                    .label("Create a first commit with a README")
                    .checked(self.first_commit)
                    .on_click(cx.listener(|form, checked: &bool, _, cx| {
                        form.first_commit = *checked;
                        cx.notify();
                    })),
            )
            .children(error_line(&self.error, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_repository_names_from_urls() {
        assert_eq!(
            repository_name_from_url("https://example.com/team/project.git"),
            "project"
        );
        assert_eq!(
            repository_name_from_url("ssh://git@example.com:5022/team/project.git/"),
            "project"
        );
        assert_eq!(
            repository_name_from_url("git@example.com:project"),
            "project"
        );
        assert_eq!(repository_name_from_url("  "), "");
    }

    #[test]
    fn checks_branch_names_and_cleans_up_after_a_failure() {
        assert!(Repository::is_valid_branch_name("main"));
        assert!(Repository::is_valid_branch_name("feature/login"));
        assert!(!Repository::is_valid_branch_name("my branch"));
        assert!(!Repository::is_valid_branch_name("main."));
        assert!(!Repository::is_valid_branch_name("-main"));
        assert!(!Repository::is_valid_branch_name("@"));

        let parent = std::env::temp_dir().join(format!("gitkrab-cleanup-{}", std::process::id()));
        let fresh = parent.join("fresh");
        let empty = parent.join("empty");
        std::fs::create_dir_all(empty.join(".git")).unwrap();
        std::fs::write(empty.join("README.md"), "# empty\n").unwrap();
        std::fs::create_dir_all(fresh.join(".git")).unwrap();

        remove_created(&fresh, false);
        remove_created(&empty, true);

        assert!(!fresh.exists());
        assert!(empty.exists());
        assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn validates_the_target_folder() {
        let parent = std::env::temp_dir().join(format!("gitkrab-target-{}", std::process::id()));
        std::fs::create_dir_all(parent.join("taken")).unwrap();
        std::fs::write(parent.join("taken").join("file"), "").unwrap();
        std::fs::create_dir_all(parent.join("empty")).unwrap();
        let parent_text = parent.display().to_string();

        let fresh = target_folder(&parent_text, "fresh");
        let empty = target_folder(&parent_text, "empty");
        let taken = target_folder(&parent_text, "taken");
        let nameless = target_folder(&parent_text, " ");
        let nested = target_folder(&parent_text, "a/b");
        let missing_parent = target_folder("/definitely/not/here", "fresh");
        std::fs::remove_dir_all(&parent).unwrap();

        assert_eq!(fresh, Ok(parent.join("fresh")));
        assert_eq!(empty, Ok(parent.join("empty")));
        assert!(taken.is_err());
        assert!(nameless.is_err());
        assert!(nested.is_err());
        assert!(missing_parent.is_err());
    }
}
