use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{App, ClipboardItem, Context, Entity, SharedString, Window};

use crate::git::{
    Branch, ChangeKind, Commit, FileChange, PullMode, Remote, RemoteBranch, ResetMode, Stash,
    Submodule, SubmoduleState, Tag,
};
use crate::settings::SettingsStore;
use crate::ui::repository::dialogs::{
    confirm, open_annotate_tag_dialog, open_create_annotated_tag_dialog, open_create_branch_dialog,
    open_create_tag_dialog, open_remote_url_dialog, open_rename_branch_dialog,
    open_rename_remote_dialog, open_set_upstream_dialog,
};
use crate::ui::repository::file_manager;
use crate::ui::repository::menu_entries::{
    MenuAction, MenuEntry, MenuSection, branch_sections, commit_sections, remote_branch_sections,
    tag_sections,
};
use crate::ui::repository::rebase_dialog::open_rebase_dialog;
use crate::ui::repository::store::{DiffSource, FileView, RepositoryStore};

type Store = Entity<RepositoryStore>;

fn run(
    label: impl Into<SharedString>,
    store: &Store,
    action: impl Fn(&mut RepositoryStore, &mut Context<RepositoryStore>) + 'static,
) -> PopupMenuItem {
    let store = store.clone();
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        store.update(cx, |store, cx| action(store, cx));
    })
}

fn open(
    label: impl Into<SharedString>,
    store: &Store,
    dialog: impl Fn(Store, &mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let store = store.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| dialog(store.clone(), window, cx))
}

fn copy(label: impl Into<SharedString>, text: String) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    })
}

pub fn show_in_file_manager(store: &Store, path: String) -> PopupMenuItem {
    let store = store.clone();
    PopupMenuItem::new("Show in the file manager").on_click(move |_, _, cx| {
        let root = store.read(cx).repository().root().to_path_buf();
        file_manager::show_in_file_manager(root, path.clone(), cx);
    })
}

pub fn folder_items(menu: PopupMenu, store: &Store, path: &str) -> PopupMenu {
    let path = path.trim_end_matches('/').to_string();
    menu.item(show_in_file_manager(store, path.clone()))
        .item(copy("Copy the path", path))
}

pub fn submodule_menu(
    menu: PopupMenu,
    store: &Store,
    submodule: &Submodule,
    cx: &App,
) -> PopupMenu {
    let path = submodule.path.clone();
    let opened = store.read(cx).repository().root().join(&submodule.path);
    let is_initialized = submodule.state != SubmoduleState::Uninitialized;
    menu.when(is_initialized, |menu| {
        menu.item(
            PopupMenuItem::new("Open in a new tab").on_click(move |_, _, cx| {
                let opened = opened.clone();
                SettingsStore::update_profile(cx, |profile| profile.open_repository(&opened));
            }),
        )
    })
    .item(run("Update", store, move |store, cx| {
        store.update_submodules(Some(path.clone()), cx)
    }))
    .separator()
    .item(show_in_file_manager(store, submodule.path.clone()))
    .item(copy("Copy the path", submodule.path.clone()))
}

pub fn visibility_items(menu: PopupMenu, store: &Store, reference: &str, cx: &App) -> PopupMenu {
    let filter = store.read(cx).ref_filter();
    let hide_label = if filter.shows(reference) {
        "Hide in the graph"
    } else {
        "Show in the graph"
    };
    let solo_label = if filter.is_solo(reference) {
        "Stop soloing"
    } else {
        "Solo in the graph"
    };
    let hidden = reference.to_string();
    let solo = reference.to_string();
    menu.separator()
        .item(run(hide_label, store, move |store, cx| {
            store.toggle_hidden_reference(&hidden, cx)
        }))
        .item(run(solo_label, store, move |store, cx| {
            store.toggle_solo_reference(&solo, cx)
        }))
}

