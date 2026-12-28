//! Content of each page.

use iced::widget::{Row, button, column, container, image, space, svg, text};
use iced::{Border, Color, Element, Length, Theme};
use rexplorer_core::config::ThemeMode;
use rexplorer_core::context_menu::ContextMenuMode;
use rexplorer_core::desktop::screens::Screen;
use rexplorer_core::desktop::sound::Device;
use rexplorer_core::desktop::status::Volume;
use rexplorer_core::desktop::wifi::{Network, Protection, Wifi};
use rexplorer_core::dwm::CornerPreference;
use rexplorer_core::i18n::Language;
use rexplorer_core::ipc::Target;
use rexplorer_core::service::{ServiceState, TargetChoice};
use rexplorer_core::startup::StartupApp;
use rexplorer_core::window_frames::RgbColor;
use rexplorer_core::windows_settings::Value;
use rexplorer_ui::tokens::{rgb_to_color, with_alpha};
use rexplorer_ui::{
    ButtonVariant, Icon, MapScreen, Typography, fit, screen_map, segmented, slider, spinner,
    toggler,
};

use crate::app::{App, Choice, HOME, LOGO, Message, ORIENTATION, PictureOf};
use crate::catalogue::{CATALOGUE, Page};
use crate::place::{Own, Place};
use crate::rows;
use crate::system::{Action, Setting, THUMBNAIL};
use crate::view::{
    avatar, card, cards, colored, fold, glyph, heading, hint, line_to, line_with_control, picture,
    row, row_with_icon, select, small_button, switch, tile, under, value,
};
use crate::words::known;

const SLIDER: f32 = 230.0;
/// Colors offered next to the one of Rexplorer.
const ACCENTS: [u32; 6] = [
    0x30_B0C7, 0x34_A853, 0xF2_A33A, 0xF0_6A3C, 0xE5_4B5E, 0x8E_8E93,
];
/// Where bugs are reported.
const ISSUES: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues");
const LOGON: &[Target] = &[Target::Logon, Target::Lock];
const WINDOWS: &[Target] = &[Target::Dwm];

pub fn view(app: &App) -> Element<'_, Message> {
    match app.place {
        Place::Home => home(app),
        Place::Tab(tab) => rows::tab(app, tab),
        Place::Page(page) => {
            let page = &CATALOGUE.pages[page];
            let mut all = match page.name {
                "PCSystemDisplay" => display(app),
                "Audio" => sound(app),
                "Wifi" => network(app),
                "PersonalizeBackground" => vec![card(app, vec![wallpapers(app)])],
                "AccountsPicture" => account(app),
                "AppsStartup" => startup(app),
                _ => Vec::new(),
            };
            all.extend(rows::page(app, page, all.is_empty()));
            // Past that, nothing more will come.
            let loading = app.loading.filter(|since| since.elapsed().as_secs() < 20);
            all.extend(loading.map(|since| {
                container(spinner(&app.tokens, since))
                    .center_x(Length::Fill)
                    .padding(6.0)
                    .into()
            }));
            cards(app, all)
        }
        Place::Rexplorer => {
            let line = |own: Own| {
                let icon = glyph(own.icon(), 18.0, app.tokens.palette.accent_top);
                let title = own.title(app.strings()).to_owned();
                card(
                    app,
                    vec![line_to(
                        app,
                        icon,
                        title,
                        None,
                        Message::Go(Place::Own(own)),
                    )],
                )
            };
            rows::list(app, Own::ALL.map(line).into())
        }
        Place::Own(Own::Look) => appearance(app),
        Place::Own(Own::Desktop) => desktop(app),
        Place::Own(Own::Service) => rexplorer(app),
        Place::Own(Own::About) => about(app),
    }
}

/// This PC, on top of the first pages.
pub fn banner(app: &App) -> Option<Element<'_, Message>> {
    let p = app.tokens.palette;
    let about = app.about.as_ref()?;
    let names = column![
        text(about.pc_name.as_str())
            .size(Typography::TITLE)
            .font(Typography::FONT_STRONG)
            .color(p.text_primary),
        text(about.version.as_str())
            .size(Typography::CAPTION)
            .color(p.text_secondary),
    ]
    .spacing(2.0)
    .align_x(app.leading());
    let logo = svg(svg::Handle::from_memory(LOGO)).width(58.0).height(58.0);
    Some(
        container(app.line(vec![logo.into(), names.into()]).spacing(16.0))
            .padding([4.0, 6.0])
            .into(),
    )
}

