use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, px,
};

use crate::git::{Branch, Remote, Repository, ResetMode};
use crate::theme::Palette;
use crate::ui::dialog::{
    TextPrompt, TitleWithClose, confirm_footer, destructive_footer, open_alert_dialog, open_dialog,
    open_text_prompt,
};
use crate::ui::repository::store::{DivergedBranch, PushTarget, RepositoryStore};
use crate::ui::segmented::SegmentedControl;

const DIALOG_WIDTH: f32 = 420.;

pub fn branch_name_from_input(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join("-")
}

fn check_new_name(
    kind: &str,
    name: &str,
    is_valid: bool,
    is_taken: bool,
) -> Result<(), SharedString> {
    if !is_valid {
        return Err(format!("{name} is not a valid {kind} name").into());
    }
    if is_taken {
        return Err(format!("A {kind} named {name} already exists").into());
    }
    Ok(())
}

fn check_new_reference_name<'a>(
    kind: &str,
    name: &str,
    is_valid: bool,
    existing: impl IntoIterator<Item = &'a str>,
) -> Result<(), SharedString> {
    let existing: Vec<&str> = existing.into_iter().collect();
    check_new_name(kind, name, is_valid, existing.contains(&name))?;
    match existing
        .into_iter()
        .find(|other| is_inside_folder(name, other) || is_inside_folder(other, name))
    {
        Some(other) => Err(format!("{name} cannot be used while the {kind} {other} exists").into()),
        None => Ok(()),
    }
}

fn is_inside_folder(name: &str, folder: &str) -> bool {
    name.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn branch_names<'a>(store: &Entity<RepositoryStore>, cx: &'a App) -> impl Iterator<Item = &'a str> {
    let branches = &store.read(cx).snapshot().references.branches;
    branches.iter().map(|branch| branch.name.as_str())
}

fn has_remote(store: &Entity<RepositoryStore>, name: &str, cx: &App) -> bool {
    let remotes = &store.read(cx).snapshot().remotes;
    remotes.iter().any(|remote| remote.name == name)
}

fn has_remote_upstream(store: &Entity<RepositoryStore>, name: &str, cx: &App) -> bool {
    let remotes = remote_names(store, cx);
    let branches = &store.read(cx).snapshot().references.branches;
    branches
        .iter()
        .any(|branch| branch.name == name && tracks_a_remote_branch(branch, &remotes))
}

fn tracks_a_remote_branch(branch: &Branch, remotes: &[String]) -> bool {
    branch
        .upstream
        .as_deref()
        .is_some_and(|upstream| split_upstream(upstream, remotes).is_some())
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
        let is_valid = Repository::is_valid_branch_name(&name);
        check_new_reference_name("branch", &name, is_valid, branch_names(&store, cx))?;
        let start_point = start_point.clone();
        store.update(cx, |store, cx| store.create_branch(name, start_point, cx));
        Ok(())
    });
}

pub fn open_upstream_dialog(
    store: Entity<RepositoryStore>,
    branch: String,
    window: &mut Window,
    cx: &mut App,
) {
    let pushed = store.clone();
    let set_upstream = !has_remote_upstream(&store, &branch, cx);
    let form = UpstreamFields {
        title: "Choose where to push".into(),
        confirm_label: "Push",
        remote: None,
        remote_branch: branch.clone(),
    };
    open_upstream_form(
        &store,
        form,
        window,
        cx,
        move |remote, remote_branch, cx| {
            let target = PushTarget {
                branch: branch.clone(),
                remote,
                remote_branch,
            };
            pushed.update(cx, |store, cx| {
                store.push_to(target, set_upstream, false, cx)
            });
        },
    );
}

pub fn open_diverged_dialog(
    store: Entity<RepositoryStore>,
    diverged: DivergedBranch,
    window: &mut Window,
    cx: &mut App,
) {
    let has_changes = !store.read(cx).snapshot().status.is_clean();
    let title = format!("{} has diverged from {}", diverged.local, diverged.remote);
    let confirm_label = format!("Reset {}", diverged.local);
    confirm(
        title,
        diverged_description(&diverged, has_changes),
        confirm_label,
        window,
        cx,
        move |cx| {
            let diverged = diverged.clone();
            store.update(cx, |store, cx| {
                let still_checked_out = store
                    .current_branch()
                    .is_some_and(|branch| branch.name == diverged.local);
                if still_checked_out {
                    store.reset(diverged.remote_tip, ResetMode::Hard, cx);
                }
            });
        },
    );
}

