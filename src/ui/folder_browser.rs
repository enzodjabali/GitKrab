use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::theme::Palette;
use crate::ui::dialog::{TitleWithClose, confirm_footer};

const DIALOG_WIDTH: f32 = 520.;
const LIST_HEIGHT: f32 = 320.;
const GIT_DIRECTORY: &str = ".git";

type FolderPicked = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;

pub fn pick_folder(
    window: &mut Window,
    cx: &mut App,
    on_picked: impl Fn(PathBuf, &mut Window, &mut App) + 'static,
) {
    let on_picked: FolderPicked = Rc::new(on_picked);
    let request = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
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
                _ => open_folder_browser(on_picked, window, cx),
            })
            .ok();
        })
        .detach();
}

fn open_folder_browser(on_picked: FolderPicked, window: &mut Window, cx: &mut App) {
    let start = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let browser = cx.new(|cx| FolderBrowser::new(start, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let browser_to_confirm = browser.clone();
        let on_picked = on_picked.clone();
        dialog
            .title_with_close("Choose a folder")
            .width(px(DIALOG_WIDTH))
            .child(browser.clone())
            .on_ok(move |_, window, cx| {
                let folder = browser_to_confirm.read(cx).typed_folder(cx);
                match folder {
                    Some(folder) => {
                        on_picked(folder, window, cx);
                        true
                    }
                    None => false,
                }
            })
            .footer(confirm_footer("Open"))
    });
}

struct FolderEntry {
    name: String,
    path: PathBuf,
    is_repository: bool,
}

pub struct FolderBrowser {
    directory: PathBuf,
    folders: Vec<FolderEntry>,
    show_hidden: bool,
    path_input: Entity<InputState>,
}

impl FolderBrowser {
    fn new(directory: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path_input = cx.new(|cx| InputState::new(window, cx));
        let mut browser = Self {
            directory: PathBuf::new(),
            folders: Vec::new(),
            show_hidden: false,
            path_input,
        };
        browser.navigate(directory, window, cx);
        browser
    }

    fn typed_folder(&self, cx: &App) -> Option<PathBuf> {
        let typed = PathBuf::from(self.path_input.read(cx).value().trim());
        typed.is_dir().then_some(typed)
    }

    fn navigate(&mut self, directory: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.folders = list_folders(&directory, self.show_hidden);
        self.directory = directory;
        let text = self.directory.display().to_string();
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
                browser.navigate(target.clone(), window, cx);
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
            let icon = if folder.is_repository {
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
                    .label("Show hidden folders")
                    .checked(self.show_hidden)
                    .on_click(cx.listener(|browser, checked: &bool, window, cx| {
                        browser.toggle_hidden(*checked, window, cx);
                    })),
            )
    }
}

fn list_folders(directory: &Path, show_hidden: bool) -> Vec<FolderEntry> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut folders: Vec<FolderEntry> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| {
            let path = entry.path();
            FolderEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_repository: path.join(GIT_DIRECTORY).exists(),
                path,
            }
        })
        .filter(|folder| show_hidden || !folder.name.starts_with('.'))
        .collect();
    folders.sort_by_cached_key(|folder| folder.name.to_lowercase());
    folders
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_sorted_and_marks_repositories() {
        let root = std::env::temp_dir().join(format!("gitrsui-folders-{}", std::process::id()));
        std::fs::create_dir_all(root.join("beta").join(GIT_DIRECTORY)).unwrap();
        std::fs::create_dir_all(root.join("Alpha")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("file.txt"), "").unwrap();

        let visible = list_folders(&root, false);
        let everything = list_folders(&root, true);
        std::fs::remove_dir_all(&root).unwrap();

        let names: Vec<&str> = visible.iter().map(|folder| folder.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta"]);
        assert!(!visible[0].is_repository);
        assert!(visible[1].is_repository);
        assert_eq!(everything.len(), 3);
    }
}
