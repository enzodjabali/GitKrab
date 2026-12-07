use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::CursorBlink;
use gpui_kit::component::{ActiveTheme, Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{
    App, Global, Hsla, Pixels, Rems, Rgba, Styled, Window, WindowAppearance, rems, rgb,
};

use crate::settings::{Appearance, SettingsStore};

const THEME_FILE: &str = include_str!("../assets/themes/gitkrab.json");
const DARK_THEME: &str = "GitKrab Dark";
const LIGHT_THEME: &str = "GitKrab Light";
const MONO_REFERENCE_REM: f32 = 16.;
const CURSOR_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const SYSTEM_APPEARANCE_ARRIVES_LATE: bool = !cfg!(any(target_os = "macos", target_os = "windows"));
const APPEARANCE_BEFORE_THE_SYSTEM_ANSWERS: ThemeMode = ThemeMode::Light;
const SYSTEM_ANSWER_WAIT: Duration = Duration::from_secs(2);
const DIALOG_RISE: Rems = rems(0.5);
const DANGER_TEXT: u32 = 0xffffff;
const DANGER_SHADE: u32 = 0x000000;
const LANE_COLORS: [u32; 10] = [
    0x15a0bf, 0x0669f7, 0x8e00c2, 0xc517b6, 0xd90171, 0xcd0101, 0xf25d2e, 0xf2ca33, 0x7bd938,
    0x2ece9d,
];

#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: Hsla,
    pub panel: Hsla,
    pub panel_header: Hsla,
    pub raised: Hsla,
    pub tab_bar: Hsla,
    pub toolbar: Hsla,
    pub separator: Hsla,
    pub hover: Hsla,
    pub selection: Hsla,
    pub segment: Hsla,
    pub current_branch: Hsla,
    pub count: Hsla,
    pub drop_target: Hsla,
    pub accent: Hsla,
    pub avatar: Hsla,
    pub danger: Hsla,
    pub stage: ActionColors,
    pub unstage: ActionColors,
    pub added: Hsla,
    pub modified: Hsla,
    pub renamed: Hsla,
    pub conflicted: Hsla,
    pub text: Hsla,
    pub text_strong: Hsla,
    pub text_muted: Hsla,
    pub lanes: [Hsla; LANE_COLORS.len()],
}

#[derive(Clone, Copy)]
pub struct ActionColors {
    pub fill: Hsla,
    pub border: Hsla,
    pub text: Hsla,
}

impl ActionColors {
    fn new(fill: u32, border: u32, text: u32) -> Self {
        Self {
            fill: rgb(fill).into(),
            border: rgb(border).into(),
            text: rgb(text).into(),
        }
    }

    pub fn hovered(&self) -> Hsla {
        mix(self.fill, self.border, 0.25)
    }

    pub fn pressed(&self) -> Hsla {
        mix(self.fill, self.border, 0.45)
    }

    pub fn button(&self, cx: &App) -> ButtonCustomVariant {
        ButtonCustomVariant::new(cx)
            .color(self.border)
            .foreground(self.text)
            .hover(self.hovered())
            .active(self.pressed())
    }

    pub fn paint(&self, button: Button, cx: &App) -> Button {
        button
            .outline()
            .custom(self.button(cx))
            .bg(self.fill)
            .border_color(self.border)
    }
}

impl Global for Palette {}

struct SystemAnswered(bool);

impl Global for SystemAnswered {}

impl Palette {
    pub fn of(cx: &App) -> Palette {
        *cx.global::<Palette>()
    }

    pub fn danger_button(&self, cx: &App) -> ButtonCustomVariant {
        let shade: Hsla = rgb(DANGER_SHADE).into();
        ButtonCustomVariant::new(cx)
            .color(self.danger)
            .foreground(rgb(DANGER_TEXT).into())
            .hover(mix(self.danger, shade, 0.15))
            .active(mix(self.danger, shade, 0.3))
    }

    pub fn lane(&self, lane: usize) -> Hsla {
        self.lanes[lane % self.lanes.len()]
    }