/// What is changed most often, as on the first page of Windows.
fn home(app: &App) -> Element<'_, Message> {
    let own = app.text();
    let title = |place: Place| place.title(&app.words, app.strings()).unwrap_or_default();
    let to = |tab: &str, page: Option<&str>| {
        let place = match page {
            Some(page) => Place::Page(CATALOGUE.page(page).unwrap_or_default()),
            None => Place::Tab(CATALOGUE.tab(tab).unwrap_or_default()).direct(),
        };
        let picture = Place::Tab(CATALOGUE.tab(tab).unwrap_or_default());
        (place, tile(app, picture, 26.0))
    };
    let mut all = Vec::new();
    all.extend(banner(app));
    let mut quick = Vec::new();
    let (place, picture) = to("System", Some("PCSystemDisplay"));
    quick.push(line_to(
        app,
        picture,
        title(place),
        None,
        Message::Go(place),
    ));
    let (place, _) = to("System", Some("Audio"));
    let picture = colored('\u{e767}', 0xF0_4F6E, app, 26.0);
    quick.push(line_to(
        app,
        picture,
        title(place),
        None,
        Message::Go(place),
    ));
    let (place, picture) = to("Network", Some("Wifi"));
    let network = app
        .connection
        .as_ref()
        .and_then(|connection| connection.network.name.clone());
    quick.push(line_to(
        app,
        picture,
        title(place),
        network,
        Message::Go(place),
    ));
    let shown = |id: &str| app.shown.as_ref()?.get(id);
    if let Some(bluetooth) = shown(HOME[0]) {
        let (place, picture) = to("Devices", Some("DevicesSettings"));
        let is_on = bluetooth.value == Value::Bool(true);
        let handle = bluetooth.handle;
        let control = toggler(&app.on_panel, is_on)
            .on_toggle(move |on| Message::SetWindows(handle, Value::Bool(on)));
        let name = app.words.get(known::BLUETOOTH).unwrap_or("Bluetooth");
        quick.push(row_with_icon(
            app,
            button(picture)
                .padding(0.0)
                .on_press(Message::Go(place))
                .style(|_: &Theme, _| button::Style::default())
                .into(),
            name,
            None,
            control,
        ));
    }
    all.push(card(app, quick));
    let (place, picture) = to("Update", None);
    let state = shown(HOME[1])
        .map(|state| state.label.clone())
        .filter(|state| !state.is_empty());
    all.push(card(
        app,
        vec![line_to(
            app,
            picture,
            title(place),
            state,
            Message::Go(place),
        )],
    ));
    all.push(heading(app, own.wallpaper));
    all.push(card(app, vec![wallpapers(app)]));
    cards(app, all)
}

/// Screens, as Windows shows them: where they stand, their light, then what they display.
fn display(app: &App) -> Vec<Element<'_, Message>> {
    let mut all = Vec::new();
    let Some(page) = CATALOGUE.page("PCSystemDisplay") else {
        return all;
    };
    let page = &CATALOGUE.pages[page];
    if app.screens.len() > 1 {
        if let Some(sentence) = app.words.get(known::PICK_SCREEN) {
            all.push(hint(app, sentence));
        }
        all.push(card(app, vec![screens(app)]));
    }
    let several = several_screens(app, page);
    if !several.is_empty() {
        all.push(card(app, several));
    }
    let light = light(app, page);
    if !light.is_empty() {
        all.extend(app.words.get(known::LIGHT).map(|title| heading(app, title)));
        all.push(rows::list(app, light));
    }
    if let Some((index, screen)) = app.screen() {
        let title = app.words.get(known::LAYOUT).unwrap_or(app.text().screen);
        all.push(heading(app, title));
        all.push(rows::list(app, layout(app, index, screen)));
    }
    all
}

