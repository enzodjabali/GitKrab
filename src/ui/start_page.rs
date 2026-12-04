use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::{
    App, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::brand::{APP_NAME, logo};
use crate::settings::SettingsStore;
use crate::theme::Palette;
use crate::ui::repository_dialogs::{
    browse_for_repository, open_clone_dialog, open_init_dialog, open_repository,
};

const CONTENT_WIDTH: f32 = 780.;
const LOGO_SIZE: f32 = 48.;

#[derive(IntoElement)]
pub struct StartPage;

impl RenderOnce for StartPage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let recent = SettingsStore::active_profile(cx)
            .map(|profile| profile.recent_repositories.clone())
            .unwrap_or_default();

        let content = v_flex()
            .w(px(CONTENT_WIDTH))
            .max_w_full()
            .py_12()
            .px_4()
            .gap_8()
            .child(
                h_flex()
                    .gap_3()
                    .children(logo(px(LOGO_SIZE), window))
                    .child(
                        div()
                            .text_xl()
                            .font_semibold()
                            .text_color(palette.text_strong)
                            .child(APP_NAME),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .child(section_title("Repositories", &palette))
                    .child(
                        h_flex()
                            .gap_4()
                            .items_stretch()
                            .child(action_card(
                                "open-repository",
                                IconName::FolderOpen,
                                "Open a repo",
                                "Pick a repository that is already on this computer",
                                &palette,
                                browse_for_repository,
                            ))
                            .child(action_card(
                                "clone-repository",
                                IconName::CloudDownload,
                                "Clone a repo",
                                "Download a repository from a remote URL",
                                &palette,
                                open_clone_dialog,
                            ))
                            .child(action_card(
                                "init-repository",
                                IconName::FolderPlus,
                                "Start a local repo",
                                "Create a new repository in an empty folder",
                                &palette,
                                open_init_dialog,
                            )),
                    ),
            )
            .child(recent_repositories(recent, &palette));

        div().size_full().bg(palette.canvas).child(
            v_flex()
                .size_full()
                .items_center()
                .child(content)
                .overflow_y_scrollbar(),
        )
    }
}

fn section_title(title: &'static str, palette: &Palette) -> impl IntoElement {
    div()
        .text_xs()
        .font_semibold()
        .text_color(palette.text_muted)
        .child(title.to_uppercase())
}

fn action_card(
    id: &'static str,
    icon: IconName,
    title: &'static str,
    description: &'static str,
    palette: &Palette,
    on_click: fn(&mut Window, &mut App),
) -> impl IntoElement {
    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .gap_2()
        .p_5()
        .rounded_lg()
        .border_1()
        .border_color(palette.separator)
        .bg(palette.panel)
        .cursor_pointer()
        .hover(|card| card.bg(palette.panel_header).border_color(palette.accent))
        .child(Icon::new(icon).large().text_color(palette.accent))
        .child(
            div()
                .text_base()
                .font_semibold()
                .text_color(palette.text_strong)
                .child(title),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.text_muted)
                .child(description),
        )
        .on_click(move |_, window, cx| on_click(window, cx))
}

fn recent_repositories(recent: Vec<PathBuf>, palette: &Palette) -> impl IntoElement {
    let rows: Vec<_> = recent
        .into_iter()
        .enumerate()
        .map(|(index, path)| recent_row(index, path, palette))
        .collect();
    v_flex()
        .gap_3()
        .child(section_title("Recent repositories", palette))
        .child(if rows.is_empty() {
            div()
                .text_sm()
                .text_color(palette.text_muted)
                .child("Repositories you open show up here.")
                .into_any_element()
        } else {
            v_flex()
                .rounded_lg()
                .border_1()
                .border_color(palette.separator)
                .bg(palette.panel)
                .overflow_hidden()
                .children(rows)
                .into_any_element()
        })
}

fn recent_row(index: usize, path: PathBuf, palette: &Palette) -> impl IntoElement {
    let name: SharedString = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
        .into();
    let location: SharedString = path.display().to_string().into();
    h_flex()
        .id(("recent-repository", index))
        .h(px(40.))
        .px_3()
        .gap_3()
        .cursor_pointer()
        .hover(|row| row.bg(palette.hover))
        .child(
            Icon::new(IconName::FolderGit2)
                .small()
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .font_medium()
                .text_color(palette.text_strong)
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .truncate()
                .text_sm()
                .text_color(palette.text_muted)
                .child(location),
        )
        .on_click(move |_, window, cx| open_repository(&path, window, cx))
}
