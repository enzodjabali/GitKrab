use std::collections::{BTreeMap, HashSet};

use crate::git::FileChange;
use crate::ui::repository::fold::Foldable;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileListMode {
    #[default]
    Path,
    Tree,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRow {
    Folder {
        path: String,
        label: String,
        depth: usize,
        expanded: bool,
    },
    File {
        change: FileChange,
        depth: usize,
        with_directory: bool,
    },
}

impl Foldable for FileRow {
    fn expansion(&self) -> Option<(&str, bool)> {
        match self {
            FileRow::Folder { path, expanded, .. } => Some((path, *expanded)),
            FileRow::File { .. } => None,
        }
    }
}

pub fn build_file_rows(
    changes: &[FileChange],
    mode: FileListMode,
    collapsed: &HashSet<String>,
) -> Vec<FileRow> {
    match mode {
        FileListMode::Path => changes
            .iter()
            .map(|change| FileRow::File {
                change: change.clone(),
                depth: 0,
                with_directory: true,
            })
            .collect(),
        FileListMode::Tree => {
            let mut root = Folder::default();
            for change in changes {
                root.insert(change);
            }
            let mut rows = Vec::with_capacity(changes.len());
            root.flatten("", 0, collapsed, &mut rows);
            rows
        }
    }
}

#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<&'a str, Folder<'a>>,
    files: Vec<&'a FileChange>,
}

impl<'a> Folder<'a> {
    fn insert(&mut self, change: &'a FileChange) {
        let mut folder = self;
        let mut segments = change.path.split('/').peekable();
        while let Some(segment) = segments.next() {
            if segments.peek().is_none() {
                break;
            }
            folder = folder.folders.entry(segment).or_default();
        }
        folder.files.push(change);
    }

    fn flatten(
        &self,
        parent: &str,
        depth: usize,
        collapsed: &HashSet<String>,
        rows: &mut Vec<FileRow>,
    ) {
        let mut folders: Vec<(&&str, &Folder)> = self.folders.iter().collect();
        folders.sort_by_cached_key(|(name, _)| name.to_lowercase());
        for (name, folder) in folders {
            let mut label = name.to_string();
            let mut folder = folder;
            while folder.files.is_empty() && folder.folders.len() == 1 {
                let (child_name, child) = folder.folders.iter().next().expect("one folder");
                label = format!("{label}/{child_name}");
                folder = child;
            }
            let path = format!("{parent}{label}/");
            let expanded = !collapsed.contains(&path);
            rows.push(FileRow::Folder {
                path: path.clone(),
                label,
                depth,
                expanded,
            });
            if expanded {
                folder.flatten(&path, depth + 1, collapsed, rows);
            }
        }
        rows.extend(self.files.iter().map(|change| FileRow::File {
            change: (*change).clone(),
            depth,
            with_directory: false,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::ChangeKind;

    fn changes(paths: &[&str]) -> Vec<FileChange> {
        paths
            .iter()
            .map(|path| FileChange {
                path: path.to_string(),
                old_path: None,
                kind: ChangeKind::Modified,
            })
            .collect()
    }

    fn describe(rows: &[FileRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                FileRow::Folder { label, depth, .. } => {
                    format!("{}[{label}]", "  ".repeat(*depth))
                }
                FileRow::File { change, depth, .. } => {
                    format!("{}{}", "  ".repeat(*depth), change.file_name())
                }
            })
            .collect()
    }

    #[test]
    fn lists_paths_as_they_are() {
        let rows = build_file_rows(
            &changes(&["README.md", "src/main.rs"]),
            FileListMode::Path,
            &HashSet::new(),
        );

        assert_eq!(describe(&rows), vec!["README.md", "main.rs"]);
        assert!(matches!(
            rows[1],
            FileRow::File {
                with_directory: true,
                ..
            }
        ));
    }

    #[test]
    fn builds_a_tree_with_folders_first() {
        let rows = build_file_rows(
            &changes(&[
                "README.md",
                "docs/guide.md",
                "src/main.rs",
                "src/ui/app.rs",
                "src/ui/menu.rs",
            ]),
            FileListMode::Tree,
            &HashSet::new(),
        );

        assert_eq!(
            describe(&rows),
            vec![
                "[docs]",
                "  guide.md",
                "[src]",
                "  [ui]",
                "    app.rs",
                "    menu.rs",
                "  main.rs",
                "README.md",
            ]
        );
    }

    #[test]
    fn joins_folders_that_only_hold_one_folder() {
        let rows = build_file_rows(
            &changes(&["src/main/java/App.java", "src/main/java/util/Text.java"]),
            FileListMode::Tree,
            &HashSet::new(),
        );

        assert_eq!(
            describe(&rows),
            vec!["[src/main/java]", "  [util]", "    Text.java", "  App.java"]
        );
        assert!(matches!(
            &rows[1],
            FileRow::Folder { path, .. } if path == "src/main/java/util/"
        ));
    }

    #[test]
    fn names_the_path_and_the_state_of_each_folder() {
        let collapsed = HashSet::from(["src/ui/".to_string()]);
        let rows = build_file_rows(
            &changes(&["docs/guide.md", "src/main.rs", "src/ui/app.rs"]),
            FileListMode::Tree,
            &collapsed,
        );

        assert_eq!(
            rows.iter().map(FileRow::expansion).collect::<Vec<_>>(),
            vec![
                Some(("docs/", true)),
                None,
                Some(("src/", true)),
                Some(("src/ui/", false)),
                None,
            ]
        );
    }

    #[test]
    fn hides_the_files_of_collapsed_folders() {
        let collapsed = HashSet::from(["src/".to_string()]);
        let rows = build_file_rows(
            &changes(&["docs/guide.md", "src/main.rs", "src/ui/app.rs"]),
            FileListMode::Tree,
            &collapsed,
        );

        assert_eq!(describe(&rows), vec!["[docs]", "  guide.md", "[src]"]);
    }
}