/// Map of the screens, and what can be done with all of them.
fn screens(app: &App) -> Element<'_, Message> {
    let picked = app.screen().map(|(index, _)| index);
    let tiles = app.screens.iter().zip(app.areas()).enumerate();
    #[allow(clippy::cast_precision_loss)] // Pixels of a desktop.
    let tiles = tiles.map(|(index, (screen, area))| MapScreen {
        label: screen.number.to_string(),
        name: screen.name.clone().unwrap_or_default(),
        area: iced::Rectangle {
            x: area.x as f32,
            y: area.y as f32,
            width: area.width as f32,
            height: area.height as f32,
        },
        is_selected: picked == Some(index),
    });
    let map = screen_map(
        &app.on_panel,
        tiles.collect(),
        Message::PickScreen,
        Message::DropScreen,
    );
    let button = |name: &str, variant, message| {
        let name = app.words.get(name)?;
        Some(small_button(app, name, variant, Some(message)))
    };
    let mut line = Vec::new();
    if app.arranged.is_some() {
        line.extend(button(
            known::CANCEL,
            ButtonVariant::Secondary,
            Message::ForgetPlaces,
        ));
        line.extend(button(
            known::APPLY,
            ButtonVariant::Primary,
            Message::Arrange,
        ));
    } else {
        let identify = Message::Do(Action::Identify);
        line.extend(button(known::IDENTIFY, ButtonVariant::Secondary, identify));
        if let Some(mode) = shown(app, "SystemSettings_Display_Duplicate")
            && let Some(now) = mode.selected.and_then(|now| mode.choices.get(now))
        {
            line.push(select(app, now.clone(), Choice::Windows(mode.handle)));
        }
    }
    let line = container(app.line(line).spacing(8.0))
        .width(Length::Fill)
        .align_x(if app.language.is_right_to_left() {
            iced::Alignment::Start
        } else {
            iced::Alignment::End
        })
        .padding(8.0);
    column![map, line].into()
}

fn shown<'a>(app: &'a App, id: &str) -> Option<&'a rexplorer_core::windows_settings::Setting> {
    app.shown.as_ref()?.get(id)
}

fn several_screens<'a>(app: &'a App, page: &'a Page) -> Vec<Element<'a, Message>> {
    const KEY: u64 = u64::MAX;
    let mut lines = Vec::new();
    if app.screens.len() > 1
        && let Some((_, screen)) = app.screen()
    {
        let places = app.screens.iter().map(|screen| {
            let area = screen.area;
            (screen.device.clone(), area.x, area.y)
        });
        let action = Action::Arrange(places.collect(), screen.device.clone());
        // The main screen only stops being it for another one.
        let control = toggler(&app.on_panel, screen.is_primary)
            .on_toggle_maybe((!screen.is_primary).then_some(move |_| Message::Do(action.clone())));
        let name = screen.name.as_deref();
        lines.push(row(app, app.text().main_screen, name, control));
    }
    lines.extend(
        [
            "SystemSettings_Display_MultiDisplay_RWTest",
            "SystemSettings_Display_MultiDisplay_MWTest",
            "SystemSettings_Display_MultiDisplay_CursorDeadzoneJumping",
            "SystemSettings_Display_Detect",
            "SystemSettings_Display_ConnectWireless",
        ]
        .into_iter()
        .filter_map(|id| rows::one(app, page, id)),
    );
    let Some(title) = app.words.get(known::SCREENS).filter(|_| !lines.is_empty()) else {
        return Vec::new();
    };
    let detail = app.words.get(known::SCREENS_DETAIL).map(ToOwned::to_owned);
    fold(
        app,
        KEY,
        picture(app, '\u{ebc6}', false),
        title.to_owned(),
        detail,
        lines,
    )
}

/// Brightness and colors, one tile each.
fn light<'a>(app: &'a App, page: &'a Page) -> Vec<Element<'a, Message>> {
    let mut tiles = Vec::new();
    let mut brightness = Vec::new();
    if let Some(level) = app.brightness {
        let control = slider(&app.on_panel, 0.0..=1.0, level, Message::SetBrightness);
        brightness.push(row_with_icon(
            app,
            picture(app, '\u{e706}', false),
            app.strings().shell.brightness,
            app.words.get(known::BRIGHTNESS_DETAIL),
            control.width(SLIDER),
        ));
    }
    brightness.extend(
        [
            "SystemSettings_Display_IsAutoBrightnessEnabled",
            "SystemSettings_Display_CABCOptions",
        ]
        .into_iter()
        .filter_map(|id| rows::one(app, page, id))
        .map(|line| under(app, line)),
    );
    if !brightness.is_empty() {
        tiles.push(card(app, brightness));
    }
    // Page, setting that tells it applies here, and its name when it has another one.
    for (opened, id, name) in [
        (
            "PCSystemDisplayBlueLight",
            "SystemSettings_Display_BlueLight_AutomaticOnScheduleWithTime",
            None,
        ),
        (
            "PCSystemDisplayColorProfile",
            "SystemSettings_Display_ColorProfile",
            None,
        ),
        (
            "PCSystemDisplayAdvancedColor",
            "SystemSettings_Display_AdvancedColorSettings",
            Some(known::HDR),
        ),
    ] {
        let Some(setting) = shown(app, id) else {
            continue;
        };
        let Some(index) = CATALOGUE.page(opened) else {
            continue;
        };
        let name = match name {
            Some(name) => app.words.get(name),
            None => Some(setting.label.as_str()).filter(|label| !label.is_empty()),
        };
        let Some(name) = name else { continue };
        let entry = page.entries().find(|entry| entry.id == id);
        let detail = entry
            .and_then(|entry| entry.detail.as_ref())
            .and_then(|detail| app.words.get(detail));
        let icon = CATALOGUE.pages[index]
            .icon
            .map(|icon| picture(app, icon.letter, icon.is_from_settings));
        tiles.push(card(
            app,
            vec![line_with_control(
                app,
                icon,
                name.to_owned(),
                detail.map(ToOwned::to_owned),
                rows::switch_of(app, setting),
                Message::Enter(index, name.to_owned()),
            )],
        ));
    }
    tiles
}

