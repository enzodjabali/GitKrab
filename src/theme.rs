use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{App, Global, Hsla, rgb};

const THEME_FILE: &str = include_str!("../assets/themes/gitrsui.json");
const DARK_THEME: &str = "Gitrsui Dark";
const LIGHT_THEME: &str = "Gitrsui Light";

#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: Hsla,
    pub panel: Hsla,
    pub panel_header: Hsla,
    pub tab_bar: Hsla,
    pub toolbar: Hsla,
    pub separator: Hsla,
    pub hover: Hsla,
    pub drop_target: Hsla,
    pub accent: Hsla,
    pub avatar: Hsla,
    pub danger: Hsla,
    pub text: Hsla,
    pub text_strong: Hsla,
    pub text_muted: Hsla,
}

impl Global for Palette {}

impl Palette {
    pub fn of(cx: &App) -> Palette {
        *cx.global::<Palette>()
    }

    fn dark() -> Self {
        Self {
            canvas: rgb(0x1c1e23).into(),
            panel: rgb(0x272a31).into(),
            panel_header: rgb(0x33363f).into(),
            tab_bar: rgb(0x282c35).into(),
            toolbar: rgb(0x313641).into(),
            separator: rgb(0x131418).into(),
            hover: rgb(0x2f323b).into(),
            drop_target: rgb(0x25334f).into(),
            accent: rgb(0x4fb6d6).into(),
            avatar: rgb(0x1c1e23).into(),
            danger: rgb(0xe5675c).into(),
            text: rgb(0xc8c9cb).into(),
            text_strong: rgb(0xf2f3f4).into(),
            text_muted: rgb(0x8c8f96).into(),
        }
    }

    fn light() -> Self {
        Self {
            canvas: rgb(0xffffff).into(),
            panel: rgb(0xf6f7f9).into(),
            panel_header: rgb(0xe7eaef).into(),
            tab_bar: rgb(0xdfe3e9).into(),
            toolbar: rgb(0xeef0f3).into(),
            separator: rgb(0xcfd3da).into(),
            hover: rgb(0xe9ecf1).into(),
            drop_target: rgb(0xd5e3f7).into(),
            accent: rgb(0x0f7fa3).into(),
            avatar: rgb(0x2b2f36).into(),
            danger: rgb(0xc93c32).into(),
            text: rgb(0x2b2f36).into(),
            text_strong: rgb(0x14171c).into(),
            text_muted: rgb(0x6b717c).into(),
        }
    }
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
    });
    set_mode(ThemeMode::Dark, cx);
}

pub fn set_mode(mode: ThemeMode, cx: &mut App) {
    Theme::change(mode, None, cx);
    let palette = if mode.is_dark() {
        Palette::dark()
    } else {
        Palette::light()
    };
    cx.set_global(palette);
}