pub fn file_view_items(
    menu: PopupMenu,
    store: &Store,
    change: &FileChange,
    source: &DiffSource,
) -> PopupMenu {
    let show = |label: &'static str, view: FileView| {
        let change = change.clone();
        let source = source.clone();
        run(label, store, move |store, cx| {
            store.open_diff(change.clone(), source.clone(), cx);
            store.show_file_view(view, cx);
        })
    };
    let is_tracked = !matches!(change.kind, ChangeKind::Untracked | ChangeKind::Conflicted);
    let menu = if is_tracked {
        menu.item(show("Show the file history", FileView::History))
            .item(show("Show the blame", FileView::Blame))
            .separator()
    } else {
        menu
    };
    let is_on_disk = !matches!(source, DiffSource::Commit(_)) && change.kind != ChangeKind::Deleted;
    let menu = if is_on_disk {
        let opened = change.path.clone();
        menu.item(run("Open the file", store, move |store, cx| {
            cx.open_with_system(&store.repository().root().join(&opened));
        }))
    } else {
        menu
    };
    menu.item(show_in_file_manager(store, change.path.clone()))
        .item(copy("Copy the path", change.path.clone()))
}

pub fn branch_menu(
    menu: PopupMenu,
    store: &Store,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let sections = branch_sections(store.read(cx).snapshot(), branch);
    sections_menu(menu, store, sections, window, cx)
}

pub fn remote_branch_menu(
    menu: PopupMenu,
    store: &Store,
    branch: &RemoteBranch,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let sections = remote_branch_sections(store.read(cx).snapshot(), branch);
    sections_menu(menu, store, sections, window, cx)
}

fn delete_branch(store: Store, branch: Branch, window: &mut Window, cx: &mut App) {
    if refuse_deleting_checked_out(&store, &branch, cx) {
        return;
    }
    confirm(
        "Delete the branch",
        format!("Delete the local branch {}?", branch.name),
        "Delete",
        window,
        cx,
        move |cx| {
            let branch = branch.clone();
            store.update(cx, |store, cx| store.delete_branch(branch, cx));
        },
    );
}

fn delete_remote_branch(store: Store, branch: RemoteBranch, window: &mut Window, cx: &mut App) {
    confirm(
        "Delete the remote branch",
        format!(
            "Delete {} from {}? This cannot be undone.",
            branch.name, branch.remote
        ),
        "Delete",
        window,
        cx,
        move |cx| {
            let branch = branch.clone();
            store.update(cx, |store, cx| store.delete_remote_branch(branch, cx));
        },
    );
}

fn delete_branch_and_remote(
    store: Store,
    branch: Branch,
    remote: RemoteBranch,
    window: &mut Window,
    cx: &mut App,
) {
    if refuse_deleting_checked_out(&store, &branch, cx) {
        return;
    }
    confirm(
        "Delete the branches",
        format!(
            "Delete the local branch {} and {} from {}? Deleting it from {} cannot be undone.",
            branch.name, remote.name, remote.remote, remote.remote
        ),
        "Delete",
        window,
        cx,
        move |cx| {
            let branch = branch.clone();
            let remote = remote.clone();
            store.update(cx, |store, cx| {
                store.delete_branch_and_remote(branch, remote, cx)
            });
        },
    );
}

fn refuse_deleting_checked_out(store: &Store, branch: &Branch, cx: &mut App) -> bool {
    if branch.is_head {
        let message = format!(
            "{} is checked out, check out another branch before deleting it",
            branch.name
        );
        store.update(cx, |store, cx| store.report_failure(message, cx));
    }
    branch.is_head
}

pub fn tag_menu(
    menu: PopupMenu,
    store: &Store,
    tag: &Tag,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let sections = tag_sections(store.read(cx).snapshot(), tag);
    sections_menu(menu, store, sections, window, cx)
}

fn delete_tag(store: Store, tag: String, window: &mut Window, cx: &mut App) {
    confirm(
        "Delete the tag",
        format!("Delete the local tag {tag}?"),
        "Delete",
        window,
        cx,
        move |cx| {
            let tag = tag.clone();
            store.update(cx, |store, cx| store.delete_tag(tag, cx));
        },
    );
}

fn delete_remote_tag(store: Store, remote: String, tag: String, window: &mut Window, cx: &mut App) {
    confirm(
        "Delete the remote tag",
        format!("Delete {tag} from {remote}? This cannot be undone."),
        "Delete",
        window,
        cx,
        move |cx| {
            let remote = remote.clone();
            let tag = tag.clone();
            store.update(cx, |store, cx| store.delete_remote_tag(remote, tag, cx));
        },
    );
}

