use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::component::{ActiveTheme, TitleBar, h_flex, status_bar::StatusBar, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Decorations, Entity, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, Styled, Subscription, Task, TitlebarOptions, Window,
    WindowDecorations, WindowOptions, div, px,
};

use crate::brand::{APP_ID, APP_NAME, window_icon};
use crate::git::{GitResult, Repository};
use crate::settings::{Profile, ProfileId, SettingsStore, WindowPlacement};
use crate::theme::{self, Palette};
use crate::ui::onboarding::Onboarding;
use crate::ui::profile_menu::ProfileMenu;
use crate::ui::repository::{RepositoryView, TOOLBAR_HEIGHT};
use crate::ui::spinner::Spinner;
use crate::ui::start_page::StartPage;
use crate::ui::tab_bar::{TabBar, repository_label};
use crate::ui::window_placement;
use crate::version::VERSION;

const MENU_ROW_HEIGHT: f32 = 30.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Os {
    Linux,
    Windows,
    Macos,
}

const OS: Os = if cfg!(target_os = "macos") {
    Os::Macos
} else if cfg!(target_os = "windows") {
    Os::Windows
} else {
    Os::Linux
};

impl Os {
    fn shows_menus_in_window(self) -> bool {
        self != Os::Macos
    }

    fn ignores_window_state_before_mapping(self) -> bool {
        self == Os::Linux
    }

    fn restores_window_position(self) -> bool {
        self != Os::Linux
    }

    fn needs_own_title_bar(self, decorations: Decorations) -> bool {
        match self {
            Os::Linux => matches!(decorations, Decorations::Client { .. }),
            Os::Windows => false,
            Os::Macos => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopRow {
    TitleBar,
    MenuRow,
    Nothing,
}

fn top_row(os: Os, decorations: Decorations, onboarding: bool) -> TopRow {
    if os.needs_own_title_bar(decorations) {
        TopRow::TitleBar
    } else if onboarding {
        TopRow::Nothing
    } else {
        TopRow::MenuRow
    }
}

fn frame_options(os: Os) -> WindowOptions {
    match os {
        Os::Linux => WindowOptions {
            window_decorations: Some(WindowDecorations::Server),
            ..WindowOptions::default()
        },
        Os::Windows => WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                appears_transparent: false,
                ..TitlebarOptions::default()
            }),
            ..WindowOptions::default()
        },
        Os::Macos => TitleBar::window_options(),
    }
}

