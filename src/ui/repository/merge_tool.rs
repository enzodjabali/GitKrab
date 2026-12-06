use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle,
};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled,
    Subscription, UniformListScrollHandle, Window, div, px, relative, uniform_list,
};

use crate::git::{Head, MergeChoice, MergeSegment, MergeSide, MergeText};
use crate::theme::{Palette, code_font_size};
use crate::ui::clickable::Clickable;
use crate::ui::repository::store::{DiffSource, RepositoryStore};

const LINE_HEIGHT: f32 = 20.;
const NUMBER_WIDTH: f32 = 44.;
const MARK_WIDTH: f32 = 24.;
const BAR_HEIGHT: f32 = 36.;
const CAPTION_HEIGHT: f32 = 28.;
const TAB_REPLACEMENT: &str = "    ";
const OUTPUT_CONTEXT_LINES: usize = 3;

#[derive(Clone)]
enum PaneRow {
    Common {
        number: usize,
        text: SharedString,
    },
    Header {
        conflict: usize,
    },
    Line {
        conflict: usize,
        line: usize,
        number: usize,
        text: SharedString,
    },
}

struct Pane {
    rows: Vec<PaneRow>,
    headers: Vec<usize>,
    scroll: UniformListScrollHandle,
}

impl Pane {
    fn of(merge: &MergeText, side: MergeSide) -> Self {
        let mut rows = Vec::new();
        let mut headers = Vec::new();
        let mut number = 0;
        let mut conflict = 0;
        for segment in &merge.segments {
            match segment {
                MergeSegment::Common(lines) => {
                    for text in lines {
                        number += 1;
                        rows.push(PaneRow::Common {
                            number,
                            text: shown_line(text),
                        });
                    }
                }
                MergeSegment::Conflict(found) => {
                    headers.push(rows.len());
                    rows.push(PaneRow::Header { conflict });
                    for (line, text) in found.lines(side).iter().enumerate() {
                        number += 1;
                        rows.push(PaneRow::Line {
                            conflict,
                            line,
                            number,
                            text: shown_line(text),
                        });
                    }
                    conflict += 1;
                }
            }
        }
        Self {
            rows,
            headers,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

fn shown_line(line: &str) -> SharedString {
    line.trim_end_matches(['\n', '\r'])
        .replace('\t', TAB_REPLACEMENT)
        .into()
}

fn side_index(side: MergeSide) -> usize {
    match side {
        MergeSide::Current => 0,
        MergeSide::Incoming => 1,
    }
}

fn side_name(side: MergeSide) -> &'static str {
    match side {
        MergeSide::Current => "Current",
        MergeSide::Incoming => "Incoming",
    }
}

fn side_color(side: MergeSide, palette: &Palette) -> Hsla {
    match side {
        MergeSide::Current => palette.added,
        MergeSide::Incoming => palette.accent,
    }
}

fn byte_ranges(text: &str, lines: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut starts = vec![0];
    starts.extend(
        text.match_indices('\n')
            .map(|(index, _)| index + 1)
            .filter(|start| *start < text.len()),
    );
    let offset = |line: usize| starts.get(line).copied().unwrap_or(text.len());
    lines
        .iter()
        .filter(|range| !range.is_empty())
        .map(|range| offset(range.start)..offset(range.end))
        .collect()
}

pub struct MergeTool {
    store: Entity<RepositoryStore>,
    path: String,
    merge: MergeText,
    choices: Vec<MergeChoice>,
    panes: [Pane; 2],
    labels: [SharedString; 2],
    output: Entity<EditorState>,
    highlights: RangeDecorationCollection,
    conflict_lines: Vec<Range<usize>>,
    generated: SharedString,
    edited: bool,
    focused: usize,
    _subscription: Subscription,
}

impl MergeTool {
    pub fn new(
        store: Entity<RepositoryStore>,
        path: String,
        merge: MergeText,
        language: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let choices = merge.no_choices();
        let built = merge.output(&choices);
        let generated: SharedString = built.text.into();
        let output = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .folding(false)
                .soft_wrap(false)
                .default_value(generated.clone())
        });
        let highlights = output.update(cx, |state, cx| {
            state.create_range_decorations_collection(Vec::new(), cx)
        });
        let subscription = cx.subscribe(&output, |tool, output, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                tool.edited = output.read(cx).value() != tool.generated;
                cx.notify();
            }
        });
        let head_branch = store
            .read(cx)
            .snapshot()
            .head
            .as_ref()
            .and_then(Head::branch_name)
            .map(str::to_string);
        let first = merge.conflicts().next();
        let label = |label: Option<&String>| -> SharedString {
            match label.map(String::as_str) {
                Some("HEAD") | None | Some("") => head_branch.clone().unwrap_or_default().into(),
                Some(label) => label.to_string().into(),
            }
        };
        let labels = [
            label(first.map(|conflict| &conflict.current_label)),
            first
                .map(|conflict| SharedString::from(conflict.incoming_label.clone()))
                .unwrap_or_default(),
        ];
        let panes = [
            Pane::of(&merge, MergeSide::Current),
            Pane::of(&merge, MergeSide::Incoming),
        ];
        let tool = Self {
            store,
            path,
            merge,
            choices,
            panes,
            labels,
            output,
            highlights,
            conflict_lines: built.conflict_lines,
            generated,
            edited: false,
            focused: 0,
            _subscription: subscription,
        };
        tool.highlight_conflicts(cx);
        tool
    }

    pub fn is_editing(&self, window: &Window, cx: &App) -> bool {
        self.output.focus_handle(cx).is_focused(window)
    }

    fn conflict_count(&self) -> usize {
        self.choices.len()
    }

    fn left_without_choice(&self) -> usize {
        self.choices
            .iter()
            .filter(|choice| !choice.is_made())
            .count()
    }

    fn regenerate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let built = self.merge.output(&self.choices);
        self.generated = built.text.into();
        self.conflict_lines = built.conflict_lines;
        let text = self.generated.clone();
        self.output
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.edited = false;
        self.highlight_conflicts(cx);
        cx.notify();
    }

    fn highlight_conflicts(&self, cx: &mut App) {
        let color = Palette::of(cx).conflicted.opacity(0.14);
        let decorations = byte_ranges(&self.generated, &self.conflict_lines)
            .into_iter()
            .map(|range| {
                RangeDecoration::new(range)
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(color)
            })
            .collect();
        self.highlights.set(decorations, cx);
    }

    fn choose(
        &mut self,
        conflict: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut MergeChoice),
    ) {
        if self.edited {
            return;
        }
        if let Some(choice) = self.choices.get_mut(conflict) {
            change(choice);
            self.focused = conflict;
            self.regenerate(window, cx);
            self.reveal_in_output(conflict, cx);
        }
    }

    fn toggle_side(
        &mut self,
        conflict: usize,
        side: MergeSide,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose(conflict, window, cx, |choice| {
            let taken = !choice.takes_all(side);
            choice.set_side(side, taken);
        });
    }

    fn take_everywhere(&mut self, side: MergeSide, window: &mut Window, cx: &mut Context<Self>) {
        for choice in &mut self.choices {
            choice.take_only(side);
        }
        self.regenerate(window, cx);
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choices = self.merge.no_choices();
        self.regenerate(window, cx);
    }

    fn go_to(&mut self, conflict: usize, cx: &mut Context<Self>) {
        if conflict >= self.conflict_count() {
            return;
        }
        self.focused = conflict;
        for pane in &self.panes {
            if let Some(row) = pane.headers.get(conflict) {
                pane.scroll.scroll_to_item(*row, ScrollStrategy::Center);
            }
        }
        self.reveal_in_output(conflict, cx);
        cx.notify();
    }

    fn reveal_in_output(&self, conflict: usize, cx: &mut Context<Self>) {
        if self.edited {
            return;
        }
        let Some(lines) = self.conflict_lines.get(conflict) else {
            return;
        };
        let above = lines.start.saturating_sub(OUTPUT_CONTEXT_LINES) as f64;
        self.output.update(cx, |state, cx| {
            if let Some(height) = state.line_height() {
                state.set_scroll_y_f64(-above * f64::from(f32::from(height)), cx);
            }
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let content = self.output.read(cx).value().to_string();
        let path = self.path.clone();
        let next = self
            .store
            .read(cx)
            .snapshot()
            .status
            .conflicted
            .iter()
            .find(|change| change.path != path)
            .cloned();
        self.store.update(cx, |store, cx| {
            store.resolve_with(path, content, cx);
            if let Some(next) = next {
                store.open_diff(next, DiffSource::Conflict, cx);
            }
        });
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let total = self.conflict_count();
        let left = self.left_without_choice();
        let status = if self.edited {
            "Output edited by hand".to_string()
        } else {
            match left {
                0 => "Every conflict has a choice".to_string(),
                1 => "1 conflict without a choice".to_string(),
                count => format!("{count} conflicts without a choice"),
            }
        };
        let focused = self.focused;
        let can_save = self.edited || left == 0;
        h_flex()
            .h(px(BAR_HEIGHT))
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
            .child(
                div()
                    .text_color(palette.text_strong)
                    .child(format!("Conflict {} of {total}", focused + 1)),
            )
            .child(
                Button::new("previous-conflict")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronUp)
                    .tooltip("Previous conflict")
                    .clickable_when(focused > 0)
                    .on_click(
                        cx.listener(move |tool, _, _, cx| {
                            tool.go_to(focused.saturating_sub(1), cx)
                        }),
                    ),
            )
            .child(
                Button::new("next-conflict")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronDown)
                    .tooltip("Next conflict")
                    .clickable_when(focused + 1 < total)
                    .on_click(cx.listener(move |tool, _, _, cx| tool.go_to(focused + 1, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.text_muted)
                    .child(status),
            )
            .child(
                Button::new("take-all-current")
                    .small()
                    .label("Take all current")
                    .cursor_pointer()
                    .on_click(cx.listener(|tool, _, window, cx| {
                        tool.take_everywhere(MergeSide::Current, window, cx)
                    })),
            )
            .child(
                Button::new("take-all-incoming")
                    .small()
                    .label("Take all incoming")
                    .cursor_pointer()
                    .on_click(cx.listener(|tool, _, window, cx| {
                        tool.take_everywhere(MergeSide::Incoming, window, cx)
                    })),
            )
            .child(
                Button::new("reset-output")
                    .small()
                    .ghost()
                    .icon(IconName::Undo2)
                    .label("Reset")
                    .tooltip("Clear every choice and edit")
                    .cursor_pointer()
                    .on_click(cx.listener(|tool, _, window, cx| tool.reset(window, cx))),
            )
            .child(
                Button::new("save-resolution")
                    .small()
                    .primary()
                    .label("Save and mark resolved")
                    .when(!can_save, |button| {
                        button.tooltip("Tick lines for every conflict or edit the output first")
                    })
                    .clickable_when(can_save)
                    .on_click(cx.listener(|tool, _, _, cx| tool.save(cx))),
            )
    }

    fn render_pane(&self, side: MergeSide, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let index = side_index(side);
        let pane = &self.panes[index];
        let color = side_color(side, &palette);
        let rows = pane.rows.len();
        let list = match side {
            MergeSide::Current => uniform_list(
                "current-lines",
                rows,
                cx.processor(|tool: &mut Self, range, window, cx| {
                    tool.render_rows(MergeSide::Current, range, window, cx)
                }),
            ),
            MergeSide::Incoming => uniform_list(
                "incoming-lines",
                rows,
                cx.processor(|tool: &mut Self, range, window, cx| {
                    tool.render_rows(MergeSide::Incoming, range, window, cx)
                }),
            ),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(side == MergeSide::Incoming, |pane| {
                pane.border_l_1().border_color(palette.separator)
            })
            .child(
                h_flex()
                    .h(px(CAPTION_HEIGHT))
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .bg(palette.raised)
                    .border_b_1()
                    .border_color(palette.separator)
                    .text_sm()
                    .child(div().size(px(8.)).rounded_full().bg(color))
                    .child(div().text_color(palette.text_strong).child(side_name(side)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.text_muted)
                            .child(self.labels[index].clone()),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(palette.canvas)
                    .child(list.track_scroll(&pane.scroll).size_full())
                    .vertical_scrollbar(&pane.scroll),
            )
    }

    fn render_rows(
        &mut self,
        side: MergeSide,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let font = cx.theme().mono_font_family.clone();
        let font_size = code_font_size(window, cx);
        let color = side_color(side, &palette);
        let edited = self.edited;
        let pane = &self.panes[side_index(side)];
        range
            .filter_map(|index| {
                let row = pane.rows.get(index)?;
                let number = |number: Option<usize>| {
                    div()
                        .w(px(NUMBER_WIDTH))
                        .flex_shrink_0()
                        .pr_2()
                        .text_right()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .children(number.map(|number| number.to_string()))
                };
                let code = |text: SharedString, text_color: Hsla| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(font.clone())
                        .text_size(font_size)
                        .text_color(text_color)
                        .child(text)
                };
                Some(match row.clone() {
                    PaneRow::Common { number: line, text } => h_flex()
                        .h(px(LINE_HEIGHT))
                        .w_full()
                        .child(div().w(px(MARK_WIDTH)).flex_shrink_0())
                        .child(number(Some(line)))
                        .child(code(text, palette.text_muted))
                        .into_any_element(),
                    PaneRow::Header { conflict } => {
                        let choice = self.choices.get(conflict);
                        let all = choice.is_some_and(|choice| choice.takes_all(side));
                        let some = choice.is_some_and(|choice| choice.takes_some(side));
                        let empty = self
                            .merge
                            .conflicts()
                            .nth(conflict)
                            .is_none_or(|found| found.lines(side).is_empty());
                        let focused = conflict == self.focused;
                        h_flex()
                            .id(("conflict-header", conflict * 2 + side_index(side)))
                            .h(px(LINE_HEIGHT))
                            .w_full()
                            .pl_1()
                            .gap_2()
                            .bg(color.opacity(if focused { 0.28 } else { 0.18 }))
                            .text_xs()
                            .child(
                                Checkbox::new(("take-side", conflict * 2 + side_index(side)))
                                    .checked(all)
                                    .indeterminate(some && !all)
                                    .clickable_when(!edited && !empty)
                                    .on_click(cx.listener(move |tool, _: &bool, window, cx| {
                                        tool.toggle_side(conflict, side, window, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .text_color(palette.text_strong)
                                    .child(format!("Conflict {}", conflict + 1)),
                            )
                            .child(div().text_color(palette.text_muted).child(if empty {
                                "nothing on this side"
                            } else {
                                "take these lines"
                            }))
                            .into_any_element()
                    }
                    PaneRow::Line {
                        conflict,
                        line,
                        number: shown,
                        text,
                    } => {
                        let taken = self
                            .choices
                            .get(conflict)
                            .is_some_and(|choice| choice.takes_line(side, line));
                        h_flex()
                            .id(("conflict-line", index * 2 + side_index(side)))
                            .h(px(LINE_HEIGHT))
                            .w_full()
                            .bg(color.opacity(if taken { 0.22 } else { 0.08 }))
                            .when(!edited, |row| {
                                row.cursor_pointer()
                                    .hover(|row| row.bg(color.opacity(0.3)))
                                    .on_click(cx.listener(move |tool, _, window, cx| {
                                        tool.choose(conflict, window, cx, |choice| {
                                            choice.toggle_line(side, line)
                                        })
                                    }))
                            })
                            .child(
                                h_flex()
                                    .w(px(MARK_WIDTH))
                                    .flex_shrink_0()
                                    .justify_center()
                                    .when(taken, |mark| {
                                        mark.child(
                                            Icon::new(IconName::Check).xsmall().text_color(color),
                                        )
                                    }),
                            )
                            .child(number(Some(shown)))
                            .child(code(text, palette.text))
                            .into_any_element()
                    }
                })
            })
            .collect()
    }

    fn render_output(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        v_flex()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(palette.separator)
            .child(
                h_flex()
                    .h(px(CAPTION_HEIGHT))
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .bg(palette.raised)
                    .border_b_1()
                    .border_color(palette.separator)
                    .text_sm()
                    .child(div().text_color(palette.text_strong).child("Output"))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.text_muted)
                            .child(if self.edited {
                                "Edited by hand, use Reset to pick lines again"
                            } else {
                                "Tick lines above or type here to write the result"
                            }),
                    ),
            )
            .child(
                div()
                    .id("merge-output")
                    .flex_1()
                    .min_h_0()
                    .bg(palette.canvas)
                    .text_size(code_font_size(window, cx))
                    .child(Editor::new(&self.output).bordered(false).h(relative(1.))),
            )
    }
}

impl Render for MergeTool {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        v_flex()
            .id("merge-tool")
            .size_full()
            .bg(palette.canvas)
            .child(self.render_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_pane(MergeSide::Current, cx))
                    .child(self.render_pane(MergeSide::Incoming, cx)),
            )
            .child(self.render_output(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_line_ranges_into_byte_ranges_of_the_output() {
        let text = "a\nbb\nccc\n";
        assert_eq!(byte_ranges(text, &[0..1, 1..3, 3..3]), [0..2, 2..9]);
        assert_eq!(byte_ranges("x\ny", &[0..1, 1..2]), [0..2, 2..3]);
        assert!(byte_ranges("", &[0..0, 0..0]).is_empty());
    }

    #[test]
    fn numbers_each_side_like_the_version_it_shows() {
        let merge =
            MergeText::parse("a\n<<<<<<< HEAD\nb\nc\n=======\nd\n>>>>>>> other\ne\n").unwrap();
        let numbers = |side| {
            Pane::of(&merge, side)
                .rows
                .iter()
                .map(|row| match row {
                    PaneRow::Common { number, .. } | PaneRow::Line { number, .. } => {
                        number.to_string()
                    }
                    PaneRow::Header { conflict } => format!("#{conflict}"),
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(numbers(MergeSide::Current), "1 #0 2 3 4");
        assert_eq!(numbers(MergeSide::Incoming), "1 #0 2 3");
        assert_eq!(Pane::of(&merge, MergeSide::Current).headers, [1]);
    }
}
