use crate::git::Head;
use crate::history::Snapshot;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Rebase(String),
    CheckoutCommit(String),
    CreateBranch(String),
    CherryPick(String),
    Reset(String),
    EditMessage(String),
    Revert(String),
    RebaseInteractively(String),
    Copy(String),
    CreateTag(String),
    CreateAnnotatedTag(String),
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
    if is_head {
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
                    "Revert commit",
                    "Rebase interactively from here",
                ],
                vec!["Copy commit id to clipboard"],
                vec!["Create tag here", "Create annotated tag here"],
            ]
        );
        assert_eq!(sections[3][0].action, MenuAction::Copy(first));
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
