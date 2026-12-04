use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, Focusable, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Task, Window, div, px,
};

use crate::avatars::{AvatarChange, IMAGE_EXTENSIONS, read_avatar_file};
use crate::settings::{Profile, ProfileDraft};
use crate::theme::Palette;
use crate::ui::avatar::Avatar;
use crate::ui::folder_browser::pick_file;
use crate::ui::spinner::SpinnerLabel;

const AVATAR_PREVIEW_DIAMETER: f32 = 56.;
const AVATAR_HINT: &str = "PNG, JPEG, GIF, WebP or BMP";

pub struct ProfileSubmitted(pub ProfileDraft, pub AvatarChange);

pub struct ProfileForm {
    name: Entity<InputState>,
    git_name: Entity<InputState>,
    git_email: Entity<InputState>,
    saved_avatar: Option<String>,
    avatar: AvatarChange,
    reading_avatar: Option<Task<()>>,
    avatar_error: Option<SharedString>,
    error: Option<SharedString>,
    submit_on_enter: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProfileSubmitted> for ProfileForm {}

impl ProfileForm {
    pub fn new(profile: Option<&Profile>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = Self::input("Work", profile.map(|profile| &profile.name), window, cx);
        let git_name = Self::input(
            "Ada Lovelace",
            profile.map(|profile| &profile.git_name),
            window,
            cx,
        );
        let git_email = Self::input(
            "ada@example.com",
            profile.map(|profile| &profile.git_email),
            window,
            cx,
        );
        let mut subscriptions: Vec<Subscription> = [&name, &git_name, &git_email]
            .into_iter()
            .map(|input| cx.subscribe(input, Self::on_input_event))
            .collect();
        subscriptions.push(cx.on_release(|form, cx| form.discard_preview(cx)));
        Self {
            name,
            git_name,
            git_email,
            saved_avatar: profile.and_then(|profile| profile.avatar.clone()),
            avatar: AvatarChange::Keep,
            reading_avatar: None,
            avatar_error: None,
            error: None,
            submit_on_enter: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn submit_on_enter(mut self) -> Self {
        self.submit_on_enter = true;
        self
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.focus_handle(cx).focus(window, cx);
    }

    pub fn validated_draft(&mut self, cx: &mut Context<Self>) -> Option<ProfileDraft> {
        let draft = ProfileDraft {
            name: self.name.read(cx).value().to_string(),
            git_name: self.git_name.read(cx).value().to_string(),
            git_email: self.git_email.read(cx).value().to_string(),
        };
        self.error = draft.validate().err().map(SharedString::from);
        cx.notify();
        self.error.is_none().then_some(draft)
    }

    pub fn submission(&mut self, cx: &mut Context<Self>) -> Option<(ProfileDraft, AvatarChange)> {
        let draft = self.validated_draft(cx)?;
        Some((draft, self.avatar.clone()))
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some((draft, avatar)) = self.submission(cx) {
            cx.emit(ProfileSubmitted(draft, avatar));
        }
    }

    pub fn choose_avatar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.entity().downgrade();
        pick_file(&IMAGE_EXTENSIONS, window, cx, move |path, _, cx| {
            form.update(cx, |form, cx| form.read_avatar(path, cx)).ok();
        });
    }

    pub fn read_avatar(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.avatar_error = None;
        let reading = cx.background_spawn(async move { read_avatar_file(&path) });
        self.reading_avatar = Some(cx.spawn(async move |form, cx| {
            let read = reading.await;
            form.update(cx, |form, cx| {
                match read {
                    Ok(avatar) => {
                        form.discard_preview(cx);
                        form.avatar = AvatarChange::Replace(avatar);
                    }
                    Err(error) => form.avatar_error = Some(error.into()),
                }
                form.reading_avatar = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn remove_avatar(&mut self, cx: &mut Context<Self>) {
        self.reading_avatar = None;
        self.avatar_error = None;
        self.discard_preview(cx);
        self.avatar = AvatarChange::Remove;
        cx.notify();
    }

    fn discard_preview(&mut self, cx: &mut App) {
        if let AvatarChange::Replace(avatar) = std::mem::take(&mut self.avatar) {
            avatar.discard(cx);
        }
    }

    fn has_avatar(&self) -> bool {
        match &self.avatar {
            AvatarChange::Keep => self.saved_avatar.is_some(),
            AvatarChange::Remove => false,
            AvatarChange::Replace(_) => true,
        }
    }

    fn input(
        placeholder: &'static str,
        value: Option<&String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        cx.new(|cx| {
            let state = InputState::new(window, cx).placeholder(placeholder);
            match value {
                Some(value) => state.default_value(value.clone()),
                None => state,
            }
        })
    }

    fn on_input_event(
        &mut self,
        _input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter { .. } if self.submit_on_enter => self.submit(cx),
            InputEvent::Change => {
                self.error = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn render_avatar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = Palette::of(cx);
        let email = self.git_email.read(cx).value().to_string();
        let preview = Avatar::new(email).diameter(px(AVATAR_PREVIEW_DIAMETER));
        let preview = match &self.avatar {
            AvatarChange::Keep => preview.profile_file(self.saved_avatar.clone()),
            AvatarChange::Remove => preview.image(None),
            AvatarChange::Replace(avatar) => preview.image(Some(
                avatar.images.for_diameter(AVATAR_PREVIEW_DIAMETER).clone(),
            )),
        };
        let reading = self.reading_avatar.is_some();
        let (hint, hint_color) = match &self.avatar_error {
            Some(error) => (error.clone(), palette.danger),
            None => (SharedString::from(AVATAR_HINT), palette.text_muted),
        };
        h_flex().gap_3().child(preview).child(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("choose-avatar")
                                .cursor_pointer()
                                .small()
                                .label_spinning("Choose image...", reading, Size::Small)
                                .when(reading, |button| button.opacity(0.8))
                                .on_click(cx.listener(|form, _, window, cx| {
                                    if form.reading_avatar.is_none() {
                                        form.choose_avatar(window, cx);
                                    }
                                })),
                        )
                        .when(self.has_avatar(), |row| {
                            row.child(
                                Button::new("remove-avatar")
                                    .cursor_pointer()
                                    .small()
                                    .ghost()
                                    .label("Remove")
                                    .on_click(cx.listener(|form, _, _, cx| {
                                        form.remove_avatar(cx);
                                    })),
                            )
                        }),
                )
                .child(div().text_xs().text_color(hint_color).child(hint)),
        )
    }
}

impl Render for ProfileForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let avatar = self.render_avatar(cx);
        v_flex()
            .gap_3()
            .child(
                v_form()
                    .child(field().label("Avatar").child(avatar))
                    .child(field().label("Profile name").child(Input::new(&self.name)))
                    .child(
                        field()
                            .label("Name for your commits")
                            .child(Input::new(&self.git_name)),
                    )
                    .child(
                        field()
                            .label("Email for your commits")
                            .child(Input::new(&self.git_email)),
                    ),
            )
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(palette.danger).child(error)),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AnyWindowHandle, RenderImage, TestAppContext, WindowOptions};
    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::{theme, ui};

    struct Host {
        form: Option<Entity<ProfileForm>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children(self.form.clone())
        }
    }

    fn choose(
        form: &Entity<ProfileForm>,
        directory: &Path,
        shade: u8,
        cx: &mut TestAppContext,
    ) -> Arc<RenderImage> {
        let path = directory.join(format!("picture-{shade}.png"));
        RgbaImage::from_pixel(64, 64, Rgba([shade, 0, 0, 255]))
            .save(&path)
            .unwrap();
        form.update(cx, |form, cx| form.read_avatar(path, cx));
        cx.run_until_parked();
        form.read_with(cx, |form, _| match &form.avatar {
            AvatarChange::Replace(avatar) => {
                avatar.images.for_diameter(AVATAR_PREVIEW_DIAMETER).clone()
            }
            AvatarChange::Keep | AvatarChange::Remove => panic!("the chosen image is not shown"),
        })
    }

    fn in_atlas_after_a_frame(
        handle: AnyWindowHandle,
        image: &RenderImage,
        cx: &mut TestAppContext,
    ) -> bool {
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, _| window.has_image_atlas_entry(image))
            .unwrap()
    }

    #[gpui_kit::test]
    fn releases_the_previews_it_no_longer_shows(cx: &mut TestAppContext) {
        let directory =
            std::env::temp_dir().join(format!("gitkrab-avatar-preview-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let (handle, host) = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let form = cx.new(|cx| ProfileForm::new(None, window, cx));
                cx.new(|_| Host { form: Some(form) })
            })
            .unwrap()
        });
        let form = host.read_with(cx, |host, _| host.form.clone()).unwrap();

