use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::TextSelection;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffConflictResolution, DiffFile, DiffLinePosition, DiffLineRange,
    DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::input::SelectAll;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseDownEvent, ParentElement, Pixels, Point,
    Render, RenderImage, SharedString, Styled, Subscription, Task, Window, canvas, div, px,
};

use crate::git::{ConflictSide, FileVersion, Hunk, HunkLine, HunkSide, MergeText, short_id};
use crate::memory;
use crate::pdf::Document;
use crate::theme::{Palette, code_font_size};
use crate::ui::clickable::Clickable;
use crate::ui::folder_browser::pick_save_path;
use crate::ui::repository::blame_view::BlameView;
use crate::ui::repository::file_history::FileHistoryList;
use crate::ui::repository::file_list::{change_color, change_icon};
use crate::ui::repository::file_preview::{
    VERSION_LABELS, VersionLabels, notice, render_file_preview, side_caption,
};
use crate::ui::repository::merge_tool::MergeTool;
use crate::ui::repository::pdf_view::PdfView;
use crate::ui::repository::store::{
    ClipboardForm, DiffSource, FilePreview, FileView, PreviewContent, PreviewSide, RepositoryStore,
    VersionSide, copy_support,
};
use crate::ui::segmented::SegmentedControl;
use crate::ui::spinner::Spinner;