pub fn stash_menu(menu: PopupMenu, store: &Store, stash: &Stash) -> PopupMenu {
    let applied = stash.id.clone();
    let popped = stash.id.clone();
    let dropped = stash.id.clone();
    let message = stash.message.clone();
    menu.item(run("Apply stash", store, move |store, cx| {
        store.apply_stash(applied.clone(), cx)
    }))
    .item(run("Pop stash", store, move |store, cx| {
        store.pop_stash(popped.clone(), cx)
    }))
    .separator()
    .item(open("Delete stash", store, move |store, window, cx| {
        let dropped = dropped.clone();
        confirm(
            "Delete the stash",
            format!("Delete the stash \"{message}\"? This cannot be undone."),
            "Delete",
            window,
            cx,
            move |cx| {
                let dropped = dropped.clone();
                store.update(cx, |store, cx| store.drop_stash(dropped, cx));
            },
        );
    }))
}

pub fn remote_menu(menu: PopupMenu, store: &Store, remote: &Remote) -> PopupMenu {
    let fetched = remote.name.clone();
    let renamed = remote.name.clone();
    let edited = remote.clone();
    let removed = remote.clone();
    menu.item(run(
        format!("Fetch {}", remote.name),
        store,
        move |store, cx| store.fetch_remote(fetched.clone(), cx),
    ))
    .separator()
    .item(open("Rename...", store, move |store, window, cx| {
        open_rename_remote_dialog(store, renamed.clone(), window, cx)
    }))
    .item(open(
        "Change the URL...",
        store,
        move |store, window, cx| open_remote_url_dialog(store, edited.clone(), window, cx),
    ))
    .item(run(
        format!("Remove {}", remote.name),
        store,
        move |store, cx| store.remove_remote(removed.clone(), cx),
    ))
    .separator()
    .item(copy("Copy the URL", remote.url.clone()))
}

pub fn commit_menu(
    menu: PopupMenu,
    store: &Store,
    commit: &Commit,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let sections = commit_sections(store.read(cx).snapshot(), &commit.id);
    sections_menu(menu, store, sections, window, cx)
}

fn sections_menu(
    menu: PopupMenu,
    store: &Store,
    sections: Vec<MenuSection>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    sections
        .into_iter()
        .filter(|section| !section.is_empty())
        .fold(menu, |menu, section| {
            section.into_iter().fold(menu.separator(), |menu, entry| {
                entry_item(menu, store, entry, window, cx)
            })
        })
}

