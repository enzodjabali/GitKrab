use gpui_kit::Styled;
use gpui_kit::component::Disableable;

pub trait Clickable: Disableable + Styled + Sized {
    fn clickable_when(self, enabled: bool) -> Self {
        let control = self.disabled(!enabled);
        if enabled {
            control.cursor_pointer()
        } else {
            control
        }
    }
}

impl<T: Disableable + Styled> Clickable for T {}

#[cfg(test)]
mod tests {
    use gpui_kit::component::button::Button;
    use gpui_kit::component::checkbox::Checkbox;
    use gpui_kit::{CursorStyle, Styled};

    use super::Clickable;

    #[test]
    fn an_enabled_control_shows_the_pointer() {
        let mut button = Button::new("enabled").clickable_when(true);
        let mut checkbox = Checkbox::new("enabled").clickable_when(true);

        assert_eq!(button.style().mouse_cursor, Some(CursorStyle::PointingHand));
        assert_eq!(
            checkbox.style().mouse_cursor,
            Some(CursorStyle::PointingHand)
        );
    }

    #[test]
    fn a_disabled_control_keeps_the_arrow() {
        let mut button = Button::new("disabled").clickable_when(false);
        let mut checkbox = Checkbox::new("disabled").clickable_when(false);

        assert_eq!(button.style().mouse_cursor, None);
        assert_eq!(checkbox.style().mouse_cursor, None);
    }
}
