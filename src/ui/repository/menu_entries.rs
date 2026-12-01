use crate::git::{Branch, Head, RemoteBranch, Tag};
use crate::history::Snapshot;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Pull,
    Push(String),
    SetUpstream(Branch),
    FastForward(String),
    Merge(String),
    Rebase(String),
    CheckoutBranch(String),
    CheckoutRemoteBranch(RemoteBranch),
    CheckoutCommit(String),
    CreateBranch(String),
    CherryPick(String),
    Reset(String),
    EditMessage(String),
    Revert(String),
    RebaseInteractively(String),
    Copy(String),
    RenameBranch(String),
    DeleteBranch(Branch),
    DeleteRemoteBranch(RemoteBranch),
    DeleteBranchAndRemote(Branch, RemoteBranch),
    CreateTag(String),
    CreateAnnotatedTag(String),
    PushTag { remote: String, tag: String },
    DeleteTag(String),
    DeleteRemoteTag { remote: String, tag: String },
    HideAllTags,
    ShowAllTags,
    AnnotateTag(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntry {
    pub label: String,
    pub action: MenuAction,
}

pub type MenuSection = Vec<MenuEntry>;

fn entry(label: impl Into<String>, action: MenuAction) -> MenuEntry {
    MenuEntry {
        label: label.into(),
        action,
    }
}

pub fn current_name(snapshot: &Snapshot) -> String {
    match &snapshot.head {
        Some(Head::Branch(name)) | Some(Head::Unborn(name)) => name.clone(),
        Some(Head::Detached(_)) | None => "HEAD".to_string(),
    }
}

pub fn commit_sections(snapshot: &Snapshot, commit: &str) -> Vec<MenuSection> {
    let mut actions = commit_actions(snapshot, commit);
    if can_rebase_interactively_from(snapshot, commit) {
        actions.push(entry(
            "Rebase interactively from here",
            MenuAction::RebaseInteractively(commit.to_string()),
        ));
    }
    let rebase = can_rebase_onto_commit(snapshot, commit).then(|| {
        entry(
            format!("Rebase {} onto this commit", current_name(snapshot)),
            MenuAction::Rebase(commit.to_string()),
        )
    });
    vec![
        rebase.into_iter().collect(),
        vec![checkout_commit(commit)],
        actions,
        vec![entry(
            "Copy commit id to clipboard",
            MenuAction::Copy(commit.to_string()),
        )],
        tag_creation(commit),
    ]
}

pub fn branch_sections(snapshot: &Snapshot, branch: &Branch) -> Vec<MenuSection> {
    let name = &branch.name;
    let commit = &branch.target;
    let remotes = remote_branches_beside(snapshot, branch);
    let mut synchronization = Vec::new();
    if branch.is_head && branch.upstream.is_some() && !branch.upstream_gone {
        synchronization.push(entry("Pull (fast-forward if possible)", MenuAction::Pull));
    }
    if !snapshot.remotes.is_empty() {
        synchronization.push(entry("Push", MenuAction::Push(name.clone())));
        synchronization.push(entry(
            "Set Upstream",
            MenuAction::SetUpstream(branch.clone()),
        ));
    }
    let integration = if branch.is_head {
        Vec::new()
    } else {
        integration(snapshot, name, &branch.reference(), commit)
    };
    let mut checkout = Vec::new();
    if !branch.is_head {
        checkout.push(entry(
            format!("Checkout {name}"),
            MenuAction::CheckoutBranch(name.clone()),
        ));
    }
    checkout.extend(remotes.iter().map(|remote| {
        entry(
            format!("Checkout {}", remote.full_name()),
            MenuAction::CheckoutRemoteBranch((*remote).clone()),
        )
    }));
    checkout.push(checkout_commit(commit));
    let mut management = vec![
        entry(
            format!("Rename {name}"),
            MenuAction::RenameBranch(name.clone()),
        ),
        entry(
            format!("Delete {name}"),
            MenuAction::DeleteBranch(branch.clone()),
        ),
    ];
    management.extend(remotes.iter().map(|remote| {
        entry(
            format!("Delete {}", remote.full_name()),
            MenuAction::DeleteRemoteBranch((*remote).clone()),
        )
    }));
    management.extend(remotes.iter().map(|remote| {
        entry(
            format!("Delete {name} and {}", remote.full_name()),
            MenuAction::DeleteBranchAndRemote(branch.clone(), (*remote).clone()),
        )
    }));
    vec![
        synchronization,
        integration,
        checkout,
        commit_actions(snapshot, commit),
        management,
        copy_names("Copy branch name to clipboard", name, commit),
        tag_creation(commit),
    ]
}

pub fn remote_branch_sections(snapshot: &Snapshot, branch: &RemoteBranch) -> Vec<MenuSection> {
    let name = branch.full_name();
    let commit = &branch.target;
    vec![
        integration(snapshot, &name, &branch.reference(), commit),
        vec![
            entry(
                format!("Checkout {name}"),
                MenuAction::CheckoutRemoteBranch(branch.clone()),
            ),
            checkout_commit(commit),
        ],
        commit_actions(snapshot, commit),
        vec![entry(
            format!("Delete {name}"),
            MenuAction::DeleteRemoteBranch(branch.clone()),
        )],
        copy_names("Copy branch name to clipboard", &name, commit),
        tag_creation(commit),
    ]
}

pub fn tag_sections(snapshot: &Snapshot, tag: &Tag) -> Vec<MenuSection> {
    let name = &tag.name;
    let commit = &tag.target;
    let remotes: Vec<&str> = snapshot
        .remotes
        .iter()
        .map(|remote| remote.name.as_str())
        .collect();
    let pushes = remotes
        .iter()
        .map(|remote| {
            entry(
                format!("Push {name} to {remote}"),
                MenuAction::PushTag {
                    remote: remote.to_string(),
                    tag: name.clone(),
                },
            )
        })
        .collect();
    let mut deletions = vec![entry(
        format!("Delete {name} locally"),
        MenuAction::DeleteTag(name.clone()),
    )];
    deletions.extend(remotes.iter().map(|remote| {
        entry(
            format!("Delete {name} from {remote}"),
            MenuAction::DeleteRemoteTag {
                remote: remote.to_string(),
                tag: name.clone(),
            },
        )
    }));
    let annotation = (!tag.annotated).then(|| {
        entry(
            format!("Annotate {name}"),
            MenuAction::AnnotateTag(name.clone()),
        )
    });
    vec![
        pushes,
        integration(snapshot, name, &tag.reference(), commit),
        vec![checkout_commit(commit)],
        commit_actions(snapshot, commit),
        deletions,
        vec![entry(
            "Copy tag name to clipboard",
            MenuAction::Copy(name.clone()),
        )],
        vec![
            entry("Hide all tags", MenuAction::HideAllTags),
            entry("Show all tags", MenuAction::ShowAllTags),
        ],
        annotation.into_iter().collect(),
    ]
}

fn remote_branches_beside<'a>(snapshot: &'a Snapshot, branch: &Branch) -> Vec<&'a RemoteBranch> {
    snapshot
        .references
        .remote_branches
        .iter()
        .filter(|remote| remote.name == branch.name && remote.target == branch.target)
        .collect()
}

