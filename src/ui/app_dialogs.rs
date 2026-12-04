use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::{App, IntoElement, ParentElement, Styled, Window, div, px};

use crate::actions::SHORTCUTS;
use crate::brand::{APP_NAME, PUBLISHER, logo};
use crate::settings::{Appearance, SettingsStore};
use crate::theme::{Palette, apply_appearance};
use crate::ui::dialog::{TitleWithClose, open_dialog};
use crate::ui::profile_menu::open_manage_profiles_dialog;
use crate::ui::segmented::SegmentedControl;
use crate::version::VERSION;

const DIALOG_WIDTH: f32 = 480.;
const ABOUT_LOGO_SIZE: f32 = 96.;
const PREFERENCES_WIDTH: f32 = 600.;
const SHORTCUTS_HEIGHT: f32 = 420.;
const APPEARANCE_CHOICES: [(Appearance, &str); 3] = [
    (Appearance::System, "System"),
    (Appearance::Dark, "Dark"),
    (Appearance::Light, "Light"),
];
const AUTO_FETCH_CHOICES: [(u32, &str); 5] = [
    (0, "Off"),
    (1, "1 min"),
    (5, "5 min"),
    (15, "15 min"),
    (30, "30 min"),
];

fn close_footer() -> DialogFooter {
    DialogFooter::new().child(
        Button::new("close-dialog")
            .cursor_pointer()
            .label("Close")
            .on_click(|_, window, cx| window.close_dialog(cx)),
    )
}

fn setting(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
    palette: &Palette,
) -> impl IntoElement {
    h_flex()
        .gap_4()
        .justify_between()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_color(palette.text_strong).child(title))
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.text_muted)
                        .child(description),
                ),
        )
        .child(control)
}

pub fn open_preferences_dialog(window: &mut Window, cx: &mut App) {
    open_dialog(window, cx, |dialog, _, cx| {
        let palette = Palette::of(cx);
        let preferences = SettingsStore::preferences(cx).clone();
        let appearance = APPEARANCE_CHOICES.into_iter().fold(
            SegmentedControl::new(),
            |control, (choice, label)| {
                control.segment_named(
                    label.to_string(),
                    preferences.appearance == choice,
                    move |_, _, cx| {
                        SettingsStore::update_preferences(cx, |preferences| {
                            preferences.appearance = choice;
                        });
                        apply_appearance(cx);
                    },
                )
            },
        );
        let auto_fetch = AUTO_FETCH_CHOICES.into_iter().fold(
            SegmentedControl::new(),
            |control, (minutes, label)| {
                control.segment_named(
                    label.to_string(),
                    preferences.auto_fetch_minutes == minutes,
                    move |_, _, cx| {
                        SettingsStore::update_preferences(cx, |preferences| {
                            preferences.auto_fetch_minutes = minutes;
                        });
                    },
                )
            },
        );
        let remote_avatars = Switch::new("remote-avatars")
            .cursor_pointer()
            .checked(preferences.show_remote_avatars)
            .on_click(|shown, _, cx| {
                let shown = *shown;
                SettingsStore::update_preferences(cx, |preferences| {
                    preferences.show_remote_avatars = shown;
                });
            });
        dialog
            .title_with_close("Preferences")
            .width(px(PREFERENCES_WIDTH))
            .child(
                v_flex()
                    .gap_5()
                    .child(setting(
                        "Appearance",
                        "The colors used by the whole application. System follows the light or dark mode of the operating system.",
                        appearance,
                        &palette,
                    ))
                    .child(setting(
                        "Fetch automatically",
                        "How often remotes are fetched in the background.",
                        auto_fetch,
                        &palette,
                    ))
                    .child(setting(
                        "Show avatars from the remote and Gravatar",
                        "Pictures of commit authors come from the repository's host, GitHub and Gravatar. When off, no request is made.",
                        remote_avatars,
                        &palette,
                    ))
                    .child(setting(
                        "Profiles",
                        "Each profile has its own tabs and commit identity.",
                        Button::new("manage-profiles")
                            .cursor_pointer()
                            .label("Manage profiles")
                            .on_click(|_, window, cx| open_manage_profiles_dialog(window, cx)),
                        &palette,
                    )),
            )
            .footer(close_footer())
    });
}

pub fn open_shortcuts_dialog(window: &mut Window, cx: &mut App) {
    open_dialog(window, cx, |dialog, _, cx| {
        let palette = Palette::of(cx);
        let rows = SHORTCUTS.iter().map(|shortcut| {
            h_flex()
                .h(px(30.))
                .flex_shrink_0()
                .justify_between()
                .child(div().text_color(palette.text).child(shortcut.description))
                .children(shortcut.keystroke(cx).map(Kbd::new))
        });
        dialog
            .title_with_close("Keyboard shortcuts")
            .width(px(DIALOG_WIDTH))
            .child(
                div().h(px(SHORTCUTS_HEIGHT)).child(
                    v_flex()
                        .size_full()
                        .pr_3()
                        .children(rows)
                        .overflow_y_scrollbar(),
                ),
            )
            .footer(close_footer())
    });
}

pub fn open_about_dialog(window: &mut Window, cx: &mut App) {
    open_dialog(window, cx, |dialog, window, cx| {
        let palette = Palette::of(cx);
        dialog
            .title_with_close("About")
            .width(px(360.))
            .child(
                v_flex()
                    .gap_1()
                    .items_center()
                    .py_4()
                    .children(logo(px(ABOUT_LOGO_SIZE), window))
                    .child(
                        div()
                            .pt_2()
                            .text_2xl()
                            .font_semibold()
                            .text_color(palette.text_strong)
                            .child(APP_NAME),
                    )
                    .child(
                        div()
                            .text_color(palette.text_muted)
                            .child(format!("Version {VERSION}")),
                    )
                    .child(
                        div()
                            .pt_2()
                            .text_sm()
                            .text_color(palette.text_muted)
                            .child("A Git client built with Rust and GPUI"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(format!("© 2026 {PUBLISHER}")),
                    ),
            )
            .footer(close_footer())
    });
}