/// What the picked screen displays, one tile each.
fn layout<'a>(app: &'a App, index: usize, screen: &'a Screen) -> Vec<Element<'a, Message>> {
    let own = app.text();
    let mode = screen.mode;
    let mut tiles = Vec::new();
    if let Some(scale) = &screen.scale {
        let control = select(app, format!("{} %", scale.current), Choice::Scale(index));
        let icon = picture(app, '\u{e740}', false);
        let line = match CATALOGUE.page("PCSystemDisplayAdvancedScaling") {
            Some(page) => line_with_control(
                app,
                Some(icon),
                own.scale.to_owned(),
                None,
                Some(control),
                Message::Enter(page, own.scale.to_owned()),
            ),
            None => row_with_icon(app, icon, own.scale, None, control),
        };
        tiles.push(card(app, vec![line]));
    }
    let size = format!("{} × {}", mode.width, mode.height);
    let line = |letter, name: &'a str, control| {
        let line = row_with_icon(app, picture(app, letter, false), name, None, control);
        card(app, vec![line])
    };
    let control = select(app, size, Choice::Resolution(index));
    tiles.push(line('\u{e9a6}', own.resolution, control));
    let turn = usize::try_from(mode.turn).unwrap_or_default();
    if let Some(setting) = shown(app, ORIENTATION)
        && let Some(now) = app.turns().get(turn)
    {
        let control = select(app, now.clone(), Choice::Turn(index));
        tiles.push(line('\u{e7ad}', setting.label.as_str(), control));
    }
    if let Some(lock) = shown(app, "SystemSettings_Display_IsRotationLocked")
        && let Some(control) = rows::switch_of(app, lock)
    {
        tiles.push(line('\u{e755}', lock.label.as_str(), control));
    }
    let control = select(app, format!("{} Hz", mode.hertz), Choice::Rate(index));
    tiles.push(line('\u{e7f4}', own.refresh_rate, control));
    tiles
}

/// The user, and how to change their picture.
fn account(app: &App) -> Vec<Element<'_, Message>> {
    const PICTURE: f32 = 96.0;
    let p = app.tokens.palette;
    let name = std::env::var("USERNAME").unwrap_or_default();
    let mut names = column![
        text(name)
            .size(Typography::TITLE)
            .font(Typography::FONT_STRONG)
            .color(p.text_primary)
    ]
    .spacing(2.0)
    .align_x(app.leading());
    if let Some(about) = &app.about {
        names = names.push(value(app, about.pc_name.as_str()));
    }
    let mut line: Vec<Element<'_, Message>> = Vec::new();
    line.extend(avatar(app, PICTURE));
    line.push(names.into());
    let mut all = vec![
        container(app.line(line).spacing(18.0))
            .padding([4.0, 6.0])
            .into(),
    ];
    let Some(page) = CATALOGUE.page("AccountsPicture") else {
        return all;
    };
    let page = &CATALOGUE.pages[page];
    let group = page.groups.iter().find_map(|group| group.title);
    all.extend(
        group
            .and_then(|title| app.words.get(title))
            .map(|title| heading(app, title)),
    );
    let rows = [
        (
            "SystemSettings_Personalize_AccountPictureCamera",
            '\u{e722}',
            Message::Do(Action::Open("microsoft.windows.camera:")),
        ),
        (
            "SystemSettings_Personalize_AccountPicturePicker",
            '\u{e8e5}',
            Message::PickPicture(PictureOf::Account),
        ),
    ];
    let rows = rows.into_iter().filter_map(|(id, letter, message)| {
        let entry = page.entries().find(|entry| entry.id == id)?;
        let name = app.words.get(entry.name.as_ref()?)?.to_owned();
        let detail = entry.detail.as_ref().and_then(|name| app.words.get(name));
        let detail = detail.map(ToOwned::to_owned);
        Some(line_to(
            app,
            picture(app, letter, false),
            name,
            detail,
            message,
        ))
    });
    all.push(card(app, rows.collect()));
    all
}