pub fn open_main_window(cx: &mut App) {
    let (display_id, window_bounds) =
        window_placement::initial_bounds(cx, OS.restores_window_position());
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        window_min_size: Some(window_placement::MINIMUM_SIZE),
        app_id: Some(APP_ID.to_string()),
        icon: window_icon(),
        ..frame_options(OS)
    };
    if let Err(error) = gpui_kit::open_window(options, cx, |window, cx| {
        if OS.ignores_window_state_before_mapping() {
            window_placement::enter_state(window, window_bounds);
        }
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
    Opening,
    Ready(Entity<RepositoryView>),
    Failed(SharedString),
}

pub struct Workspace {
    menu_bar: Option<Entity<AppMenuBar>>,
    onboarding: Option<Entity<Onboarding>>,
    profile: Option<ProfileId>,
    repositories: HashMap<PathBuf, OpenedRepository>,
    shown: Option<PathBuf>,
    title: SharedString,
    tab_strip: ScrollHandle,
    placement: Option<WindowPlacement>,
    saving_placement: Task<()>,
    _subscriptions: [Subscription; 4],
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title(APP_NAME);
        theme::follow_system_appearance(window);
        let mut workspace = Self {
            menu_bar: OS.shows_menus_in_window().then(|| AppMenuBar::new(cx)),
            onboarding: None,
            profile: None,
            repositories: HashMap::new(),
            shown: None,
            title: APP_NAME.into(),
            tab_strip: ScrollHandle::new(),
            placement: None,
            saving_placement: Task::ready(()),
            _subscriptions: [
                cx.observe_global_in::<SettingsStore>(window, Self::follow_settings),
                cx.observe_window_bounds(window, Self::placement_changed),
                cx.on_release(|workspace, cx| workspace.save_placement(cx)),
                cx.on_app_quit(|workspace, cx| {
                    workspace.save_placement(cx);
                    SettingsStore::flush(cx);
                    async {}
                }),
            ],
        };
        workspace.follow_settings(window, cx);
        workspace
    }

    pub fn active_repository(&self) -> Option<Entity<RepositoryView>> {
        match self.repositories.get(self.shown.as_ref()?)? {
            OpenedRepository::Ready(view) => Some(view.clone()),
            OpenedRepository::Opening | OpenedRepository::Failed(_) => None,
        }
    }

    pub fn add_opened(
        &mut self,
        repository: Repository,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(profile) = SettingsStore::active_profile(cx) {
            self.follow_profile(profile.id);
        }
        let path = repository.location().to_path_buf();
        if !matches!(
            self.repositories.get(&path),
            Some(OpenedRepository::Ready(_))
        ) {
            let opened = Self::opened_repository(Ok(repository), window, cx);
            self.repositories.insert(path, opened);
            cx.notify();
        }
    }

    fn placement_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self
            .placement
            .as_ref()
            .or(SettingsStore::get(cx).window.as_ref());
        let placement =
            window_placement::observed(previous, window, cx, OS.restores_window_position());
        if self.placement.as_ref() == Some(&placement) {
            return;
        }
        self.placement = Some(placement);
        self.saving_placement = cx.spawn(async move |workspace, cx| {
            cx.background_executor()
                .timer(window_placement::SAVE_DELAY)
                .await;
            workspace
                .update(cx, |workspace, cx| workspace.save_placement(cx))
                .ok();
        });
    }

    fn save_placement(&self, cx: &mut App) {
        if let Some(placement) = self.placement.clone() {
            SettingsStore::remember_window(cx, placement);
        }
    }

    fn follow_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_onboarding(window, cx);
        self.sync_repositories(window, cx);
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
        self.follow_profile(profile.id);
        self.repositories
            .retain(|path, _| profile.has_repository(path));
        let active = profile.active_repository.clone();
        let active_tab = active.as_deref().and_then(|active| profile.tab_of(active));

        let title = window_title(active.as_deref());
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        if active != self.shown {
            self.shown = active.clone();
            if let Some(tab) = active_tab {
                self.tab_strip.scroll_to_item(tab);
            }
            if let Some(OpenedRepository::Ready(view)) =
                active.as_ref().and_then(|path| self.repositories.get(path))
            {
                view.update(cx, |view, cx| view.refresh(cx));
            }
        }

        if let Some(path) = active
            && !self.repositories.contains_key(&path)
        {
            Self::open_in_background(path.clone(), window, cx);
            self.repositories.insert(path, OpenedRepository::Opening);
        }
    }

    fn follow_profile(&mut self, profile: ProfileId) {
        if self.profile != Some(profile) {
            self.repositories.clear();
            self.profile = Some(profile);
        }
    }

    fn open_in_background(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |workspace, cx| {
            let location = path.clone();
            let opened = cx
                .background_spawn(async move { Repository::open(&location) })
                .await;
            workspace
                .update_in(cx, |workspace, window, cx| {
                    workspace.finish_opening(path, opened, window, cx)
                })
                .ok();
        })
        .detach();
    }

    fn finish_opening(
        &mut self,
        path: PathBuf,
        opened: GitResult<Repository>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.repositories.get(&path),
            Some(OpenedRepository::Opening)
        ) {
            let opened = Self::opened_repository(opened, window, cx);
            self.repositories.insert(path, opened);
            cx.notify();
        }
    }

    fn opened_repository(
        opened: GitResult<Repository>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> OpenedRepository {
        match opened {
            Ok(repository) => {
                let identity = SettingsStore::active_profile(cx).map(Profile::identity);
                let repository = repository.with_identity(identity);
                OpenedRepository::Ready(cx.new(|cx| RepositoryView::new(repository, window, cx)))
            }
            Err(error) => OpenedRepository::Failed(error.to_string().into()),
        }
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let menu_bar = self.menu_bar.clone().filter(|_| self.onboarding.is_none());
        TitleBar::new()
            .child(h_flex().flex_1().children(menu_bar))
            .child(
                div()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child(self.title.clone()),
            )
            .child(div().flex_1())
    }

    fn render_menu_row(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu_bar = self.menu_bar.clone()?;
        let theme = cx.theme();
        Some(
            h_flex()
                .h(px(MENU_ROW_HEIGHT))
                .flex_shrink_0()
                .px_1()
                .bg(theme.title_bar)
                .border_b_1()
                .border_color(theme.title_bar_border)
                .child(menu_bar),
        )
    }

    fn render_top_row(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let onboarding = self.onboarding.is_some();
        match top_row(OS, window.window_decorations(), onboarding) {
            TopRow::TitleBar => Some(self.render_title_bar(cx).into_any_element()),
            TopRow::MenuRow => self.render_menu_row(cx).map(IntoElement::into_any_element),
            TopRow::Nothing => None,
        }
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

    fn render_opening(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        h_flex()
            .size_full()
            .justify_center()
            .gap_2()
            .bg(palette.canvas)
            .text_color(palette.text_muted)
            .child(Spinner::new())
            .child("Opening the repository")
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(path) = self.shown.as_deref() else {
            return self.render_start_page(cx);
        };
        match self.repositories.get(path) {
            Some(OpenedRepository::Ready(view)) => view.clone().into_any_element(),
            Some(OpenedRepository::Failed(message)) => self.render_failure(path, message, cx),
            Some(OpenedRepository::Opening) | None => self.render_opening(cx),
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
        let body = match &self.onboarding {
            Some(onboarding) => div().flex_1().child(onboarding.clone()).into_any_element(),
            None => v_flex()
                .flex_1()
                .overflow_hidden()
                .child(TabBar::new(self.tab_strip.clone()))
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
            .children(self.render_top_row(window, cx))
            .child(body)
            .child(self.render_status_bar(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::component::ThemeMode;
    use gpui_kit::test::{TestAppContextExt, TestWindowExt};
    use gpui_kit::{AnyWindowHandle, TestAppContext, Tiling};

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::settings::{Appearance, ProfileDraft, Settings};
    use crate::{actions, theme, ui};

    fn state_of(workspace: &Workspace, path: &Path) -> &'static str {
        match workspace.repositories.get(path) {
            None => "absent",
            Some(OpenedRepository::Opening) => "opening",
            Some(OpenedRepository::Ready(_)) => "ready",
            Some(OpenedRepository::Failed(_)) => "failed",
        }
    }

    fn open_workspace(
        settings: Settings,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Workspace>) {
        cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            actions::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Workspace::new(window, cx))
            })
            .unwrap()
        })
    }

    fn draft(name: &str) -> ProfileDraft {
        ProfileDraft {
            name: name.to_string(),
            git_name: "Ada Lovelace".to_string(),
            git_email: "ada@example.com".to_string(),
        }
    }

    fn settings_with_tabs(tabs: &[&Path]) -> Settings {
        let mut settings = Settings::default();
        let profile = settings.add_profile(&draft("Work"));
        if let Some(profile) = settings.profile_mut(profile) {
            for tab in tabs {
                profile.open_repository(tab);
            }
        }
        settings
    }

    fn open_workspace_on(
        tab: &Path,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Workspace>) {
        open_workspace(settings_with_tabs(&[tab]), cx)
    }

    fn update_profile(cx: &mut TestAppContext, change: impl FnOnce(&mut Profile)) {
        cx.update(|cx| SettingsStore::update_profile(cx, change));
    }

    fn states_of<const N: usize>(
        workspace: &Entity<Workspace>,
        paths: [&Path; N],
        cx: &mut TestAppContext,
    ) -> [&'static str; N] {
        workspace.read_with(cx, |workspace, _| {
            paths.map(|path| state_of(workspace, path))
        })
    }

    fn title_of(handle: AnyWindowHandle, cx: &mut TestAppContext) -> Option<String> {
        gpui_kit::VisualTestContext::from_window(handle, cx).window_title()
    }

    #[cfg(target_os = "linux")]
    fn leave_the_decorations_to_the_app(handle: AnyWindowHandle, cx: &mut TestAppContext) {
        let client = Decorations::Client {
            tiling: Tiling::default(),
        };
        cx.simulate_window_decorations_change(handle, client);
    }

    #[cfg(target_os = "linux")]
    fn shown_title_bar_and_menus(handle: AnyWindowHandle, cx: &mut TestAppContext) -> (bool, bool) {
        use gpui_kit::test::TestQueryExt;

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (
                window.try_find("title-bar").is_some(),
                !window.find_all_by_label("File").is_empty(),
            )
        })
        .unwrap()
    }

    fn first_frame(
        tab: &Path,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<Workspace>, &'static str) {
        let (handle, workspace) = open_workspace_on(tab, cx);
        let state = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                state_of(workspace.read(cx), tab)
            })
            .unwrap();
        (handle, workspace, state)
    }

    #[gpui_kit::test]
    fn renders_a_restored_tab_without_waiting_for_its_repository(cx: &mut TestAppContext) {
        let test = TestRepository::new();

        let (_, _, state) = first_frame(test.repository.location(), cx);

        assert_eq!(state, "opening");
    }

    #[gpui_kit::test]
    async fn reports_a_restored_tab_that_is_no_longer_a_repository(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let missing = test.repository.location().join("missing");

        let (handle, workspace, first) = first_frame(&missing, cx);
        let watched = workspace.clone();
        let path = missing.clone();
        cx.wait_for(handle, Duration::from_secs(5), move |_, cx| {
            state_of(watched.read(cx), &path) == "failed"
        })
        .await;
        let message = workspace.read_with(cx, |workspace, _| {
            match workspace.repositories.get(&missing) {
                Some(OpenedRepository::Failed(message)) => message.to_string(),
                _ => String::new(),
            }
        });

        assert_eq!(first, "opening");
        assert_eq!(message, Repository::open(&missing).unwrap_err().to_string());
    }

    #[gpui_kit::test]
    fn opens_and_closes_the_tabs_as_the_settings_change(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let location = test.repository.location();
        let (handle, workspace) = open_workspace(settings_with_tabs(&[]), cx);

        update_profile(cx, |profile| profile.open_repository(location));
        let [opened] = states_of(&workspace, [location], cx);
        let opened_title = title_of(handle, cx);
        update_profile(cx, |profile| profile.close_repository(location));
        let [closed] = states_of(&workspace, [location], cx);
        let closed_title = title_of(handle, cx);

        assert_eq!(opened, "opening");
        assert_eq!(opened_title, Some(window_title(Some(location)).to_string()));
        assert_eq!(closed, "absent");
        assert_eq!(closed_title, Some(APP_NAME.to_string()));
    }

    #[gpui_kit::test]
    fn trades_the_tabs_of_one_profile_for_those_of_the_profile_it_switches_to(
        cx: &mut TestAppContext,
    ) {
        let work = TestRepository::new();
        let home = TestRepository::new();
        let (work_tab, home_tab) = (work.repository.location(), home.repository.location());
        let mut settings = settings_with_tabs(&[work_tab]);
        let other = settings.add_profile(&draft("Home"));
        if let Some(profile) = settings.profile_mut(other) {
            profile.open_repository(home_tab);
        }
        let (handle, workspace) = open_workspace(settings, cx);

        let before = states_of(&workspace, [work_tab, home_tab], cx);
        cx.update(|cx| SettingsStore::update(cx, |settings| settings.active_profile = Some(other)));
        let after = states_of(&workspace, [work_tab, home_tab], cx);

        assert_eq!(before, ["opening", "absent"]);
        assert_eq!(after, ["absent", "opening"]);
        assert_eq!(
            title_of(handle, cx),
            Some(window_title(Some(home_tab)).to_string())
        );
    }

    #[gpui_kit::test]
    fn keeps_a_repository_opened_while_switching_to_the_profile_that_takes_it(
        cx: &mut TestAppContext,
    ) {
        let work = TestRepository::new();
        let home = TestRepository::new();
        let (work_tab, home_tab) = (work.repository.location(), home.repository.location());
        let mut settings = settings_with_tabs(&[work_tab]);
        let other = settings.add_profile(&draft("Home"));
        let (handle, workspace) = open_workspace(settings, cx);

        cx.update_window(handle, |_, window, cx| {
            SettingsStore::update(cx, |settings| {
                settings.active_profile = Some(other);
                if let Some(profile) = settings.profile_mut(other) {
                    profile.open_repository(home_tab);
                }
            });
            workspace.update(cx, |workspace, cx| {
                workspace.add_opened(home.repository.clone(), window, cx)
            });
        })
        .unwrap();

        assert_eq!(
            states_of(&workspace, [work_tab, home_tab], cx),
            ["absent", "ready"]
        );
    }

    #[gpui_kit::test]
    fn leaves_the_onboarding_once_a_profile_exists_and_returns_to_it_without_one(
        cx: &mut TestAppContext,
    ) {
        let (_, workspace) = open_workspace(Settings::default(), cx);
        let onboarding = |cx: &mut TestAppContext| {
            workspace.read_with(cx, |workspace, _| workspace.onboarding.is_some())
        };

        let at_start = onboarding(cx);
        let profile = cx.update(|cx| {
            SettingsStore::update(cx, |settings| settings.add_profile(&draft("Work")))
        });
        let with_a_profile = onboarding(cx);
        cx.update(|cx| SettingsStore::update(cx, |settings| settings.remove_profile(profile)));
        let without_a_profile = onboarding(cx);

        assert!(at_start);
        assert!(!with_a_profile);
        assert!(without_a_profile);
    }

    #[gpui_kit::test]
    fn scrolls_the_tab_strip_to_the_tab_that_becomes_active(cx: &mut TestAppContext) {
        let tabs: Vec<PathBuf> = (0..60)
            .map(|index| PathBuf::from(format!("/nowhere/repository-{index}")))
            .collect();
        let listed: Vec<&Path> = tabs.iter().map(PathBuf::as_path).collect();
        let mut settings = settings_with_tabs(&listed);
        if let Some(profile) = settings.active_profile_mut() {
            profile.active_repository = tabs.first().cloned();
        }
        let (handle, workspace) = open_workspace(settings, cx);
        let scrolled = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
            workspace.read_with(cx, |workspace, _| workspace.tab_strip.offset().x)
        };

        let on_the_first = scrolled(cx);
        update_profile(cx, |profile| {
            profile.active_repository = tabs.last().cloned()
        });
        let on_the_last = scrolled(cx);
        update_profile(cx, |profile| {
            profile.active_repository = tabs.first().cloned()
        });
        let back_on_the_first = scrolled(cx);

        assert_eq!(on_the_first, px(0.));
        assert!(on_the_last < px(0.));
        assert_eq!(back_on_the_first, px(0.));
    }

    fn shown_appearance_after_opening(settings: Settings, cx: &mut TestAppContext) -> ThemeMode {
        open_workspace(settings, cx);
        cx.run_until_parked();
        cx.update(|cx| cx.theme().mode)
    }

    #[gpui_kit::test]
    fn takes_the_appearance_its_window_reports_when_following_the_system(cx: &mut TestAppContext) {
        let shown = shown_appearance_after_opening(Settings::default(), cx);

        assert_eq!(shown, ThemeMode::Light);
    }

    #[gpui_kit::test]
    fn keeps_the_chosen_appearance_whatever_its_window_reports(cx: &mut TestAppContext) {
        let mut settings = Settings::default();
        settings.preferences.appearance = Appearance::Dark;

        let shown = shown_appearance_after_opening(settings, cx);

        assert_eq!(shown, ThemeMode::Dark);
    }

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn shows_the_menus_under_the_title_bar_the_system_draws(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let location = test.repository.location();
        let (handle, _) = open_workspace_on(location, cx);

        let (title_bar, menus) = shown_title_bar_and_menus(handle, cx);
        let title = gpui_kit::VisualTestContext::from_window(handle, cx).window_title();

        assert!(!title_bar);
        assert!(menus);
        assert_eq!(title, Some(window_title(Some(location)).to_string()));
    }

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn draws_its_own_title_bar_when_the_system_leaves_the_decorations_to_it(
        cx: &mut TestAppContext,
    ) {
        let test = TestRepository::new();
        let (handle, _) = open_workspace_on(test.repository.location(), cx);

        leave_the_decorations_to_the_app(handle, cx);
        let (title_bar, menus) = shown_title_bar_and_menus(handle, cx);

        assert!(title_bar);
        assert!(menus);
    }

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn draws_its_own_title_bar_without_the_menus_during_onboarding(cx: &mut TestAppContext) {
        let (handle, workspace) = open_workspace(Settings::default(), cx);

        leave_the_decorations_to_the_app(handle, cx);
        let (title_bar, menus) = shown_title_bar_and_menus(handle, cx);
        let onboarding = workspace.read_with(cx, |workspace, _| workspace.onboarding.is_some());

        assert!(onboarding);
        assert!(title_bar);
        assert!(!menus);
    }

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn shows_neither_title_bar_nor_menus_during_onboarding(cx: &mut TestAppContext) {
        let (handle, workspace) = open_workspace(Settings::default(), cx);

        let (title_bar, menus) = shown_title_bar_and_menus(handle, cx);
        let onboarding = workspace.read_with(cx, |workspace, _| workspace.onboarding.is_some());

        assert!(onboarding);
        assert!(!title_bar);
        assert!(!menus);
    }

    fn remembered_window(cx: &mut TestAppContext) -> Option<WindowPlacement> {
        cx.update(|cx| SettingsStore::get(cx).window.clone())
    }

    #[gpui_kit::test]
    fn remembers_the_window_size_once_resizing_settles(cx: &mut TestAppContext) {
        let (handle, _) = open_workspace(Settings::default(), cx);

        for width in [1000., 1100., 1234.] {
            cx.simulate_window_resize(handle, gpui_kit::size(px(width), px(700.)));
            cx.executor()
                .advance_clock(window_placement::SAVE_DELAY / 2);
        }
        cx.run_until_parked();
        let while_resizing = remembered_window(cx);
        cx.executor().advance_clock(window_placement::SAVE_DELAY);
        cx.run_until_parked();
        let settled = remembered_window(cx).unwrap();

        assert_eq!(while_resizing, None);
        assert_eq!(
            (
                settled.width,
                settled.height,
                settled.maximized,
                settled.fullscreen
            ),
            (1234, 700, false, false)
        );
    }

    #[gpui_kit::test]
    fn remembers_the_window_at_once_when_it_closes(cx: &mut TestAppContext) {
        let (handle, _) = open_workspace(Settings::default(), cx);

        cx.simulate_window_resize(handle, gpui_kit::size(px(1250.), px(810.)));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        let remembered = remembered_window(cx).unwrap();

        assert_eq!((remembered.width, remembered.height), (1250, 810));
    }

    #[gpui_kit::test]
    fn remembers_the_window_at_once_when_the_app_quits(cx: &mut TestAppContext) {
        let (handle, _) = open_workspace(Settings::default(), cx);

        cx.simulate_window_resize(handle, gpui_kit::size(px(1300.), px(820.)));
        cx.run_until_parked();
        cx.update(|cx| cx.shutdown());
        let remembered = remembered_window(cx).unwrap();

        assert_eq!((remembered.width, remembered.height), (1300, 820));
    }

    #[test]
    fn lets_the_system_draw_the_title_bar_except_on_macos() {
        let cases = [
            (
                Os::Linux,
                None,
                Some(false),
                Some(WindowDecorations::Server),
                false,
            ),
            (Os::Windows, Some("GitKrab"), Some(false), None, false),
            (Os::Macos, None, Some(true), None, true),
        ];
        for (os, title, transparent, decorations, owns_drag) in cases {
            let options = frame_options(os);
            let titlebar = options.titlebar.as_ref();

            assert_eq!(
                titlebar.and_then(|titlebar| titlebar.title.as_deref()),
                title,
                "{os:?}"
            );
            assert_eq!(
                titlebar.map(|titlebar| titlebar.appears_transparent),
                transparent,
                "{os:?}"
            );
            assert_eq!(options.window_decorations, decorations, "{os:?}");
            assert_eq!(options.app_owns_titlebar_drag, owns_drag, "{os:?}");
        }
    }

    #[test]
    fn picks_the_top_row_from_the_system_and_the_decorations_it_grants() {
        let client = Decorations::Client {
            tiling: Tiling::default(),
        };
        let server = Decorations::Server;
        let cases = [
            (Os::Linux, client, false, TopRow::TitleBar),
            (Os::Linux, client, true, TopRow::TitleBar),
            (Os::Linux, server, false, TopRow::MenuRow),
            (Os::Linux, server, true, TopRow::Nothing),
            (Os::Windows, server, false, TopRow::MenuRow),
            (Os::Windows, server, true, TopRow::Nothing),
            (Os::Windows, client, false, TopRow::MenuRow),
            (Os::Macos, server, false, TopRow::TitleBar),
            (Os::Macos, server, true, TopRow::TitleBar),
            (Os::Macos, client, false, TopRow::TitleBar),
        ];
        for (os, decorations, onboarding, row) in cases {
            assert_eq!(
                top_row(os, decorations, onboarding),
                row,
                "{os:?} {decorations:?} onboarding: {onboarding}"
            );
        }
    }

    #[test]
    fn restores_the_window_position_except_on_linux() {
        assert!(!Os::Linux.restores_window_position());
        assert!(Os::Windows.restores_window_position());
        assert!(Os::Macos.restores_window_position());
    }

    #[test]
    fn asks_again_for_the_saved_window_state_only_on_linux() {
        assert!(Os::Linux.ignores_window_state_before_mapping());
        assert!(!Os::Windows.ignores_window_state_before_mapping());
        assert!(!Os::Macos.ignores_window_state_before_mapping());
    }

    #[test]
    fn keeps_the_menus_in_the_window_except_on_macos() {
        assert!(Os::Linux.shows_menus_in_window());
        assert!(Os::Windows.shows_menus_in_window());
        assert!(!Os::Macos.shows_menus_in_window());
    }

    #[test]
    fn names_the_window_after_the_open_repository_and_the_application() {
        assert_eq!(
            window_title(Some(Path::new("/home/dev/repos/demo"))),
            "demo - GitKrab"
        );
        assert_eq!(window_title(None), "GitKrab");
    }
}
