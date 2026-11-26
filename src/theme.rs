use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{App, Global, Hsla, rgb};

const THEME_FILE: &str = include_str!("../assets/themes/gitrsui.json");
const DARK_THEME: &str = "Gitrsui Dark";
const LIGHT_THEME: &str = "Gitrsui Light";

pub struct Palette {
    pub canvas: Hsla,
    pub text_strong: Hsla,
    pub text_muted: Hsla,
}

impl Global for Palette {}

impl Palette {
    pub fn of(cx: &App) -> &Palette {
        cx.global::<Palette>()
    }

    fn dark() -> Self {
        Self {
            canvas: rgb(0x1c1e23).into(),
            text_strong: rgb(0xf2f3f4).into(),
            text_muted: rgb(0x8c8f96).into(),
        }
    }

    fn light() -> Self {
        Self {
            canvas: rgb(0xffffff).into(),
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