const HUNK_CONTEXT_LINES: usize = 3;
const DIFF_ROW_HEIGHT_PER_FONT_SIZE: f32 = 1.6;
const SIDE_HEADER_HEIGHT: f32 = 28.;
const COPIED_FEEDBACK: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiffLayout {
    Hunks,
    Inline,
    Split,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConflictView {
    MergeTool,
    Inline,
}

struct MergeToolSlot {
    path: String,
    source: Arc<str>,
    tool: Option<Entity<MergeTool>>,
}

enum DiffContent {
    Loading,
    Ready,
    Preview,
    Message(SharedString),
}

#[derive(Default)]
struct DiffViewport {
    top: Pixels,
    row_height: Pixels,
    hunks: Rc<[Hunk]>,
    first_hunk: Option<(usize, Pixels)>,
    bounds: Bounds<Pixels>,
}

impl DiffViewport {
    fn see_hunk(&mut self, index: usize, top: Pixels) {
        if self.first_hunk.is_none_or(|(_, first_top)| top < first_top) {
            self.first_hunk = Some((index, top));
        }
    }

    fn first_line(&self, layout: DiffLayout) -> Option<(HunkSide, usize)> {
        let (index, top) = self.first_hunk?;
        let hunk = self.hunks.get(index)?;
        if self.row_height <= px(0.) {
            return None;
        }
        let rows_to_hunk = ((top - self.top) / self.row_height).floor() - 1.;
        line_above_hunk(hunk, rows_to_hunk.max(0.) as usize, layout)
    }
}

fn line_above_hunk(
    hunk: &Hunk,
    rows_above_hunk: usize,
    layout: DiffLayout,
) -> Option<(HunkSide, usize)> {
    let rows = hunk_rows(hunk, layout == DiffLayout::Split);
    let hunk_row = rows
        .iter()
        .position(|row| row.on(hunk.side) == Some(hunk.line))?;
    let line_of = |row: &HunkLine| {
        [hunk.side, hunk.side.other()]
            .into_iter()
            .find_map(|side| row.on(side).map(|line| (side, line)))
    };
    match hunk_row.checked_sub(rows_above_hunk) {
        Some(top_row) => line_of(&rows[top_row]),
        None if layout == DiffLayout::Hunks => line_of(rows.first()?),
        None => rows
            .first()?
            .on(hunk.side)?
            .checked_sub(rows_above_hunk - hunk_row)
            .filter(|line| *line > 0)
            .map(|line| (hunk.side, line)),
    }
}

fn hunk_rows(hunk: &Hunk, paired: bool) -> Vec<HunkLine> {
    if !paired {
        return hunk.lines.clone();
    }
    let mut rows = Vec::new();
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for line in &hunk.lines {
        match (line.original, line.modified) {
            (Some(original), None) => removed.push(original),
            (None, Some(modified)) => added.push(modified),
            _ => {
                pair_changes(&mut rows, &mut removed, &mut added);
                rows.push(*line);
            }
        }
    }
    pair_changes(&mut rows, &mut removed, &mut added);
    rows
}

fn pair_changes(rows: &mut Vec<HunkLine>, removed: &mut Vec<usize>, added: &mut Vec<usize>) {
    for index in 0..removed.len().max(added.len()) {
        rows.push(HunkLine {
            original: removed.get(index).copied(),
            modified: added.get(index).copied(),
        });
    }
    removed.clear();
    added.clear();
}

fn shown_line(side: HunkSide, line: usize, hunks: &[Hunk]) -> Option<usize> {
    let spans: Vec<_> = hunks.iter().filter_map(|hunk| hunk.span(side)).collect();
    spans
        .iter()
        .find(|span| *span.end() >= line)
        .map(|span| line.max(*span.start()))
        .or_else(|| spans.last().map(|span| *span.end()))
}

fn first_change(patch: &str) -> Option<(HunkSide, usize)> {
    let mut original = 0;
    let mut modified = 0;
    let mut in_hunk = false;
    for line in patch.lines() {
        if let Some(header) = line.strip_prefix("@@ ") {
            (original, modified) = hunk_starts(header)?;
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        match line.as_bytes().first() {
            Some(b'+') => return Some((HunkSide::Modified, modified)),
            Some(b'-') => return Some((HunkSide::Original, original)),
            Some(b' ') | None => {
                original += 1;
                modified += 1;
            }
            Some(b'\\') => {}
            Some(_) => in_hunk = false,
        }
    }
    None
}

fn hunk_starts(header: &str) -> Option<(usize, usize)> {
    let mut ranges = header.split(' ');
    let start = |range: &str| range.split(',').next()?.parse().ok();
    let original = start(ranges.next()?.strip_prefix('-')?)?;
    let modified = start(ranges.next()?.strip_prefix('+')?)?;
    Some((original, modified))
}

fn side_under(bounds: Bounds<Pixels>, position: Point<Pixels>) -> Option<DiffSide> {
    if !bounds.contains(&position) {
        return None;
    }
    Some(if position.x < bounds.left() + bounds.size.width / 2. {
        DiffSide::Original
    } else {
        DiffSide::Modified
    })
}

fn diff_side(side: HunkSide) -> DiffSide {
    match side {
        HunkSide::Original => DiffSide::Original,
        HunkSide::Modified => DiffSide::Modified,
    }
}

pub struct DiffPanel {
    store: Entity<RepositoryStore>,
    state: Entity<DiffState>,
    history: Entity<FileHistoryList>,
    blame: Entity<BlameView>,
    layout: DiffLayout,
    content: DiffContent,
    preview: Option<Arc<FilePreview>>,
    prefers_text: bool,
    document_side: VersionSide,
    document: Option<(Arc<Document>, Entity<PdfView>)>,
    copied: Option<VersionSide>,
    copied_reset: Task<()>,
    clicked_side: Option<DiffSide>,
    painted_images: Vec<Arc<RenderImage>>,
    file: Option<(String, DiffSource)>,
    shown: Option<(String, DiffSource)>,
    hunks: Rc<[Hunk]>,
    viewport: Rc<RefCell<DiffViewport>>,
    shown_revision: usize,
    refresh_after_layout: bool,
    pending_change: Option<(HunkSide, usize)>,
    conflict_view: ConflictView,
    merge_tool: Option<MergeToolSlot>,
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
            cx.observe(&store, |panel, _, cx| {
                panel.sync(cx);
                cx.notify();
            }),
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.on_release(|panel: &mut Self, cx| {
                for image in panel.painted_images.drain(..) {
                    cx.drop_image(image, None);
                }
            }),
        ];
        let mut panel = Self {
            history: cx.new(|cx| FileHistoryList::new(store.clone(), cx)),
            blame: cx.new(|cx| BlameView::new(store.clone(), cx)),
            store,
            state,
            layout: DiffLayout::Split,
            content: DiffContent::Loading,
            preview: None,
            prefers_text: false,
            document_side: VersionSide::After,
            document: None,
            copied: None,
            copied_reset: Task::ready(()),
            clicked_side: None,
            painted_images: Vec::new(),
            file: None,
            shown: None,
            hunks: Rc::from([]),
            viewport: Rc::default(),
            shown_revision: usize::MAX,
            refresh_after_layout: false,
            pending_change: None,
            conflict_view: ConflictView::MergeTool,
            merge_tool: None,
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
        let not_text = opened.is_some_and(|opened| opened.not_text);
        let parsed =
            opened.and_then(|opened| opened.parsed.as_ref().map(|parsed| parsed.files.clone()));
        let is_conflict = opened.is_some_and(|opened| opened.source == DiffSource::Conflict);
        let preview = opened.and_then(|opened| opened.preview.clone());
        let (files, content) = match parsed {
            Some(_) if not_text => (
                Vec::new(),
                DiffContent::Message(
                    "This file is not plain text, so it cannot be edited here. Keep the current or the incoming version.".into(),
                ),
            ),
            None => (Vec::new(), DiffContent::Loading),
            Some(Ok(files)) if files.iter().any(DiffFile::is_binary) => (
                Vec::new(),
                match preview {
                    Some(_) => DiffContent::Preview,
                    None => {
                        DiffContent::Message("This file is binary, its content is not shown".into())
                    }
                },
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
        let file = opened.map(|opened| (opened.change.path.clone(), opened.source.clone()));
        if file != self.file {
            if self.file.is_some() {
                memory::return_freed_memory(cx);
            }
            self.prefers_text = false;
            self.document_side = VersionSide::After;
            self.copied = None;
            self.copied_reset = Task::ready(());
            self.clicked_side = None;
            self.file = file.clone();
        }
        let shown = file.filter(|_| matches!(content, DiffContent::Ready));
        let first = opened
            .and_then(|opened| opened.parsed.as_ref())
            .and_then(|parsed| first_change(parsed.text()));
        let hunks: Rc<[Hunk]> =
            opened.map_or_else(|| Rc::from([]), |opened| opened.hunks.clone().into());
        let kept_line = if shown.is_some() && shown == self.shown {
            self.viewport
                .borrow()
                .first_line(self.layout)
                .and_then(|(side, line)| match self.layout {
                    DiffLayout::Hunks => shown_line(side, line, &hunks).map(|line| (side, line)),
                    DiffLayout::Inline | DiffLayout::Split => Some((side, line)),
                })
        } else {
            None
        };
        if shown.is_none() {
            self.pending_change = None;
        } else if shown != self.shown && !is_conflict {
            self.pending_change = first;
        }
        self.shown = shown;
        self.hunks = hunks;
        self.content = content;
        let kept: Vec<Arc<RenderImage>> = preview
            .iter()
            .flat_map(|preview| preview.images().cloned())
            .collect();
        for image in self.take_images_not_in(&kept) {
            cx.drop_image(image, None);
        }
        self.preview = preview;
        self.show_document(cx);
        self.state
            .update(cx, |state, cx| state.set_files(files, cx));
        self.apply_layout(is_conflict, cx);
        if let Some((side, line)) = kept_line {
            self.state.update(cx, |state, cx| {
                if let Some(path) = state.files().first().map(|file| file.path().clone()) {
                    state.scroll_to_line(DiffLinePosition::new(path, diff_side(side), line), cx);
                }
            });
        }
        self.refresh_after_layout = true;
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

    fn render_diff(&self, cx: &Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let diff = Diff::new(&self.state)
            .header_visible(false)
            .size_full()
            .bg(palette.canvas)
            .border_0();
        let Some(opened) = self.store.read(cx).opened_diff() else {
            return diff.into_any_element();
        };
        let staged = match opened.source {
            DiffSource::Unstaged => false,
            DiffSource::Staged => true,
            _ => return diff.into_any_element(),
        };
        let path = self
            .state
            .read(cx)
            .files()
            .first()
            .map(|file| file.path().clone())
            .unwrap_or_else(|| opened.change.path.clone().into());
        let positions: Vec<DiffLinePosition> = self
            .hunks
            .iter()
            .map(|hunk| DiffLinePosition::new(path.clone(), diff_side(hunk.side), hunk.line))
            .collect();
        let annotations = positions
            .iter()
            .enumerate()
            .map(|(index, position)| DiffAnnotation::line(("hunk", index), position.clone()));
        let store = self.store.clone();
        let viewport = self.viewport.clone();
        diff.annotations(annotations)
            .render_annotation(move |annotation, _, _| {
                let index = positions
                    .iter()
                    .position(|position| Some(position) == annotation.position());
                let viewport = viewport.clone();
                div()
                    .relative()
                    .child(hunk_actions(index, staged, &store))
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                if let Some(index) = index {
                                    viewport.borrow_mut().see_hunk(index, bounds.top());
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
            })
            .into_any_element()
    }

    fn center_first_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((side, line)) = self.pending_change else {
            return;
        };
        let (rows, measured) = {
            let viewport = self.viewport.borrow();
            let height = viewport.bounds.size.height;
            let measured = viewport.row_height > px(0.) && height > px(0.);
            let rows = if measured {
                (height / viewport.row_height).floor() as usize
            } else {
                0
            };
            (rows, measured)
        };
        if !measured {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
            return;
        }
        self.pending_change = None;
        let top = line.saturating_sub(rows / 2).max(1);
        self.state.update(cx, |state, cx| {
            let Some(path) = state.files().first().map(|file| file.path().clone()) else {
                return;
            };
            let target = (top..=line)
                .map(|line| DiffLinePosition::new(path.clone(), diff_side(side), line))
                .find(|position| state.has_line(position));
            if let Some(position) = target {
                state.scroll_to_line(position, cx);
            }
        });
    }

    fn track_viewport(&self) -> impl IntoElement + use<> {
        let viewport = self.viewport.clone();
        canvas(
            move |bounds, window, cx| {
                let mut viewport = viewport.borrow_mut();
                if viewport.bounds.size != bounds.size {
                    window.request_animation_frame();
                }
                viewport.top = bounds.top();
                viewport.bounds = bounds;
                viewport.row_height = code_font_size(window, cx) * DIFF_ROW_HEIGHT_PER_FONT_SIZE;
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    fn selects_one_side(&self, cx: &Context<Self>) -> bool {
        self.layout == DiffLayout::Split && self.shows_text_versions(cx)
    }

    fn note_clicked_side(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.selects_one_side(cx) {
            let bounds = self.viewport.borrow().bounds;
            self.clicked_side = side_under(bounds, event.position).or(self.clicked_side);
        }
    }

    fn select_clicked_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selects_one_side(cx) || !self.state.focus_handle(cx).is_focused(window) {
            return;
        }
        let Some(side) = self.clicked_side else {
            return;
        };
        let Some(path) = self
            .state
            .read(cx)
            .files()
            .first()
            .map(|file| file.path().clone())
        else {
            return;
        };
        cx.stop_propagation();
        TextSelection::clear(window, cx);
        self.state.update(cx, |state, cx| {
            state.set_selected_lines(None, cx);
            state.set_selected_lines(Some(DiffLineRange::new(path, side, 1, usize::MAX)), cx);
        });
    }

    fn sync_merge_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self
            .store
            .read(cx)
            .opened_diff()
            .filter(|opened| {
                opened.source == DiffSource::Conflict
                    && !opened.not_text
                    && opened.deleting_side.is_none()
            })
            .and_then(|opened| {
                let parsed = opened.parsed.as_ref()?;
                let language = parsed
                    .files
                    .as_ref()
                    .ok()
                    .and_then(|files| files.first())
                    .map(DiffFile::language);
                Some((opened.change.path.clone(), parsed.text().clone(), language))
            });
        let Some((path, source, language)) = wanted else {
            self.merge_tool = None;
            return;
        };
        if self
            .merge_tool
            .as_ref()
            .is_some_and(|slot| slot.path == path && *slot.source == *source)
        {
            return;
        }
        let tool = MergeText::parse(&source).map(|merge| {
            let store = self.store.clone();
            let path = path.clone();
            cx.new(|cx| {
                MergeTool::new(
                    store,
                    path,
                    merge,
                    language.unwrap_or_else(|| "text".into()),
                    window,
                    cx,
                )
            })
        });
        self.merge_tool = Some(MergeToolSlot { path, source, tool });
    }

    fn shown_merge_tool(&self) -> Option<&Entity<MergeTool>> {
        self.merge_tool
            .as_ref()
            .and_then(|slot| slot.tool.as_ref())
            .filter(|_| self.conflict_view == ConflictView::MergeTool)
    }

    fn editing_output(&self, window: &Window, cx: &App) -> bool {
        self.shown_merge_tool()
            .is_some_and(|tool| tool.read(cx).is_editing(window, cx))
    }

    fn render_conflict_switch(&self, cx: &Context<Self>) -> Option<SegmentedControl> {
        self.merge_tool.as_ref()?.tool.as_ref()?;
        let choose = |view: ConflictView| {
            cx.listener(move |panel: &mut Self, _: &ClickEvent, _, cx| {
                panel.conflict_view = view;
                panel.refresh_after_layout = true;
                cx.notify();
            })
        };
        Some(
            SegmentedControl::new()
                .segment(
                    "merge-tool-view",
                    IconName::GitMerge,
                    "Merge tool",
                    self.conflict_view == ConflictView::MergeTool,
                    choose(ConflictView::MergeTool),
                )
                .segment(
                    "inline-conflict-view",
                    IconName::TextAlignJustify,
                    "Inline",
                    self.conflict_view == ConflictView::Inline,
                    choose(ConflictView::Inline),
                ),
        )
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

    fn render_side_choice(&self, path: &str, cx: &Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let deleting_side = self
            .store
            .read(cx)
            .opened_diff()
            .and_then(|opened| opened.deleting_side);
        let parsed = self
            .state
            .read(cx)
            .files()
            .iter()
            .any(|file| file.path().as_ref() == path);
        let message = match deleting_side {
            Some(ConflictSide::Current) => "The current version deletes this file",
            Some(ConflictSide::Incoming) => "The incoming version deletes this file",
            None if parsed => "No conflict markers are left in this file",
            None => "Choose the version to keep",
        };
        let can_mark_resolved = parsed && deleting_side.is_none();
        let resolved_path = path.to_string();
        let keep = |id: &'static str, label: &'static str, side: ConflictSide| {
            let store = self.store.clone();
            let path = path.to_string();
            Button::new(id)
                .cursor_pointer()
                .small()
                .label(label)
                .on_click(move |_, _, cx| {
                    let path = path.clone();
                    store.update(cx, |store, cx| store.take_side(path, side, cx));
                })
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
            .child(div().flex_1().text_color(palette.text).child(message))
            .child(keep("keep-current", "Keep current", ConflictSide::Current))
            .child(keep(
                "keep-incoming",
                "Keep incoming",
                ConflictSide::Incoming,
            ))
            .when(can_mark_resolved, |bar| {
                bar.child(
                    Button::new("mark-resolved")
                        .cursor_pointer()
                        .small()
                        .primary()
                        .label("Mark as resolved")
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            let paths = vec![resolved_path.clone()];
                            panel.store.update(cx, |store, cx| store.stage(paths, cx));
                        })),
                )
            })
            .into_any_element()
    }

    fn render_conflict_bar(&self, path: &str, cx: &Context<Self>) -> AnyElement {
        let whole_file = self
            .store
            .read(cx)
            .opened_diff()
            .is_some_and(|opened| opened.not_text || opened.deleting_side.is_some());
        let state = self.state.read(cx);
        let total = state
            .files()
            .iter()
            .find(|file| file.path().as_ref() == path)
            .map_or(0, |file| file.conflicts().len());
        if whole_file || total == 0 {
            return self.render_side_choice(path, cx);
        }
        let palette = Palette::of(cx);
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
                    .cursor_pointer()
                    .small()
                    .label("Take all current")
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.resolve_every_conflict(DiffConflictResolution::Current, cx)
                    })),
            )
            .child(
                Button::new("take-incoming")
                    .cursor_pointer()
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
                    .clickable_when(unresolved == 0)
                    .on_click(cx.listener(|panel, _, _, cx| panel.save_resolution(cx))),
            )
            .into_any_element()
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
            .children(self.render_view_switch(cx))
            .children(self.render_conflict_switch(cx))
            .child(
                Button::new("close-diff")
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|panel, _, _, cx| panel.close(cx))),
            )
    }

    fn render_view_switch(&self, cx: &Context<Self>) -> Option<SegmentedControl> {
        let store = self.store.read(cx);
        let is_conflict = store
            .opened_diff()
            .is_none_or(|opened| opened.source == DiffSource::Conflict);
        if is_conflict {
            return None;
        }
        let current = store.file_view();
        let choose = |target: FileView| {
            cx.listener(move |panel: &mut Self, _: &ClickEvent, _, cx| {
                panel
                    .store
                    .update(cx, |store, cx| store.show_file_view(target, cx));
            })
        };
        Some(
            SegmentedControl::new()
                .segment(
                    "diff-view",
                    IconName::FileDiff,
                    "Diff",
                    current == FileView::Diff,
                    choose(FileView::Diff),
                )
                .segment(
                    "history-view",
                    IconName::FileClock,
                    "History",
                    current == FileView::History,
                    choose(FileView::History),
                )
                .segment(
                    "blame-view",
                    IconName::UserSearch,
                    "Blame",
                    current == FileView::Blame,
                    choose(FileView::Blame),
                ),
        )
    }

    fn shows_preview(&self) -> bool {
        match self.content {
            DiffContent::Preview => true,
            DiffContent::Ready => self.preview.is_some() && !self.prefers_text,
            DiffContent::Loading | DiffContent::Message(_) => false,
        }
    }

    fn render_preview_switch(&self, cx: &Context<Self>) -> Option<SegmentedControl> {
        if self.preview.is_none() || !matches!(self.content, DiffContent::Ready) {
            return None;
        }
        let choose = |as_text: bool| {
            cx.listener(move |panel: &mut Self, _: &ClickEvent, _, cx| {
                panel.prefers_text = as_text;
                panel.refresh_after_layout = true;
                cx.notify();
            })
        };
        Some(
            SegmentedControl::new()
                .segment(
                    "preview-layout",
                    IconName::Eye,
                    "Preview",
                    !self.prefers_text,
                    choose(false),
                )
                .segment(
                    "text-layout",
                    IconName::FileCode,
                    "Text",
                    self.prefers_text,
                    choose(true),
                ),
        )
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let palette = Palette::of(cx);
        let preview_switch = self.render_preview_switch(cx);
        let bar = h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .justify_end()
            .bg(palette.canvas)
            .border_b_1()
            .border_color(palette.separator);
        if self.shows_preview() {
            let document_switch = self.render_document_switch(cx);
            if preview_switch.is_none() && document_switch.is_none() {
                return None;
            }
            return Some(
                bar.children(document_switch)
                    .children(preview_switch)
                    .into_any_element(),
            );
        }
        let layout = self.layout;
        let choose = |target: DiffLayout| {
            cx.listener(move |panel: &mut Self, _: &ClickEvent, _, cx| panel.set_layout(target, cx))
        };
        let copies = (layout != DiffLayout::Split && self.shows_text_versions(cx)).then(|| {
            h_flex()
                .flex_1()
                .gap_1()
                .children(self.text_copy_button(VersionSide::Before, "Copy before", cx))
                .children(self.text_copy_button(VersionSide::After, "Copy after", cx))
        });
        Some(
            bar.children(copies)
                .children(preview_switch)
                .child(
                    Button::new("previous-change")
                        .cursor_pointer()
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
                        .cursor_pointer()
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
                .into_any_element(),
        )
    }

    fn render_preview(&self, cx: &Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        let name = self
            .store
            .read(cx)
            .opened_diff()
            .map(|opened| opened.change.file_name().to_string())
            .unwrap_or_default();
        match &self.preview {
            Some(preview) if preview.shows_documents() => {
                self.render_document(preview, &palette, cx)
            }
            Some(preview) => render_file_preview(
                preview,
                &name,
                &self.store,
                &palette,
                &|side, shown, labels| self.version_action(side, shown, labels, cx),
            ),
            None => div().into_any_element(),
        }
    }

    fn chosen_side<'a>(&self, preview: &'a FilePreview) -> Option<(VersionSide, &'a PreviewSide)> {
        let before = preview
            .before
            .as_ref()
            .map(|side| (VersionSide::Before, side));
        let after = preview
            .after
            .as_ref()
            .map(|side| (VersionSide::After, side));
        match self.document_side {
            VersionSide::Before => before.or(after),
            VersionSide::After => after.or(before),
        }
    }

    fn compared_version(&self, side: VersionSide, cx: &App) -> Option<FileVersion> {
        self.store
            .read(cx)
            .opened_diff()?
            .versions
            .as_ref()?
            .get(side)
            .cloned()
    }

    fn copy_version(&mut self, side: VersionSide, form: ClipboardForm, cx: &mut Context<Self>) {
        let Some(version) = self.compared_version(side, cx) else {
            return;
        };
        self.copied = None;
        let copied = self
            .store
            .update(cx, |store, cx| store.copy_file_version(version, form, cx));
        self.copied_reset = cx.spawn(async move |panel, cx| {
            if !copied.await {
                return;
            }
            panel
                .update(cx, |panel, cx| {
                    panel.copied = Some(side);
                    cx.notify();
                })
                .ok();
            cx.background_executor().timer(COPIED_FEEDBACK).await;
            panel
                .update(cx, |panel, cx| {
                    panel.copied = None;
                    cx.notify();
                })
                .ok();
        });
    }

    fn save_version(&mut self, side: VersionSide, window: &mut Window, cx: &mut Context<Self>) {
        let Some(version) = self.compared_version(side, cx) else {
            return;
        };
        let store = self.store.clone();
        let name = version.file_name().to_string();
        pick_save_path(name, window, cx, move |target, _, cx| {
            let version = version.clone();
            store.update(cx, |store, cx| store.save_file_version(version, target, cx));
        });
    }

    fn copy_button(
        &self,
        side: VersionSide,
        form: ClipboardForm,
        label: &'static str,
        cx: &Context<Self>,
    ) -> Button {
        let copied = self.copied == Some(side);
        let (id, tooltip) = match side {
            VersionSide::Before => ("copy-before", "Copy the version before the change"),
            VersionSide::After => ("copy-after", "Copy the version after the change"),
        };
        Button::new(id)
            .cursor_pointer()
            .small()
            .icon(if copied {
                IconName::Check
            } else {
                IconName::Copy
            })
            .label(if copied { "Copied" } else { label })
            .tooltip(tooltip)
            .on_click(cx.listener(move |panel, _, _, cx| panel.copy_version(side, form, cx)))
    }

    fn save_button(
        &self,
        side: VersionSide,
        label: &'static str,
        missing_package: Option<&'static str>,
        cx: &Context<Self>,
    ) -> Button {
        let id = match side {
            VersionSide::Before => "save-before",
            VersionSide::After => "save-after",
        };
        Button::new(id)
            .cursor_pointer()
            .small()
            .icon(IconName::Download)
            .label(label)
            .when_some(missing_package, |button, package| {
                button.tooltip(format!(
                    "Install the {package} package to copy images and files to the clipboard"
                ))
            })
            .on_click(cx.listener(move |panel, _, window, cx| panel.save_version(side, window, cx)))
    }

    fn version_action(
        &self,
        side: VersionSide,
        shown: &PreviewSide,
        labels: VersionLabels,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        self.compared_version(side, cx)?;
        if matches!(shown.content, PreviewContent::Unreadable(_)) {
            return None;
        }
        let support = copy_support();
        Some(match support.form(&shown.content) {
            Some(form) => self
                .copy_button(side, form, labels.copy, cx)
                .into_any_element(),
            None => self
                .save_button(side, labels.save, support.missing_package, cx)
                .into_any_element(),
        })
    }

    fn shows_text_versions(&self, cx: &Context<Self>) -> bool {
        matches!(self.content, DiffContent::Ready)
            && !self.shows_preview()
            && self.conflicted_path(cx).is_none()
    }

    fn text_copy_button(
        &self,
        side: VersionSide,
        label: &'static str,
        cx: &Context<Self>,
    ) -> Option<Button> {
        self.compared_version(side, cx)?;
        Some(
            self.copy_button(side, ClipboardForm::Text, label, cx)
                .ghost(),
        )
    }

    fn render_side_headers(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.layout != DiffLayout::Split || !self.shows_text_versions(cx) {
            return None;
        }
        let palette = Palette::of(cx);
        let header = |side: VersionSide, label: &'static str| {
            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .pl_3()
                .pr_1()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(label),
                )
                .children(
                    self.text_copy_button(side, "Copy", cx)
                        .map(|button| button.xsmall()),
                )
        };
        Some(
            h_flex()
                .h(px(SIDE_HEADER_HEIGHT))
                .flex_shrink_0()
                .bg(palette.canvas)
                .border_b_1()
                .border_color(palette.separator)
                .child(header(VersionSide::Before, "Before"))
                .child(div().w(px(1.)).h_full().bg(palette.separator))
                .child(header(VersionSide::After, "After"))
                .into_any_element(),
        )
    }

    fn show_document(&mut self, cx: &mut Context<Self>) {
        let wanted = self
            .preview
            .as_ref()
            .filter(|preview| preview.shows_documents())
            .and_then(|preview| self.chosen_side(preview))
            .and_then(|(_, side)| match &side.content {
                PreviewContent::Document(document) => Some(document.clone()),
                _ => None,
            });
        match wanted {
            Some(document)
                if self
                    .document
                    .as_ref()
                    .is_some_and(|(shown, _)| Arc::ptr_eq(shown, &document)) => {}
            Some(document) => {
                let view = cx.new(|cx| PdfView::new(document.clone(), cx));
                self.document = Some((document, view));
            }
            None => self.document = None,
        }
    }

    fn render_document_switch(&self, cx: &Context<Self>) -> Option<SegmentedControl> {
        let preview = self.preview.as_ref()?;
        if !preview.shows_documents() || preview.before.is_none() || preview.after.is_none() {
            return None;
        }
        let choose = |side: VersionSide| {
            cx.listener(move |panel: &mut Self, _: &ClickEvent, _, cx| {
                panel.document_side = side;
                panel.show_document(cx);
                cx.notify();
            })
        };
        Some(
            SegmentedControl::new()
                .segment_named(
                    "Before".to_string(),
                    self.document_side == VersionSide::Before,
                    choose(VersionSide::Before),
                )
                .segment_named(
                    "After".to_string(),
                    self.document_side == VersionSide::After,
                    choose(VersionSide::After),
                ),
        )
    }

    fn render_document(
        &self,
        preview: &FilePreview,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some((version, side)) = self.chosen_side(preview) else {
            return div().into_any_element();
        };
        let action = self.version_action(version, side, VERSION_LABELS, cx);
        let body = match (&side.content, &self.document) {
            (PreviewContent::Document(_), Some((_, view))) => view.clone().into_any_element(),
            (content, _) => h_flex()
                .size_full()
                .justify_center()
                .text_sm()
                .text_color(palette.text_muted)
                .child(notice(content).unwrap_or_else(|| side.description.clone().into()))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(body))
            .child(
                div()
                    .py_3()
                    .border_t_1()
                    .border_color(palette.separator)
                    .child(side_caption(
                        "open-document",
                        side,
                        action,
                        &self.store,
                        palette,
                    )),
            )
            .into_any_element()
    }

    fn take_images_not_in(&mut self, kept: &[Arc<RenderImage>]) -> Vec<Arc<RenderImage>> {
        let (painted, hidden) = std::mem::take(&mut self.painted_images)
            .into_iter()
            .partition(|image| kept.iter().any(|kept| kept.id == image.id));
        self.painted_images = painted;
        hidden
    }

    fn release_hidden_images(&mut self, window: &mut Window) {
        let shown: Vec<Arc<RenderImage>> = self
            .preview
            .iter()
            .filter(|_| self.shows_preview())
            .flat_map(|preview| preview.images().cloned())
            .collect();
        for image in self.take_images_not_in(&shown) {
            window.drop_image(image).ok();
        }
        self.painted_images = shown;
    }
}