fn entry_item(
    menu: PopupMenu,
    store: &Store,
    entry: MenuEntry,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let label = entry.label;
    match entry.action {
        MenuAction::Pull => menu.item(run(label, store, |store, cx| {
            store.pull(PullMode::FastForwardIfPossible, cx)
        })),
        MenuAction::Push(branch) => menu.item(run(label, store, move |store, cx| {
            store.push_branch(branch.clone(), cx)
        })),
        MenuAction::SetUpstream(branch) => {
            menu.item(open(label, store, move |store, window, cx| {
                open_set_upstream_dialog(store, branch.clone(), window, cx)
            }))
        }
        MenuAction::FastForward(reference) => menu.item(run(label, store, move |store, cx| {
            store.fast_forward(reference.clone(), cx)
        })),
        MenuAction::Merge(reference) => menu.item(run(label, store, move |store, cx| {
            store.merge(reference.clone(), cx)
        })),
        MenuAction::Rebase(onto) => menu.item(run(label, store, move |store, cx| {
            store.rebase(onto.clone(), cx)
        })),
        MenuAction::CheckoutBranch(name) => menu.item(run(label, store, move |store, cx| {
            store.checkout_branch(name.clone(), cx)
        })),
        MenuAction::CheckoutRemoteBranch(branch) => {
            menu.item(run(label, store, move |store, cx| {
                store.checkout_remote_branch(branch.clone(), cx)
            }))
        }
        MenuAction::CheckoutCommit(id) => menu.item(run(label, store, move |store, cx| {
            store.checkout_commit(id.clone(), cx)
        })),
        MenuAction::CreateBranch(start_point) => {
            menu.item(open(label, store, move |store, window, cx| {
                open_create_branch_dialog(store, start_point.clone(), window, cx)
            }))
        }
        MenuAction::CherryPick(id) => menu.item(run(label, store, move |store, cx| {
            store.cherry_pick(id.clone(), cx)
        })),
        MenuAction::Reset(target) => reset_submenu(menu, label, store, target, window, cx),
        MenuAction::EditMessage(id) => menu.item(run(label, store, move |store, cx| {
            store.edit_message(id.clone(), cx)
        })),
        MenuAction::Revert(id) => menu.item(run(label, store, move |store, cx| {
            store.revert(id.clone(), cx)
        })),
        MenuAction::RebaseInteractively(id) => {
            menu.item(open(label, store, move |store, window, cx| {
                open_rebase_dialog(store, id.clone(), window, cx)
            }))
        }
        MenuAction::RenameBranch(name) => {
            menu.item(open(label, store, move |store, window, cx| {
                open_rename_branch_dialog(store, name.clone(), window, cx)
            }))
        }
        MenuAction::DeleteBranch(branch) => {
            menu.item(open(label, store, move |store, window, cx| {
                delete_branch(store, branch.clone(), window, cx)
            }))
        }
        MenuAction::DeleteRemoteBranch(branch) => {
            menu.item(open(label, store, move |store, window, cx| {
                delete_remote_branch(store, branch.clone(), window, cx)
            }))
        }
        MenuAction::DeleteBranchAndRemote(branch, remote) => {
            menu.item(open(label, store, move |store, window, cx| {
                delete_branch_and_remote(store, branch.clone(), remote.clone(), window, cx)
            }))
        }
        MenuAction::PushTag { remote, tag } => menu.item(run(label, store, move |store, cx| {
            store.push_tag(remote.clone(), tag.clone(), cx)
        })),
        MenuAction::DeleteTag(tag) => menu.item(open(label, store, move |store, window, cx| {
            delete_tag(store, tag.clone(), window, cx)
        })),
        MenuAction::DeleteRemoteTag { remote, tag } => {
            menu.item(open(label, store, move |store, window, cx| {
                delete_remote_tag(store, remote.clone(), tag.clone(), window, cx)
            }))
        }
        MenuAction::HideAllTags => {
            menu.item(run(label, store, |store, cx| store.hide_all_tags(cx)))
        }
        MenuAction::ShowAllTags => {
            menu.item(run(label, store, |store, cx| store.show_all_tags(cx)))
        }
        MenuAction::AnnotateTag(tag) => menu.item(open(label, store, move |store, window, cx| {
            open_annotate_tag_dialog(store, tag.clone(), window, cx)
        })),
        MenuAction::Copy(text) => menu.item(copy(label, text)),
        MenuAction::CreateTag(target) => menu.item(open(label, store, move |store, window, cx| {
            open_create_tag_dialog(store, target.clone(), window, cx)
        })),
        MenuAction::CreateAnnotatedTag(target) => {
            menu.item(open(label, store, move |store, window, cx| {
                open_create_annotated_tag_dialog(store, target.clone(), window, cx)
            }))
        }
    }
}

fn reset_submenu(
    menu: PopupMenu,
    label: String,
    store: &Store,
    target: String,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let store = store.clone();
    menu.submenu(label, window, cx, move |menu, _, _| {
        [ResetMode::Soft, ResetMode::Mixed, ResetMode::Hard]
            .into_iter()
            .fold(menu, |menu, mode| {
                let target = target.clone();
                menu.item(run(reset_label(mode), &store, move |store, cx| {
                    store.reset(target.clone(), mode, cx)
                }))
            })
    })
}

fn reset_label(mode: ResetMode) -> &'static str {
    match mode {
        ResetMode::Soft => "Soft - keep all changes",
        ResetMode::Mixed => "Mixed - keep working copy but reset index",
        ResetMode::Hard => "Hard - discard all changes",
    }
}

pub fn working_tree_menu(menu: PopupMenu, store: &Store) -> PopupMenu {
    menu.item(run("Stage all changes", store, |store, cx| {
        store.stage_all(cx)
    }))
    .item(run("Stash all changes", store, |store, cx| store.stash(cx)))
}
