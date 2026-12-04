use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, px,
};

use crate::git::{Commit, RebaseAction, RebaseStep};
use crate::theme::Palette;
use crate::ui::clickable::Clickable;
use crate::ui::dialog::{TitleWithClose, confirm_footer, open_dialog};
use crate::ui::repository::store::RepositoryStore;
use crate::ui::segmented::SegmentedControl;

const DIALOG_WIDTH: f32 = 720.;
const ROW_HEIGHT: f32 = 36.;
const EDITOR_HEIGHT: f32 = 132.;
const DESCRIPTION_HEIGHT: f32 = 72.;
const MAX_LIST_HEIGHT: f32 = 420.;

struct MessageEditor {
    summary: Entity<InputState>,
    description: Entity<TextareaState>,
}

struct PlanRow {
    commit: Commit,
    action: RebaseAction,
    editor: Option<MessageEditor>,
}

struct RebasePlan {
    rows: Vec<PlanRow>,
    rewrites_pushed_commits: bool,
    error: Option<SharedString>,
}

impl RebasePlan {
    fn new(commits: Vec<Commit>, rewrites_pushed_commits: bool) -> Self {
        let rows = commits
            .into_iter()
            .map(|commit| PlanRow {
                commit,
                action: RebaseAction::Pick,
                editor: None,
            })
            .collect();
        Self {
            rows,
            rewrites_pushed_commits,
            error: None,
        }
    }

    fn set_action(
        &mut self,
        index: usize,
        action: RebaseAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        row.action = action;
        if action == RebaseAction::Reword && row.editor.is_none() {
            let summary = row.commit.summary.clone();
            let body = row.commit.body.clone();
            let editor = MessageEditor {
                summary: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("Summary")
                        .default_value(summary)
                }),
                description: cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .placeholder("Description")
                        .default_value(body)
                }),
            };
            editor
                .summary
                .update(cx, |input, cx| input.focus(window, cx));
            row.editor = Some(editor);
        }
        self.error = None;
        cx.notify();
    }

    fn move_row(&mut self, index: usize, target: usize, cx: &mut Context<Self>) {
        if index < self.rows.len() && target < self.rows.len() {
            self.rows.swap(index, target);
            self.error = None;
            cx.notify();
        }
    }

    fn steps(&self, cx: &App) -> Result<Vec<RebaseStep>, SharedString> {
        let first_kept = self
            .rows
            .iter()
            .find(|row| row.action != RebaseAction::Drop);
        if first_kept.is_some_and(|row| row.action == RebaseAction::Squash) {
            return Err("The first commit cannot be squashed, nothing comes before it".into());
        }
        self.rows
            .iter()
            .map(|row| {
                let message = match (&row.editor, row.action) {
                    (Some(editor), RebaseAction::Reword) => {
                        let summary = editor.summary.read(cx).value();
                        let description = editor.description.read(cx).value();
                        compose_message(&summary, &description)
                            .ok_or("Enter a summary for every reworded commit")?
                    }
                    _ => String::new(),
                };
                Ok(RebaseStep {
                    commit: row.commit.id.to_string(),
                    action: row.action,
                    message,
                })
            })
            .collect()
    }

    fn list_height(&self) -> f32 {
        let editors = self
            .rows
            .iter()
            .filter(|row| row.action == RebaseAction::Reword)
            .count();
        let height = self.rows.len() as f32 * ROW_HEIGHT + editors as f32 * EDITOR_HEIGHT;
        height.min(MAX_LIST_HEIGHT)
    }

    fn render_row(&self, index: usize, row: &PlanRow, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let dropped = row.action == RebaseAction::Drop;
        let actions =
            RebaseAction::ALL
                .into_iter()
                .fold(SegmentedControl::new(), |control, action| {
                    control.segment_named(
                        action.label().to_string(),
                        row.action == action,
                        cx.listener(move |plan, _, window, cx| {
                            plan.set_action(index, action, window, cx)
                        }),
                    )
                });
        let mover = |id: &'static str, icon: IconName, target: Option<usize>| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .clickable_when(target.is_some())
                .on_click(cx.listener(move |plan, _, _, cx| {
                    if let Some(target) = target {
                        plan.move_row(index, target, cx);
                    }
                }))
        };
        let below = Some(index + 1).filter(|below| *below < self.rows.len());
        v_flex()
            .id(("rebase-row", index))
            .flex_shrink_0()
            .child(
                h_flex()
                    .h(px(ROW_HEIGHT))
                    .gap_3()
                    .child(actions)
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(row.commit.short_id().to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .text_color(if dropped {
                                palette.text_muted
                            } else {
                                palette.text_strong
                            })
                            .when(dropped, |summary| summary.line_through())
                            .child(SharedString::from(&*row.commit.summary)),
                    )
                    .child(mover("move-up", IconName::ChevronUp, index.checked_sub(1)))
                    .child(mover("move-down", IconName::ChevronDown, below)),
            )
            .children(
                row.editor
                    .as_ref()
                    .filter(|_| row.action == RebaseAction::Reword)
                    .map(|editor| {
                        v_flex()
                            .h(px(EDITOR_HEIGHT))
                            .pb_3()
                            .gap_2()
                            .child(Input::new(&editor.summary))
                            .child(Textarea::new(&editor.description).h(px(DESCRIPTION_HEIGHT)))
                    }),
            )
    }
}