        let first = choose(&form, &directory, 10, cx);
        assert!(in_atlas_after_a_frame(handle, &first, cx));
        let second = choose(&form, &directory, 20, cx);
        assert!(in_atlas_after_a_frame(handle, &second, cx));
        assert!(!in_atlas_after_a_frame(handle, &first, cx));

        cx.update_window(handle, |_, _, cx| {
            form.update(cx, |form, cx| form.remove_avatar(cx));
        })
        .unwrap();
        assert!(!in_atlas_after_a_frame(handle, &second, cx));

        let third = choose(&form, &directory, 30, cx);
        assert!(in_atlas_after_a_frame(handle, &third, cx));
        drop(form);
        host.update(cx, |host, cx| {
            host.form = None;
            cx.notify();
        });
        assert!(!in_atlas_after_a_frame(handle, &third, cx));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[gpui_kit::test]
    fn reading_an_image_asks_for_no_frames(cx: &mut TestAppContext) {
        let (handle, host) = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let form = cx.new(|cx| ProfileForm::new(None, window, cx));
                cx.new(|_| Host { form: Some(form) })
            })
            .unwrap()
        });
        let form = host.read_with(cx, |host, _| host.form.clone()).unwrap();
        form.update(cx, |form, cx| {
            form.reading_avatar = Some(cx.spawn(async |_, _| std::future::pending().await));
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();

        let requested: usize = (0..10)
            .map(|_| {
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(100));
                let requested = cx
                    .update_window(handle, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap();
                cx.run_until_parked();
                requested
            })
            .sum();
        assert_eq!(requested, 0);
    }
}