fn sound(app: &App) -> Vec<Element<'_, Message>> {
    let own = app.text();
    let Some(sound) = &app.sound else {
        return Vec::new();
    };
    vec![
        devices(
            app,
            &sound.outputs,
            own.output,
            own.no_output,
            Choice::Output,
        ),
        devices(app, &sound.inputs, own.input, own.no_input, Choice::Input),
    ]
}

fn devices<'a>(
    app: &'a App,
    devices: &'a [Device],
    label: &'static str,
    none: &'static str,
    choice: Choice,
) -> Element<'a, Message> {
    let Some(device) = devices.iter().find(|device| device.is_default) else {
        return hint(app, none);
    };
    // Names of sound cards can be longer than the window.
    let name = fit(&device.name, Typography::CAPTION, 330.0);
    let current = if devices.len() > 1 {
        select(app, name, choice)
    } else {
        value(app, name)
    };
    let mut rows = vec![row(app, label, None, current)];
    if let Some(volume) = device.volume {
        rows.push(row(
            app,
            app.strings().shell.volume,
            None,
            level(app, device, volume),
        ));
    }
    card(app, rows)
}

/// Mute button, then the level.
fn level<'a>(app: &App, device: &'a Device, volume: Volume) -> Element<'a, Message> {
    let p = app.tokens.palette;
    let icon = if volume.muted {
        Icon::Muted
    } else {
        Icon::Volume
    };
    let muted = Volume {
        muted: !volume.muted,
        ..volume
    };
    let mute = button(glyph(icon, 16.0, p.text_primary))
        .padding(4.0)
        .on_press(Message::SetVolume(device.id.clone(), muted))
        .style(|_: &Theme, _| button::Style::default());
    let shown = if volume.muted { 0.0 } else { volume.level };
    let id = device.id.clone();
    let level = slider(&app.on_panel, 0.0..=1.0, shown, move |level| {
        let muted = false;
        Message::SetVolume(id.clone(), Volume { level, muted })
    });
    Row::with_children([mute.into(), level.width(SLIDER).into()])
        .spacing(8.0)
        .align_y(iced::Alignment::Center)
        .into()
}

fn network(app: &App) -> Vec<Element<'_, Message>> {
    let own = app.text();
    let shell = &app.strings().shell;
    let Some(connection) = &app.connection else {
        return Vec::new();
    };
    let network = &connection.network;
    let state = match (&network.name, network.online) {
        (Some(name), true) => name.clone(),
        (None, true) => shell.connected.to_owned(),
        (_, false) => shell.offline.to_owned(),
    };
    let mut rows = vec![row(app, own.connection, None, value(app, state))];
    if let Some(address) = &connection.address {
        rows.push(row(app, own.address, None, value(app, address.as_str())));
    }
    let mut all = vec![card(app, rows)];

    let is_on = matches!(connection.wifi, Wifi::On(_) | Wifi::Hidden);
    if connection.wifi == Wifi::Absent {
        all.push(hint(app, own.no_wifi));
        return all;
    }
    all.push(card(
        app,
        vec![switch(app, own.wifi, None, is_on, |on| {
            Message::Do(Action::Wifi(on))
        })],
    ));
    match &connection.wifi {
        Wifi::Absent => {}
        Wifi::Off => all.push(hint(app, own.wifi_is_off)),
        Wifi::Hidden => all.push(card(
            app,
            vec![row(
                app,
                own.wifi_hidden.title,
                Some(own.wifi_hidden.detail),
                small_button(
                    app,
                    own.allow,
                    ButtonVariant::Primary,
                    CATALOGUE
                        .page("PrivacyLocation")
                        .map(|page| Message::Go(Place::Page(page))),
                ),
            )],
        )),
        Wifi::On(networks) if networks.is_empty() => all.push(hint(app, own.no_networks)),
        Wifi::On(networks) => {
            all.push(heading(app, own.networks));
            let rows = networks.iter().map(|one| network_row(app, one)).collect();
            all.push(card(app, rows));
        }
    }
    all
}