impl Focusable for DiffPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl Render for DiffPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refresh_after_layout) {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        self.release_hidden_images(window);
        self.sync_merge_tool(window, cx);
        if matches!(self.content, DiffContent::Ready) && !self.shows_preview() {
            self.center_first_change(window, cx);
        }
        {
            let mut viewport = self.viewport.borrow_mut();
            viewport.first_hunk = None;
            viewport.hunks = self.hunks.clone();
        }
        let palette = Palette::of(cx);
        let focus_handle = self.state.focus_handle(cx);
        let body = match &self.content {
            _ if self.shows_preview() => self.render_preview(cx),
            DiffContent::Ready | DiffContent::Preview => self.render_diff(cx),
            DiffContent::Loading => h_flex()
                .size_full()
                .justify_center()
                .gap_2()
                .text_color(palette.text_muted)
                .child(Spinner::new())
                .child("Loading the diff")
                .into_any_element(),
            DiffContent::Message(message) => h_flex()
                .size_full()
                .justify_center()
                .text_color(palette.text_muted)
                .child(message.clone())
                .into_any_element(),
        };
        let view = self.store.read(cx).file_view();
        let diff = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(match self.conflicted_path(cx) {
                Some(path) => Some(self.render_conflict_bar(&path, cx)),
                None => self.render_toolbar(cx),
            })
            .children(self.render_side_headers(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .overflow_hidden()
                    .capture_any_mouse_down(
                        cx.listener(|panel, event, _, cx| panel.note_clicked_side(event, cx)),
                    )
                    .capture_action(cx.listener(|panel, _: &SelectAll, window, cx| {
                        panel.select_clicked_side(window, cx)
                    }))
                    .child(body)
                    .child(self.track_viewport()),
            );
        let content = match view {
            FileView::Diff => match self.shown_merge_tool() {
                Some(tool) => tool.clone().into_any_element(),
                None => diff.into_any_element(),
            },
            FileView::History => h_flex()
                .size_full()
                .child(self.history.clone())
                .child(diff)
                .into_any_element(),
            FileView::Blame => self.blame.clone().into_any_element(),
        };
        v_flex()
            .id("diff-panel")
            .track_focus(&focus_handle)
            .size_full()
            .bg(palette.canvas)
            .on_key_down(cx.listener(|panel, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !panel.editing_output(window, cx) {
                    panel.close(cx);
                }
            }))
            .child(self.render_header(cx))
            .child(div().flex_1().overflow_hidden().child(content))
    }
}

