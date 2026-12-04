use std::cell::Cell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::actions::{SelectDown, SelectUp};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Context, FocusHandle, Global, InteractiveElement,
    IntoElement, KeyBinding, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Task, TestSupportExt, Window, div, px,
};

use crate::command_line::OpenRequest;
use crate::git::Repository;
use crate::settings::{Profile, ProfileId, Settings, SettingsStore};
use crate::theme::Palette;
use crate::ui::avatar::Avatar;
use crate::ui::dialog::{TitleWithClose, confirm_footer, open_dialog};
use crate::ui::repository_dialogs::show_repository_in_profile;
use crate::ui::tab_bar::repository_label;
use crate::ui::workspace::open_main_window;

const CHOICE_CONTEXT: &str = "ProfileChoice";
const DIALOG_WIDTH: f32 = 440.;
const AVATAR_DIAMETER: f32 = 28.;
const DIALOG_CHECK_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Open(ProfileId),
    Ask { preselected: ProfileId },
    AfterOnboarding,
}

pub fn destination(settings: &Settings, repository: &Path) -> Destination {
    let holds = |profile: &&Profile| profile.has_repository(repository);
    let active = settings.active_profile();
    let holding = active
        .filter(holds)
        .or_else(|| settings.profiles.iter().find(holds));
    if let Some(profile) = holding {
        return Destination::Open(profile.id);
    }
    match settings.profiles.as_slice() {
        [] => Destination::AfterOnboarding,
        [only] => Destination::Open(only.id),
        [first, ..] => Destination::Ask {
            preselected: active.map_or(first.id, |profile| profile.id),
        },
    }
}

#[derive(Default)]
struct OpenRequests {
    waiting: VecDeque<Repository>,
    retrying: Option<Task<()>>,
}

impl Global for OpenRequests {}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectUp, Some(CHOICE_CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(CHOICE_CONTEXT)),
    ]);
    cx.observe_global::<SettingsStore>(|cx| {
        let waiting = cx
            .try_global::<OpenRequests>()
            .is_some_and(|requests| !requests.waiting.is_empty());
        if waiting && let Some(window) = main_window(cx) {
            window.update(cx, |_, window, cx| drain(window, cx)).ok();
        }
    })
    .detach();
}

pub fn listen(
    requests: Option<async_channel::Receiver<OpenRequest>>,
    first: OpenRequest,
    cx: &mut App,
) {
    if let Some(received) = requests {
        cx.spawn(async move |cx| {
            while let Ok(request) = received.recv().await {
                cx.update(|cx| handle(request, cx));
            }
        })
        .detach();
    }
    if first.repository.is_some() {
        handle(first, cx);
    }
}

pub fn handle(request: OpenRequest, cx: &mut App) {
    let Some(window) = bring_forward(cx) else {
        return;
    };
    if let Some(path) = request.repository {
        window
            .update(cx, |_, window, cx| open_requested(path, window, cx))
            .ok();
    }
}

fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    let open = cx.windows();
    cx.active_window()
        .filter(|active| open.contains(active))
        .or_else(|| open.first().copied())
}

fn bring_forward(cx: &mut App) -> Option<AnyWindowHandle> {
    if main_window(cx).is_none() {
        open_main_window(cx);
    }
    let window = main_window(cx)?;
    cx.activate(true);
    window
        .update(cx, |_, window, _| window.activate_window())
        .ok();
    Some(window)
}

fn open_requested(path: PathBuf, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let opened = cx
                .background_spawn(async move { Repository::open(&path) })
                .await;
            cx.update(|window, cx| match opened {
                Ok(repository) => accept(repository, window, cx),
                Err(error) => window.push_notification(Notification::error(error.to_string()), cx),
            })
            .ok();
        })
        .detach();
}

fn accept(repository: Repository, window: &mut Window, cx: &mut App) {
    cx.default_global::<OpenRequests>()
        .waiting
        .push_back(repository);
    drain(window, cx);
}

fn drain(window: &mut Window, cx: &mut App) {
    loop {
        if cx.default_global::<OpenRequests>().waiting.is_empty() {
            return;
        }
        if window.has_active_dialog(cx) {
            drain_once_dialogs_close(window, cx);
            return;
        }
        let Some(repository) = cx.global_mut::<OpenRequests>().waiting.pop_front() else {
            return;
        };
        match destination(SettingsStore::get(cx), repository.location()) {
            Destination::Open(profile) => {
                show_repository_in_profile(profile, repository, window, cx);
            }
            Destination::Ask { preselected } => {
                ask_for_profile(repository, preselected, window, cx);
                return;
            }
            Destination::AfterOnboarding => {
                cx.global_mut::<OpenRequests>()
                    .waiting
                    .push_front(repository);
                return;
            }
        }
    }
}

