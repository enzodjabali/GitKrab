use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use std::cell::Cell;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, App, AppContext, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window,
    div, px,
};

use crate::avatars::AvatarStore;
use crate::settings::{Profile, ProfileId, SettingsStore};
use crate::theme::Palette;
use crate::ui::avatar::Avatar;
use crate::ui::dialog::{
    TitleWithClose, confirm_footer, destructive_footer, open_alert_dialog, open_dialog,
};
use crate::ui::profile_form::ProfileForm;

const DIALOG_WIDTH: f32 = 420.;
const MENU_AVATAR_DIAMETER: f32 = 18.;

#[derive(IntoElement)]
pub struct ProfileMenu;

impl RenderOnce for ProfileMenu {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let Some(profile) = SettingsStore::get(cx).active_profile() else {
            return div().into_any_element();
        };
        Button::new("profile-menu")
            .cursor_pointer()
            .ghost()
            .child(
                h_flex()
                    .gap_2()
                    .child(Avatar::profile(profile).diameter(px(26.)))
                    .child(
                        v_flex()
                            .items_start()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_strong)
                                    .child(profile.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(profile.git_email.clone()),
                            ),
                    ),
            )
            .dropdown_menu_with_anchor(Anchor::TopRight, |menu, _, cx| {
                let settings = SettingsStore::get(cx);
                let active = settings.active_profile;
                let mut menu = menu.label("Profiles");
                for profile in &settings.profiles {
                    let id = profile.id;
                    let name = SharedString::from(profile.name.clone());
                    let email = SharedString::from(profile.git_email.clone());
                    let file = profile.avatar.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .gap_2()
                                .child(
                                    Avatar::new(email.clone())
                                        .profile_file(file.clone())
                                        .diameter(px(MENU_AVATAR_DIAMETER)),
                                )
                                .child(name.clone())
                        })
                        .checked(active == Some(id))
                        .on_click(move |_, _, cx| switch_profile(id, cx)),
                    );
                }
                menu.separator()
                    .item(
                        PopupMenuItem::new("Add profile...")
                            .icon(IconName::Plus)
                            .on_click(|_, window, cx| open_profile_dialog(None, window, cx)),
                    )
                    .item(
                        PopupMenuItem::new("Manage profiles...")
                            .icon(IconName::Settings)
                            .on_click(|_, window, cx| open_manage_profiles_dialog(window, cx)),
                    )
            })
            .into_any_element()
    }
}

fn switch_profile(id: ProfileId, cx: &mut App) {
    SettingsStore::update(cx, |settings| settings.active_profile = Some(id));
}

pub fn open_profile_dialog(profile: Option<ProfileId>, window: &mut Window, cx: &mut App) {
    let existing = profile.and_then(|id| {
        SettingsStore::get(cx)
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
    });
    let title: SharedString = if existing.is_some() {
        "Edit profile".into()
    } else {
        "Add profile".into()
    };
    let form = cx.new(|cx| ProfileForm::new(existing.as_ref(), window, cx));
    let needs_focus = Cell::new(true);

    open_dialog(window, cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            form.update(cx, |form, cx| form.focus(window, cx));
        }
        let submitted_form = form.clone();
        dialog
            .title_with_close(title.clone())
            .width(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, _, cx| {
                let submission = submitted_form.update(cx, |form, cx| form.submission(cx));
                let Some((draft, avatar)) = submission else {
                    return false;
                };
                let id = SettingsStore::update(cx, |settings| match profile {
                    Some(id) => {
                        settings.update_profile(id, &draft);
                        id
                    }
                    None => {
                        let id = settings.add_profile(&draft);
                        settings.active_profile = Some(id);
                        id
                    }
                });
                avatar.apply(id, cx);
                true
            })
            .footer(confirm_footer("Save"))
    });
}

pub fn open_manage_profiles_dialog(window: &mut Window, cx: &mut App) {
    open_dialog(window, cx, |dialog, _, cx| {
        let settings = SettingsStore::get(cx);
        let can_delete = settings.profiles.len() > 1;
        let rows: Vec<_> = settings
            .profiles
            .iter()
            .map(|profile| profile_row(profile, can_delete, cx))
            .collect();
        dialog
            .title_with_close("Profiles")
            .width(px(DIALOG_WIDTH))
            .child(v_flex().gap_1().children(rows))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("close-profiles")
                            .cursor_pointer()
                            .label("Close")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("add-profile")
                            .cursor_pointer()
                            .primary()
                            .label("Add profile")
                            .on_click(|_, window, cx| open_profile_dialog(None, window, cx)),
                    ),
            )
    });
}

fn profile_row(profile: &Profile, can_delete: bool, cx: &App) -> impl IntoElement + use<> {
    let palette = Palette::of(cx);
    let id = profile.id;
    h_flex()
        .gap_3()
        .p_2()
        .rounded_md()
        .bg(palette.panel_header)
        .child(Avatar::profile(profile).diameter(px(30.)))
        .child(
            v_flex()
                .flex_1()
                .overflow_hidden()
                .child(
                    div()
                        .font_medium()
                        .text_color(palette.text_strong)
                        .child(profile.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(format!("{} <{}>", profile.git_name, profile.git_email)),
                ),
        )
        .child(
            Button::new(("edit-profile", id))
                .cursor_pointer()
                .ghost()
                .small()
                .icon(IconName::Pencil)
                .tooltip("Edit")
                .on_click(move |_, window, cx| open_profile_dialog(Some(id), window, cx)),
        )
        .when(can_delete, |row| {
            row.child(
                Button::new(("delete-profile", id))
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .icon(IconName::Trash)
                    .tooltip("Delete")
                    .on_click(move |_, window, cx| confirm_profile_removal(id, window, cx)),
            )
        })
}

fn confirm_profile_removal(id: ProfileId, window: &mut Window, cx: &mut App) {
    let name = SettingsStore::get(cx)
        .profiles
        .iter()
        .find(|profile| profile.id == id)
        .map(|profile| profile.name.clone())
        .unwrap_or_default();
    open_alert_dialog(window, cx, move |alert, _, _| {
        alert
            .title("Delete profile")
            .description(format!(
                "Delete the profile {name}? Its tabs are forgotten, the repositories stay on disk."
            ))
            .footer(destructive_footer("Delete"))
            .on_ok(move |_, _, cx| {
                let avatar = SettingsStore::update(cx, |settings| {
                    let avatar = settings.set_profile_avatar(id, None);
                    settings.remove_profile(id);
                    avatar
                });
                if let Some(avatar) = avatar {
                    AvatarStore::forget(avatar, cx);
                }
                true
            })
    });
}
