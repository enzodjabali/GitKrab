use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, Hsla, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::theme::Palette;
use crate::ui::dialog::{TitleWithClose, open_dialog};
use crate::ui::repository::store::RepositoryStore;

const DIALOG_WIDTH: f32 = 460.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedReference {
    pub name: String,
    pub reference: String,
    pub is_local_branch: bool,
}

impl DraggedReference {
    fn can_merge_into(&self, target: &DraggedReference) -> bool {
        self != target && target.is_local_branch
    }

    fn can_rebase_onto(&self, target: &DraggedReference) -> bool {
        self != target && self.is_local_branch
    }

    fn can_drop_on(&self, target: &DraggedReference) -> bool {
        self.can_merge_into(target) || self.can_rebase_onto(target)
    }
}

impl Render for DraggedReference {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        h_flex()
            .h(px(24.))
            .px_2()
            .gap_1()
            .rounded_sm()
            .bg(palette.segment)
            .text_sm()
            .text_color(palette.text_strong)
            .child(Icon::new(IconName::GitBranch).xsmall())
            .child(self.name.clone())
    }
}

pub fn with_reference_drop(
    element: Stateful<Div>,
    store: &Entity<RepositoryStore>,
    reference: DraggedReference,
    drop_color: Hsla,
) -> Stateful<Div> {
    let store = store.clone();
    let reference = Rc::new(reference);
    let hovered = reference.clone();
    let target = reference.clone();
    element
        .on_drag(reference, |dragged, _, _, cx| {
            cx.new(|_| DraggedReference::clone(dragged))
        })
        .drag_over::<Rc<DraggedReference>>(move |style, dragged, _, _| {
            if dragged.can_drop_on(&hovered) {
                style.bg(drop_color)
            } else {
                style
            }
        })
        .on_drop(move |dragged: &Rc<DraggedReference>, window, cx| {
            if dragged.can_drop_on(&target) {
                let source = DraggedReference::clone(dragged);
                let target = DraggedReference::clone(&target);
                open_drop_dialog(store.clone(), source, target, window, cx);
            }
        })
}

fn open_drop_dialog(
    store: Entity<RepositoryStore>,
    source: DraggedReference,
    target: DraggedReference,
    window: &mut Window,
    cx: &mut App,
) {
    open_dialog(window, cx, move |dialog, _, cx| {
        let palette = Palette::of(cx);
        let title: SharedString = format!("{} onto {}", source.name, target.name).into();
        let merge = source.can_merge_into(&target).then(|| {
            let store = store.clone();
            let merged = source.reference.clone();
            let into = target.name.clone();
            choice(
                "merge-dropped",
                IconName::GitMerge,
                format!("Merge {} into {}", source.name, target.name),
                move |cx| {
                    let (into, merged) = (into.clone(), merged.clone());
                    store.update(cx, |store, cx| store.merge_into(into, merged, cx));
                },
            )
        });
        let rebase = source.can_rebase_onto(&target).then(|| {
            let store = store.clone();
            let rebased = source.name.clone();
            let onto = target.reference.clone();
            choice(
                "rebase-dropped",
                IconName::GitPullRequestArrow,
                format!("Rebase {} onto {}", source.name, target.name),
                move |cx| {
                    let (rebased, onto) = (rebased.clone(), onto.clone());
                    store.update(cx, |store, cx| store.rebase_branch(rebased, onto, cx));
                },
            )
        });
        dialog
            .title_with_close(title)
            .width(px(DIALOG_WIDTH))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text_muted)
                            .child("Choose what to do with these two references."),
                    )
                    .children(merge)
                    .children(rebase),
            )
            .footer(
                DialogFooter::new().child(
                    Button::new("cancel-drop")
                        .cursor_pointer()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

fn choice(
    id: &'static str,
    icon: IconName,
    label: String,
    on_click: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    Button::new(id)
        .cursor_pointer()
        .outline()
        .w_full()
        .justify_start()
        .icon(icon)
        .label(label)
        .on_click(move |_, window, cx| {
            on_click(cx);
            window.close_dialog(cx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(name: &str, is_local_branch: bool) -> DraggedReference {
        DraggedReference {
            name: name.to_string(),
            reference: format!("refs/{name}"),
            is_local_branch,
        }
    }

    #[test]
    fn merges_into_local_branches_and_rebases_local_branches() {
        let feature = reference("feature", true);
        let main = reference("main", true);
        let remote = reference("origin/main", false);
        let tag = reference("1.0.0", false);

        assert!(feature.can_merge_into(&main));
        assert!(feature.can_rebase_onto(&main));
        assert!(remote.can_merge_into(&main));
        assert!(!remote.can_rebase_onto(&main));
        assert!(feature.can_rebase_onto(&remote));
        assert!(!feature.can_merge_into(&remote));
        assert!(!tag.can_drop_on(&remote));
        assert!(!main.can_drop_on(&main));
    }
}