fn drain_once_dialogs_close(window: &mut Window, cx: &mut App) {
    let retrying = window.spawn(cx, async move |cx| {
        loop {
            cx.background_executor().timer(DIALOG_CHECK_INTERVAL).await;
            let dialog_open = cx.update(|window, cx| window.has_active_dialog(cx));
            match dialog_open {
                Ok(true) => continue,
                Ok(false) => {
                    cx.update(drain).ok();
                    return;
                }
                Err(_) => return,
            }
        }
    });
    cx.default_global::<OpenRequests>().retrying = Some(retrying);
}

fn ask_for_profile(
    repository: Repository,
    preselected: ProfileId,
    window: &mut Window,
    cx: &mut App,
) {
    let choice = cx.new(|cx| ProfileChoice::new(repository, preselected, cx));
    let needs_focus = Cell::new(true);
    open_dialog(window, cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            let focus = choice.read(cx).focus.clone();
            focus.focus(window, cx);
        }
        let chosen = choice.clone();
        dialog
            .title_with_close("Open repository")
            .width(px(DIALOG_WIDTH))
            .child(choice.clone())
            .on_ok(move |_, window, cx| {
                let (profile, repository) = chosen.read(cx).answer(cx);
                if let Some(profile) = profile {
                    show_repository_in_profile(profile, repository, window, cx);
                }
                true
            })
            .on_close(|_, window, cx| window.defer(cx, drain))
            .footer(confirm_footer("Open"))
    });
}

struct ProfileChoice {
    repository: Repository,
    selected: ProfileId,
    focus: FocusHandle,
}

impl ProfileChoice {
    fn new(repository: Repository, selected: ProfileId, cx: &mut Context<Self>) -> Self {
        Self {
            repository,
            selected,
            focus: cx.focus_handle(),
        }
    }

    fn profile_ids(cx: &App) -> Vec<ProfileId> {
        SettingsStore::get(cx)
            .profiles
            .iter()
            .map(|profile| profile.id)
            .collect()
    }

    fn answer(&self, cx: &App) -> (Option<ProfileId>, Repository) {
        let profiles = Self::profile_ids(cx);
        let profile = profiles
            .contains(&self.selected)
            .then_some(self.selected)
            .or_else(|| profiles.first().copied());
        (profile, self.repository.clone())
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let profiles = Self::profile_ids(cx);
        let Some(last) = profiles.len().checked_sub(1) else {
            return;
        };
        let current = profiles
            .iter()
            .position(|id| *id == self.selected)
            .unwrap_or(0);
        let next = if forward {
            (current + 1).min(last)
        } else {
            current.saturating_sub(1)
        };
        self.selected = profiles[next];
        cx.notify();
    }

    fn render_row(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = Palette::of(cx);
        let id = profile.id;
        let selected = id == self.selected;
        h_flex()
            .id(("open-in-profile", id))
            .gap_3()
            .p_2()
            .rounded_md()
            .cursor_pointer()
            .border_1()
            .border_color(if selected {
                palette.accent
            } else {
                palette.separator
            })
            .when(selected, |row| row.bg(palette.selection))
            .when(!selected, |row| row.hover(|row| row.bg(palette.hover)))
            .child(Avatar::profile(profile).diameter(px(AVATAR_DIAMETER)))
            .child(
                v_flex()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .font_medium()
                            .text_color(palette.text_strong)
                            .truncate()
                            .child(profile.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .truncate()
                            .child(profile.git_email.clone()),
                    ),
            )
            .when(selected, |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .small()
                        .text_color(palette.accent),
                )
            })
            .on_click(cx.listener(move |choice, _, window, cx| {
                choice.selected = id;
                choice.focus.focus(window, cx);
                cx.notify();
            }))
            .test_support()
    }
}