fn integration(snapshot: &Snapshot, name: &str, reference: &str, commit: &str) -> MenuSection {
    let Some(head) = &snapshot.head else {
        return Vec::new();
    };
    let current = current_name(snapshot);
    let mut section = Vec::new();
    if can_fast_forward_to(snapshot, reference, commit) {
        section.push(entry(
            format!("Fast-forward {current} to {name}"),
            MenuAction::FastForward(reference.to_string()),
        ));
    }
    section.push(entry(
        format!("Merge {name} into {current}"),
        MenuAction::Merge(reference.to_string()),
    ));
    if !matches!(head, Head::Unborn(_)) {
        section.push(entry(
            format!("Rebase {current} onto {name}"),
            MenuAction::Rebase(reference.to_string()),
        ));
    }
    section
}

fn can_fast_forward_to(snapshot: &Snapshot, reference: &str, commit: &str) -> bool {
    match snapshot.head_id.as_deref() {
        Some(head_id) => {
            head_id != commit
                && (snapshot
                    .references_containing_head
                    .as_ref()
                    .is_some_and(|references| references.contains(reference))
                    || snapshot.is_ancestor(head_id, commit))
        }
        None => matches!(snapshot.head, Some(Head::Unborn(_))),
    }
}

fn copy_names(label: &str, name: &str, commit: &str) -> MenuSection {
    vec![
        entry(label, MenuAction::Copy(name.to_string())),
        entry(
            "Copy commit id to clipboard",
            MenuAction::Copy(commit.to_string()),
        ),
    ]
}