    fn dark() -> Self {
        Self {
            canvas: rgb(0x1c1e23).into(),
            panel: rgb(0x272a31).into(),
            panel_header: rgb(0x33363f).into(),
            raised: rgb(0x3e424e).into(),
            tab_bar: rgb(0x282c35).into(),
            toolbar: rgb(0x313641).into(),
            separator: rgb(0x131418).into(),
            hover: rgb(0x2f323b).into(),
            selection: rgb(0x25334f).into(),
            segment: rgb(0x384665).into(),
            current_branch: rgb(0x37553e).into(),
            count: rgb(0x93a9ec).into(),
            drop_target: rgb(0x25334f).into(),
            accent: rgb(0x4fb6d6).into(),
            avatar: rgb(0x1c1e23).into(),
            danger: rgb(0xe5675c).into(),
            stage: ActionColors::new(0x3a5044, 0x5f9d6e, 0xd3e0d7),
            unstage: ActionColors::new(0x543a40, 0xa4575b, 0xe3d3d6),
            added: rgb(0x58b96a).into(),
            modified: rgb(0xde9b43).into(),
            renamed: rgb(0x5aa0e6).into(),
            conflicted: rgb(0xe8c94a).into(),
            text: rgb(0xc8c9cb).into(),
            text_strong: rgb(0xf2f3f4).into(),
            text_muted: rgb(0x8c8f96).into(),
            lanes: LANE_COLORS.map(|color| rgb(color).into()),
        }
    }

    fn light() -> Self {
        Self {
            canvas: rgb(0xffffff).into(),
            panel: rgb(0xf6f7f9).into(),
            panel_header: rgb(0xe7eaef).into(),
            raised: rgb(0xdadee5).into(),
            tab_bar: rgb(0xdfe3e9).into(),
            toolbar: rgb(0xeef0f3).into(),
            separator: rgb(0xcfd3da).into(),
            hover: rgb(0xe9ecf1).into(),
            selection: rgb(0xd5e3f7).into(),
            segment: rgb(0xc3d3ee).into(),
            current_branch: rgb(0xcfe8d4).into(),
            count: rgb(0x4a63b8).into(),
            drop_target: rgb(0xd5e3f7).into(),
            accent: rgb(0x0f7fa3).into(),
            avatar: rgb(0x2b2f36).into(),
            danger: rgb(0xc93c32).into(),
            stage: ActionColors::new(0xdcefe1, 0x4c9a61, 0x1d5e30),
            unstage: ActionColors::new(0xf6dfe1, 0xc45a60, 0x7d2930),
            added: rgb(0x2f8545).into(),
            modified: rgb(0xb5741d).into(),
            renamed: rgb(0x2a6fbd).into(),
            conflicted: rgb(0x9a7b00).into(),
            text: rgb(0x2b2f36).into(),
            text_strong: rgb(0x14171c).into(),
            text_muted: rgb(0x6b717c).into(),
            lanes: LANE_COLORS.map(|color| rgb(color).into()),
        }
    }
}

pub fn mix(base: Hsla, tint: Hsla, amount: f32) -> Hsla {
    let base = base.to_rgb();
    let tint = tint.to_rgb();
    let blend = |from: f32, to: f32| from + (to - from) * amount;
    Hsla::from(Rgba {
        r: blend(base.r, tint.r),
        g: blend(base.g, tint.g),
        b: blend(base.b, tint.b),
        a: 1.,
    })
}

pub fn code_font_size(window: &Window, cx: &App) -> Pixels {
    window.rem_size() * (f32::from(cx.theme().mono_font_size) / MONO_REFERENCE_REM)
}

pub fn init(cx: &mut App) {
    if let Err(error) = ThemeRegistry::global_mut(cx).load_themes_from_str(THEME_FILE) {
        eprintln!("failed to load the bundled themes: {error}");
    }
    let themes = ThemeRegistry::global(cx).themes();
    let dark = themes.get(DARK_THEME).cloned();
    let light = themes.get(LIGHT_THEME).cloned();
    Theme::update(cx, |theme| {
        if let Some(dark) = dark {
            theme.dark_theme = dark;
        }
        if let Some(light) = light {
            theme.light_theme = light;
        }
        theme.cursor_blink = CursorBlink::default().with_idle_timeout(CURSOR_IDLE_TIMEOUT);
        theme.motion.distance_short = DIALOG_RISE;
    });
    show(ThemeMode::Dark, cx);
}

pub fn apply_saved_appearance(cx: &mut App) {
    if SYSTEM_APPEARANCE_ARRIVES_LATE {
        cx.set_global(SystemAnswered(false));
        cx.spawn(async move |cx| {
            cx.background_executor().timer(SYSTEM_ANSWER_WAIT).await;
            cx.update(|cx| {
                cx.set_global(SystemAnswered(true));
                system_appearance_reported(cx.window_appearance(), cx);
            });
        })
        .detach();
    }
    apply_appearance(cx);
}

