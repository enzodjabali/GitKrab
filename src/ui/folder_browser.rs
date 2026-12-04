use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::git::SaveTarget;
use crate::theme::Palette;
use crate::ui::dialog::{TitleWithClose, confirm_footer, open_dialog};

const DIALOG_WIDTH: f32 = 520.;
const LIST_HEIGHT: f32 = 320.;
const GIT_DIRECTORY: &str = ".git";

type FolderPicked = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
type FileExtensions = Option<&'static [&'static str]>;

pub fn pick_folder(
    window: &mut Window,
    cx: &mut App,
    on_picked: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
) {
    pick(None, window, cx, on_picked);
}

pub fn pick_file(
    extensions: &'static [&'static str],
    window: &mut Window,
    cx: &mut App,
    on_picked: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
) {
    pick(Some(extensions), window, cx, on_picked);
}

fn pick(
    files: FileExtensions,
    window: &mut Window,
    cx: &mut App,
    on_picked: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
) {
    let on_picked: FolderPicked = Rc::new(on_picked);
    let request = cx.prompt_for_paths(PathPromptOptions {
        files: files.is_some(),
        directories: files.is_none(),
        multiple: false,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            let answer = request.await;
            cx.update(|window, cx| match answer {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        on_picked(path, window, cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    let title = if files.is_some() {
                        "Choose a file"
                    } else {
                        "Choose a folder"
                    };
                    open_folder_browser(home_folder(), files, title, "Open", on_picked, window, cx)
                }
            })
            .ok();
        })
        .detach();
}

pub fn pick_save_path(
    name: String,
    window: &mut Window,
    cx: &mut App,
    on_picked: impl Fn(SaveTarget, &mut Window, &mut App) + 'static,
) {
    let on_picked = Rc::new(on_picked);
    let start = dirs::download_dir().unwrap_or_else(home_folder);
    let request = cx.prompt_for_new_path(&start, Some(&name));
    window
        .spawn(cx, async move |cx| {
            let answer = request.await;
            cx.update(|window, cx| match answer {
                Ok(Ok(Some(path))) => on_picked(SaveTarget::File(path), window, cx),
                Ok(Ok(None)) => {}
                _ => open_folder_browser(
                    start,
                    None,
                    "Choose where to save the copy",
                    "Save",
                    Rc::new(move |folder, window, cx| {
                        on_picked(SaveTarget::Folder(folder), window, cx)
                    }),
                    window,
                    cx,
                ),
            })
            .ok();
        })
        .detach();
}

fn home_folder() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

fn open_folder_browser(
    start: PathBuf,
    files: FileExtensions,
    title: &'static str,
    button: &'static str,
    on_picked: FolderPicked,
    window: &mut Window,
    cx: &mut App,
) {
    let browser = cx.new(|cx| FolderBrowser::new(start, files, window, cx));
    open_dialog(window, cx, move |dialog, _, _| {
        let browser_to_confirm = browser.clone();
        let on_picked = on_picked.clone();
        dialog
            .title_with_close(title)
            .width(px(DIALOG_WIDTH))
            .child(browser.clone())
            .on_ok(move |_, window, cx| {
                let folder = browser_to_confirm.read(cx).typed_path(cx);
                match folder {
                    Some(folder) => {
                        on_picked(folder, window, cx);
                        true
                    }
                    None => false,
                }
            })
            .footer(confirm_footer(button))
    });
}

struct FolderEntry {
    name: String,
    path: PathBuf,
    is_repository: bool,
    is_file: bool,
}

pub struct FolderBrowser {
    directory: PathBuf,
    folders: Vec<FolderEntry>,
    show_hidden: bool,
    files: FileExtensions,
    path_input: Entity<InputState>,
}

impl FolderBrowser {
    fn new(
        directory: PathBuf,
        files: FileExtensions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let path_input = cx.new(|cx| InputState::new(window, cx));
        let mut browser = Self {
            directory: PathBuf::new(),
            folders: Vec::new(),
            show_hidden: false,
            files,
            path_input,
        };
        browser.navigate(directory, window, cx);
        browser
    }

    fn typed_path(&self, cx: &App) -> Option<PathBuf> {
        let typed = PathBuf::from(self.path_input.read(cx).value().trim());
        let accepted = match self.files {
            Some(extensions) => typed.is_file() && has_extension(&typed, extensions),
            None => typed.is_dir(),
        };
        accepted.then_some(typed)
    }

    fn navigate(&mut self, directory: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.folders = list_folders(&directory, self.show_hidden, self.files);
        self.directory = directory;
        let text = self.directory.display().to_string();
        self.path_input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        cx.notify();
    }

    fn select_file(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = file.display().to_string();
        self.path_input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        cx.notify();
    }

