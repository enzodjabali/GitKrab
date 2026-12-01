use gpui_kit::{App, Entity, Window};

use crate::git::PullMode;
use crate::ui::repository::dialogs::open_create_branch_dialog;
use crate::ui::repository::store::RepositoryStore;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RepositoryCommand {
    Undo,
    Redo,
    Fetch,
    Pull,
    Push,
    CreateBranch,
    Stash,
    PopStash,
    StageAll,
    UnstageAll,
    Refresh,
}

impl RepositoryCommand {
    pub fn is_available(self, store: &RepositoryStore) -> bool {
        let snapshot = store.snapshot();
        let has_remote = !snapshot.remotes.is_empty();
        let has_commits = snapshot.head_id.is_some();
        match self {
            Self::Undo => store.can_undo(),
            Self::Redo => store.can_redo(),
            Self::Fetch | Self::Pull | Self::Push => has_remote,
            Self::CreateBranch => has_commits,
            Self::Stash => has_commits && !snapshot.status.is_clean(),
            Self::PopStash => !snapshot.stashes.is_empty(),
            Self::StageAll => !snapshot.status.unstaged.is_empty(),
            Self::UnstageAll => !snapshot.status.staged.is_empty(),
            Self::Refresh => true,
        }
    }

    pub fn run(self, store: &Entity<RepositoryStore>, window: &mut Window, cx: &mut App) {
        if !self.is_available(store.read(cx)) {
            return;
        }
        if self == Self::CreateBranch {
            open_create_branch_dialog(store.clone(), "HEAD".to_string(), window, cx);
            return;
        }
        store.update(cx, |store, cx| match self {
            Self::Undo => store.undo(cx),
            Self::Redo => store.redo(cx),
            Self::Fetch => store.fetch(cx),
            Self::Pull => store.pull(PullMode::FastForwardIfPossible, cx),
            Self::Push => store.push(cx),
            Self::Stash => store.stash(cx),
            Self::PopStash => {
                if let Some(latest) = store.snapshot().stashes.first() {
                    let id = latest.id.clone();
                    store.pop_stash(id, cx);
                }
            }
            Self::StageAll => store.stage_all(cx),
            Self::UnstageAll => store.unstage_all(cx),
            Self::Refresh => store.refresh(cx),
            Self::CreateBranch => {}
        });
    }
}