pub fn apply_appearance(cx: &mut App) {
    let preferences = SettingsStore::preferences(cx);
    let appearance = preferences.appearance;
    let remembered = preferences.system_appearance;
    cx.set_window_appearance(forced_window_appearance(appearance));
    let system = system_mode(
        remembered,
        cx.window_appearance(),
        SYSTEM_APPEARANCE_ARRIVES_LATE,
    );
    show(resolve(appearance, system), cx);
}

pub fn follow_system_appearance(window: &Window) {
    window
        .observe_window_appearance(|window, cx| system_appearance_reported(window.appearance(), cx))
        .detach();
}

fn system_appearance_reported(reported: WindowAppearance, cx: &mut App) {
    let system = ThemeMode::from(reported);
    let answered = cx
        .try_global::<SystemAnswered>()
        .is_none_or(|answered| answered.0);
    if !is_system_answer(system, answered) {
        return;
    }
    if !answered {
        cx.set_global(SystemAnswered(true));
    }
    if SYSTEM_APPEARANCE_ARRIVES_LATE {
        remember_system_appearance(system, cx);
    }
    let follows_system = SettingsStore::preferences(cx).appearance == Appearance::System;
    if follows_system && cx.theme().mode != system {
        show(system, cx);
    }
}

fn is_system_answer(reported: ThemeMode, answered: bool) -> bool {
    answered || reported != APPEARANCE_BEFORE_THE_SYSTEM_ANSWERS
}

fn remember_system_appearance(system: ThemeMode, cx: &mut App) {
    if SettingsStore::preferences(cx).system_appearance != Some(system) {
        SettingsStore::update_preferences(cx, |preferences| {
            preferences.system_appearance = Some(system);
        });
    }
}

fn resolve(appearance: Appearance, system: ThemeMode) -> ThemeMode {
    match appearance {
        Appearance::System => system,
        Appearance::Dark => ThemeMode::Dark,
        Appearance::Light => ThemeMode::Light,
    }
}

fn system_mode(
    remembered: Option<ThemeMode>,
    reported: WindowAppearance,
    arrives_late: bool,
) -> ThemeMode {
    remembered
        .filter(|_| arrives_late)
        .unwrap_or_else(|| ThemeMode::from(reported))
}

fn forced_window_appearance(appearance: Appearance) -> Option<WindowAppearance> {
    match appearance {
        Appearance::System => None,
        Appearance::Dark => Some(WindowAppearance::Dark),
        Appearance::Light => Some(WindowAppearance::Light),
    }
}