fn diverged_description(diverged: &DivergedBranch, has_changes: bool) -> String {
    let DivergedBranch {
        local,
        remote,
        ahead,
        behind,
        ..
    } = diverged;
    let mut description = format!(
        "{local} has {ahead} {} that {remote} does not have, and {remote} has {behind} that {local} does not have. Resetting {local} to {remote} drops its {ahead} local {}. Undo brings them back.",
        commits(*ahead),
        commits(*ahead)
    );
    if has_changes {
        description.push_str(" Your uncommitted changes are discarded too.");
    }
    description
}

fn commits(count: usize) -> &'static str {
    if count == 1 { "commit" } else { "commits" }
}

pub fn open_set_upstream_dialog(
    store: Entity<RepositoryStore>,
    branch: Branch,
    window: &mut Window,
    cx: &mut App,
) {
    let remotes = remote_names(&store, cx);
    let upstream = branch
        .upstream
        .as_deref()
        .and_then(|upstream| split_upstream(upstream, &remotes));
    let (remote, remote_branch) = match upstream {
        Some((remote, remote_branch)) => (Some(remote), remote_branch),
        None => (None, branch.name.clone()),
    };
    let form = UpstreamFields {
        title: format!("Set the upstream of {}", branch.name).into(),
        confirm_label: "Set upstream",
        remote,
        remote_branch,
    };
    let updated = store.clone();
    open_upstream_form(
        &store,
        form,
        window,
        cx,
        move |remote, remote_branch, cx| {
            let name = branch.name.clone();
            updated.update(cx, |store, cx| {
                store.set_upstream(name, remote, remote_branch, cx)
            });
        },
    );
}

fn split_upstream(upstream: &str, remotes: &[String]) -> Option<(String, String)> {
    remotes
        .iter()
        .filter_map(|remote| {
            let remote_branch = upstream.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            Some((remote.clone(), remote_branch.to_string()))
        })
        .max_by_key(|(remote, _)| remote.len())
}

fn remote_names(store: &Entity<RepositoryStore>, cx: &App) -> Vec<String> {
    let remotes = &store.read(cx).snapshot().remotes;
    remotes.iter().map(|remote| remote.name.clone()).collect()
}

struct UpstreamFields {
    title: SharedString,
    confirm_label: &'static str,
    remote: Option<String>,
    remote_branch: String,
}

fn open_upstream_form(
    store: &Entity<RepositoryStore>,
    fields: UpstreamFields,
    window: &mut Window,
    cx: &mut App,
    on_submit: impl Fn(String, String, &mut App) + 'static,
) {
    let remotes = remote_names(store, cx);
    let form = cx.new(|cx| {
        UpstreamForm::new(
            remotes,
            fields.remote.as_deref(),
            &fields.remote_branch,
            window,
            cx,
        )
    });
    let needs_focus = Cell::new(true);
    let on_submit = Rc::new(on_submit);
    open_dialog(window, cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            form.read(cx)
                .remote_branch
                .focus_handle(cx)
                .focus(window, cx);
        }
        let submitted_form = form.clone();
        let on_submit = on_submit.clone();
        dialog
            .title_with_close(fields.title.clone())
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
                on_submit(remote, remote_branch, cx);
                true
            })
            .footer(confirm_footer(fields.confirm_label))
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
        if name == branch {
            return Ok(());
        }
        let is_valid = Repository::is_valid_branch_name(&name);
        let other_branches = branch_names(&store, cx).filter(|other| *other != branch);
        check_new_reference_name("branch", &name, is_valid, other_branches)?;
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
        if name == remote {
            return Ok(());
        }
        let is_valid = Repository::is_valid_remote_name(name);
        check_new_name("remote", name, is_valid, has_remote(&store, name, cx))?;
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
                return Err("Enter a name and a URL".into());
            }
            let is_valid = Repository::is_valid_remote_name(&name);
            check_new_name("remote", &name, is_valid, has_remote(&store, &name, cx))?;
            store.update(cx, |store, cx| store.add_remote(name, url, cx));
            Ok(())
        },
    );
}

