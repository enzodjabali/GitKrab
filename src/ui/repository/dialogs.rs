use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{WindowExt, h_flex};
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    Window, px,
};

use crate::git::Remote;
use crate::ui::dialog::{TextPrompt, confirm_footer, open_text_prompt};
use crate::ui::repository::store::{PushTarget, RepositoryStore};
use crate::ui::segmented::SegmentedControl;

const DIALOG_WIDTH: f32 = 420.;

pub fn branch_name_from_input(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join("-")
}

pub fn open_create_branch_dialog(
    store: Entity<RepositoryStore>,
    start_point: String,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = TextPrompt {
        title: "Create a branch",
        label: "Branch name",
        value: String::new(),
        confirm_label: "Create branch",
    };
    open_text_prompt(prompt, window, cx, move |name, _, cx| {
        let name = branch_name_from_input(name);
        let start_point = start_point.clone();
        store.update(cx, |store, cx| store.create_branch(name, start_point, cx));
        Ok(())
    });
}

pub fn open_force_push_dialog(
    store: Entity<RepositoryStore>,
    target: PushTarget,
    set_upstream: bool,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let store = store.clone();
        let target = target.clone();
        alert
            .confirm()
            .title("The push was rejected")
            .description(format!(
                "{}/{} has commits that {} does not have. Pull first, or force the push and replace them.",
                target.remote, target.remote_branch, target.branch
            ))
            .ok_text("Force push")
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, _, cx| {
                let target = target.clone();
                store.update(cx, |store, cx| store.push_to(target, set_upstream, true, cx));
                true
            })
    });
}

pub fn open_upstream_dialog(
    store: Entity<RepositoryStore>,
    branch: String,
    window: &mut Window,
    cx: &mut App,
) {
    let remotes: Vec<String> = store
        .read(cx)
        .snapshot()
        .remotes
        .iter()
        .map(|remote| remote.name.clone())
        .collect();
    let form = cx.new(|cx| UpstreamForm::new(remotes, &branch, window, cx));
    let needs_focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            form.read(cx)
                .remote_branch
                .focus_handle(cx)
                .focus(window, cx);
        }
        let store = store.clone();
        let submitted_form = form.clone();
        let branch = branch.clone();
        dialog
            .title("Choose where to push")
            .width(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, _, cx| {
                let form = submitted_form.read(cx);
                let remote_branch = form.remote_branch.read(cx).value().trim().to_string();
                let Some(remote) = form.remotes.get(form.selected).cloned() else {
                    return false;
                };
                if remote_branch.is_empty() {
                    return false;
                }
                let target = PushTarget {
                    branch: branch.clone(),
                    remote,
                    remote_branch,
                };
                store.update(cx, |store, cx| store.push_to(target, true, false, cx));
                true
            })
            .footer(confirm_footer("Push"))
    });
}

pub fn open_rename_branch_dialog(
    store: Entity<RepositoryStore>,
    branch: String,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = TextPrompt {
        title: "Rename the branch",
        label: "Branch name",
        value: branch.clone(),
        confirm_label: "Rename",
    };
    open_text_prompt(prompt, window, cx, move |name, _, cx| {
        let name = branch_name_from_input(name);
        let branch = branch.clone();
        store.update(cx, |store, cx| store.rename_branch(branch, name, cx));
        Ok(())
    });
}

pub fn open_rename_remote_dialog(
    store: Entity<RepositoryStore>,
    remote: String,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = TextPrompt {
        title: "Rename the remote",
        label: "Remote name",
        value: remote.clone(),
        confirm_label: "Rename",
    };
    open_text_prompt(prompt, window, cx, move |name, _, cx| {
        let name = name.to_string();
        let remote = remote.clone();
        store.update(cx, |store, cx| store.rename_remote(remote, name, cx));
        Ok(())
    });
}

pub fn open_remote_url_dialog(
    store: Entity<RepositoryStore>,
    remote: Remote,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = TextPrompt {
        title: "Change the remote URL",
        label: "URL",
        value: remote.url.clone(),
        confirm_label: "Save",
    };
    open_text_prompt(prompt, window, cx, move |url, _, cx| {
        let url = url.to_string();
        let name = remote.name.clone();
        store.update(cx, |store, cx| store.set_remote_url(name, url, cx));
        Ok(())
    });
}

