use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext};

#[derive(Debug, PartialEq, Eq)]
enum Shown {
    Item(PathBuf),
    Folder(PathBuf),
}

pub fn show_in_file_manager(root: PathBuf, path: String, cx: &mut App) {
    cx.spawn(async move |cx| {
        let shown = cx
            .background_spawn(async move { shown_location(&root, &path) })
            .await;
        cx.update(|cx| match shown {
            Shown::Item(item) => cx.reveal_path(&item),
            Shown::Folder(folder) => cx.open_with_system(&folder),
        });
    })
    .detach();
}

fn shown_location(root: &Path, path: &str) -> Shown {
    let item = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .fold(root.to_path_buf(), |item, segment| item.join(segment));
    if item != root && item.exists() {
        return Shown::Item(item);
    }
    let folder = item
        .ancestors()
        .skip(usize::from(item != root))
        .take_while(|folder| folder.starts_with(root))
        .find(|folder| folder.is_dir())
        .unwrap_or(root);
    Shown::Folder(folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::TestRepository;

    #[test]
    fn selects_a_file_that_is_in_the_working_tree() {
        let test = TestRepository::new();
        test.write("docs/guide/intro.md", "Hello\n");
        let root = test.repository.root();

        assert_eq!(
            shown_location(root, "docs/guide/intro.md"),
            Shown::Item(root.join("docs").join("guide").join("intro.md"))
        );
        assert_eq!(
            shown_location(root, "docs/guide/"),
            Shown::Item(root.join("docs").join("guide"))
        );
    }

    #[test]
    fn opens_the_closest_remaining_folder_of_a_file_that_is_gone() {
        let test = TestRepository::new();
        test.write("docs/readme.md", "Hello\n");
        let root = test.repository.root();

        assert_eq!(
            shown_location(root, "docs/old.md"),
            Shown::Folder(root.join("docs"))
        );
        assert_eq!(
            shown_location(root, "docs/removed/deeper/file.png"),
            Shown::Folder(root.join("docs"))
        );
        assert_eq!(
            shown_location(root, "gone/file.txt"),
            Shown::Folder(root.to_path_buf())
        );
    }

    #[test]
    fn skips_a_file_that_took_the_name_of_a_removed_folder() {
        let test = TestRepository::new();
        test.write("assets", "now a file\n");
        let root = test.repository.root();

        assert_eq!(
            shown_location(root, "assets/logo.png"),
            Shown::Folder(root.to_path_buf())
        );
    }

    #[test]
    fn opens_the_repository_itself_for_an_empty_path() {
        let test = TestRepository::new();
        let root = test.repository.root();

        assert_eq!(shown_location(root, ""), Shown::Folder(root.to_path_buf()));
        assert_eq!(shown_location(root, "/"), Shown::Folder(root.to_path_buf()));
    }

    #[test]
    fn stays_inside_the_repository_when_it_is_gone() {
        let test = TestRepository::new();
        let root = test.repository.root().join("missing-checkout");

        assert_eq!(shown_location(&root, "src/main.rs"), Shown::Folder(root));
    }
}