fn checkout_commit(commit: &str) -> MenuEntry {
    entry(
        "Checkout this commit",
        MenuAction::CheckoutCommit(commit.to_string()),
    )
}

fn commit_actions(snapshot: &Snapshot, commit: &str) -> MenuSection {
    let current = current_name(snapshot);
    let has_head = snapshot.head_id.is_some();
    let is_head = snapshot.head_id.as_deref() == Some(commit);
    let mut section = vec![entry(
        "Create branch here",
        MenuAction::CreateBranch(commit.to_string()),
    )];
    if has_head && !is_head {
        section.push(entry(
            "Cherrypick commit",
            MenuAction::CherryPick(commit.to_string()),
        ));
    }
    if has_head {
        section.push(entry(
            format!("Reset {current} to this commit"),
            MenuAction::Reset(commit.to_string()),
        ));
    }
    if snapshot.commits_changed_by_rewording(commit).is_some() {
        section.push(entry(
            "Edit commit message",
            MenuAction::EditMessage(commit.to_string()),
        ));
    }
    if has_head {
        section.push(entry(
            "Revert commit",
            MenuAction::Revert(commit.to_string()),
        ));
    }
    section
}

fn tag_creation(commit: &str) -> MenuSection {
    vec![
        entry("Create tag here", MenuAction::CreateTag(commit.to_string())),
        entry(
            "Create annotated tag here",
            MenuAction::CreateAnnotatedTag(commit.to_string()),
        ),
    ]
}

fn can_rebase_interactively_from(snapshot: &Snapshot, commit: &str) -> bool {
    matches!(snapshot.head, Some(Head::Branch(_)))
        && snapshot.pending.is_none()
        && snapshot.linear_commits_from(commit).is_some()
}