pub fn open_add_remote_dialog(store: Entity<RepositoryStore>, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| PairForm::new("Name", "origin", "URL", "", window, cx));
    open_pair_dialog(
        "Add a remote",
        "Add remote",
        form,
        window,
        cx,
        move |name, url, cx| {
            if name.is_empty() || url.is_empty() {
                return false;
            }
            store.update(cx, |store, cx| store.add_remote(name, url, cx));
            true
        },
    );
}

pub fn open_create_tag_dialog(
    store: Entity<RepositoryStore>,
    target: String,
    window: &mut Window,
    cx: &mut App,
) {
    let form =
        cx.new(|cx| PairForm::new("Tag name", "1.0.0", "Message (optional)", "", window, cx));
    open_pair_dialog(
        "Create a tag",
        "Create tag",
        form,
        window,
        cx,
        move |name, message, cx| {
            if name.is_empty() {
                return false;
            }
            let target = target.clone();
            store.update(cx, |store, cx| store.create_tag(name, target, message, cx));
            true
        },
    );
}

pub fn confirm(
    title: &'static str,
    description: String,
    confirm_label: &'static str,
    window: &mut Window,
    cx: &mut App,
    on_confirm: impl Fn(&mut App) + 'static,
) {
    let on_confirm = Rc::new(on_confirm);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let on_confirm = on_confirm.clone();
        alert
            .confirm()
            .title(title)
            .description(description.clone())
            .ok_text(confirm_label)
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, _, cx| {
                on_confirm(cx);
                true
            })
    });
}

fn open_pair_dialog(
    title: &'static str,
    confirm_label: &'static str,
    form: Entity<PairForm>,
    window: &mut Window,
    cx: &mut App,
    on_submit: impl Fn(String, String, &mut App) -> bool + 'static,
) {
    let needs_focus = Cell::new(true);
    let on_submit = Rc::new(on_submit);
    window.open_dialog(cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            form.read(cx).first.focus_handle(cx).focus(window, cx);
        }
        let submitted_form = form.clone();
        let on_submit = on_submit.clone();
        dialog
            .title(title)
            .width(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, _, cx| {
                let form = submitted_form.read(cx);
                let first = form.first.read(cx).value().trim().to_string();
                let second = form.second.read(cx).value().trim().to_string();
                on_submit(first, second, cx)
            })
            .footer(confirm_footer(confirm_label))
    });
}

struct PairForm {
    first_label: &'static str,
    second_label: &'static str,
    first: Entity<InputState>,
    second: Entity<InputState>,
}

impl PairForm {
    fn new(
        first_label: &'static str,
        first_placeholder: &'static str,
        second_label: &'static str,
        second_placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            first_label,
            second_label,
            first: cx.new(|cx| InputState::new(window, cx).placeholder(first_placeholder)),
            second: cx.new(|cx| InputState::new(window, cx).placeholder(second_placeholder)),
        }
    }
}

impl Render for PairForm {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        v_form()
            .child(
                field()
                    .label(self.first_label)
                    .child(Input::new(&self.first)),
            )
            .child(
                field()
                    .label(self.second_label)
                    .child(Input::new(&self.second)),
            )
    }
}

struct UpstreamForm {
    remotes: Vec<String>,
    selected: usize,
    remote_branch: Entity<InputState>,
}

impl UpstreamForm {
    fn new(
        remotes: Vec<String>,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selected = remotes
            .iter()
            .position(|remote| remote == "origin")
            .unwrap_or(0);
        let remote_branch =
            cx.new(|cx| InputState::new(window, cx).default_value(branch.to_string()));
        Self {
            remotes,
            selected,
            remote_branch,
        }
    }
}

impl Render for UpstreamForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let remotes = self.remotes.iter().enumerate().fold(
            SegmentedControl::new(),
            |control, (index, remote)| {
                control.segment_named(
                    remote.clone(),
                    index == self.selected,
                    cx.listener(move |form, _, _, cx| {
                        form.selected = index;
                        cx.notify();
                    }),
                )
            },
        );
        v_form()
            .child(field().label("Remote").child(h_flex().child(remotes)))
            .child(
                field()
                    .label("Remote branch")
                    .child(Input::new(&self.remote_branch).w_full()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_spaces_into_dashes_in_branch_names() {
        assert_eq!(branch_name_from_input("  fix the login "), "fix-the-login");
        assert_eq!(branch_name_from_input("feature/search"), "feature/search");
    }
}
