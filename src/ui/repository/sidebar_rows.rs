use std::cmp::Ordering;
use std::collections::HashSet;

use crate::git::{Branch, References, Remote, RemoteBranch, Stash, Submodule, Tag};
use crate::ui::repository::fold::Foldable;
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

    pub fn key(&self) -> String {
        match self {
            SidebarReference::Stash(stash) => format!("stash:{}", stash.id),
            SidebarReference::Submodule(submodule) => format!("submodule:{}", submodule.path),
            reference => reference.reference().unwrap_or_default(),
        }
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

impl Foldable for SidebarRow {
    fn expansion(&self) -> Option<(&str, bool)> {
        match self {
            SidebarRow::Section {
                section, expanded, ..
            } => Some((section.key(), *expanded)),
            SidebarRow::Group { key, expanded, .. } => Some((key, *expanded)),
            SidebarRow::Reference { .. } => None,
        }
    }
}

pub struct SidebarSource<'a> {
    pub references: &'a References,
    pub remotes: &'a [Remote],
    pub stashes: &'a [Stash],
    pub submodules: &'a [Submodule],
}

struct Indexed<T> {
    search: String,
    item: T,
}

impl<T: Clone> Indexed<T> {
    fn new(search: &str, item: &T) -> Self {
        Self {
            search: search.to_lowercase(),
            item: item.clone(),
        }
    }
}

struct RemoteGroup {
    name: String,
    branches: Vec<usize>,
}

pub struct SidebarIndex {
    branches: Vec<Indexed<Branch>>,
    remote_branches: Vec<Indexed<RemoteBranch>>,
    remotes: Vec<RemoteGroup>,
    stashes: Vec<Indexed<Stash>>,
    tags: Vec<Indexed<Tag>>,
    submodules: Vec<Indexed<Submodule>>,
}

impl SidebarIndex {
    pub fn new(source: &SidebarSource) -> Self {
        let mut branches: Vec<Indexed<Branch>> = source
            .references
            .branches
            .iter()
            .map(|branch| Indexed::new(&branch.name, branch))
            .collect();
        branches.sort_by(|left, right| left.search.cmp(&right.search));

        let mut remote_branches: Vec<Indexed<RemoteBranch>> = source
            .references
            .remote_branches
            .iter()
            .map(|branch| Indexed::new(&branch.full_name(), branch))
            .collect();
        remote_branches.sort_by_cached_key(|branch| branch.item.name.to_lowercase());

        let mut remote_names: Vec<&str> = source
            .remotes
            .iter()
            .map(|remote| remote.name.as_str())
            .collect();
        remote_names.sort_by_key(|name| name.to_lowercase());
        let remotes = remote_names
            .into_iter()
            .map(|name| RemoteGroup {
                name: name.to_string(),
                branches: remote_branches
                    .iter()
                    .enumerate()
                    .filter(|(_, branch)| branch.item.remote == name)
                    .map(|(index, _)| index)
                    .collect(),
            })
            .collect();

        let mut tags: Vec<Indexed<Tag>> = source
            .references
            .tags
            .iter()
            .map(|tag| Indexed::new(&tag.name, tag))
            .collect();
        tags.sort_by(|left, right| natural_order(&right.item.name, &left.item.name));

        Self {
            branches,
            remote_branches,
            remotes,
            stashes: source
                .stashes
                .iter()
                .map(|stash| Indexed::new(&stash.message, stash))
                .collect(),
            tags,
            submodules: source
                .submodules
                .iter()
                .map(|submodule| Indexed::new(&submodule.path, submodule))
                .collect(),
        }
    }