impl Render for RebasePlan {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| self.render_row(index, row, cx).into_any_element())
            .collect();
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child("The commits are applied from the top to the bottom."),
            )
            .child(
                div().h(px(self.list_height())).child(
                    v_flex()
                        .size_full()
                        .pr_3()
                        .children(rows)
                        .overflow_y_scrollbar(),
                ),
            )
            .when(self.rewrites_pushed_commits, |plan| {
                plan.child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(palette.conflicted)
                        .child(Icon::new(IconName::TriangleAlert).small())
                        .child("Some of these commits are already pushed, pushing again will need a force push."),
                )
            })
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(palette.danger).child(error)),
            )
    }
}

fn compose_message(summary: &str, description: &str) -> Option<String> {
    let summary = summary.trim();
    let description = description.trim();
    if summary.is_empty() {
        None
    } else if description.is_empty() {
        Some(summary.to_string())
    } else {
        Some(format!("{summary}\n\n{description}"))
    }
}

pub fn open_rebase_dialog(
    store: Entity<RepositoryStore>,
    target: String,
    window: &mut Window,
    cx: &mut App,
) {
    let state = store.read(cx);
    let Some(commits) = state.snapshot().linear_commits_from(&target) else {
        return;
    };
    let base = commits
        .first()
        .and_then(|commit| commit.parents.first().map(ToString::to_string));
    let planned_head = state.snapshot().head_id.clone();
    let rewrites_pushed_commits = state
        .current_branch()
        .is_some_and(|branch| branch.upstream.is_some() && commits.len() > branch.ahead);
    let plan = cx.new(|_| RebasePlan::new(commits, rewrites_pushed_commits));

    open_dialog(window, cx, move |dialog, _, _| {
        let submitted = plan.clone();
        let store = store.clone();
        let base = base.clone();
        let planned_head = planned_head.clone();
        dialog
            .title_with_close("Interactive rebase")
            .width(px(DIALOG_WIDTH))
            .child(plan.clone())
            .on_ok(move |_, _, cx| {
                let steps = submitted.read(cx).steps(cx);
                match steps {
                    Ok(steps) => {
                        let base = base.clone();
                        let planned_head = planned_head.clone();
                        store.update(cx, |store, cx| {
                            store.rebase_interactively(base, steps, planned_head, cx)
                        });
                        true
                    }
                    Err(error) => {
                        submitted.update(cx, |plan, cx| {
                            plan.error = Some(error);
                            cx.notify();
                        });
                        false
                    }
                }
            })
            .footer(confirm_footer("Start the rebase"))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_the_message_from_the_summary_and_the_description() {
        assert_eq!(
            compose_message(" Fix it ", "\nBecause.\n").as_deref(),
            Some("Fix it\n\nBecause.")
        );
        assert_eq!(compose_message("Fix it", "  ").as_deref(), Some("Fix it"));
        assert_eq!(compose_message("  ", "Because."), None);
    }
}