fn network_row<'a>(app: &'a App, network: &'a Network) -> Element<'a, Message> {
    let own = app.text();
    let p = app.tokens.palette;
    let is_joining = app
        .joining
        .as_ref()
        .is_some_and(|(name, _)| *name == network.name);
    let detail = if network.is_connected {
        app.strings().shell.connected
    } else if is_joining {
        own.connecting
    } else if network.profile.is_some() {
        own.known
    } else {
        match network.protection {
            Protection::Open => own.open_network,
            Protection::Other => own.company_network.title,
            _ => own.secured,
        }
    };
    let mut controls: Vec<Element<'a, Message>> = Vec::new();
    if let Some(profile) = &network.profile {
        controls.push(small_button(
            app,
            own.forget,
            ButtonVariant::Ghost,
            Some(Message::Do(Action::Forget(profile.clone()))),
        ));
    }
    if network.is_connected {
        controls.push(small_button(
            app,
            own.disconnect,
            ButtonVariant::Secondary,
            Some(Message::Do(Action::Disconnect)),
        ));
    } else {
        let join = match (&network.profile, network.protection) {
            (Some(profile), _) => Message::Do(Action::Connect(profile.clone())),
            (None, Protection::Open) => Message::Do(Action::Join(network.clone(), String::new())),
            // Windows knows how to ask for a name and a certificate.
            (None, Protection::Other) => Message::Do(Action::Open("ms-settings:network-wifi")),
            (None, _) => Message::AskPassword(network.clone()),
        };
        controls.push(small_button(
            app,
            own.connect,
            ButtonVariant::Secondary,
            app.joining.is_none().then_some(join),
        ));
    }
    // The weaker the signal, the paler the icon.
    #[allow(clippy::cast_precision_loss)] // A percentage.
    let strength = 0.35 + 0.65 * network.signal as f32 / 100.0;
    let color = if network.is_connected {
        p.accent_top
    } else {
        p.text_primary
    };
    row_with_icon(
        app,
        glyph(Icon::Network, 17.0, with_alpha(color, strength)),
        network.name.as_str(),
        Some(detail),
        app.line(controls).spacing(8.0),
    )
}

fn appearance(app: &App) -> Element<'_, Message> {
    let own = app.text();
    let settings = &app.settings;
    let themes = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];
    let corners = [
        CornerPreference::Round,
        CornerPreference::RoundSmall,
        CornerPreference::DoNotRound,
    ];
    let place = |found: Option<usize>| found.unwrap_or_default();
    let theme = segmented(
        &app.on_panel,
        [own.theme_windows, own.theme_light, own.theme_dark],
        place(themes.iter().position(|theme| *theme == settings.theme)),
        move |index| Message::Set(Setting::Theme(themes[index])),
    );
    let corner = segmented(
        &app.on_panel,
        [own.corners_round, own.corners_small, own.corners_square],
        place(
            corners
                .iter()
                .position(|one| *one == settings.glass.corners),
        ),
        move |index| Message::Set(Setting::Corners(corners[index])),
    );
    let language = settings
        .language
        .map_or(own.theme_windows, Language::native_name);
    cards(
        app,
        vec![card(
            app,
            vec![
                row(app, own.theme, None, theme),
                row(app, own.accent, None, accents(app)),
                row(app, own.corners, None, corner),
                switch(
                    app,
                    own.glass.title,
                    Some(own.glass.detail),
                    settings.glass.enabled,
                    |on| Message::Set(Setting::Glass(on)),
                ),
                row(
                    app,
                    own.language,
                    None,
                    select(app, language.to_owned(), Choice::Language),
                ),
            ],
        )],
    )
}

/// Dots of color, the chosen one with a ring.
fn accents(app: &App) -> Element<'_, Message> {
    const DOT: f32 = 20.0;
    let p = app.tokens.palette;
    let own = rexplorer_ui::Palette::for_theme(app.tokens.mode).accent_top;
    let current = app.settings.window_frames.accent_color;
    let choices = std::iter::once((None, own)).chain(ACCENTS.map(|hex| {
        let color = RgbColor::from_hex(hex);
        (Some(color), rgb_to_color(color))
    }));
    let dots = choices.map(|(accent, color)| {
        let ring = if accent == current {
            p.text_primary
        } else {
            Color::TRANSPARENT
        };
        button(space().width(DOT - 6.0).height(DOT - 6.0))
            .padding(3.0)
            .on_press(Message::Set(Setting::Accent(accent)))
            .style(move |_: &Theme, _| button::Style {
                background: Some(color.into()),
                border: Border {
                    color: ring,
                    width: 2.0,
                    radius: DOT.into(),
                },
                ..button::Style::default()
            })
            .into()
    });
    Row::with_children(dots).spacing(8.0).into()
}

