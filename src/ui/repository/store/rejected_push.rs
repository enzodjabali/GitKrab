use crate::git::{Head, Repository};
use crate::history::Snapshot;

use super::PushTarget;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedPush {
    pub target: PushTarget,
    pub set_upstream: bool,
    diverged: bool,
    checked_out: Option<String>,
    local_tip: Option<String>,
    remote_tip: Option<String>,
}

impl RejectedPush {
    pub(super) fn after_rejection(
        repository: &Repository,
        target: PushTarget,
        set_upstream: bool,
    ) -> Self {
        let _ = repository.fetch_remote(&target.remote);
        let local_tip = repository.branch_tip(&target.branch).ok();
        let remote_tip = repository
            .resolve(&format!(
                "refs/remotes/{}/{}",
                target.remote, target.remote_branch
            ))
            .ok();
        let diverged = match (&local_tip, &remote_tip) {
            (Some(local), Some(remote)) => repository
                .divergence(local, remote)
                .is_ok_and(|(ahead, _)| ahead > 0),
            _ => false,
        };
        Self {
            target,
            set_upstream,
            diverged,
            checked_out: repository.current_branch(),
            local_tip,
            remote_tip,
        }
    }

    pub fn can_pull(&self) -> bool {
        self.checked_out.as_deref() == Some(self.target.branch.as_str())
    }

    pub fn message(&self) -> String {
        let PushTarget {
            branch,
            remote,
            remote_branch,
        } = &self.target;
        let relation = if self.diverged {
            "has diverged from"
        } else {
            "is behind"
        };
        let advice = if self.can_pull() {
            "Update your branch by doing a Pull."
        } else {
            "Check it out and pull to update it."
        };
        format!("{branch} {relation} {remote}/{remote_branch}. {advice}")
    }

    pub(super) fn is_settled_by(&self, snapshot: &Snapshot) -> bool {
        let checked_out = match &snapshot.head {
            Some(Head::Branch(name)) => Some(name.as_str()),
            _ => None,
        };
        if checked_out != self.checked_out.as_deref() {
            return true;
        }
        let references = &snapshot.references;
        let local = references
            .branches
            .iter()
            .find(|branch| branch.name == self.target.branch);
        let remote = references.remote_branches.iter().find(|branch| {
            branch.remote == self.target.remote && branch.name == self.target.remote_branch
        });
        let (Some(local), Some(remote)) = (local, remote) else {
            return true;
        };
        let moved = Some(&local.target) != self.local_tip.as_ref()
            || Some(&remote.target) != self.remote_tip.as_ref();
        moved
            && (local.target == remote.target
                || snapshot.is_ancestor(&remote.target, &local.target))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, Entity, TestAppContext};

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::git::{
        Branch, Commit, PullMode, References, RemoteBranch, rejected_as_non_fast_forward,
    };
    use crate::history::HistoryRow;
    use crate::settings::{ProfileDraft, Settings, SettingsStore};
    use crate::ui::repository::store::RepositoryStore;
    use crate::{theme, ui};

    fn target(branch: &str) -> PushTarget {
        PushTarget {
            branch: branch.to_string(),
            remote: "origin".to_string(),
            remote_branch: branch.to_string(),
        }
    }

    fn rejected(diverged: bool, checked_out: &str) -> RejectedPush {
        RejectedPush {
            target: target("main"),
            set_upstream: false,
            diverged,
            checked_out: Some(checked_out.to_string()),
            local_tip: Some("local".to_string()),
            remote_tip: Some("remote".to_string()),
        }
    }

    #[test]
    fn says_whether_the_branch_is_behind_or_has_diverged_and_how_to_update_it() {
        assert_eq!(
            rejected(false, "main").message(),
            "main is behind origin/main. Update your branch by doing a Pull."
        );
        assert_eq!(
            rejected(true, "main").message(),
            "main has diverged from origin/main. Update your branch by doing a Pull."
        );
        assert_eq!(
            rejected(true, "dev").message(),
            "main has diverged from origin/main. Check it out and pull to update it."
        );
        assert!(rejected(false, "main").can_pull());
        assert!(!rejected(false, "dev").can_pull());
    }

    fn commit(id: &str, parents: &[&str]) -> HistoryRow {
        HistoryRow::Commit {
            commit: Commit {
                id: id.to_string(),
                parents: parents.iter().map(|parent| parent.to_string()).collect(),
                author_name: String::new(),
                author_email: String::new(),
                author_time: 0,
                committer_name: String::new(),
                committer_email: String::new(),
                commit_time: 0,
                summary: id.to_string(),
                body: String::new(),
            },
            labels: Vec::new(),
        }
    }

    fn snapshot(head: Head, local: Option<&str>, remote: &str) -> Snapshot {
        Snapshot {
            head: Some(head),
            references: References {
                branches: local
                    .map(|target| Branch {
                        name: "main".to_string(),
                        target: target.to_string(),
                        upstream: Some("origin/main".to_string()),
                        upstream_gone: false,
                        ahead: 0,
                        behind: 0,
                        is_head: true,
                    })
                    .into_iter()
                    .collect(),
                remote_branches: vec![RemoteBranch {
                    remote: "origin".to_string(),
                    name: "main".to_string(),
                    target: remote.to_string(),
                }],
                tags: Vec::new(),
            },
            rows: vec![
                commit("merged", &["local", "newer"]),
                commit("newer", &["remote"]),
                commit("remote", &["base"]),
                commit("local", &["base"]),
                commit("base", &[]),
            ],
            ..Snapshot::default()
        }
    }

