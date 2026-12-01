use std::time::Duration;

use gpui_kit::assets::IconName;

use crate::history::{RefLabel, RefLabelKind};

pub const OPEN_DELAY: Duration = Duration::from_millis(250);
pub const CLOSE_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelRow {
    pub index: usize,
    pub commit: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    Open,
    Close,
    Stop,
}

#[derive(Default)]
pub struct LabelList {
    shown: Option<LabelRow>,
    pointed: Option<LabelRow>,
    pressed: bool,
    over_list: bool,
    menu_is_open: bool,
}

impl LabelList {
    pub fn shown(&self) -> Option<&LabelRow> {
        self.shown.as_ref()
    }

    pub fn point_labels(&mut self, row: LabelRow, hovered: bool) -> Timer {
        let left = self
            .pointed
            .as_ref()
            .is_some_and(|pointed| pointed.index == row.index);
        if hovered || left {
            self.pointed = hovered.then_some(row);
            self.pressed = false;
        }
        self.timer()
    }

    pub fn press_labels(&mut self, pressed: bool) -> Timer {
        self.pressed = pressed;
        self.timer()
    }

    pub fn point_list(&mut self, hovered: bool) -> Timer {
        self.over_list = hovered;
        self.timer()
    }

    pub fn set_menu_open(&mut self, open: bool) -> Timer {
        self.menu_is_open = open;
        self.timer()
    }

    pub fn show_pointed(&mut self) {
        if self.pointed.is_some() && self.can_open() {
            self.shown = self.pointed.clone();
        }
    }

    pub fn close_unless_held(&mut self) {
        if !self.is_held() {
            self.shown = None;
        }
    }

    pub fn dismiss(&mut self) {
        *self = Self::default();
    }

    fn can_open(&self) -> bool {
        !self.menu_is_open && !self.pressed
    }

    fn is_held(&self) -> bool {
        self.over_list
            || self.menu_is_open
            || (self.pointed.is_some() && self.pointed == self.shown)
    }

    fn timer(&self) -> Timer {
        match &self.pointed {
            Some(row) if self.can_open() && self.shown.as_ref() != Some(row) => Timer::Open,
            _ if self.shown.is_some() && !self.is_held() => Timer::Close,
            _ => Timer::Stop,
        }
    }
}

pub fn trailing_icons(label: &RefLabel) -> Vec<IconName> {
    let kind = match label.kind {
        RefLabelKind::Tag => Some(IconName::Tag),
        RefLabelKind::Branch | RefLabelKind::DetachedHead if label.is_local => {
            Some(IconName::Laptop)
        }
        _ => None,
    };
    let remote = (!label.remotes.is_empty()).then_some(IconName::Cloud);
    kind.into_iter().chain(remote).collect()
}