fn wallpapers(app: &App) -> Element<'_, Message> {
    let own = app.text();
    let p = app.tokens.palette;
    let radius = app.tokens.radius.control();
    let (width, height) = THUMBNAIL;
    #[allow(clippy::cast_precision_loss)] // Small sizes.
    let (width, height) = (width as f32 / 2.0, height as f32 / 2.0);
    let pictures = app.wallpapers.iter().map(|picture| {
        let is_current = app.look.wallpaper.as_ref() == Some(&picture.path);
        let ring = if is_current {
            p.accent_top
        } else {
            Color::TRANSPARENT
        };
        button(
            image(picture.handle.clone())
                .width(width)
                .height(height)
                .border_radius(radius),
        )
        .padding(3.0)
        .on_press(Message::Do(Action::Wallpaper(picture.path.clone())))
        .style(move |_: &Theme, _| button::Style {
            border: Border {
                color: ring,
                width: 2.0,
                radius: (radius + 3.0).into(),
            },
            ..button::Style::default()
        })
        .into()
    });
    let grid = Row::with_children(pictures).spacing(5.0).wrap();
    iced::widget::column![
        grid,
        small_button(
            app,
            own.choose_picture,
            ButtonVariant::Secondary,
            Some(Message::PickPicture(PictureOf::Desktop))
        ),
    ]
    .spacing(12.0)
    .padding(12.0)
    .width(Length::Fill)
    .align_x(app.leading())
    .into()
}

fn desktop(app: &App) -> Element<'_, Message> {
    let own = app.text();
    let settings = &app.settings;
    let menu = &settings.context_menu;
    let is_own = menu.mode == ContextMenuMode::Rexplorer;
    #[allow(clippy::cast_precision_loss)] // A few dozen pixels.
    let height = settings.shell.top_bar_height.clamp(24, 48) as f32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Same.
    let bar = slider(&app.on_panel, 24.0..=48.0, height, |height| {
        Message::Set(Setting::BarHeight(height.round() as u32))
    })
    .step(1.0)
    .width(SLIDER);

    let mut menus = vec![switch(
        app,
        own.own_menu.title,
        Some(own.own_menu.detail),
        is_own,
        |on| Message::Set(Setting::OwnMenu(on)),
    )];
    if is_own {
        menus.push(switch(
            app,
            own.own_menu_desktop,
            None,
            menu.intercept_desktop,
            |on| Message::Set(Setting::MenuOnDesktop(on)),
        ));
        menus.push(switch(
            app,
            own.own_menu_files,
            None,
            menu.intercept_files,
            |on| Message::Set(Setting::MenuInFiles(on)),
        ));
    }
    menus.push(switch(
        app,
        own.full_menu.title,
        Some(own.full_menu.detail),
        app.full_menu,
        |on| Message::Do(Action::FullMenu(on)),
    ));

    cards(
        app,
        vec![
            heading(app, own.top_bar),
            card(
                app,
                vec![
                    row(app, own.bar_height, None, bar),
                    switch(
                        app,
                        own.clock_seconds,
                        None,
                        settings.shell.show_clock_seconds,
                        |on| Message::Set(Setting::ClockSeconds(on)),
                    ),
                ],
            ),
            heading(app, own.dock),
            card(
                app,
                vec![switch(
                    app,
                    own.dock_hides,
                    None,
                    settings.shell.dock_hides,
                    |on| Message::Set(Setting::DockHides(on)),
                )],
            ),
            heading(app, own.right_click),
            card(app, menus),
            heading(app, own.explorer),
            card(
                app,
                vec![
                    switch(app, own.icon_view, None, settings.files.icon_view, |on| {
                        Message::Set(Setting::IconView(on))
                    }),
                    switch(
                        app,
                        own.hidden_files,
                        None,
                        settings.files.show_hidden,
                        |on| Message::Set(Setting::HiddenFiles(on)),
                    ),
                ],
            ),
        ],
    )
}

