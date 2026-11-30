use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    ElementId, Hsla, InteractiveElement, ParentElement, SharedString, Stateful, Styled, div, px,
};

use crate::git::{ChangeKind, FileChange};
use crate::theme::Palette;

pub const FILE_ROW_HEIGHT: f32 = 26.;
const INDENT: f32 = 14.;

pub fn change_icon(kind: ChangeKind) -> IconName {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => IconName::Plus,
        ChangeKind::Modified | ChangeKind::TypeChanged => IconName::Pencil,
        ChangeKind::Deleted => IconName::Minus,
        ChangeKind::Renamed => IconName::CornerDownRight,
        ChangeKind::Copied => IconName::Copy,
        ChangeKind::Conflicted => IconName::TriangleAlert,
    }
}

pub fn change_color(kind: ChangeKind, palette: &Palette) -> Hsla {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => palette.added,
        ChangeKind::Modified | ChangeKind::TypeChanged => palette.modified,
        ChangeKind::Deleted => palette.danger,
        ChangeKind::Renamed | ChangeKind::Copied => palette.renamed,
        ChangeKind::Conflicted => palette.conflicted,
    }
}

pub fn list_row(
    id: impl Into<ElementId>,
    depth: usize,
    palette: &Palette,
) -> Stateful<gpui_kit::Div> {
    let hover = palette.hover;
    h_flex()
        .id(id)
        .w_full()
        .h(px(FILE_ROW_HEIGHT))
        .pl(px(10. + depth as f32 * INDENT))
        .pr_2()
        .gap_2()
        .cursor_pointer()
        .text_base()
        .text_color(palette.text)
        .hover(move |row| row.bg(hover))
}

pub fn file_row(
    id: impl Into<ElementId>,
    change: &FileChange,
    depth: usize,
    with_directory: bool,
    selected: bool,
    palette: &Palette,
) -> Stateful<gpui_kit::Div> {
    let name: SharedString = change.file_name().to_string().into();
    let directory: SharedString = change.directory().to_string().into();
    list_row(id, depth, palette)
        .when(selected, |row| row.bg(palette.selection))
        .child(
            Icon::new(change_icon(change.kind))
                .small()
                .text_color(change_color(change.kind, palette)),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .when(with_directory && !directory.is_empty(), |path| {
                    path.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.text_muted)
                            .child(directory),
                    )
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(palette.text_strong)
                        .child(name),
                ),
        )
}

pub fn folder_row(
    id: impl Into<ElementId>,
    label: &str,
    depth: usize,
    expanded: bool,
    palette: &Palette,
) -> Stateful<gpui_kit::Div> {
    let (chevron, folder) = if expanded {
        (IconName::ChevronDown, IconName::FolderOpen)
    } else {
        (IconName::ChevronRight, IconName::Folder)
    };
    list_row(id, depth, palette)
        .child(Icon::new(chevron).xsmall().text_color(palette.text_muted))
        .child(Icon::new(folder).small().text_color(palette.text_muted))
        .child(div().flex_1().truncate().child(label.to_string()))
}
