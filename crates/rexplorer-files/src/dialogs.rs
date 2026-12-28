//! Small panels that ask something: a password, or how to compress.

use std::path::PathBuf;

use iced::widget::{column, opaque, pin, space, text};
use iced::{Element, Length, Size};
use rexplorer_ui::{ButtonVariant, GlassButton, Typography, glass_elevated, segmented, text_input};

use crate::app::{App, Message};
use crate::archive::Format;

pub const PASSWORD_ID: &str = "files-password";
pub const NAME_ID: &str = "files-archive-name";

/// Password asked before an extraction.
pub struct Unlock {
    pub archive: PathBuf,
    pub password: String,
    /// The last one was refused.
    pub is_wrong: bool,
}

/// Archive about to be created.
pub struct Compress {
    pub sources: Vec<PathBuf>,
    pub name: String,
    pub format: Format,
    pub password: String,
}

/// What the user does in these panels.
#[derive(Debug, Clone)]
pub enum Action {
    Name(String),
    Format(usize),
    Password(String),
    Submit,
}

pub fn unlock<'a>(app: &'a App, unlock: &'a Unlock, openness: f32) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let labels = app.text();
    let (detail, color) = if unlock.is_wrong {
        (labels.wrong_password.to_owned(), t.palette.danger)
    } else {
        let name = unlock.archive.file_name().unwrap_or_default();
        let name = rexplorer_ui::fit(&name.to_string_lossy(), Typography::BODY, 320.0);
        (name, t.palette.text_secondary)
    };
    let content = column![
        text(labels.protected)
            .size(16.0)
            .font(Typography::FONT_STRONG)
            .color(t.palette.text_primary),
        text(detail).size(Typography::BODY).color(color),
        space().height(4.0),
        password(app, labels.password, &unlock.password),
    ];
    panel(
        app,
        content,
        labels.extract,
        !unlock.password.is_empty(),
        196.0,
        openness,
    )
}

pub fn compress<'a>(app: &'a App, compress: &'a Compress, openness: f32) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let labels = app.text();
    let selected = Format::ALL
        .iter()
        .position(|format| *format == compress.format)
        .unwrap_or_default();
    let mut content = column![
        text(labels.compress)
            .size(16.0)
            .font(Typography::FONT_STRONG)
            .color(t.palette.text_primary),
        text_input(&app.on_panel, labels.name, &compress.name)
            .id(NAME_ID)
            .on_input_and_submit(
                |name| Message::Ask(Action::Name(name)),
                Message::Ask(Action::Submit)
            ),
        segmented(
            &app.on_panel,
            Format::ALL.map(|format| format.extension().to_uppercase()),
            selected,
            |index| Message::Ask(Action::Format(index))
        )
        .width(Length::Fill),
    ];
    if compress.format.has_password() {
        content = content.push(password(app, labels.password_optional, &compress.password));
    }
    panel(
        app,
        content.spacing(12.0),
        labels.compress,
        !compress.name.trim().is_empty(),
        248.0,
        openness,
    )
}

fn password<'a>(app: &'a App, hint: &str, value: &str) -> Element<'a, Message> {
    text_input(&app.on_panel, hint, value)
        .id(PASSWORD_ID)
        .secret()
        .on_input_and_submit(
            |password| Message::Ask(Action::Password(password)),
            Message::Ask(Action::Submit),
        )
        .into()
}

fn panel<'a>(
    app: &'a App,
    content: iced::widget::Column<'a, Message>,
    action: &'a str,
    is_ready: bool,
    height: f32,
    openness: f32,
) -> Element<'a, Message> {
    let t = &app.reading_glass;
    let choice = |label, variant, message| {
        GlassButton::new(&app.on_panel, text(label).size(Typography::BODY), variant)
            .padding([8.0, 16.0])
            .on_press_maybe(message)
            .into()
    };
    let size = Size::new(420.0, height);
    let window = app.window_size();
    let panel = glass_elevated(
        t,
        column![
            content.align_x(app.leading()),
            space().height(Length::Fill),
            app.line(vec![
                space::horizontal().into(),
                choice(
                    app.text().cancel,
                    ButtonVariant::Secondary,
                    Some(Message::CloseOverlay)
                ),
                choice(
                    action,
                    ButtonVariant::Primary,
                    is_ready.then_some(Message::Ask(Action::Submit))
                ),
            ])
            .spacing(8.0),
        ],
    )
    .padding([22.0, 24.0])
    .width(size.width)
    .height(size.height)
    .reveal(openness, 0.5);
    pin(opaque(panel))
        .x((window.width - size.width) * 0.5)
        .y((window.height - size.height) * 0.42)
        .into()
}
