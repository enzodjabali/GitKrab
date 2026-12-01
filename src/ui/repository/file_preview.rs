use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Bounds, Corners, Entity, Hsla, IntoElement, ParentElement, Pixels, SharedString,
    Size, Styled, Window, canvas, div, fill, point, px, size,
};

use crate::file_kind::{FileKind, format_size};
use crate::git::FileVersion;
use crate::theme::Palette;
use crate::ui::repository::store::{
    FilePreview, PreviewContent, PreviewImage, PreviewSide, RepositoryStore, VersionSide,
};

const CHECKER_CELL: f32 = 10.;
const CARD_ICON_SIZE: f32 = 48.;
const OPEN_LABEL: &str = "Open with the default application";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionLabels {
    pub copy: &'static str,
    pub save: &'static str,
}

pub const VERSION_LABELS: VersionLabels = VersionLabels {
    copy: "Copy",
    save: "Save a copy...",
};
const PREVIOUS_VERSION_LABELS: VersionLabels = VersionLabels {
    copy: "Copy the previous version",
    save: "Save the previous version...",
};

pub type VersionAction<'a> =
    &'a dyn Fn(VersionSide, &PreviewSide, VersionLabels) -> Option<AnyElement>;

pub fn render_file_preview(
    preview: &FilePreview,
    name: &str,
    store: &Entity<RepositoryStore>,
    palette: &Palette,
    action: VersionAction,
) -> AnyElement {
    if preview.shows_images() {
        render_image_columns(preview, store, palette, action)
    } else {
        render_file_card(preview, name, store, palette, action)
    }
}

fn render_image_columns(
    preview: &FilePreview,
    store: &Entity<RepositoryStore>,
    palette: &Palette,
    action: VersionAction,
) -> AnyElement {
    let compared = preview.before.is_some() && preview.after.is_some();
    let column = |id: &'static str, label: &'static str, version: VersionSide, side| {
        let action = action(version, side, VERSION_LABELS);
        image_column(id, compared.then_some(label), side, action, store, palette)
    };
    h_flex()
        .size_full()
        .children(
            preview
                .before
                .as_ref()
                .map(|side| column("open-before", "Before", VersionSide::Before, side)),
        )
        .when(compared, |row| {
            row.child(div().w(px(1.)).h_full().bg(palette.separator))
        })
        .children(
            preview
                .after
                .as_ref()
                .map(|side| column("open-after", "After", VersionSide::After, side)),
        )
        .into_any_element()
}

fn image_column(
    id: &'static str,
    label: Option<&'static str>,
    side: &PreviewSide,
    action: Option<AnyElement>,
    store: &Entity<RepositoryStore>,
    palette: &Palette,
) -> AnyElement {
    let body = match &side.content {
        PreviewContent::Image(image) => image_canvas(image, palette).into_any_element(),
        content => h_flex()
            .size_full()
            .justify_center()
            .text_sm()
            .text_color(palette.text_muted)
            .child(notice(content).unwrap_or_else(|| side.description.clone().into()))
            .into_any_element(),
    };
    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .p_4()
        .gap_3()
        .when_some(label, |column, label| {
            column.child(div().text_sm().text_color(palette.text_strong).child(label))
        })
        .child(div().flex_1().min_h_0().w_full().child(body))
        .child(side_caption(id, side, action, store, palette))
        .into_any_element()
}

pub fn side_caption(
    id: &'static str,
    side: &PreviewSide,
    action: Option<AnyElement>,
    store: &Entity<RepositoryStore>,
    palette: &Palette,
) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .justify_center()
        .gap_3()
        .child(
            div()
                .text_sm()
                .text_color(palette.text_muted)
                .child(side_details(side)),
        )
        .child(open_button(id, OPEN_LABEL, side.version.clone(), store))
        .children(action)
        .into_any_element()
}

fn side_details(side: &PreviewSide) -> String {
    match &side.content {
        PreviewContent::Image(image) => format!(
            "{}, {} × {}, {}",
            side.description,
            image.width,
            image.height,
            format_size(side.size)
        ),
        PreviewContent::Document(document) => format!(
            "{}, {}, {}",
            side.description,
            match document.page_count {
                1 => "1 page".to_string(),
                count => format!("{count} pages"),
            },
            format_size(side.size)
        ),
        _ => format!("{}, {}", side.description, format_size(side.size)),
    }
}

fn image_canvas(image: &PreviewImage, palette: &Palette) -> impl IntoElement {
    let texture = image.image.clone();
    let natural = size(px(image.width as f32), px(image.height as f32));
    let (light, dark) = (palette.panel, palette.panel_header);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let fitted = fit_within(natural, bounds);
            paint_checkerboard(fitted, light, dark, window);
            window
                .paint_image(fitted, fitted, Corners::default(), texture, 0, false)
                .ok();
        },
    )
    .size_full()
}