fn can_rebase_onto_commit(snapshot: &Snapshot, commit: &str) -> bool {
    let Some(head_id) = snapshot.head_id.as_deref() else {
        return false;
    };
    let references = &snapshot.references;
    let has_branch = references
        .branches
        .iter()
        .any(|branch| branch.target == commit)
        || references
            .remote_branches
            .iter()
            .any(|branch| branch.target == commit);
    matches!(snapshot.head, Some(Head::Branch(_)))
        && snapshot.pending.is_none()
        && !has_branch
        && !snapshot.is_ancestor(commit, head_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::history::RefFilter;

    fn snapshot(test: &TestRepository) -> Snapshot {
        Snapshot::load(&test.repository, 100, RefFilter::default()).unwrap()
    }

    fn labels(sections: &[MenuSection]) -> Vec<Vec<&str>> {
        sections
            .iter()
            .filter(|section| !section.is_empty())
            .map(|section| section.iter().map(|entry| entry.label.as_str()).collect())
            .collect()
    }

    fn branch(snapshot: &Snapshot, name: &str) -> Branch {
        snapshot
            .references
            .branches
            .iter()
            .find(|branch| branch.name == name)
            .unwrap()
            .clone()
    }

    fn remote_branch(snapshot: &Snapshot, name: &str) -> RemoteBranch {
        snapshot
            .references
            .remote_branches
            .iter()
            .find(|branch| branch.full_name() == name)
            .unwrap()
            .clone()
    }

    fn published(test: &TestRepository, branch: &str) {
        test.repository
            .push_branch("origin", branch, branch, true, false)
            .unwrap();
    }

    #[test]
    fn the_current_branch_beside_its_remote_branch_offers_the_full_menu() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        published(&test, "main");
        test.git(&["switch", "--quiet", "--create", "dev"]);
        test.commit_file("a.txt", "b\n", "Second");
        published(&test, "dev");
        let snapshot = snapshot(&test);

        let sections = branch_sections(&snapshot, &branch(&snapshot, "dev"));

        assert_eq!(
            labels(&sections),
            vec![
                vec!["Pull (fast-forward if possible)", "Push", "Set Upstream"],
                vec!["Checkout origin/dev", "Checkout this commit"],
                vec![
                    "Create branch here",
                    "Reset dev to this commit",
                    "Edit commit message",
                    "Revert commit",
                ],
                vec![
                    "Rename dev",
                    "Delete dev",
                    "Delete origin/dev",
                    "Delete dev and origin/dev",
                ],
                vec![
                    "Copy branch name to clipboard",
                    "Copy commit id to clipboard"
                ],
                vec!["Create tag here", "Create annotated tag here"],
            ]
        );
    }

    #[test]
    fn another_branch_ahead_of_the_current_one_can_be_fast_forwarded_to() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "feature"]);
        test.commit_file("a.txt", "b\n", "Feature");
        test.git(&["switch", "--quiet", "main"]);
        let snapshot = snapshot(&test);

        let sections = branch_sections(&snapshot, &branch(&snapshot, "feature"));

        assert_eq!(
            labels(&sections),
            vec![
                vec!["Push", "Set Upstream"],
                vec![
                    "Fast-forward main to feature",
                    "Merge feature into main",
                    "Rebase main onto feature",
                ],
                vec!["Checkout feature", "Checkout this commit"],
                vec![
                    "Create branch here",
                    "Cherrypick commit",
                    "Reset main to this commit",
                    "Revert commit",
                ],
                vec!["Rename feature", "Delete feature"],
                vec![
                    "Copy branch name to clipboard",
                    "Copy commit id to clipboard"
                ],
                vec!["Create tag here", "Create annotated tag here"],
            ]
        );
        assert_eq!(
            sections[1][0].action,
            MenuAction::FastForward("refs/heads/feature".to_string())
        );
    }

    #[test]
    fn a_diverged_branch_cannot_be_fast_forwarded_to() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "feature"]);
        test.commit_file("b.txt", "b\n", "Feature");
        test.git(&["switch", "--quiet", "main"]);
        test.commit_file("c.txt", "c\n", "Main");
        let snapshot = snapshot(&test);

        let sections = branch_sections(&snapshot, &branch(&snapshot, "feature"));

        assert_eq!(
            labels(&sections)[0],
            vec!["Merge feature into main", "Rebase main onto feature"]
        );
    }

    #[test]
    fn a_branch_ahead_of_a_current_commit_that_is_not_loaded_can_be_fast_forwarded_to() {
        let test = TestRepository::new();
        let old = test.commit_file("a.txt", "0\n", "Commit 0");
        test.git(&["branch", "old"]);
        for index in 1..=5 {
            test.commit_file("a.txt", &format!("{index}\n"), &format!("Commit {index}"));
        }
        test.git(&["switch", "--quiet", "old"]);
        let snapshot = Snapshot::load(&test.repository, 3, RefFilter::default()).unwrap();

        let sections = branch_sections(&snapshot, &branch(&snapshot, "main"));

        assert_eq!(snapshot.row_index(&old), None);
        assert_eq!(
            labels(&sections)[0],
            vec![
                "Fast-forward old to main",
                "Merge main into old",
                "Rebase old onto main",
            ]
        );
    }

    #[test]
    fn the_current_branch_pulls_only_while_its_upstream_exists() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        published(&test, "main");
        test.git(&["switch", "--quiet", "--create", "topic"]);
        published(&test, "topic");
        test.repository
            .delete_remote_branch("origin", "topic")
            .unwrap();
        let snapshot = snapshot(&test);

        let sections = branch_sections(&snapshot, &branch(&snapshot, "topic"));

        assert_eq!(labels(&sections)[0], vec!["Push", "Set Upstream"]);
    }

    #[test]
    fn a_branch_without_any_remote_cannot_be_pushed() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let snapshot = snapshot(&test);

        let sections = branch_sections(&snapshot, &branch(&snapshot, "main"));

        assert_eq!(labels(&sections)[0], vec!["Checkout this commit"]);
    }

    #[test]
    fn a_remote_branch_offers_the_full_menu() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        published(&test, "main");
        test.git(&["switch", "--quiet", "--create", "topic"]);
        test.commit_file("a.txt", "b\n", "Topic");
        published(&test, "topic");
        test.git(&["switch", "--quiet", "main"]);
        test.git(&["branch", "--quiet", "--delete", "--force", "topic"]);
        let snapshot = snapshot(&test);

        let sections = remote_branch_sections(&snapshot, &remote_branch(&snapshot, "origin/topic"));

        assert_eq!(
            labels(&sections),
            vec![
                vec![
                    "Fast-forward main to origin/topic",
                    "Merge origin/topic into main",
                    "Rebase main onto origin/topic",
                ],
                vec!["Checkout origin/topic", "Checkout this commit"],
                vec![
                    "Create branch here",
                    "Cherrypick commit",
                    "Reset main to this commit",
                    "Revert commit",
                ],
                vec!["Delete origin/topic"],
                vec![
                    "Copy branch name to clipboard",
                    "Copy commit id to clipboard"
                ],
                vec!["Create tag here", "Create annotated tag here"],
            ]
        );
        assert_eq!(
            sections[4][0].action,
            MenuAction::Copy("origin/topic".to_string())
        );
    }

    #[test]
    fn a_detached_head_integrates_branches_by_name() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.commit_file("a.txt", "b\n", "Second");
        test.git(&["checkout", "--quiet", "--detach", &first]);
        let snapshot = snapshot(&test);

        let sections = branch_sections(&snapshot, &branch(&snapshot, "main"));

        assert_eq!(
            labels(&sections)[0..2],
            [
                vec![
                    "Fast-forward HEAD to main",
                    "Merge main into HEAD",
                    "Rebase HEAD onto main",
                ],
                vec!["Checkout main", "Checkout this commit"],
            ]
        );
    }

    #[test]
    fn an_unborn_branch_can_take_another_branch_but_not_rebase_onto_it() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["checkout", "--quiet", "--orphan", "fresh"]);
        let snapshot = snapshot(&test);

        let sections = branch_sections(&snapshot, &branch(&snapshot, "main"));

        assert_eq!(
            labels(&sections)[0..3],
            [
                vec!["Fast-forward fresh to main", "Merge main into fresh"],
                vec!["Checkout main", "Checkout this commit"],
                vec!["Create branch here"],
            ]
        );
    }

    fn tag(snapshot: &Snapshot, name: &str) -> Tag {
        snapshot
            .references
            .tags
            .iter()
            .find(|tag| tag.name == name)
            .unwrap()
            .clone()
    }

    #[test]
    fn a_lightweight_tag_ahead_of_the_current_branch_offers_the_full_menu() {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "dev"]);
        test.git(&["switch", "--quiet", "--create", "release"]);
        test.commit_file("a.txt", "b\n", "Release");
        test.repository.create_tag("1.7.0", "HEAD", "").unwrap();
        test.git(&["switch", "--quiet", "dev"]);
        let snapshot = snapshot(&test);

        let sections = tag_sections(&snapshot, &tag(&snapshot, "1.7.0"));

        assert_eq!(
            labels(&sections),
            vec![
                vec!["Push 1.7.0 to origin"],
                vec![
                    "Fast-forward dev to 1.7.0",
                    "Merge 1.7.0 into dev",
                    "Rebase dev onto 1.7.0",
                ],
                vec!["Checkout this commit"],
                vec![
                    "Create branch here",
                    "Cherrypick commit",
                    "Reset dev to this commit",
                    "Revert commit",
                ],
                vec!["Delete 1.7.0 locally", "Delete 1.7.0 from origin"],
                vec!["Copy tag name to clipboard"],
                vec!["Hide all tags", "Show all tags"],
                vec!["Annotate 1.7.0"],
            ]
        );
        assert_eq!(
            sections[1][0].action,
            MenuAction::FastForward("refs/tags/1.7.0".to_string())
        );
    }

    #[test]
    fn a_hidden_tag_ahead_of_the_current_branch_can_still_be_fast_forwarded_to() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--detach"]);
        let release = test.commit_file("a.txt", "b\n", "Release");
        test.repository.create_tag("2.0.0", "HEAD", "").unwrap();
        test.git(&["switch", "--quiet", "main"]);
        let mut filter = RefFilter::default();
        filter.hide_all(&["refs/tags/2.0.0".to_string()]);
        let snapshot = Snapshot::load(&test.repository, 100, filter).unwrap();

        let sections = tag_sections(&snapshot, &tag(&snapshot, "2.0.0"));

        assert_eq!(snapshot.row_index(&release), None);
        assert_eq!(
            labels(&sections)[0],
            vec![
                "Fast-forward main to 2.0.0",
                "Merge 2.0.0 into main",
                "Rebase main onto 2.0.0",
            ]
        );
    }

    #[test]
    fn an_annotated_tag_without_remotes_can_only_be_deleted_locally() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .create_tag("1.6.0", "HEAD", "Release 1.6.0")
            .unwrap();
        test.commit_file("a.txt", "b\n", "Second");
        let snapshot = snapshot(&test);

        let sections = tag_sections(&snapshot, &tag(&snapshot, "1.6.0"));

        assert_eq!(
            labels(&sections),
            vec![
                vec!["Merge 1.6.0 into main", "Rebase main onto 1.6.0"],
                vec!["Checkout this commit"],
                vec![
                    "Create branch here",
                    "Cherrypick commit",
                    "Reset main to this commit",
                    "Edit commit message",
                    "Revert commit",
                ],
                vec!["Delete 1.6.0 locally"],
                vec!["Copy tag name to clipboard"],
                vec!["Hide all tags", "Show all tags"],
            ]
        );
    }

    #[test]
    fn an_older_commit_of_the_current_branch_offers_the_full_menu() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.commit_file("a.txt", "b\n", "Second");
        test.git(&["switch", "--quiet", "--create", "dev"]);

        let sections = commit_sections(&snapshot(&test), &first);

        assert_eq!(
            labels(&sections),
            vec![
                vec!["Checkout this commit"],
                vec![
                    "Create branch here",
                    "Cherrypick commit",
                    "Reset dev to this commit",
                    "Edit commit message",
                    "Revert commit",
                    "Rebase interactively from here",
                ],
                vec!["Copy commit id to clipboard"],
                vec!["Create tag here", "Create annotated tag here"],
            ]
        );
        assert_eq!(sections[3][0].action, MenuAction::Copy(first.clone()));
        assert_eq!(sections[2][3].action, MenuAction::EditMessage(first));
    }

    fn offers_to_edit(snapshot: &Snapshot, commit: &str) -> bool {
        commit_sections(snapshot, commit).concat().contains(&entry(
            "Edit commit message",
            MenuAction::EditMessage(commit.to_string()),
        ))
    }

    #[test]
    fn edits_the_message_of_every_commit_of_the_checked_out_branch_and_of_no_other() {
        let test = TestRepository::new();
        let root = test.commit_file("a.txt", "one\n", "First");
        test.git(&["switch", "--quiet", "--create", "side"]);
        let outside = test.commit_file("a.txt", "side\n", "Side");
        test.git(&["switch", "--quiet", "main"]);
        let middle = test.commit_file("b.txt", "b\n", "Middle");
        let head = test.commit_file("a.txt", "main\n", "Head");
        test.write("c.txt", "draft\n");
        test.git(&["stash", "--quiet", "--include-untracked"]);
        let clean = snapshot(&test);
        let stash = clean.stashes[0].id.clone();

        for commit in [&root, &middle, &head] {
            assert!(offers_to_edit(&clean, commit), "{commit}");
        }
        assert!(!offers_to_edit(&clean, &outside));
        assert!(!offers_to_edit(&clean, &stash));

        test.repository
            .git()
            .args(["merge", "--quiet", "side"])
            .run()
            .unwrap_err();
        let merging = snapshot(&test);
        for commit in [&root, &middle, &head] {
            assert!(!offers_to_edit(&merging, commit), "{commit}");
        }
    }

    #[test]
    fn the_head_commit_offers_to_edit_its_message_instead_of_cherrypicking_it() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let head = test.commit_file("a.txt", "b\n", "Second");

        let sections = commit_sections(&snapshot(&test), &head);

        assert_eq!(
            labels(&sections)[1],
            vec![
                "Create branch here",
                "Reset main to this commit",
                "Edit commit message",
                "Revert commit",
                "Rebase interactively from here",
            ]
        );
    }

    #[test]
    fn a_commit_outside_the_current_branch_without_branches_offers_to_rebase_onto_it() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "topic"]);
        let outside = test.commit_file("b.txt", "b\n", "Outside");
        test.commit_file("b.txt", "c\n", "Topic tip");
        test.git(&["switch", "--quiet", "main"]);
        test.commit_file("c.txt", "c\n", "Main");

        let sections = commit_sections(&snapshot(&test), &outside);

        assert_eq!(labels(&sections)[0], vec!["Rebase main onto this commit"]);
        assert_eq!(sections[0][0].action, MenuAction::Rebase(outside));
        assert!(
            !labels(&sections)
                .concat()
                .contains(&"Rebase interactively from here")
        );
    }

    #[test]
    fn a_commit_with_a_branch_leaves_rebasing_to_the_branch_menu() {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "topic"]);
        let topic = test.commit_file("b.txt", "b\n", "Topic");
        test.git(&["switch", "--quiet", "main"]);

        let sections = commit_sections(&snapshot(&test), &topic);

        assert_eq!(labels(&sections)[0], vec!["Checkout this commit"]);
    }

    #[test]
    fn a_detached_head_is_reset_by_name() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("a.txt", "b\n", "Second");
        test.git(&["checkout", "--quiet", "--detach", &second]);

        let sections = commit_sections(&snapshot(&test), &first);

        assert_eq!(
            labels(&sections)[1],
            vec![
                "Create branch here",
                "Cherrypick commit",
                "Reset HEAD to this commit",
                "Revert commit",
            ]
        );
    }

    #[test]
    fn an_unborn_branch_only_offers_what_works_without_a_commit() {
        let test = TestRepository::new();
        let first = test.commit_file("a.txt", "a\n", "First");
        test.git(&["checkout", "--quiet", "--orphan", "fresh"]);

        let sections = commit_sections(&snapshot(&test), &first);

        assert_eq!(
            labels(&sections),
            vec![
                vec!["Checkout this commit"],
                vec!["Create branch here"],
                vec!["Copy commit id to clipboard"],
                vec!["Create tag here", "Create annotated tag here"],
            ]
        );
    }
}
