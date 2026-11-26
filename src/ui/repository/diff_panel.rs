use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::{
    AppContext, ClickEvent, Context, Entity, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};

use crate::git::short_id;
use crate::theme::Palette;
use crate::ui::repository::file_list::{change_color, change_icon};
use crate::ui::repository::store::{DiffSource, RepositoryStore};
use crate::ui::segmented::SegmentedControl;

const HUNK_CONTEXT_LINES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiffLayout {
    Hunks,
    Inline,
    Split,
}

enum DiffContent {
    Loading,
    Ready,
    Message(SharedString),
}

pub struct DiffPanel {
    store: Entity<RepositoryStore>,
    state: Entity<DiffState>,
    layout: DiffLayout,
    content: DiffContent,
    shown_revision: usize,
    _subscription: Subscription,
}

impl DiffPanel {
    pub fn new(store: Entity<RepositoryStore>, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| {
            DiffState::new(Vec::new(), cx)
                .with_mode(DiffMode::Split)
                .with_context_lines(None)
        });
        let subscription = cx.observe(&store, |panel, _, cx| panel.sync(cx));
        let mut panel = Self {
            store,
            state,
            layout: DiffLayout::Split,
            content: DiffContent::Loading,
            shown_revision: usize::MAX,
            _subscription: subscription,
        };
        panel.sync(cx);
        panel
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let revision = store.diff_revision();
        if revision == self.shown_revision {
            return;
        }
        self.shown_revision = revision;
        let patch = store.opened_diff().and_then(|opened| opened.patch.clone());
        let (files, content) = match patch {
            None => (Vec::new(), DiffContent::Loading),
            Some(patch) => match DiffFile::parse(&patch) {
                Ok(files) if files.iter().any(DiffFile::is_binary) => (
                    Vec::new(),
                    DiffContent::Message("This file is binary, its content is not shown".into()),
                ),
                Ok(files) if files.iter().any(DiffFile::has_changes) => (files, DiffContent::Ready),
                Ok(_) => (
                    Vec::new(),
                    DiffContent::Message("The content of this file did not change".into()),
                ),
                Err(error) => (
                    Vec::new(),
                    DiffContent::Message(
                        format!("The diff could not be read: {}", error.message()).into(),
                    ),
                ),
            },
        };
        self.content = content;
        self.state
            .update(cx, |state, cx| state.set_files(files, cx));
        cx.notify();
    }

    fn set_layout(&mut self, layout: DiffLayout, cx: &mut Context<Self>) {
        self.layout = layout;
        self.state.update(cx, |state, cx| {
            state.set_mode(
                match layout {
                    DiffLayout::Split => DiffMode::Split,
                    DiffLayout::Hunks | DiffLayout::Inline => DiffMode::Unified,
                },
                cx,
            );
            state.set_context_lines(
                match layout {
                    DiffLayout::Hunks => Some(HUNK_CONTEXT_LINES),
                    DiffLayout::Inline | DiffLayout::Split => None,
                },
                cx,
            );
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.close_diff(cx));
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let opened = self.store.read(cx).opened_diff();
        let (icon, color, directory, name, origin) = match opened {
            Some(opened) => (
                change_icon(opened.change.kind),
                change_color(opened.change.kind, &palette),
                opened.change.directory().to_string(),
                opened.change.file_name().to_string(),
                match &opened.source {
                    DiffSource::Commit(id) => format!("commit {}", short_id(id)),
                    DiffSource::Staged => "staged changes".to_string(),
                    DiffSource::Unstaged => "unstaged changes".to_string(),
                },
            ),
            None => (
                IconName::File,
                palette.text_muted,
                String::new(),
                String::new(),
                String::new(),
            ),
        };
        h_flex()
            .h(px(32.))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .bg(palette.raised)
            .border_b_1()
            .border_color(palette.separator)
            .text_sm()
            .child(Icon::new(icon).small().text_color(color))
            .child(
                h_flex()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_color(palette.text_muted)
                            .child(directory),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(palette.text_strong)
                            .child(name),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(origin),
            )
            .child(
                Button::new("close-diff")
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|panel, _, _, cx| panel.close(cx))),
            )
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let layout = self.layout;
        let choose = |target: DiffLayout| {
            cx.listener(move |panel: &mut Self, _: &ClickEvent, _, cx| panel.set_layout(target, cx))
        };
        h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .justify_end()
            .bg(palette.canvas)
            .border_b_1()
            .border_color(palette.separator)
            .child(
                Button::new("previous-change")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowUp)
                    .tooltip("Previous change")
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel
                            .state
                            .update(cx, |state, cx| state.previous_change(cx));
                    })),
            )
            .child(
                Button::new("next-change")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowDown)
                    .tooltip("Next change")
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.state.update(cx, |state, cx| state.next_change(cx));
                    })),
            )
            .child(
                SegmentedControl::new()
                    .segment(
                        "hunk-layout",
                        IconName::Rows3,
                        "Hunks",
                        layout == DiffLayout::Hunks,
                        choose(DiffLayout::Hunks),
                    )
                    .segment(
                        "inline-layout",
                        IconName::TextAlignJustify,
                        "Inline",
                        layout == DiffLayout::Inline,
                        choose(DiffLayout::Inline),
                    )
                    .segment(
                        "split-layout",
                        IconName::Columns2,
                        "Split",
                        layout == DiffLayout::Split,
                        choose(DiffLayout::Split),
                    ),
            )
    }
}

impl Render for DiffPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let focus_handle = self.state.focus_handle(cx);
        let body = match &self.content {
            DiffContent::Ready => Diff::new(&self.state)
                .header_visible(false)
                .size_full()
                .bg(palette.canvas)
                .border_0()
                .into_any_element(),
            DiffContent::Loading => h_flex()
                .size_full()
                .justify_center()
                .gap_2()
                .text_color(palette.text_muted)
                .child(Spinner::new().small())
                .child("Loading the diff")
                .into_any_element(),
            DiffContent::Message(message) => h_flex()
                .size_full()
                .justify_center()
                .text_color(palette.text_muted)
                .child(message.clone())
                .into_any_element(),
        };
        v_flex()
            .id("diff-panel")
            .track_focus(&focus_handle)
            .size_full()
            .bg(palette.canvas)
            .on_key_down(cx.listener(|panel, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    panel.close(cx);
                }
            }))
            .child(self.render_header(cx))
            .child(self.render_toolbar(cx))
            .child(div().flex_1().overflow_hidden().child(body))
    }
}