    pub fn rows(&self, filter: &str, collapsed: &HashSet<String>) -> Vec<SidebarRow> {
        let filter = filter.trim().to_lowercase();
        let matches = |search: &str| filter.is_empty() || search.contains(&filter);
        let tree = TreeOptions {
            collapsed,
            expand_everything: !filter.is_empty(),
        };
        let mut rows = Vec::new();

        let branches: Vec<&Branch> = self
            .branches
            .iter()
            .filter(|branch| matches(&branch.search))
            .map(|branch| &branch.item)
            .collect();
        let total = self.branches.len();
        if push_section(&mut rows, Section::Local, branches.len(), total, collapsed) {
            let items = branches.into_iter().map(|branch| {
                (
                    branch.name.as_str(),
                    SidebarReference::Branch(branch.clone()),
                )
            });
            push_tree(&mut rows, Section::Local.key(), 0, items, &tree);
        }

        let shown_remote_branches: Vec<bool> = self
            .remote_branches
            .iter()
            .map(|branch| matches(&branch.search))
            .collect();
        let shown = shown_remote_branches.iter().filter(|shown| **shown).count();
        let total = self.remote_branches.len();
        if push_section(&mut rows, Section::Remote, shown, total, collapsed) {
            for remote in &self.remotes {
                let key = format!("{}/{}", Section::Remote.key(), remote.name);
                let expanded = tree.is_expanded(&key);
                let own: Vec<&RemoteBranch> = remote
                    .branches
                    .iter()
                    .filter(|index| shown_remote_branches[**index])
                    .map(|index| &self.remote_branches[*index].item)
                    .collect();
                if own.is_empty() && !filter.is_empty() {
                    continue;
                }
                rows.push(SidebarRow::Group {
                    key: key.clone(),
                    label: remote.name.clone(),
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

        let stashes: Vec<&Stash> = self
            .stashes
            .iter()
            .filter(|stash| matches(&stash.search))
            .map(|stash| &stash.item)
            .collect();
        let total = self.stashes.len();
        if total > 0 && push_section(&mut rows, Section::Stashes, stashes.len(), total, collapsed) {
            rows.extend(stashes.into_iter().map(|stash| SidebarRow::Reference {
                reference: SidebarReference::Stash(stash.clone()),
                label: stash.message.clone(),
                depth: 0,
            }));
        }

        let tags: Vec<&Tag> = self
            .tags
            .iter()
            .filter(|tag| matches(&tag.search))
            .map(|tag| &tag.item)
            .collect();
        let total = self.tags.len();
        if push_section(&mut rows, Section::Tags, tags.len(), total, collapsed) {
            rows.extend(tags.into_iter().map(|tag| SidebarRow::Reference {
                reference: SidebarReference::Tag(tag.clone()),
                label: tag.name.clone(),
                depth: 0,
            }));
        }

        let submodules: Vec<&Submodule> = self
            .submodules
            .iter()
            .filter(|submodule| matches(&submodule.search))
            .map(|submodule| &submodule.item)
            .collect();
        let total = self.submodules.len();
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
            replacements: Vec::new(),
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
        describe(&SidebarIndex::new(&source).rows(filter, &collapsed))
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
    fn filters_the_same_index_again_without_losing_the_order() {
        let references = references();
        let remotes = remotes();
        let source = SidebarSource {
            references: &references,
            remotes: &remotes,
            stashes: &[],
            submodules: &[],
        };
        let index = SidebarIndex::new(&source);
        let collapsed = HashSet::new();
        let everything = describe(&index.rows("", &collapsed));

        assert_eq!(
            describe(&index.rows("1.", &collapsed)),
            vec![
                "LOCAL 0/4",
                "REMOTE 0/3",
                "TAGS 3/3",
                "1.10.0",
                "1.9.1",
                "1.2.0"
            ]
        );
        assert_eq!(
            describe(&index.rows("main", &collapsed)),
            vec![
                "LOCAL 1/4",
                "main",
                "REMOTE 2/3",
                "[fork]",
                "  main",
                "[origin]",
                "  main",
                "TAGS 0/3"
            ]
        );
        assert_eq!(describe(&index.rows("", &collapsed)), everything);
        assert_eq!(everything, rows("", &[]));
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
        let rows = SidebarIndex::new(&source).rows("", &HashSet::new());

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
        let rows = SidebarIndex::new(&source).rows("", &HashSet::new());

        let Some(SidebarRow::Reference { reference, .. }) = rows.last() else {
            panic!("expected a submodule row");
        };
        assert_eq!(reference.target(), None);
    }

    #[test]
    fn names_the_key_and_the_state_of_each_foldable_row() {
        let references = references();
        let remotes = remotes();
        let source = SidebarSource {
            references: &references,
            remotes: &remotes,
            stashes: &[],
            submodules: &[],
        };
        let collapsed = HashSet::from(["local/feature".to_string()]);
        let rows = SidebarIndex::new(&source).rows("", &collapsed);

        assert_eq!(
            rows.iter()
                .filter_map(SidebarRow::expansion)
                .collect::<Vec<_>>(),
            vec![
                ("local", true),
                ("local/bugfix", true),
                ("local/feature", false),
                ("remote", true),
                ("remote/fork", true),
                ("remote/origin", true),
                ("remote/origin/feature", true),
                ("tags", true),
            ]
        );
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
