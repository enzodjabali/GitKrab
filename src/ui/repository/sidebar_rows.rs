use std::cmp::Ordering;
use std::collections::HashSet;

use crate::git::{Branch, References, Remote, RemoteBranch, Stash, Submodule, Tag};
use crate::ui::repository::reference_drop::DraggedReference;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Local,
    Remote,
    Stashes,
    Tags,
    Submodules,
}

impl Section {
    pub fn title(&self) -> &'static str {
        match self {
            Section::Local => "LOCAL",
            Section::Remote => "REMOTE",
            Section::Stashes => "STASHES",
            Section::Tags => "TAGS",
            Section::Submodules => "SUBMODULES",
        }
    }

    pub fn key(&self) -> &'static str {
        match self {
            Section::Local => "local",
            Section::Remote => "remote",
            Section::Stashes => "stashes",
            Section::Tags => "tags",
            Section::Submodules => "submodules",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarReference {
    Branch(Branch),
    RemoteBranch(RemoteBranch),
    Stash(Stash),
    Tag(Tag),
    Submodule(Submodule),
}

impl SidebarReference {
    pub fn target(&self) -> Option<&str> {
        match self {
            SidebarReference::Branch(branch) => Some(&branch.target),
            SidebarReference::RemoteBranch(branch) => Some(&branch.target),
            SidebarReference::Stash(stash) => Some(&stash.id),
            SidebarReference::Tag(tag) => Some(&tag.target),
            SidebarReference::Submodule(_) => None,
        }
    }

    pub fn dragged(&self) -> Option<DraggedReference> {
        let (name, is_local_branch) = match self {
            SidebarReference::Branch(branch) => (branch.name.clone(), true),
            SidebarReference::RemoteBranch(branch) => (branch.full_name(), false),
            SidebarReference::Tag(tag) => (tag.name.clone(), false),
            SidebarReference::Stash(_) | SidebarReference::Submodule(_) => return None,
        };
        Some(DraggedReference {
            name,
            reference: self.reference()?,
            is_local_branch,
        })
    }

    pub fn reference(&self) -> Option<String> {
        match self {
            SidebarReference::Branch(branch) => Some(branch.reference()),
            SidebarReference::RemoteBranch(branch) => Some(branch.reference()),
            SidebarReference::Tag(tag) => Some(tag.reference()),
            SidebarReference::Stash(_) | SidebarReference::Submodule(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarRow {
    Section {
        section: Section,
        shown: usize,
        total: usize,
        expanded: bool,
    },
    Group {
        key: String,
        label: String,
        depth: usize,
        expanded: bool,
        is_remote: bool,
    },
    Reference {
        reference: SidebarReference,
        label: String,
        depth: usize,
    },
}

pub struct SidebarSource<'a> {
    pub references: &'a References,
    pub remotes: &'a [Remote],
    pub stashes: &'a [Stash],
    pub submodules: &'a [Submodule],
}

pub fn build_rows(
    source: &SidebarSource,
    filter: &str,
    collapsed: &HashSet<String>,
) -> Vec<SidebarRow> {
    let filter = filter.trim().to_lowercase();
    let matches = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
    let tree = TreeOptions {
        collapsed,
        expand_everything: !filter.is_empty(),
    };
    let mut rows = Vec::new();

    let mut branches: Vec<&Branch> = source
        .references
        .branches
        .iter()
        .filter(|branch| matches(&branch.name))
        .collect();
    branches.sort_by_cached_key(|branch| branch.name.to_lowercase());
    let total = source.references.branches.len();
    if push_section(&mut rows, Section::Local, branches.len(), total, collapsed) {
        let items = branches.into_iter().map(|branch| {
            (
                branch.name.as_str(),
                SidebarReference::Branch(branch.clone()),
            )
        });
        push_tree(&mut rows, Section::Local.key(), 0, items, &tree);
    }

    let mut remote_branches: Vec<&RemoteBranch> = source
        .references
        .remote_branches
        .iter()
        .filter(|branch| matches(&branch.full_name()))
        .collect();
    remote_branches.sort_by_cached_key(|branch| branch.name.to_lowercase());
    let total = source.references.remote_branches.len();
    if push_section(
        &mut rows,
        Section::Remote,
        remote_branches.len(),
        total,
        collapsed,
    ) {
        let mut remotes: Vec<&str> = source
            .remotes
            .iter()
            .map(|remote| remote.name.as_str())
            .collect();
        remotes.sort_by_key(|name| name.to_lowercase());
        for remote in remotes {
            let key = format!("{}/{remote}", Section::Remote.key());
            let expanded = tree.is_expanded(&key);
            let own: Vec<&RemoteBranch> = remote_branches
                .iter()
                .copied()
                .filter(|branch| branch.remote == remote)
                .collect();
            if own.is_empty() && !filter.is_empty() {
                continue;
            }
            rows.push(SidebarRow::Group {
                key: key.clone(),
                label: remote.to_string(),
                depth: 0,
                expanded,
                is_remote: true,
            });
            if expanded {
                let items = own.into_iter().map(|branch| {
                    (
                        branch.name.as_str(),
                        SidebarReference::RemoteBranch(branch.clone()),
                    )
                });
                push_tree(&mut rows, &key, 1, items, &tree);
            }
        }
    }

    let stashes: Vec<&Stash> = source
        .stashes
        .iter()
        .filter(|stash| matches(&stash.message))
        .collect();
    let total = source.stashes.len();
    if total > 0 && push_section(&mut rows, Section::Stashes, stashes.len(), total, collapsed) {
        rows.extend(stashes.into_iter().map(|stash| SidebarRow::Reference {
            reference: SidebarReference::Stash(stash.clone()),
            label: stash.message.clone(),
            depth: 0,
        }));
    }

    let mut tags: Vec<&Tag> = source
        .references
        .tags
        .iter()
        .filter(|tag| matches(&tag.name))
        .collect();
    tags.sort_by(|left, right| natural_order(&right.name, &left.name));
    let total = source.references.tags.len();
    if push_section(&mut rows, Section::Tags, tags.len(), total, collapsed) {
        rows.extend(tags.into_iter().map(|tag| SidebarRow::Reference {
            reference: SidebarReference::Tag(tag.clone()),
            label: tag.name.clone(),
            depth: 0,
        }));
    }

    let submodules: Vec<&Submodule> = source
        .submodules
        .iter()
        .filter(|submodule| matches(&submodule.path))
        .collect();
    let total = source.submodules.len();
    let shown = submodules.len();
    if total > 0 && push_section(&mut rows, Section::Submodules, shown, total, collapsed) {
        rows.extend(
            submodules
                .into_iter()
                .map(|submodule| SidebarRow::Reference {
                    reference: SidebarReference::Submodule(submodule.clone()),
                    label: submodule.path.clone(),
                    depth: 0,
                }),
        );
    }
    rows
}

struct TreeOptions<'a> {
    collapsed: &'a HashSet<String>,
    expand_everything: bool,
}

impl TreeOptions<'_> {
    fn is_expanded(&self, key: &str) -> bool {
        self.expand_everything || !self.collapsed.contains(key)
    }
}

fn push_section(
    rows: &mut Vec<SidebarRow>,
    section: Section,
    shown: usize,
    total: usize,
    collapsed: &HashSet<String>,
) -> bool {
    let expanded = !collapsed.contains(section.key());
    rows.push(SidebarRow::Section {
        section,
        shown,
        total,
        expanded,
    });
    expanded
}

fn push_tree<'a>(
    rows: &mut Vec<SidebarRow>,
    parent_key: &str,
    base_depth: usize,
    items: impl Iterator<Item = (&'a str, SidebarReference)>,
    options: &TreeOptions,
) {
    let mut known_folders: HashSet<String> = HashSet::new();
    for (name, reference) in items {
        let mut segments: Vec<&str> = name.split('/').collect();
        let label = segments.pop().unwrap_or(name);
        let mut visible = true;
        let mut key = parent_key.to_string();
        for (level, folder) in segments.iter().enumerate() {
            key = format!("{key}/{folder}");
            let expanded = options.is_expanded(&key);
            if visible && known_folders.insert(key.clone()) {
                rows.push(SidebarRow::Group {
                    key: key.clone(),
                    label: folder.to_string(),
                    depth: base_depth + level,
                    expanded,
                    is_remote: false,
                });
            }
            visible = visible && expanded;
        }
        if visible {
            rows.push(SidebarRow::Reference {
                reference,
                label: label.to_string(),
                depth: base_depth + segments.len(),
            });
        }
    }
}

pub fn natural_order(left: &str, right: &str) -> Ordering {
    let mut left = left.chars().peekable();
    let mut right = right.chars().peekable();
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) if a.is_ascii_digit() && b.is_ascii_digit() => {
                let take_number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut number = 0u64;
                    while let Some(digit) = chars.peek().and_then(|digit| digit.to_digit(10)) {
                        number = number.saturating_mul(10).saturating_add(u64::from(digit));
                        chars.next();
                    }
                    number
                };
                let order = take_number(&mut left).cmp(&take_number(&mut right));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(a), Some(b)) => {
                let order = a.to_lowercase().cmp(b.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                left.next();
                right.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str) -> Branch {
        Branch {
            name: name.to_string(),
            target: format!("{name}-id"),
            upstream: None,
            upstream_gone: false,
            ahead: 0,
            behind: 0,
            is_head: name == "main",
        }
    }

    fn remote_branch(remote: &str, name: &str) -> RemoteBranch {
        RemoteBranch {
            remote: remote.to_string(),
            name: name.to_string(),
            target: format!("{remote}-{name}-id"),
        }
    }

    fn tag(name: &str) -> Tag {
        Tag {
            name: name.to_string(),
            target: format!("{name}-id"),
            annotated: false,
        }
    }

    fn references() -> References {
        References {
            branches: vec![
                branch("main"),
                branch("feature/login"),
                branch("feature/search/index"),
                branch("bugfix/typo"),
            ],
            remote_branches: vec![
                remote_branch("origin", "main"),
                remote_branch("origin", "feature/login"),
                remote_branch("fork", "main"),
            ],
            tags: vec![tag("1.2.0"), tag("1.10.0"), tag("1.9.1")],
        }
    }

    fn remotes() -> Vec<Remote> {
        ["origin", "fork"]
            .into_iter()
            .map(|name| Remote {
                name: name.to_string(),
                url: String::new(),
            })
            .collect()
    }

    fn describe(rows: &[SidebarRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                SidebarRow::Section {
                    section,
                    shown,
                    total,
                    ..
                } => format!("{} {shown}/{total}", section.title()),
                SidebarRow::Group { label, depth, .. } => {
                    format!("{}[{label}]", "  ".repeat(*depth))
                }
                SidebarRow::Reference { label, depth, .. } => {
                    format!("{}{label}", "  ".repeat(*depth))
                }
            })
            .collect()
    }

    fn rows(filter: &str, collapsed: &[&str]) -> Vec<String> {
        let references = references();
        let remotes = remotes();
        let source = SidebarSource {
            references: &references,
            remotes: &remotes,
            stashes: &[],
            submodules: &[],
        };
        let collapsed = collapsed.iter().map(|key| key.to_string()).collect();
        describe(&build_rows(&source, filter, &collapsed))
    }

    #[test]
    fn groups_branches_into_folders() {
        assert_eq!(
            rows("", &[]),
            vec![
                "LOCAL 4/4",
                "[bugfix]",
                "  typo",
                "[feature]",
                "  login",
                "  [search]",
                "    index",
                "main",
                "REMOTE 3/3",
                "[fork]",
                "  main",
                "[origin]",
                "  [feature]",
                "    login",
                "  main",
                "TAGS 3/3",
                "1.10.0",
                "1.9.1",
                "1.2.0",
            ]
        );
    }

    #[test]
    fn hides_the_content_of_collapsed_groups() {
        assert_eq!(
            rows("", &["local/feature", "remote/origin", "tags"]),
            vec![
                "LOCAL 4/4",
                "[bugfix]",
                "  typo",
                "[feature]",
                "main",
                "REMOTE 3/3",
                "[fork]",
                "  main",
                "[origin]",
                "TAGS 3/3",
            ]
        );
    }

    #[test]
    fn filters_references_and_expands_matches() {
        assert_eq!(
            rows("LOGIN", &["local/feature"]),
            vec![
                "LOCAL 1/4",
                "[feature]",
                "  login",
                "REMOTE 1/3",
                "[origin]",
                "  [feature]",
                "    login",
                "TAGS 0/3",
            ]
        );
    }

    #[test]
    fn lists_stashes_only_when_there_are_some() {
        let references = References::default();
        let stashes = vec![Stash {
            index: 0,
            id: "stash-id".to_string(),
            parents: Vec::new(),
            message: "On main: draft".to_string(),
            time: 0,
        }];
        let source = SidebarSource {
            references: &references,
            remotes: &[],
            stashes: &stashes,
            submodules: &[],
        };
        let rows = build_rows(&source, "", &HashSet::new());

        assert_eq!(
            describe(&rows),
            vec![
                "LOCAL 0/0",
                "REMOTE 0/0",
                "STASHES 1/1",
                "On main: draft",
                "TAGS 0/0"
            ]
        );
        let SidebarRow::Reference { reference, .. } = &rows[3] else {
            panic!("expected a stash row");
        };
        assert_eq!(reference.target(), Some("stash-id"));
    }

    #[test]
    fn submodules_have_no_commit_to_reveal() {
        let references = References::default();
        let submodules = vec![Submodule {
            path: "libs/dep".to_string(),
            commit: "submodule-commit".to_string(),
            state: crate::git::SubmoduleState::UpToDate,
        }];
        let source = SidebarSource {
            references: &references,
            remotes: &[],
            stashes: &[],
            submodules: &submodules,
        };
        let rows = build_rows(&source, "", &HashSet::new());

        let Some(SidebarRow::Reference { reference, .. }) = rows.last() else {
            panic!("expected a submodule row");
        };
        assert_eq!(reference.target(), None);
    }

    #[test]
    fn orders_names_with_numbers_naturally() {
        assert_eq!(natural_order("1.9.1", "1.10.0"), Ordering::Less);
        assert_eq!(natural_order("v2", "v10"), Ordering::Less);
        assert_eq!(natural_order("1.2", "1.2.0"), Ordering::Less);
        assert_eq!(natural_order("Alpha", "alpha"), Ordering::Equal);
        assert_eq!(natural_order("b", "a10"), Ordering::Greater);
    }
}
