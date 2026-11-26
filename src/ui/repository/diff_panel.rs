use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::diff::{
    Diff, DiffConflictResolution, DiffEvent, DiffFile, DiffMode, DiffState,
};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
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
    refresh_after_layout: bool,
    _subscriptions: Vec<Subscription>,
}

impl DiffPanel {
    pub fn new(store: Entity<RepositoryStore>, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| {
            DiffState::new(Vec::new(), cx)
                .with_mode(DiffMode::Split)
                .with_context_lines(None)
        });
        let subscriptions = vec![
            cx.observe(&store, |panel, _, cx| panel.sync(cx)),
            cx.subscribe(&state, |_, _, event: &DiffEvent, cx| {
                if matches!(event, DiffEvent::ConflictResolved(..)) {
                    cx.notify();
                }
            }),
        ];
        let mut panel = Self {
            store,
            state,
            layout: DiffLayout::Split,
            content: DiffContent::Loading,
            shown_revision: usize::MAX,
            refresh_after_layout: false,
            _subscriptions: subscriptions,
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
        let opened = store.opened_diff();
        let patch = opened.and_then(|opened| opened.patch.clone());
        let conflicted_path = opened
            .filter(|opened| opened.source == DiffSource::Conflict)
            .map(|opened| opened.change.path.clone());
        let parsed = patch.map(|patch| match &conflicted_path {
            Some(path) => DiffFile::parse_conflicts(path.clone(), &patch).map(|file| vec![file]),
            None => DiffFile::parse(&patch),
        });
        let is_conflict = conflicted_path.is_some();
        let (files, content) = match parsed {
            None => (Vec::new(), DiffContent::Loading),
            Some(Ok(files)) if files.iter().any(DiffFile::is_binary) => (
                Vec::new(),
                DiffContent::Message("This file is binary, its content is not shown".into()),
            ),
            Some(Ok(files)) if is_conflict || files.iter().any(DiffFile::has_changes) => {
                (files, DiffContent::Ready)
            }
            Some(Ok(_)) => (
                Vec::new(),
                DiffContent::Message("The content of this file did not change".into()),
            ),
            Some(Err(error)) => (
                Vec::new(),
                DiffContent::Message(
                    format!("The diff could not be read: {}", error.message()).into(),
                ),
            ),
        };
        self.content = content;
        self.state
            .update(cx, |state, cx| state.set_files(files, cx));
        self.apply_layout(is_conflict, cx);
        self.refresh_after_layout = true;
        cx.notify();
    }

    fn set_layout(&mut self, layout: DiffLayout, cx: &mut Context<Self>) {
        self.layout = layout;
        self.apply_layout(false, cx);
        cx.notify();
    }

    fn apply_layout(&mut self, is_conflict: bool, cx: &mut Context<Self>) {
        let layout = if is_conflict {
            DiffLayout::Inline
        } else {
            self.layout
        };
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
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.close_diff(cx));
    }

    fn conflicted_path(&self, cx: &Context<Self>) -> Option<String> {
        self.store
            .read(cx)
            .opened_diff()
            .filter(|opened| opened.source == DiffSource::Conflict)
            .map(|opened| opened.change.path.clone())
    }

    fn resolve_every_conflict(
        &mut self,
        resolution: DiffConflictResolution,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.conflicted_path(cx) else {
            return;
        };
        self.state.update(cx, |state, cx| {
            let count = state
                .files()
                .iter()
                .find(|file| file.path().as_ref() == path)
                .map_or(0, |file| file.conflicts().len());
            for index in 0..count {
                state.resolve_conflict(&path, index, Some(resolution), cx);
            }
        });
        cx.notify();
    }

    fn save_resolution(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.conflicted_path(cx) else {
            return;
        };
        if let Some(content) = self.state.read(cx).resolved_text(&path) {
            self.store
                .update(cx, |store, cx| store.resolve_with(path, content, cx));
        }
    }

    fn render_conflict_bar(&self, path: &str, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let state = self.state.read(cx);
        let total = state
            .files()
            .iter()
            .find(|file| file.path().as_ref() == path)
            .map_or(0, |file| file.conflicts().len());
        let unresolved = (0..total)
            .filter(|index| state.conflict_resolution(path, *index).is_none())
            .count();
        let summary = match unresolved {
            0 => "Every conflict has a resolution".to_string(),
            1 => "1 conflict left".to_string(),
            count => format!("{count} conflicts left"),
        };
        h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .bg(palette.panel_header)
            .border_b_1()
            .border_color(palette.separator)
            .text_sm()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .small()
                    .text_color(palette.conflicted),
            )
            .child(div().flex_1().text_color(palette.text).child(summary))
            .child(
                Button::new("take-current")
                    .small()
                    .label("Take all current")
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.resolve_every_conflict(DiffConflictResolution::Current, cx)
                    })),
            )
            .child(
                Button::new("take-incoming")
                    .small()
                    .label("Take all incoming")
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.resolve_every_conflict(DiffConflictResolution::Incoming, cx)
                    })),
            )
            .child(
                Button::new("mark-resolved")
                    .small()
                    .primary()
                    .label("Mark as resolved")
                    .disabled(unresolved > 0)
                    .on_click(cx.listener(|panel, _, _, cx| panel.save_resolution(cx))),
            )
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
                    DiffSource::Conflict => "conflicts".to_string(),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refresh_after_layout) {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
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
            .child(match self.conflicted_path(cx) {
                Some(path) => self.render_conflict_bar(&path, cx).into_any_element(),
                None => self.render_toolbar(cx).into_any_element(),
            })
            .child(div().flex_1().overflow_hidden().child(body))
    }
}
