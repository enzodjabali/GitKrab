use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::{ParentElement, div};

pub fn confirm_footer(confirm_label: &'static str) -> DialogFooter {
    DialogFooter::new()
        .child(div().child(DialogClose::new().trigger(|button| button.label("Cancel"))))
        .child(div().child(
            DialogAction::new().child(Button::new("confirm").primary().label(confirm_label)),
        ))
}