    #[test]
    fn stays_until_the_branch_is_pulled_pushed_or_switched() {
        let banner = rejected(true, "main");
        let on_main = || Head::Branch("main".to_string());

        assert!(!banner.is_settled_by(&snapshot(on_main(), Some("local"), "remote")));
        assert!(!banner.is_settled_by(&snapshot(on_main(), Some("local"), "newer")));
        assert!(banner.is_settled_by(&snapshot(on_main(), Some("merged"), "newer")));
        assert!(banner.is_settled_by(&snapshot(on_main(), Some("local"), "local")));
        assert!(banner.is_settled_by(&snapshot(
            Head::Branch("dev".to_string()),
            Some("local"),
            "remote"
        )));
        assert!(banner.is_settled_by(&snapshot(
            Head::Detached("local".to_string()),
            Some("local"),
            "remote"
        )));
        assert!(banner.is_settled_by(&snapshot(on_main(), None, "remote")));
    }

    fn published(test: &TestRepository) {
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
    }

    #[test]
    fn fetches_the_remote_branch_to_tell_behind_from_diverged() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        published(&test);
        let other = test.clone_remote();
        let remote_tip = other.commit_file("b.txt", "b\n", "Remote");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();

        let behind = test
            .repository
            .push_branch("origin", "main", "main", false, false);
        assert!(behind.as_ref().is_err_and(rejected_as_non_fast_forward));
        let behind = RejectedPush::after_rejection(&test.repository, target("main"), false);
        test.commit_file("c.txt", "c\n", "Local");
        let diverged = RejectedPush::after_rejection(&test.repository, target("main"), false);

        assert_eq!(behind.remote_tip, Some(remote_tip.clone()));
        assert_eq!(
            behind.message(),
            "main is behind origin/main. Update your branch by doing a Pull."
        );
        assert_eq!(
            diverged.message(),
            "main has diverged from origin/main. Update your branch by doing a Pull."
        );
    }

    fn open_store(test: &TestRepository, cx: &mut TestAppContext) -> Entity<RepositoryStore> {
        let mut settings = Settings::default();
        settings.add_profile(&ProfileDraft {
            name: "Work".to_string(),
            git_name: "Ada Lovelace".to_string(),
            git_email: "ada@example.com".to_string(),
        });
        let store = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx))
        });
        cx.run_until_parked();
        store
    }

    fn push(store: &Entity<RepositoryStore>, cx: &mut TestAppContext) -> Option<String> {
        store.update(cx, |store, cx| store.push(cx));
        cx.run_until_parked();
        cx.read(|cx| store.read(cx).rejected_push().map(RejectedPush::message))
    }

    #[gpui_kit::test]
    fn shows_one_banner_per_rejected_push_until_cancelled_forced_or_pulled(
        cx: &mut TestAppContext,
    ) {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        published(&test);
        let other = test.clone_remote();
        other.commit_file("b.txt", "b\n", "Remote");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        let local = test.commit_file("c.txt", "c\n", "Local");
        let store = open_store(&test, cx);
        let diverged =
            Some("main has diverged from origin/main. Update your branch by doing a Pull.");

        assert_eq!(push(&store, cx).as_deref(), diverged);
        assert_eq!(push(&store, cx).as_deref(), diverged);
        store.update(cx, |store, cx| store.dismiss_rejected_push(cx));
        assert_eq!(cx.read(|cx| store.read(cx).rejected_push().cloned()), None);

        assert_eq!(push(&store, cx).as_deref(), diverged);
        store.update(cx, |store, cx| store.pull_after_rejected_push(cx));
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| store.read(cx).rejected_push().cloned()), None);
        assert_eq!(test.git(&["rev-list", "--count", "HEAD"]).trim(), "4");
        assert_eq!(push(&store, cx), None);
        assert_eq!(
            other
                .git(&["ls-remote", "origin", "main"])
                .split_whitespace()
                .next(),
            test.repository.head_id().as_deref()
        );

        test.git(&["reset", "--quiet", "--hard", &local]);
        let replacing = test.commit_file("d.txt", "d\n", "Local again");
        store.update(cx, |store, cx| store.refresh(cx));
        cx.run_until_parked();
        assert_eq!(push(&store, cx).as_deref(), diverged);
        store.update(cx, |store, cx| store.force_rejected_push(cx));
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| store.read(cx).rejected_push().cloned()), None);
        assert_eq!(
            other
                .git(&["ls-remote", "origin", "main"])
                .split_whitespace()
                .next(),
            Some(replacing.as_str())
        );
    }

    #[gpui_kit::test]
    fn leaves_by_itself_once_the_branch_is_pulled_elsewhere_or_switched(cx: &mut TestAppContext) {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        published(&test);
        test.git(&["branch", "dev"]);
        let other = test.clone_remote();
        other.commit_file("b.txt", "b\n", "Remote");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        test.commit_file("c.txt", "c\n", "Local");
        let store = open_store(&test, cx);
        let shown =
            |cx: &mut TestAppContext| cx.read(|cx| store.read(cx).rejected_push().is_some());

        assert!(push(&store, cx).is_some());
        store.update(cx, |store, cx| {
            store.pull(PullMode::FastForwardIfPossible, cx)
        });
        cx.run_until_parked();
        assert!(!shown(cx));

        other.commit_file("d.txt", "d\n", "Remote again");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        assert!(push(&store, cx).is_some());
        test.git(&["switch", "--quiet", "dev"]);
        store.update(cx, |store, cx| store.refresh(cx));
        cx.run_until_parked();
        assert!(!shown(cx));
    }
}