pub fn open_create_tag_dialog(
    store: Entity<RepositoryStore>,
    target: String,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = TextPrompt {
        title: "Create a tag",
        label: "Tag name",
        value: String::new(),
        confirm_label: "Create tag",
    };
    open_text_prompt(prompt, window, cx, move |name, _, cx| {
        check_new_tag_name(&store, name, cx)?;
        let name = name.to_string();
        let target = target.clone();
        store.update(cx, |store, cx| {
            store.create_tag(name, target, String::new(), cx)
        });
        Ok(())
    });
}

pub fn open_create_annotated_tag_dialog(
    store: Entity<RepositoryStore>,
    target: String,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| PairForm::new("Tag name", "1.0.0", "Message", "", window, cx));
    open_pair_dialog(
        "Create an annotated tag",
        "Create tag",
        form,
        window,
        cx,
        move |name, message, cx| {
            if name.is_empty() {
                return Err("Enter a tag name".into());
            }
            if message.is_empty() {
                return Err("Enter a message for the tag".into());
            }
            check_new_tag_name(&store, &name, cx)?;
            let target = target.clone();
            store.update(cx, |store, cx| store.create_tag(name, target, message, cx));
            Ok(())
        },
    );
}

pub fn open_annotate_tag_dialog(
    store: Entity<RepositoryStore>,
    tag: String,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = TextPrompt {
        title: "Annotate the tag",
        label: "Message",
        value: String::new(),
        confirm_label: "Annotate",
    };
    open_text_prompt(prompt, window, cx, move |message, _, cx| {
        let tag = tag.clone();
        let message = message.to_string();
        store.update(cx, |store, cx| store.annotate_tag(tag, message, cx));
        Ok(())
    });
}

fn check_new_tag_name(
    store: &Entity<RepositoryStore>,
    name: &str,
    cx: &App,
) -> Result<(), SharedString> {
    let is_valid = Repository::is_valid_tag_name(name);
    let tags = &store.read(cx).snapshot().references.tags;
    let tag_names = tags.iter().map(|tag| tag.name.as_str());
    check_new_reference_name("tag", name, is_valid, tag_names)
}

pub fn confirm(
    title: impl Into<SharedString>,
    description: String,
    confirm_label: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
    on_confirm: impl Fn(&mut App) + 'static,
) {
    let title = title.into();
    let confirm_label = confirm_label.into();
    let on_confirm = Rc::new(on_confirm);
    open_alert_dialog(window, cx, move |alert, _, _| {
        let on_confirm = on_confirm.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .footer(destructive_footer(confirm_label.clone()))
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
    on_submit: impl Fn(String, String, &mut App) -> Result<(), SharedString> + 'static,
) {
    let needs_focus = Cell::new(true);
    let on_submit = Rc::new(on_submit);
    open_dialog(window, cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            form.read(cx).first.focus_handle(cx).focus(window, cx);
        }
        let submitted_form = form.clone();
        let on_submit = on_submit.clone();
        dialog
            .title_with_close(title)
            .width(px(DIALOG_WIDTH))
            .child(form.clone())
            .on_ok(move |_, _, cx| {
                let form = submitted_form.read(cx);
                let first = form.first.read(cx).value().trim().to_string();
                let second = form.second.read(cx).value().trim().to_string();
                let outcome = on_submit(first, second, cx);
                let accepted = outcome.is_ok();
                submitted_form.update(cx, |form, cx| {
                    form.error = outcome.err();
                    cx.notify();
                });
                accepted
            })
            .footer(confirm_footer(confirm_label))
    });
}

struct PairForm {
    first_label: &'static str,
    second_label: &'static str,
    first: Entity<InputState>,
    second: Entity<InputState>,
    error: Option<SharedString>,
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
            error: None,
        }
    }
}