    fn toggle_hidden(&mut self, show_hidden: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_hidden = show_hidden;
        self.navigate(self.directory.clone(), window, cx);
    }

    fn render_row(
        &self,
        index: usize,
        label: String,
        icon: IconName,
        target: PathBuf,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::of(cx);
        h_flex()
            .id(("folder", index))
            .h(px(28.))
            .px_2()
            .gap_2()
            .flex_shrink_0()
            .rounded_sm()
            .cursor_pointer()
            .hover(|row| row.bg(palette.hover))
            .child(Icon::new(icon).small().text_color(palette.text_muted))
            .child(div().truncate().child(label))
            .on_click(cx.listener(move |browser, _, window, cx| {
                if target.is_file() {
                    browser.select_file(&target, window, cx);
                } else {
                    browser.navigate(target.clone(), window, cx);
                }
            }))
    }
}

impl Render for FolderBrowser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let parent = self.directory.parent().map(Path::to_path_buf);
        let mut rows = Vec::with_capacity(self.folders.len() + 1);
        if let Some(parent) = parent {
            rows.push(
                self.render_row(0, "..".to_string(), IconName::CornerLeftUp, parent, cx)
                    .into_any_element(),
            );
        }
        for (index, folder) in self.folders.iter().enumerate() {
            let icon = if folder.is_file {
                IconName::FileImage
            } else if folder.is_repository {
                IconName::FolderGit2
            } else {
                IconName::Folder
            };
            rows.push(
                self.render_row(
                    index + 1,
                    folder.name.clone(),
                    icon,
                    folder.path.clone(),
                    cx,
                )
                .into_any_element(),
            );
        }

        v_flex()
            .gap_2()
            .child(Input::new(&self.path_input))
            .child(
                div()
                    .h(px(LIST_HEIGHT))
                    .rounded_md()
                    .border_1()
                    .border_color(palette.separator)
                    .bg(palette.canvas)
                    .child(
                        v_flex()
                            .size_full()
                            .p_1()
                            .children(rows)
                            .overflow_y_scrollbar(),
                    ),
            )
            .child(
                Checkbox::new("show-hidden")
                    .cursor_pointer()
                    .label(if self.files.is_some() {
                        "Show hidden files and folders"
                    } else {
                        "Show hidden folders"
                    })
                    .checked(self.show_hidden)
                    .on_click(cx.listener(|browser, checked: &bool, window, cx| {
                        browser.toggle_hidden(*checked, window, cx);
                    })),
            )
    }
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extensions
                .iter()
                .any(|accepted| accepted.eq_ignore_ascii_case(extension))
        })
}

fn list_folders(directory: &Path, show_hidden: bool, files: FileExtensions) -> Vec<FolderEntry> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut folders: Vec<FolderEntry> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let is_file = match files {
                Some(extensions) if path.is_file() => has_extension(&path, extensions),
                _ => false,
            };
            (is_file || path.is_dir()).then(|| FolderEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_repository: !is_file && path.join(GIT_DIRECTORY).exists(),
                is_file,
                path,
            })
        })
        .filter(|folder| show_hidden || !folder.name.starts_with('.'))
        .collect();
    folders.sort_by_cached_key(|folder| (folder.is_file, folder.name.to_lowercase()));
    folders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_sorted_and_marks_repositories() {
        let root = std::env::temp_dir().join(format!("gitkrab-folders-{}", std::process::id()));
        std::fs::create_dir_all(root.join("beta").join(GIT_DIRECTORY)).unwrap();
        std::fs::create_dir_all(root.join("Alpha")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("file.txt"), "").unwrap();

        let visible = list_folders(&root, false, None);
        let everything = list_folders(&root, true, None);
        std::fs::remove_dir_all(&root).unwrap();

        let names: Vec<&str> = visible.iter().map(|folder| folder.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta"]);
        assert!(!visible[0].is_repository);
        assert!(visible[1].is_repository);
        assert_eq!(everything.len(), 3);
    }

    #[test]
    fn lists_the_wanted_files_after_the_folders() {
        let root = std::env::temp_dir().join(format!("gitkrab-files-{}", std::process::id()));
        std::fs::create_dir_all(root.join("pictures")).unwrap();
        for file in ["b.PNG", "a.jpg", "notes.txt", ".hidden.png"] {
            std::fs::write(root.join(file), "").unwrap();
        }

        let listed = list_folders(&root, false, Some(&["png", "jpg"]));
        std::fs::remove_dir_all(&root).unwrap();

        let names: Vec<&str> = listed.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["pictures", "a.jpg", "b.PNG"]);
        assert!(!listed[0].is_file);
        assert!(listed[1].is_file && listed[2].is_file);
    }
}
