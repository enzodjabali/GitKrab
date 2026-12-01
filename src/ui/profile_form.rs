use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::v_flex;
use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, Focusable, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div,
};

use crate::settings::{Profile, ProfileDraft};
use crate::theme::Palette;

pub struct ProfileSubmitted(pub ProfileDraft);

pub struct ProfileForm {
    name: Entity<InputState>,
    git_name: Entity<InputState>,
    git_email: Entity<InputState>,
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
        let subscriptions = [&name, &git_name, &git_email]
            .into_iter()
            .map(|input| cx.subscribe(input, Self::on_input_event))
            .collect();
        Self {
            name,
            git_name,
            git_email,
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

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.validated_draft(cx) {
            cx.emit(ProfileSubmitted(draft));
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
            InputEvent::Change if self.error.is_some() => {
                self.error = None;
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Render for ProfileForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        v_flex()
            .gap_3()
            .child(
                v_form()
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