impl Render for PairForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = Palette::of(cx).danger;
        v_flex()
            .gap_2()
            .child(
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
                    ),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(danger).child(error)),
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
        remote: Option<&str>,
        remote_branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preferred = remote.unwrap_or("origin");
        let selected = remotes
            .iter()
            .position(|remote| remote == preferred)
            .unwrap_or(0);
        let remote_branch =
            cx.new(|cx| InputState::new(window, cx).default_value(remote_branch.to_string()));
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
    use crate::git::test_support::TestRepository;

    #[test]
    fn splits_an_upstream_on_the_remote_with_the_longest_matching_name() {
        let remotes = vec!["origin".to_string(), "origin/mirror".to_string()];

        assert_eq!(
            split_upstream("origin/feature/login", &remotes),
            Some(("origin".to_string(), "feature/login".to_string()))
        );
        assert_eq!(
            split_upstream("origin/mirror/main", &remotes),
            Some(("origin/mirror".to_string(), "main".to_string()))
        );
        assert_eq!(split_upstream("main", &remotes), None);
    }

    #[test]
    fn keeps_only_an_upstream_on_a_remote_when_pushing_from_the_dialog() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        test.git(&["branch", "--track", "on-remote", "origin/main"]);
        test.git(&["branch", "--track", "on-local", "main"]);
        test.git(&["branch", "--no-track", "untracked", "main"]);

        let remotes = test.repository.remotes().unwrap();
        let names: Vec<String> = remotes.iter().map(|remote| remote.name.clone()).collect();
        let references = test.repository.references(&remotes).unwrap();
        let kept: Vec<&str> = references
            .branches
            .iter()
            .filter(|branch| tracks_a_remote_branch(branch, &names))
            .map(|branch| branch.name.as_str())
            .collect();
        assert_eq!(kept, ["main", "on-remote"]);
    }

    #[test]
    fn explains_what_resetting_a_diverged_branch_drops() {
        let diverged = DivergedBranch {
            local: "main".to_string(),
            remote: "origin/main".to_string(),
            remote_tip: String::new(),
            ahead: 113,
            behind: 528,
        };
        assert_eq!(
            diverged_description(&diverged, false),
            "main has 113 commits that origin/main does not have, and origin/main has 528 that main does not have. Resetting main to origin/main drops its 113 local commits. Undo brings them back."
        );
        let single = DivergedBranch {
            ahead: 1,
            ..diverged
        };
        assert_eq!(
            diverged_description(&single, true),
            "main has 1 commit that origin/main does not have, and origin/main has 528 that main does not have. Resetting main to origin/main drops its 1 local commit. Undo brings them back. Your uncommitted changes are discarded too."
        );
    }

    #[test]
    fn turns_spaces_into_dashes_in_branch_names() {
        assert_eq!(branch_name_from_input("  fix the login "), "fix-the-login");
        assert_eq!(branch_name_from_input("feature/search"), "feature/search");
    }

    #[test]
    fn refuses_a_name_used_as_a_folder_by_an_existing_reference_or_the_other_way_round() {
        let check =
            |name| check_new_reference_name("branch", name, true, ["main", "feature/login"]);

        assert_eq!(
            check("feature"),
            Err("feature cannot be used while the branch feature/login exists".into())
        );
        assert_eq!(
            check("feature/login/fix"),
            Err("feature/login/fix cannot be used while the branch feature/login exists".into())
        );
        assert_eq!(
            check("feature/login"),
            Err("A branch named feature/login already exists".into())
        );
        assert_eq!(check("feature/signup"), Ok(()));
        assert_eq!(check("feature-login"), Ok(()));
        assert_eq!(check("main2"), Ok(()));
    }

    #[test]
    fn accepts_exactly_the_names_git_can_store_next_to_the_existing_references() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["branch", "feature/login"]);
        test.git(&["tag", "v1/rc"]);

        for name in [
            "feature",
            "feature/login/fix",
            "feature/signup",
            "feature-login",
        ] {
            let accepted =
                check_new_reference_name("branch", name, true, ["main", "feature/login"]).is_ok();
            let created = test.repository.create_branch(name, "HEAD", false).is_ok();
            assert_eq!(accepted, created, "{name}");
        }
        for name in ["v1", "v1/rc/2", "v1/final", "v1.1"] {
            let accepted = check_new_reference_name("tag", name, true, ["v1/rc"]).is_ok();
            let created = test.repository.create_tag(name, "HEAD", "").is_ok();
            assert_eq!(accepted, created, "{name}");
        }
    }
}