pub fn remotes_tooltip(remotes: &[String]) -> String {
    match remotes {
        [] => String::new(),
        [remote] => format!("On {remote}"),
        [others @ .., last] => format!("On {} and {last}", others.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: usize) -> LabelRow {
        LabelRow {
            index,
            commit: format!("commit-{index}"),
        }
    }

    fn label(kind: RefLabelKind, is_current: bool, remotes: &[&str]) -> RefLabel {
        RefLabel {
            name: "name".to_string(),
            kind,
            is_current,
            is_local: kind != RefLabelKind::RemoteBranch,
            remotes: remotes.iter().map(|remote| remote.to_string()).collect(),
        }
    }

    fn shown_after_pointing(index: usize) -> LabelList {
        let mut list = LabelList::default();
        assert_eq!(list.point_labels(row(index), true), Timer::Open);
        list.show_pointed();
        list
    }

    #[test]
    fn opens_after_a_delay_over_the_labels_and_closes_after_the_pointer_leaves() {
        let mut list = shown_after_pointing(3);

        assert_eq!(list.shown(), Some(&row(3)));
        assert_eq!(list.point_labels(row(3), false), Timer::Close);
        list.close_unless_held();
        assert_eq!(list.shown(), None);
    }

    #[test]
    fn leaving_the_labels_before_the_delay_opens_nothing() {
        let mut list = LabelList::default();

        assert_eq!(list.point_labels(row(3), true), Timer::Open);
        assert_eq!(list.point_labels(row(3), false), Timer::Stop);
        list.show_pointed();
        assert_eq!(list.shown(), None);
    }

    #[test]
    fn a_press_on_the_labels_holds_the_list_back_until_the_button_is_released() {
        let mut list = LabelList::default();

        assert_eq!(list.point_labels(row(3), true), Timer::Open);
        assert_eq!(list.press_labels(true), Timer::Stop);
        list.show_pointed();
        assert_eq!(list.shown(), None);
        assert_eq!(list.press_labels(false), Timer::Open);
        list.show_pointed();
        assert_eq!(list.shown(), Some(&row(3)));
    }

    #[test]
    fn leaving_the_labels_with_a_button_down_forgets_the_press() {
        let mut list = LabelList::default();
        list.point_labels(row(3), true);
        list.press_labels(true);

        assert_eq!(list.point_labels(row(3), false), Timer::Stop);
        assert_eq!(list.point_labels(row(3), true), Timer::Open);
    }

    #[test]
    fn a_press_on_other_labels_lets_the_shown_list_close() {
        let mut list = shown_after_pointing(3);

        assert_eq!(list.point_labels(row(3), false), Timer::Close);
        assert_eq!(list.point_labels(row(7), true), Timer::Open);
        assert_eq!(list.press_labels(true), Timer::Close);
        list.close_unless_held();
        assert_eq!(list.shown(), None);
    }

    #[test]
    fn stays_open_while_the_pointer_is_over_the_labels_or_the_list() {
        let mut list = shown_after_pointing(3);

        assert_eq!(list.point_list(true), Timer::Stop);
        assert_eq!(list.point_labels(row(3), false), Timer::Stop);
        list.close_unless_held();
        assert_eq!(list.shown(), Some(&row(3)));
        assert_eq!(list.point_labels(row(3), true), Timer::Stop);
        assert_eq!(list.point_list(false), Timer::Stop);
        assert_eq!(list.point_labels(row(3), false), Timer::Close);
    }

    #[test]
    fn a_pointer_that_comes_back_before_the_delay_keeps_the_list_open() {
        let mut list = shown_after_pointing(3);

        assert_eq!(list.point_labels(row(3), false), Timer::Close);
        assert_eq!(list.point_labels(row(3), true), Timer::Stop);
        list.close_unless_held();
        assert_eq!(list.shown(), Some(&row(3)));
    }

    #[test]
    fn leaving_a_row_that_now_holds_another_commit_still_closes_the_list() {
        let mut list = shown_after_pointing(3);
        let replaced = LabelRow {
            index: 3,
            commit: "reloaded".to_string(),
        };

        assert_eq!(list.point_labels(replaced, false), Timer::Close);
        list.close_unless_held();
        assert_eq!(list.shown(), None);
    }

    #[test]
    fn stays_open_while_a_menu_opened_from_it_is_open() {
        let mut list = shown_after_pointing(3);
        list.point_list(true);

        assert_eq!(list.set_menu_open(true), Timer::Stop);
        assert_eq!(list.point_list(false), Timer::Stop);
        assert_eq!(list.point_labels(row(5), true), Timer::Stop);
        list.show_pointed();
        list.close_unless_held();
        assert_eq!(list.shown(), Some(&row(3)));
        assert_eq!(list.point_labels(row(5), false), Timer::Stop);
        assert_eq!(list.set_menu_open(false), Timer::Close);
        list.close_unless_held();
        assert_eq!(list.shown(), None);
    }

    #[test]
    fn pointing_at_the_labels_of_another_commit_shows_them_after_the_delay() {
        let mut list = shown_after_pointing(3);

        assert_eq!(list.point_labels(row(3), false), Timer::Close);
        assert_eq!(list.point_labels(row(7), true), Timer::Open);
        list.show_pointed();
        assert_eq!(list.shown(), Some(&row(7)));
        assert_eq!(list.point_labels(row(7), false), Timer::Close);
    }

    #[test]
    fn dismissing_closes_the_list_until_the_pointer_comes_back() {
        let mut list = shown_after_pointing(3);
        list.point_list(true);

        list.dismiss();
        assert_eq!(list.shown(), None);
        assert_eq!(list.point_list(false), Timer::Stop);
        assert_eq!(list.point_labels(row(3), false), Timer::Stop);
        assert_eq!(list.point_labels(row(3), true), Timer::Open);
    }

    #[test]
    fn each_label_shows_where_its_reference_lives() {
        assert_eq!(
            trailing_icons(&label(RefLabelKind::Branch, true, &["origin"])),
            vec![IconName::Laptop, IconName::Cloud]
        );
        assert_eq!(
            trailing_icons(&label(RefLabelKind::Branch, false, &[])),
            vec![IconName::Laptop]
        );
        assert_eq!(
            trailing_icons(&label(RefLabelKind::RemoteBranch, false, &["origin"])),
            vec![IconName::Cloud]
        );
        assert_eq!(
            trailing_icons(&label(RefLabelKind::Tag, false, &[])),
            vec![IconName::Tag]
        );
        assert_eq!(
            trailing_icons(&label(RefLabelKind::DetachedHead, true, &[])),
            vec![IconName::Laptop]
        );
    }

    #[test]
    fn the_remote_icon_names_every_remote_that_holds_the_branch() {
        let remotes = |names: &[&str]| {
            remotes_tooltip(
                &names
                    .iter()
                    .map(|name| name.to_string())
                    .collect::<Vec<_>>(),
            )
        };

        assert_eq!(remotes(&["origin"]), "On origin");
        assert_eq!(remotes(&["backup", "origin"]), "On backup and origin");
        assert_eq!(
            remotes(&["backup", "origin", "upstream"]),
            "On backup, origin and upstream"
        );
    }
}