fn startup(app: &App) -> Vec<Element<'_, Message>> {
    let own = app.text();
    let Some(apps) = &app.startup else {
        return Vec::new();
    };
    let list = if apps.is_empty() {
        hint(app, own.no_startup)
    } else {
        card(app, apps.iter().map(|one| startup_row(app, one)).collect())
    };
    vec![hint(app, own.startup_intro), list]
}

fn startup_row<'a>(app: &'a App, one: &'a StartupApp) -> Element<'a, Message> {
    const ICON: f32 = 22.0;
    let own = app.text();
    let icon = one.path.as_ref().and_then(|path| app.icons.get(path));
    let icon: Element<'a, Message> = match icon {
        Some(handle) => image(handle.clone()).width(ICON).height(ICON).into(),
        None => container(glyph(Icon::Open, 14.0, app.tokens.palette.text_muted))
            .center(ICON)
            .into(),
    };
    let detail = if one.path.is_none() {
        Some(own.program_missing)
    } else {
        one.source.needs_admin().then_some(own.for_everyone)
    };
    let control = toggler(&app.on_panel, one.is_enabled)
        .on_toggle(|on| Message::Do(Action::Startup(one.clone(), on)));
    row_with_icon(app, icon, one.name.as_str(), detail, control)
}

fn rexplorer(app: &App) -> Element<'_, Message> {
    let own = app.text();
    let setup = &app.strings().setup;
    let Some(service) = &app.service else {
        return space().into();
    };
    let is_running = service.state == ServiceState::Running;
    let state = match service.state {
        ServiceState::Running => own.service_running,
        ServiceState::NotInstalled => own.service_missing,
        _ => own.service_stopped,
    };
    let target = |title, detail, choice: TargetChoice, targets: &'static [Target]| {
        let detail = if choice.is_blocked {
            own.blocked
        } else {
            detail
        };
        let control = toggler(&app.on_panel, choice.is_enabled && !choice.is_blocked)
            .on_toggle_maybe(
                is_running.then_some(move |on| Message::Do(Action::Targets(targets, on))),
            );
        row(app, title, Some(detail), control)
    };
    let mut all = vec![card(
        app,
        vec![
            row(
                app,
                setup.service.title,
                Some(setup.service.detail),
                value(app, state),
            ),
            target(
                setup.windows.title,
                setup.windows.detail,
                service.windows,
                WINDOWS,
            ),
            target(setup.logon.title, setup.logon.detail, service.logon, LOGON),
        ],
    )];
    if service.state == ServiceState::NotInstalled {
        all.push(hint(app, own.service_needed));
    }
    let nothing = service.to_undo.is_empty();
    let detail = if nothing {
        own.undo_nothing
    } else {
        own.undo.detail
    };
    let undo = small_button(
        app,
        own.undo_action,
        ButtonVariant::Destructive,
        (!nothing && app.running == 0).then_some(Message::AskUndo),
    );
    all.push(card(
        app,
        vec![row(app, own.undo.title, Some(detail), undo)],
    ));
    cards(app, all)
}

fn about(app: &App) -> Element<'_, Message> {
    let own = app.text();
    let Some(about) = &app.about else {
        return space().into();
    };
    #[allow(clippy::cast_precision_loss)] // Shown to the nearest gigabyte.
    let memory = about.memory as f64 / f64::from(1_u32 << 30);
    let memory = format!("{memory:.0} {}", app.strings().files.units[3]);
    let version = format!("{} {}", rexplorer_core::APP_NAME, env!("CARGO_PKG_VERSION"));
    let line = |label, content: String| row(app, label, None, value(app, content));
    cards(
        app,
        vec![
            card(
                app,
                vec![
                    line(own.pc_name, about.pc_name.clone()),
                    line(own.processor, about.processor.clone()),
                    line(own.memory, memory),
                    line("Windows", about.version.clone()),
                ],
            ),
            card(
                app,
                vec![
                    line(own.version, version),
                    row(
                        app,
                        "GitHub",
                        None,
                        small_button(
                            app,
                            own.report_bug,
                            ButtonVariant::Secondary,
                            Some(Message::Do(Action::Open(ISSUES))),
                        ),
                    ),
                ],
            ),
            container(
                text("PolyForm Noncommercial 1.0.0")
                    .size(Typography::MICRO)
                    .color(app.tokens.palette.text_muted),
            )
            .padding([0.0, 6.0])
            .into(),
        ],
    )
}