fn fit_within(natural: Size<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    if natural.width <= px(0.) || natural.height <= px(0.) {
        return Bounds {
            origin: area.center(),
            size: Size::default(),
        };
    }
    let scale = (area.size.width / natural.width)
        .min(area.size.height / natural.height)
        .clamp(0., 1.);
    let fitted = size(
        (natural.width * scale).floor(),
        (natural.height * scale).floor(),
    );
    Bounds {
        origin: point(
            area.origin.x + ((area.size.width - fitted.width) / 2.).floor(),
            area.origin.y + ((area.size.height - fitted.height) / 2.).floor(),
        ),
        size: fitted,
    }
}

fn paint_checkerboard(area: Bounds<Pixels>, light: Hsla, dark: Hsla, window: &mut Window) {
    window.paint_quad(fill(area, light));
    let cell = px(CHECKER_CELL);
    let columns = (area.size.width / cell).ceil().max(0.) as usize;
    let rows = (area.size.height / cell).ceil().max(0.) as usize;
    for row in 0..rows {
        for column in (row % 2..columns).step_by(2) {
            let origin = point(
                area.origin.x + cell * column as f32,
                area.origin.y + cell * row as f32,
            );
            let extent = size(
                (area.right() - origin.x).min(cell),
                (area.bottom() - origin.y).min(cell),
            );
            window.paint_quad(fill(
                Bounds {
                    origin,
                    size: extent,
                },
                dark,
            ));
        }
    }
}

fn render_file_card(
    preview: &FilePreview,
    name: &str,
    store: &Entity<RepositoryStore>,
    palette: &Palette,
    action: VersionAction,
) -> AnyElement {
    let (shown_side, shown) = match (&preview.after, &preview.before) {
        (Some(after), _) => (VersionSide::After, after),
        (None, Some(before)) => (VersionSide::Before, before),
        (None, None) => return div().into_any_element(),
    };
    let previous = preview.before.as_ref().filter(|_| preview.after.is_some());
    let sizes = match previous {
        Some(previous) => format!(
            "{} before, {} after",
            format_size(previous.size),
            format_size(shown.size)
        ),
        None => format_size(shown.size),
    };
    let notice = preview.sides().find_map(|side| notice(&side.content));
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .p_6()
        .child(
            Icon::new(card_icon(shown))
                .size(px(CARD_ICON_SIZE))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .pt_2()
                .text_lg()
                .text_color(palette.text_strong)
                .child(name.to_string()),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.text)
                .child(shown.description.clone()),
        )
        .child(div().text_sm().text_color(palette.text_muted).child(sizes))
        .children(notice.map(|notice| div().text_sm().text_color(palette.text_muted).child(notice)))
        .child(
            h_flex()
                .pt_3()
                .gap_2()
                .child(open_button("open-file", OPEN_LABEL, shown.version.clone(), store).primary())
                .children(action(shown_side, shown, VERSION_LABELS)),
        )
        .children(previous.map(|previous| {
            h_flex()
                .gap_2()
                .child(open_button(
                    "open-previous",
                    "Open the previous version",
                    previous.version.clone(),
                    store,
                ))
                .children(action(
                    VersionSide::Before,
                    previous,
                    PREVIOUS_VERSION_LABELS,
                ))
        }))
        .into_any_element()
}

fn card_icon(side: &PreviewSide) -> IconName {
    match FileKind::from_path(&side.version.path) {
        FileKind::Image(_) | FileKind::Svg => IconName::FileImage,
        FileKind::Pdf => IconName::FileText,
        FileKind::Other => IconName::File,
    }
}

pub fn notice(content: &PreviewContent) -> Option<SharedString> {
    match content {
        PreviewContent::TooLarge => Some("This file is too large to be previewed".into()),
        PreviewContent::Unreadable(message) => Some(message.clone().into()),
        PreviewContent::Image(_) | PreviewContent::Document(_) | PreviewContent::Binary => None,
    }
}

fn open_button(
    id: &'static str,
    label: &'static str,
    version: FileVersion,
    store: &Entity<RepositoryStore>,
) -> Button {
    let store = store.clone();
    Button::new(id)
        .cursor_pointer()
        .small()
        .icon(IconName::ExternalLink)
        .label(label)
        .on_click(move |_, _, cx| {
            let version = version.clone();
            store.update(cx, |store, cx| store.open_file_version(version, cx));
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    #[test]
    fn keeps_a_small_image_at_its_own_size_in_the_middle() {
        let fitted = fit_within(size(px(16.), px(16.)), area(100., 50., 400., 300.));

        assert_eq!(fitted, area(292., 192., 16., 16.));
    }

    #[test]
    fn scales_a_large_image_down_to_fit_without_distorting_it() {
        let wide = fit_within(size(px(6000.), px(4000.)), area(0., 0., 600., 600.));
        let tall = fit_within(size(px(1000.), px(4000.)), area(0., 0., 600., 600.));

        assert_eq!(wide, area(0., 100., 600., 400.));
        assert_eq!(tall, area(225., 0., 150., 600.));
    }

    #[test]
    fn gives_an_empty_area_to_an_image_without_pixels() {
        let fitted = fit_within(size(px(0.), px(10.)), area(0., 0., 100., 100.));

        assert_eq!(fitted.size, Size::default());
    }
}