pub(crate) fn show(mode: ThemeMode, cx: &mut App) {
    let palette = match mode {
        ThemeMode::Dark => Palette::dark(),
        ThemeMode::Light => Palette::light(),
    };
    Theme::change(mode, None, cx);
    cx.set_global(palette);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeSet;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::component::highlighter::{HighlightThemeStyle, SyntaxColors};
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::component::{ActiveTheme, ThemeConfig, ThemeConfigColors, ThemeMode, ThemeSet};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AnyWindowHandle, App, AppContext, Context, Entity, IntoElement, Render, TestAppContext,
        Window, WindowAppearance, WindowOptions,
    };
    use serde::Serialize;
    use serde_json::Value;

    use super::{
        CURSOR_IDLE_TIMEOUT, Palette, SYSTEM_APPEARANCE_ARRIVES_LATE, THEME_FILE, apply_appearance,
        apply_saved_appearance, init, is_system_answer, resolve, show, system_appearance_reported,
        system_mode,
    };
    use crate::settings::{Appearance, Settings, SettingsStore};
    use crate::ui;

    struct Field(Entity<InputState>);

    impl Render for Field {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Input::new(&self.0)
        }
    }

    fn open_focused_field(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<InputState>) {
        let (handle, field) = cx.update(|cx| {
            ui::init(cx);
            init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let state = cx.new(|cx| InputState::new(window, cx));
                cx.new(|_| Field(state))
            })
            .unwrap()
        });
        let state = cx.read(|cx| field.read(cx).0.clone());
        cx.update_window(handle, |_, window, cx| {
            state.update(cx, |state, cx| state.focus(window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        (handle, state)
    }

    fn let_time_pass(span: Duration, cx: &mut TestAppContext) {
        cx.run_until_parked();
        let step = Duration::from_millis(100);
        let mut elapsed = Duration::ZERO;
        while elapsed < span {
            cx.executor().advance_clock(step);
            cx.run_until_parked();
            elapsed += step;
        }
    }

    fn repaints_during(
        state: &Entity<InputState>,
        span: Duration,
        cx: &mut TestAppContext,
    ) -> usize {
        cx.run_until_parked();
        let repaints = Rc::new(Cell::new(0));
        let counter = repaints.clone();
        let _observer =
            cx.update(|cx| cx.observe(state, move |_, _| counter.set(counter.get() + 1)));
        let_time_pass(span, cx);
        repaints.get()
    }

    #[gpui_kit::test]
    fn a_focused_field_stops_blinking_once_idle_and_blinks_again_after_typing(
        cx: &mut TestAppContext,
    ) {
        let (handle, state) = open_focused_field(cx);
        assert!(repaints_during(&state, Duration::from_secs(2), cx) >= 3);

        let_time_pass(CURSOR_IDLE_TIMEOUT, cx);
        assert_eq!(repaints_during(&state, Duration::from_secs(5), cx), 0);

        cx.update_window(handle, |_, window, cx| window.input("a", cx))
            .unwrap();
        assert_eq!(cx.read(|cx| state.read(cx).value().to_string()), "a");
        assert!(repaints_during(&state, Duration::from_secs(2), cx) >= 3);
    }

    #[gpui_kit::test]
    fn switching_the_appearance_keeps_the_idle_caret_still(cx: &mut TestAppContext) {
        let (_, state) = open_focused_field(cx);
        cx.update(|cx| show(ThemeMode::Light, cx));
        cx.update(|cx| show(ThemeMode::Dark, cx));

        let_time_pass(CURSOR_IDLE_TIMEOUT, cx);
        assert_eq!(repaints_during(&state, Duration::from_secs(5), cx), 0);
    }

    fn keys_of(value: &Value) -> BTreeSet<String> {
        value
            .as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn keys_read_into<T: Default + Serialize>() -> BTreeSet<String> {
        keys_of(&serde_json::to_value(T::default()).unwrap())
    }

    fn unknown_keys(value: &Value, known: &BTreeSet<String>) -> Vec<String> {
        keys_of(value).difference(known).cloned().collect()
    }

    #[test]
    fn the_bundled_themes_only_hold_settings_the_toolkit_reads() {
        let known = keys_read_into::<ThemeConfig>();
        let known_colors = keys_read_into::<ThemeConfigColors>();
        let known_highlight = keys_read_into::<HighlightThemeStyle>();
        let known_syntax = keys_read_into::<SyntaxColors>();
        let file: Value = serde_json::from_str(THEME_FILE).unwrap();
        let themes = file["themes"].as_array().unwrap();

        assert_eq!(themes.len(), 2);
        for theme in themes {
            assert_eq!(unknown_keys(theme, &known), Vec::<String>::new());
            assert_eq!(
                unknown_keys(&theme["colors"], &known_colors),
                Vec::<String>::new()
            );
            assert_eq!(
                unknown_keys(&theme["highlight"], &known_highlight),
                Vec::<String>::new()
            );
            assert_eq!(
                unknown_keys(&theme["highlight"]["syntax"], &known_syntax),
                Vec::<String>::new()
            );
        }
    }

    #[test]
    fn the_bundled_themes_set_the_compact_text_sizes() {
        let themes: ThemeSet = serde_json::from_str(THEME_FILE).unwrap();

        for theme in themes.themes {
            assert_eq!(theme.font_size, Some(14.));
            assert_eq!(theme.mono_font_size, Some(14.));
        }
    }

    #[test]
    fn the_bundled_themes_round_dialogs_more_than_controls() {
        let themes: ThemeSet = serde_json::from_str(THEME_FILE).unwrap();

        for theme in themes.themes {
            assert_eq!(theme.radius, Some(4));
            assert_eq!(theme.radius_lg, Some(8));
        }
    }

    #[test]
    fn resolves_the_chosen_appearance_against_the_system_one() {
        for system in [ThemeMode::Dark, ThemeMode::Light] {
            assert_eq!(resolve(Appearance::System, system), system);
            assert_eq!(resolve(Appearance::Dark, system), ThemeMode::Dark);
            assert_eq!(resolve(Appearance::Light, system), ThemeMode::Light);
        }
    }

    #[test]
    fn trusts_the_remembered_system_appearance_only_where_the_system_answers_late() {
        let remembered = Some(ThemeMode::Dark);

        assert_eq!(
            system_mode(remembered, WindowAppearance::Light, true),
            ThemeMode::Dark
        );
        assert_eq!(
            system_mode(remembered, WindowAppearance::Light, false),
            ThemeMode::Light
        );
        assert_eq!(
            system_mode(None, WindowAppearance::VibrantDark, true),
            ThemeMode::Dark
        );
        assert_eq!(
            system_mode(None, WindowAppearance::Light, true),
            ThemeMode::Light
        );
    }

    #[test]
    fn takes_a_light_report_for_the_system_answer_only_once_the_system_answered() {
        assert!(!is_system_answer(ThemeMode::Light, false));
        assert!(is_system_answer(ThemeMode::Dark, false));
        assert!(is_system_answer(ThemeMode::Light, true));
        assert!(is_system_answer(ThemeMode::Dark, true));
    }

    fn shown_mode(cx: &App) -> ThemeMode {
        let mode = cx.theme().mode;
        let canvas = if mode.is_dark() {
            Palette::dark().canvas
        } else {
            Palette::light().canvas
        };
        assert_eq!(Palette::of(cx).canvas, canvas);
        mode
    }

    fn remembered(cx: &App) -> Option<ThemeMode> {
        SettingsStore::preferences(cx).system_appearance
    }

    fn choose(appearance: Appearance, cx: &mut App) {
        SettingsStore::update_preferences(cx, |preferences| preferences.appearance = appearance);
        apply_appearance(cx);
    }

    fn start_with(settings: Settings, cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            super::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            apply_saved_appearance(cx);
        });
    }

    fn report(appearance: WindowAppearance, cx: &mut TestAppContext) {
        cx.update(|cx| system_appearance_reported(appearance, cx));
    }

    #[gpui_kit::test]
    fn applies_each_choice_at_once_and_follows_the_system_while_chosen(cx: &mut TestAppContext) {
        start_with(Settings::default(), cx);
        report(WindowAppearance::VibrantDark, cx);
        cx.update(|cx| {
            assert_eq!(shown_mode(cx), ThemeMode::Dark);
            let remembered_here = SYSTEM_APPEARANCE_ARRIVES_LATE.then_some(ThemeMode::Dark);
            assert_eq!(remembered(cx), remembered_here);

            system_appearance_reported(WindowAppearance::Light, cx);
            assert_eq!(shown_mode(cx), ThemeMode::Light);

            choose(Appearance::Light, cx);
            assert_eq!(shown_mode(cx), ThemeMode::Light);
            system_appearance_reported(WindowAppearance::Dark, cx);
            assert_eq!(shown_mode(cx), ThemeMode::Light);

            choose(Appearance::Dark, cx);
            assert_eq!(shown_mode(cx), ThemeMode::Dark);
            system_appearance_reported(WindowAppearance::Light, cx);
            assert_eq!(shown_mode(cx), ThemeMode::Dark);

            choose(Appearance::System, cx);
            assert_eq!(shown_mode(cx), ThemeMode::Light);
        });
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn remembering_a_dark_system() -> Settings {
        let mut settings = Settings::default();
        settings.preferences.system_appearance = Some(ThemeMode::Dark);
        settings
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[gpui_kit::test]
    fn starts_with_the_remembered_system_appearance_until_the_system_answers(
        cx: &mut TestAppContext,
    ) {
        start_with(remembering_a_dark_system(), cx);
        report(WindowAppearance::Light, cx);
        cx.update(|cx| {
            assert_eq!(shown_mode(cx), ThemeMode::Dark);
            assert_eq!(remembered(cx), Some(ThemeMode::Dark));
        });

        report(WindowAppearance::Dark, cx);
        report(WindowAppearance::Light, cx);
        cx.update(|cx| {
            assert_eq!(shown_mode(cx), ThemeMode::Light);
            assert_eq!(remembered(cx), Some(ThemeMode::Light));
        });
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[gpui_kit::test]
    fn takes_the_reported_appearance_when_the_system_never_answers(cx: &mut TestAppContext) {
        start_with(remembering_a_dark_system(), cx);
        report(WindowAppearance::Light, cx);
        cx.executor().advance_clock(super::SYSTEM_ANSWER_WAIT / 2);
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(shown_mode(cx), ThemeMode::Dark));

        cx.executor().advance_clock(super::SYSTEM_ANSWER_WAIT);
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(shown_mode(cx), ThemeMode::Light);
            assert_eq!(remembered(cx), Some(ThemeMode::Light));
        });
    }
}