impl Render for ProfileChoice {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let name: SharedString = repository_label(self.repository.location()).into();
        let location: SharedString = self.repository.location().display().to_string().into();
        let profiles = SettingsStore::get(cx).profiles.clone();
        let rows: Vec<_> = profiles
            .iter()
            .map(|profile| self.render_row(profile, cx))
            .collect();
        v_flex()
            .key_context(CHOICE_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|choice, _: &SelectUp, _, cx| choice.step(false, cx)))
            .on_action(cx.listener(|choice, _: &SelectDown, _, cx| choice.step(true, cx)))
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text)
                            .child(format!("In which profile do you want to open {name}?")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .truncate()
                            .child(location),
                    ),
            )
            .child(v_flex().gap_1().children(rows))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::test::{TestAppContextExt, TestWindowExt};
    use gpui_kit::{TestAppContext, WindowOptions};

    use gpui_kit::Entity;

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::settings::ProfileDraft;
    use crate::ui::workspace::Workspace;
    use crate::{actions, theme, ui};

    const PATIENCE: Duration = Duration::from_secs(5);

    fn draft(name: &str) -> ProfileDraft {
        ProfileDraft {
            name: name.to_string(),
            git_name: "Ada Lovelace".to_string(),
            git_email: "ada@example.com".to_string(),
        }
    }

    fn with_profiles(profiles: &[(&str, &[&Path])]) -> Settings {
        let mut settings = Settings::default();
        for (name, tabs) in profiles {
            let id = settings.add_profile(&draft(name));
            if let Some(profile) = settings.profile_mut(id) {
                for tab in *tabs {
                    profile.open_repository(tab);
                }
            }
        }
        settings
    }

    #[test]
    fn shows_a_repository_already_open_in_the_active_profile_there() {
        let shared = Path::new("/repos/shared");
        let mut settings = with_profiles(&[("Work", &[shared]), ("Home", &[shared])]);
        settings.active_profile = Some(2);

        assert_eq!(destination(&settings, shared), Destination::Open(2));
    }

    #[test]
    fn switches_to_the_profile_that_already_has_the_repository() {
        let home = Path::new("/repos/home");
        let settings = with_profiles(&[("Work", &[]), ("Home", &[Path::new("/repos/x"), home])]);

        assert_eq!(destination(&settings, home), Destination::Open(2));
    }

    #[test]
    fn finds_a_repository_kept_in_a_folder_tab() {
        let grouped = Path::new("/repos/grouped");
        let mut settings = with_profiles(&[("Work", &[]), ("Home", &[grouped])]);
        if let Some(profile) = settings.profile_mut(2) {
            profile.move_to_folder(grouped, "Side projects");
        }

        assert_eq!(destination(&settings, grouped), Destination::Open(2));
    }

    #[test]
    fn asks_for_the_profile_when_several_could_take_a_new_repository() {
        let mut settings = with_profiles(&[("Work", &[]), ("Home", &[]), ("Club", &[])]);
        settings.active_profile = Some(3);

        assert_eq!(
            destination(&settings, Path::new("/repos/new")),
            Destination::Ask { preselected: 3 }
        );
    }

    #[test]
    fn opens_a_new_repository_in_the_only_profile_without_asking() {
        let settings = with_profiles(&[("Work", &[Path::new("/repos/old")])]);

        assert_eq!(
            destination(&settings, Path::new("/repos/new")),
            Destination::Open(1)
        );
    }

    #[test]
    fn keeps_the_repository_until_a_first_profile_exists() {
        assert_eq!(
            destination(&Settings::default(), Path::new("/repos/new")),
            Destination::AfterOnboarding
        );
    }

    struct Host;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn open_window(settings: Settings, cx: &mut TestAppContext) -> AnyWindowHandle {
        cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            actions::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            let (handle, _) =
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Host))
                    .unwrap();
            handle
        })
    }

    fn request(repository: &Path, cx: &mut TestAppContext) {
        let request = OpenRequest {
            repository: Some(repository.to_path_buf()),
        };
        cx.update(|cx| handle(request, cx));
        cx.run_until_parked();
    }

    fn shown(cx: &mut TestAppContext) -> (Option<String>, Option<PathBuf>) {
        cx.update(|cx| {
            let profile = SettingsStore::active_profile(cx);
            (
                profile.map(|profile| profile.name.clone()),
                profile.and_then(|profile| profile.active_repository.clone()),
            )
        })
    }

    fn tabs_of(name: &str, cx: &mut TestAppContext) -> Vec<PathBuf> {
        cx.update(|cx| {
            SettingsStore::get(cx)
                .profiles
                .iter()
                .find(|profile| profile.name == name)
                .map(|profile| profile.repositories().into_iter().cloned().collect())
                .unwrap_or_default()
        })
    }

    async fn dialog_shown(handle: AnyWindowHandle, shown: bool, cx: &mut TestAppContext) {
        cx.wait_for(handle, PATIENCE, move |window, _| {
            window.try_find("dialog").is_some() == shown
        })
        .await;
    }

    fn press(handle: AnyWindowHandle, keys: &[&str], cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| {
            for key in keys {
                window.press(key, cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn click(handle: AnyWindowHandle, id: impl Into<gpui_kit::ElementId>, cx: &mut TestAppContext) {
        let id = id.into();
        cx.update_window(handle, |_, window, cx| window.click(id, cx))
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn switches_to_the_profile_and_tab_that_already_hold_the_repository(cx: &mut TestAppContext) {
        let work = TestRepository::new();
        let home = TestRepository::new();
        let (work_tab, home_tab) = (work.repository.location(), home.repository.location());
        let handle = open_window(
            with_profiles(&[("Work", &[work_tab]), ("Home", &[home_tab, work_tab])]),
            cx,
        );
        cx.update(|cx| {
            SettingsStore::update(cx, |settings| {
                if let Some(profile) = settings.profile_mut(2) {
                    profile.active_repository = Some(work_tab.to_path_buf());
                }
            })
        });

        request(home_tab, cx);
        let dialog = cx
            .update_window(handle, |_, window, _| window.try_find("dialog").is_some())
            .unwrap();

        assert_eq!(shown(cx), (Some("Home".into()), Some(home_tab.into())));
        assert_eq!(tabs_of("Home", cx), vec![home_tab, work_tab]);
        assert!(!dialog);
    }

    #[gpui_kit::test]
    async fn asks_for_the_profile_and_opens_the_repository_in_the_one_chosen_with_the_keyboard(
        cx: &mut TestAppContext,
    ) {
        let new = TestRepository::new();
        let location = new.repository.location();
        let handle = open_window(with_profiles(&[("Work", &[]), ("Home", &[])]), cx);

        request(location, cx);
        dialog_shown(handle, true, cx).await;
        let before = shown(cx);
        press(handle, &["down", "enter"], cx);
        dialog_shown(handle, false, cx).await;

        assert_eq!(before, (Some("Work".into()), None));
        assert_eq!(shown(cx), (Some("Home".into()), Some(location.into())));
        assert_eq!(tabs_of("Home", cx), vec![location]);
        assert!(tabs_of("Work", cx).is_empty());
    }

    #[gpui_kit::test]
    async fn opens_the_repository_in_the_profile_picked_with_the_mouse(cx: &mut TestAppContext) {
        let new = TestRepository::new();
        let location = new.repository.location();
        let handle = open_window(
            with_profiles(&[("Work", &[]), ("Home", &[]), ("Club", &[])]),
            cx,
        );

        request(location, cx);
        dialog_shown(handle, true, cx).await;
        click(handle, ("open-in-profile", 3u64), cx);
        click(handle, "confirm", cx);
        dialog_shown(handle, false, cx).await;

        assert_eq!(shown(cx), (Some("Club".into()), Some(location.into())));
        assert_eq!(tabs_of("Club", cx), vec![location]);
    }

    #[gpui_kit::test]
    async fn leaves_everything_as_it_was_when_the_choice_is_cancelled(cx: &mut TestAppContext) {
        let new = TestRepository::new();
        let location = new.repository.location();
        let handle = open_window(with_profiles(&[("Work", &[]), ("Home", &[])]), cx);

        request(location, cx);
        dialog_shown(handle, true, cx).await;
        press(handle, &["down", "escape"], cx);
        dialog_shown(handle, false, cx).await;

        assert_eq!(shown(cx), (Some("Work".into()), None));
        assert!(tabs_of("Work", cx).is_empty());
        assert!(tabs_of("Home", cx).is_empty());
    }

    #[gpui_kit::test]
    async fn answers_requests_that_arrive_during_the_choice_one_after_the_other(
        cx: &mut TestAppContext,
    ) {
        let first = TestRepository::new();
        let second = TestRepository::new();
        let (first_tab, second_tab) = (first.repository.location(), second.repository.location());
        let handle = open_window(with_profiles(&[("Work", &[]), ("Home", &[])]), cx);

        request(first_tab, cx);
        dialog_shown(handle, true, cx).await;
        request(second_tab, cx);
        let dialogs = cx
            .update_window(handle, |_, window, _| window.find_all("dialog").len())
            .unwrap();
        press(handle, &["down", "enter"], cx);
        cx.executor().advance_clock(PATIENCE);
        cx.run_until_parked();
        dialog_shown(handle, true, cx).await;
        let after_first = shown(cx);
        press(handle, &["enter"], cx);
        dialog_shown(handle, false, cx).await;

        assert_eq!(dialogs, 1);
        assert_eq!(after_first, (Some("Home".into()), Some(first_tab.into())));
        assert_eq!(shown(cx), (Some("Home".into()), Some(second_tab.into())));
        assert_eq!(tabs_of("Home", cx), vec![first_tab, second_tab]);
    }

    #[gpui_kit::test]
    fn opens_a_new_repository_in_the_only_profile_at_once(cx: &mut TestAppContext) {
        let old = TestRepository::new();
        let new = TestRepository::new();
        let (old_tab, new_tab) = (old.repository.location(), new.repository.location());
        open_window(with_profiles(&[("Work", &[old_tab])]), cx);

        request(new_tab, cx);

        assert_eq!(shown(cx), (Some("Work".into()), Some(new_tab.into())));
        assert_eq!(tabs_of("Work", cx), vec![old_tab, new_tab]);
    }

    #[gpui_kit::test]
    fn opens_the_repository_once_the_first_profile_is_created(cx: &mut TestAppContext) {
        let new = TestRepository::new();
        let location = new.repository.location();
        open_window(Settings::default(), cx);

        request(location, cx);
        let during_onboarding = shown(cx);
        cx.update(|cx| SettingsStore::update(cx, |settings| settings.add_profile(&draft("Work"))));
        cx.run_until_parked();

        assert_eq!(during_onboarding, (None, None));
        assert_eq!(shown(cx), (Some("Work".into()), Some(location.into())));
        assert_eq!(tabs_of("Work", cx), vec![location]);
    }

    #[gpui_kit::test]
    fn adds_nothing_for_a_folder_that_is_not_a_repository(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let missing = test.repository.location().join("missing");
        let handle = open_window(with_profiles(&[("Work", &[]), ("Home", &[])]), cx);

        request(&missing, cx);
        let dialog = cx
            .update_window(handle, |_, window, _| window.try_find("dialog").is_some())
            .unwrap();

        assert!(!dialog);
        assert_eq!(shown(cx), (Some("Work".into()), None));
        assert!(tabs_of("Work", cx).is_empty());
        assert!(tabs_of("Home", cx).is_empty());
    }

    #[gpui_kit::test]
    async fn asks_again_in_a_window_opened_after_the_one_holding_the_choice_went_away(
        cx: &mut TestAppContext,
    ) {
        let first = TestRepository::new();
        let second = TestRepository::new();
        let (first_tab, second_tab) = (first.repository.location(), second.repository.location());
        let handle = open_window(with_profiles(&[("Work", &[]), ("Home", &[])]), cx);

        request(first_tab, cx);
        dialog_shown(handle, true, cx).await;
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        let reopened = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Host))
                .unwrap()
                .0
        });
        cx.run_until_parked();
        request(second_tab, cx);
        cx.executor().advance_clock(PATIENCE);
        cx.run_until_parked();
        let chosen = cx.update(|cx| main_window(cx));
        let dialog = cx
            .update_window(reopened, |_, window, _| window.try_find("dialog").is_some())
            .unwrap();

        assert_eq!(chosen, Some(reopened));
        assert!(dialog);
    }

    fn open_unrelated_dialog(handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| {
            open_dialog(window, cx, |dialog, _, _| {
                dialog
                    .title_with_close("Create branch")
                    .footer(confirm_footer("Create branch"))
            })
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn waits_for_an_open_dialog_to_close_before_switching_profiles(cx: &mut TestAppContext) {
        let work = TestRepository::new();
        let home = TestRepository::new();
        let (work_tab, home_tab) = (work.repository.location(), home.repository.location());
        let handle = open_window(
            with_profiles(&[("Work", &[work_tab]), ("Home", &[home_tab])]),
            cx,
        );

        open_unrelated_dialog(handle, cx);
        request(home_tab, cx);
        cx.executor().advance_clock(PATIENCE);
        cx.run_until_parked();
        let while_open = shown(cx);
        cx.update_window(handle, |_, window, cx| window.close_dialog(cx))
            .unwrap();
        cx.executor().advance_clock(PATIENCE);
        cx.run_until_parked();

        assert_eq!(while_open, (Some("Work".into()), Some(work_tab.into())));
        assert_eq!(shown(cx), (Some("Home".into()), Some(home_tab.into())));
    }

    #[gpui_kit::test]
    async fn asks_for_the_profile_only_once_an_open_dialog_has_closed(cx: &mut TestAppContext) {
        let new = TestRepository::new();
        let handle = open_window(with_profiles(&[("Work", &[]), ("Home", &[])]), cx);

        open_unrelated_dialog(handle, cx);
        request(new.repository.location(), cx);
        cx.executor().advance_clock(PATIENCE);
        cx.run_until_parked();
        let dialogs_while_open = cx
            .update_window(handle, |_, window, _| window.find_all("dialog").len())
            .unwrap();
        cx.update_window(handle, |_, window, cx| window.close_dialog(cx))
            .unwrap();
        cx.executor().advance_clock(PATIENCE);
        cx.run_until_parked();
        dialog_shown(handle, true, cx).await;
        let asked = cx
            .update_window(handle, |_, window, _| {
                window.try_find(("open-in-profile", 1u64)).is_some()
            })
            .unwrap();

        assert_eq!(dialogs_while_open, 1);
        assert!(asked);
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

    fn accept_now(handle: AnyWindowHandle, location: &Path, cx: &mut TestAppContext) {
        let repository = Repository::open(location).unwrap();
        cx.update_window(handle, |_, window, cx| accept(repository, window, cx))
            .unwrap();
    }

    fn shows_a_ready_repository(workspace: &Entity<Workspace>, cx: &mut TestAppContext) -> bool {
        workspace.read_with(cx, |workspace, _| workspace.active_repository().is_some())
    }

    #[gpui_kit::test]
    fn the_workspace_follows_to_the_profile_and_tab_that_hold_the_repository(
        cx: &mut TestAppContext,
    ) {
        let work = TestRepository::new();
        let home = TestRepository::new();
        let (work_tab, home_tab) = (work.repository.location(), home.repository.location());
        let mut settings = with_profiles(&[("Work", &[]), ("Home", &[home_tab, work_tab])]);
        if let Some(profile) = settings.profile_mut(2) {
            profile.active_repository = Some(work_tab.to_path_buf());
        }
        let (handle, workspace) = open_workspace(settings, cx);

        accept_now(handle, home_tab, cx);

        assert_eq!(shown(cx), (Some("Home".into()), Some(home_tab.into())));
        assert_eq!(tabs_of("Home", cx), vec![home_tab, work_tab]);
        assert!(shows_a_ready_repository(&workspace, cx));
    }

    #[gpui_kit::test]
    async fn the_workspace_shows_the_repository_in_the_profile_chosen_in_the_dialog(
        cx: &mut TestAppContext,
    ) {
        let new = TestRepository::new();
        let location = new.repository.location();
        let (handle, workspace) =
            open_workspace(with_profiles(&[("Work", &[]), ("Home", &[])]), cx);

        accept_now(handle, location, cx);
        dialog_shown(handle, true, cx).await;
        let before = shown(cx);
        cx.update_window(handle, |_, window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
        })
        .unwrap();

        assert_eq!(before, (Some("Work".into()), None));
        assert_eq!(shown(cx), (Some("Home".into()), Some(location.into())));
        assert_eq!(tabs_of("Home", cx), vec![location]);
        assert!(shows_a_ready_repository(&workspace, cx));
    }

    #[gpui_kit::test]
    fn the_workspace_leaves_the_onboarding_on_the_repository_requested_during_it(
        cx: &mut TestAppContext,
    ) {
        let new = TestRepository::new();
        let location = new.repository.location();
        let (handle, workspace) = open_workspace(Settings::default(), cx);

        accept_now(handle, location, cx);
        let during_onboarding = shown(cx);
        cx.update(|cx| SettingsStore::update(cx, |settings| settings.add_profile(&draft("Work"))));

        assert_eq!(during_onboarding, (None, None));
        assert_eq!(shown(cx), (Some("Work".into()), Some(location.into())));
        assert!(shows_a_ready_repository(&workspace, cx));
    }
}