fn hunk_actions(
    index: Option<usize>,
    staged: bool,
    store: &Entity<RepositoryStore>,
) -> impl IntoElement + use<> {
    let index = index.unwrap_or(usize::MAX);
    let action =
        |id: &'static str,
         label: &'static str,
         run: fn(&mut RepositoryStore, usize, &mut Context<RepositoryStore>)| {
            let store = store.clone();
            Button::new((id, index))
                .cursor_pointer()
                .small()
                .outline()
                .label(label)
                .on_click(move |_, _, cx| {
                    store.update(cx, |store, cx| run(store, index, cx));
                })
        };
    h_flex().w_full().gap_2().justify_end().map(|bar| {
        if staged {
            bar.child(action(
                "unstage-hunk",
                "Unstage hunk",
                |store, index, cx| store.unstage_hunk(index, cx),
            ))
        } else {
            bar.child(action(
                "discard-hunk",
                "Discard hunk",
                |store, index, cx| store.discard_hunk(index, cx),
            ))
            .child(action("stage-hunk", "Stage hunk", |store, index, cx| {
                store.stage_hunk(index, cx)
            }))
        }
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::TestAppContext;

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::settings::{Settings, SettingsStore};
    use crate::{theme, ui};

    fn line(original: Option<usize>, modified: Option<usize>) -> HunkLine {
        HunkLine { original, modified }
    }

    fn hunk_at(start: usize, removed: usize, added: usize) -> Hunk {
        let change = start + HUNK_CONTEXT_LINES;
        let mut lines: Vec<HunkLine> = (start..change)
            .map(|number| line(Some(number), Some(number)))
            .collect();
        lines.extend((change..change + removed).map(|number| line(Some(number), None)));
        lines.extend((change..change + added).map(|number| line(None, Some(number))));
        lines.extend((0..HUNK_CONTEXT_LINES).map(|offset| {
            line(
                Some(change + removed + offset),
                Some(change + added + offset),
            )
        }));
        let (side, last) = if added > 0 {
            (HunkSide::Modified, change + added - 1)
        } else {
            (HunkSide::Original, change + removed - 1)
        };
        Hunk {
            patch: Vec::new(),
            side,
            line: last,
            added,
            removed,
            lines,
        }
    }

    fn viewport_with_hunks(hunks: Vec<Hunk>) -> DiffViewport {
        DiffViewport {
            top: px(100.),
            row_height: px(20.),
            hunks: hunks.into(),
            first_hunk: None,
            bounds: Bounds::default(),
        }
    }

    #[test]
    fn finds_the_first_changed_line_of_a_patch() {
        let added = concat!(
            "diff --git a/a.txt b/a.txt\n",
            "--- a/a.txt\n",
            "+++ b/a.txt\n",
            "@@ -1,5 +1,6 @@\n",
            " one\n",
            "\n",
            " three\n",
            "+inserted\n",
            " four\n",
            "@@ -40,2 +41,2 @@\n",
            "-old\n",
            "+new\n",
        );
        assert_eq!(first_change(added), Some((HunkSide::Modified, 4)));

        let removed =
            "--- a/a.txt\n+++ b/a.txt\n@@ -97,3 +97,2 @@ fn main()\n kept\n-gone\n kept\n";
        assert_eq!(first_change(removed), Some((HunkSide::Original, 98)));

        assert_eq!(first_change("@@ -1 +1 @@\n same\n"), None);
        assert_eq!(first_change("not a patch"), None);
    }

    #[test]
    fn finds_the_side_under_the_pointer_in_the_split_layout() {
        let bounds = Bounds {
            origin: gpui_kit::point(px(250.), px(240.)),
            size: gpui_kit::size(px(970.), px(700.)),
        };
        let at = |x: f32, y: f32| side_under(bounds, gpui_kit::point(px(x), px(y)));

        assert_eq!(at(260., 300.), Some(DiffSide::Original));
        assert_eq!(at(734., 900.), Some(DiffSide::Original));
        assert_eq!(at(736., 300.), Some(DiffSide::Modified));
        assert_eq!(at(1210., 939.), Some(DiffSide::Modified));
        assert_eq!(at(240., 300.), None);
        assert_eq!(at(500., 200.), None);
    }

    fn viewport_with_hunk(hunk: &Hunk, rows_above_hunk: f32) -> DiffViewport {
        let mut viewport = viewport_with_hunks(vec![hunk.clone()]);
        viewport.see_hunk(0, px(100.) + px(20.) * (rows_above_hunk + 1.) + px(13.));
        viewport
    }

    #[test]
    fn keeps_the_line_shown_at_the_top_above_the_first_hunk() {
        let hunk = hunk_at(40, 1, 1);
        let first_line = |rows_above_hunk| {
            viewport_with_hunk(&hunk, rows_above_hunk).first_line(DiffLayout::Split)
        };

        assert_eq!(first_line(10.), Some((HunkSide::Modified, 33)));
        assert_eq!(first_line(0.), Some((HunkSide::Modified, 43)));
        assert_eq!(first_line(10.5), Some((HunkSide::Modified, 32)));
        assert_eq!(first_line(10.25), Some((HunkSide::Modified, 33)));
    }

    #[test]
    fn stays_on_the_hunk_when_it_starts_above_the_viewport() {
        let hunk = hunk_at(40, 1, 1);

        assert_eq!(
            viewport_with_hunk(&hunk, -2.).first_line(DiffLayout::Split),
            Some((HunkSide::Modified, 43))
        );
    }

    #[test]
    fn stays_at_the_top_of_the_file_when_it_was_shown() {
        let hunk = hunk_at(2, 1, 1);

        assert_eq!(
            viewport_with_hunk(&hunk, 10.).first_line(DiffLayout::Split),
            None
        );
    }

    #[test]
    fn counts_removed_rows_above_added_ones_in_one_column() {
        let hunk = hunk_at(40, 5, 2);

        assert_eq!(
            line_above_hunk(&hunk, 9, DiffLayout::Inline),
            Some((HunkSide::Modified, 40))
        );
        assert_eq!(
            line_above_hunk(&hunk, 4, DiffLayout::Inline),
            Some((HunkSide::Original, 45))
        );
        assert_eq!(
            line_above_hunk(&hunk, 12, DiffLayout::Inline),
            Some((HunkSide::Modified, 37))
        );
        assert_eq!(
            line_above_hunk(&hunk, 4, DiffLayout::Split),
            Some((HunkSide::Modified, 40))
        );
    }

    #[test]
    fn pairs_removed_and_added_lines_in_the_split_layout() {
        let rows = hunk_rows(&hunk_at(10, 3, 1), true);

        assert_eq!(
            rows[3..6],
            [
                line(Some(13), Some(13)),
                line(Some(14), None),
                line(Some(15), None)
            ]
        );
        assert_eq!(rows[6], line(Some(16), Some(14)));
    }

    #[test]
    fn keeps_the_start_of_a_large_hunk_in_the_hunks_layout() {
        let hunk = hunk_at(57, 30, 30);

        assert_eq!(
            line_above_hunk(&hunk, 62, DiffLayout::Hunks),
            Some((HunkSide::Modified, 57))
        );
        assert_eq!(
            line_above_hunk(&hunk, 70, DiffLayout::Hunks),
            Some((HunkSide::Modified, 57))
        );
        assert_eq!(
            line_above_hunk(&hunk, 20, DiffLayout::Hunks),
            Some((HunkSide::Modified, 69))
        );
        assert_eq!(
            line_above_hunk(&hunk, 40, DiffLayout::Hunks),
            Some((HunkSide::Original, 79))
        );
    }

    #[test]
    fn moves_to_the_next_hunk_when_the_kept_line_is_folded() {
        let hunks = [hunk_at(57, 30, 30), hunk_at(147, 1, 1)];

        assert_eq!(shown_line(HunkSide::Modified, 17, &hunks), Some(57));
        assert_eq!(shown_line(HunkSide::Modified, 70, &hunks), Some(70));
        assert_eq!(shown_line(HunkSide::Modified, 100, &hunks), Some(147));
        assert_eq!(shown_line(HunkSide::Modified, 200, &hunks), Some(153));
        assert_eq!(shown_line(HunkSide::Modified, 17, &[]), None);
    }

    #[test]
    fn follows_the_highest_hunk_on_screen() {
        let mut viewport = viewport_with_hunks(vec![
            hunk_at(72, 1, 1),
            hunk_at(42, 1, 1),
            hunk_at(102, 1, 1),
        ]);
        viewport.see_hunk(0, px(100.) + px(20.) * 21. + px(13.));
        viewport.see_hunk(1, px(100.) + px(20.) * 11. + px(13.));
        viewport.see_hunk(2, px(600.));

        assert_eq!(
            viewport.first_line(DiffLayout::Split),
            Some((HunkSide::Modified, 35))
        );
    }

    #[gpui_kit::test]
    fn redraws_whenever_the_store_or_the_shown_diff_changes(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let (store, panel) = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(Settings::default(), cx);
            let store = cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx));
            let panel = cx.new(|cx| DiffPanel::new(store.clone(), cx));
            (store, panel)
        });
        cx.run_until_parked();
        let notified = Rc::new(Cell::new(0));
        let _counting = cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&panel, move |_, _| notified.set(notified.get() + 1))
        });
        let revision = cx.read(|cx| store.read(cx).diff_revision());

        store.update(cx, |store, cx| store.show_file_view(FileView::History, cx));
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| store.read(cx).diff_revision()), revision);
        assert_eq!(notified.get(), 1);

        let state = cx.read(|cx| panel.read(cx).state.clone());
        state.update(cx, |state, cx| state.set_context_lines(Some(1), cx));
        cx.run_until_parked();
        assert_eq!(notified.get(), 2);
    }

    #[test]
    fn keeps_nothing_without_a_hunk_or_a_measured_row() {
        assert!(
            DiffViewport::default()
                .first_line(DiffLayout::Split)
                .is_none()
        );
        let mut viewport = viewport_with_hunk(&hunk_at(40, 1, 1), 10.);
        viewport.row_height = px(0.);
        assert!(viewport.first_line(DiffLayout::Split).is_none());
    }
}
