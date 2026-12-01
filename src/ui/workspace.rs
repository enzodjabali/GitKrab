use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::{TitleBar, h_flex, status_bar::StatusBar, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, WindowBounds, WindowDecorations, WindowOptions, div,
    prelude::FluentBuilder, px, size,
};

use crate::brand::{APP_ID, APP_NAME, window_icon};
use crate::git::Repository;
use crate::settings::{ProfileId, SettingsStore};
use crate::theme::Palette;
use crate::ui::onboarding::Onboarding;
use crate::ui::profile_menu::ProfileMenu;
use crate::ui::repository::{RepositoryView, TOOLBAR_HEIGHT};
use crate::ui::start_page::StartPage;
use crate::ui::tab_bar::{TabBar, repository_label};
use crate::version::VERSION;

pub fn open_main_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(960.), px(600.))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.to_string()),
        icon: window_icon(),
        ..TitleBar::window_options()
    };
    if let Err(error) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Workspace::new(window, cx))
    }) {
        eprintln!("failed to open the main window: {error}");
        cx.quit();
    }
}

fn window_title(active: Option<&Path>) -> SharedString {
    match active {
        Some(path) => format!("{} - {APP_NAME}", repository_label(path)).into(),
        None => APP_NAME.into(),
    }
}

enum OpenedRepository {
    Ready(Entity<RepositoryView>),
    Failed(SharedString),
}

pub struct Workspace {
    menu_bar: Entity<AppMenuBar>,
    onboarding: Option<Entity<Onboarding>>,
    profile: Option<ProfileId>,
    repositories: HashMap<PathBuf, OpenedRepository>,
    shown: Option<PathBuf>,
    title: SharedString,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title(APP_NAME);
        Self {
            menu_bar: AppMenuBar::new(cx),
            onboarding: None,
            profile: None,
            repositories: HashMap::new(),
            shown: None,
            title: APP_NAME.into(),
        }
    }

    pub fn active_repository(&self, cx: &App) -> Option<Entity<RepositoryView>> {
        let active = SettingsStore::active_profile(cx)?
            .active_repository
            .as_ref()?;
        match self.repositories.get(active)? {
            OpenedRepository::Ready(view) => Some(view.clone()),
            OpenedRepository::Failed(_) => None,
        }
    }

    fn sync_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_profile = SettingsStore::active_profile(cx).is_some();
        if has_profile {
            self.onboarding = None;
        } else if self.onboarding.is_none() {
            self.onboarding = Some(cx.new(|cx| Onboarding::new(window, cx)));
        }
    }

    fn sync_repositories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = SettingsStore::active_profile(cx) else {
            self.repositories.clear();
            self.profile = None;
            return;
        };
        if self.profile != Some(profile.id) {
            self.repositories.clear();
            self.profile = Some(profile.id);
        }
        let open: Vec<PathBuf> = profile.repositories().into_iter().cloned().collect();
        let active = profile.active_repository.clone();
        let identity = profile.identity();
        self.repositories.retain(|path, _| open.contains(path));

        let title = window_title(active.as_deref());
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        if active != self.shown {
            self.shown = active.clone();
            if let Some(OpenedRepository::Ready(view)) =
                active.as_ref().and_then(|path| self.repositories.get(path))
            {
                view.update(cx, |view, cx| view.refresh(cx));
            }
        }

        if let Some(path) = active
            && !self.repositories.contains_key(&path)
        {
            let opened = match Repository::open(&path) {
                Ok(repository) => {
                    let repository = repository.with_identity(Some(identity));
                    OpenedRepository::Ready(
                        cx.new(|cx| RepositoryView::new(repository, window, cx)),
                    )
                }
                Err(error) => OpenedRepository::Failed(error.to_string().into()),
            };
            self.repositories.insert(path, opened);
        }
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let shows_menu_bar = !cfg!(target_os = "macos") && self.onboarding.is_none();
        TitleBar::new()
            .child(
                h_flex()
                    .flex_1()
                    .when(shows_menu_bar, |side| side.child(self.menu_bar.clone())),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child(self.title.clone()),
            )
            .child(div().flex_1())
    }

    fn render_start_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .h(px(TOOLBAR_HEIGHT))
                    .flex_shrink_0()
                    .px_3()
                    .justify_end()
                    .bg(palette.toolbar)
                    .border_b_1()
                    .border_color(palette.separator)
                    .child(ProfileMenu),
            )
            .child(div().flex_1().overflow_hidden().child(StartPage))
            .into_any_element()
    }

    fn render_failure(
        &self,
        path: &Path,
        message: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let closed = path.to_path_buf();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(palette.canvas)
            .child(
                div()
                    .text_color(palette.text_strong)
                    .child("This repository cannot be opened"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child(message.clone()),
            )
            .child(
                Button::new("close-missing-repository")
                    .cursor_pointer()
                    .label("Close the tab")
                    .on_click(move |_, _, cx| {
                        let closed = closed.clone();
                        SettingsStore::update_profile(cx, |profile| {
                            profile.close_repository(&closed)
                        });
                    }),
            )
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let active =
            SettingsStore::active_profile(cx).and_then(|profile| profile.active_repository.clone());
        let Some(path) = active else {
            return self.render_start_page(cx);
        };
        match self.repositories.get(&path) {
            Some(OpenedRepository::Ready(view)) => view.clone().into_any_element(),
            Some(OpenedRepository::Failed(message)) => self.render_failure(&path, message, cx),
            None => div().into_any_element(),
        }
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = Palette::of(cx).danger;
        let problem = SettingsStore::problem(cx).map(|problem| {
            div()
                .text_color(danger)
                .truncate()
                .child(problem.to_string())
        });
        let status = StatusBar::new();
        let status = match problem {
            Some(problem) => status.left(problem),
            None => status,
        };
        status.right(format!("{APP_NAME} {VERSION}"))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_onboarding(window, cx);
        self.sync_repositories(window, cx);
        let body = match &self.onboarding {
            Some(onboarding) => div().flex_1().child(onboarding.clone()).into_any_element(),
            None => v_flex()
                .flex_1()
                .overflow_hidden()
                .child(TabBar)
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .child(self.render_content(cx)),
                )
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(self.render_title_bar(cx))
            .child(body)
            .child(self.render_status_bar(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_window_after_the_open_repository_and_the_application() {
        assert_eq!(
            window_title(Some(Path::new("/home/dev/repos/demo"))),
            "demo - Gitrsui"
        );
        assert_eq!(window_title(None), "Gitrsui");
    }
}
