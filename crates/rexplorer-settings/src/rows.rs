//! Pages of Windows: their lines are made from what its modules answer.

use iced::widget::{Row, button, column, container, space};
use iced::{Border, Color, Element, Length, Padding, Theme};
use rexplorer_core::windows_settings::{ActKind, Kind, Setting, Value};
use rexplorer_ui::{ButtonVariant, Icon, Typography, fit, search_input, slider, toggler};

use crate::app::{App, Choice, Message, name_of};
use crate::catalogue::{CATALOGUE, Entry, Page};
use crate::system::Action;
use crate::view::{
    card, chevron, glyph, heading, hint, line_to, line_with, line_with_control, names, pressed,
    row, select, sentence_line, small_button, value, windows_glyph,
};
use crate::words::{beside, known};

const SLIDER: f32 = 230.0;
/// A list longer than that can be filtered.
const LONG: usize = 12;
/// A text longer than that explains rather than names.
const SENTENCE: usize = 60;
/// Most lines of a list drawn at once.
const MOST: usize = 250;

/// Settings of Windows that a page of Rexplorer already shows in a better way.
pub fn replaced(page: &str) -> &'static [&'static str] {
    match page {
        "PCSystemDisplay" => &[
            "SystemSettings_Display_Brightness",
            "SystemSettings_Display_Resolution",
            "SystemSettings_Display_Scaling_ItemSizeOverride",
            "SystemSettings_Display_MonitorActions_ApplyCancel",
            "SystemSettings_Display_MonitorActions_Identify",
            "SystemSettings_Display_MonitorSelection",
            "SystemSettings_Display_MainMonitor",
            "SystemSettings_Display_ColorProfileSetting",
        ],
        "Audio" => &[
            "SystemSettings_Audio_OutputList_Slice",
            "SystemSettings_Audio_InputList_Slice",
            "SystemSettings_Audio_Output_VolumeValue",
            "SystemSettings_Audio_Input_VolumeValue",
        ],
        "Wifi" => &[
            "SystemSettings_Network_Wifi_QuickAction",
            "SystemSettings_Connections_Wifi_Adapter_List",
        ],
        "PersonalizeColors" => &["SystemSettings_Personalize_Color_SimpleColorMode"],
        "PersonalizeBackground" => &[
            "SystemSettings_Personalize_Background_History",
            "SystemSettings_Personalize_Background_ImagePicker",
        ],
        "AccountsPicture" => &[
            "SystemSettings_Personalize_AccountPicture",
            "SystemSettings_Users_UserTile",
            "SystemSettings_Personalize_AccountPictureCamera",
            "SystemSettings_Personalize_AccountPicturePicker",
        ],
        "AppsStartup" => &[
            "SystemSettings_Apps_StartupAppListOptions",
            "SystemSettings_Apps_StartupAppList",
        ],
        _ => &[],
    }
}

/// Settings that a page of Rexplorer places itself, and still reads from Windows.
fn placed(page: &str) -> &'static [&'static str] {
    match page {
        "PCSystemDisplay" => &[
            "SystemSettings_Display_Duplicate",
            "SystemSettings_Display_MultiDisplay_RWTest",
            "SystemSettings_Display_MultiDisplay_MWTest",
            "SystemSettings_Display_MultiDisplay_CursorDeadzoneJumping",
            "SystemSettings_Display_Detect",
            "SystemSettings_Display_ConnectWireless",
            "SystemSettings_Display_IsAutoBrightnessEnabled",
            "SystemSettings_Display_CABCOptions",
            "SystemSettings_Display_BlueLight_AutomaticOnScheduleWithTime",
            "SystemSettings_Display_ColorProfile",
            "SystemSettings_Display_AdvancedColorSupport",
            "SystemSettings_Display_AdvancedColorSettings",
            "SystemSettings_Display_IsRotationLocked",
            crate::app::ORIENTATION,
        ],
        _ => &[],
    }
}

/// Line of one setting of `page`, wherever it is on it.
pub fn one<'a>(app: &'a App, page: &'a Page, id: &str) -> Option<Element<'a, Message>> {
    let entry = page.entries().find(|entry| entry.id == id)?;
    of_entry(app, None, entry, app.shown.as_ref()?.get(id)?, false)
}

/// Lines of a tab, one tile each, under the headings that Windows gives them.
pub fn tab(app: &App, tab: usize) -> Element<'_, Message> {
    let p = app.tokens.palette;
    let mut all = Vec::new();
    if CATALOGUE.tabs[tab].name == "System" {
        all.extend(crate::pages::banner(app));
        all.push(space().height(6.0).into());
    }
    let mut under = None;
    for &index in &CATALOGUE.tabs[tab].pages {
        let page = &CATALOGUE.pages[index];
        let Some(title) = app.words.get(page.title) else {
            continue;
        };
        // Some tabs only have a heading on a few lines, which would cut them at random.
        let group = app.words.get(&beside(page.title, "GroupName"));
        if has_headings(CATALOGUE.tabs[tab].name) && group != under && group.is_some() {
            under = group;
            all.push(heading(app, group.unwrap_or_default()));
        }
        let picture = page.icon.map_or_else(
            || glyph(Icon::Sliders, 18.0, p.text_primary),
            |icon| windows_glyph(icon, 18.0, p.text_primary),
        );
        let detail = app.words.get(&beside(page.title, "Description"));
        all.push(card(
            app,
            vec![line_to(
                app,
                picture,
                title.to_owned(),
                detail.map(ToOwned::to_owned),
                Message::Go(crate::place::Place::Page(index)),
            )],
        ));
    }
    list(app, all)
}

fn has_headings(tab: &str) -> bool {
    matches!(tab, "Accessibility" | "Privacy")
}

/// Tiles close to each other, as they are lines of the same list.
pub fn list<'a>(app: &App, lines: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    iced::widget::Column::with_children(lines)
        .spacing(5.0)
        .align_x(app.leading())
        .width(Length::Fill)
        .into()
}

/// Cards of a page of Windows. `is_alone` when nothing else is on it.
pub fn page<'a>(app: &'a App, page: &'a Page, is_alone: bool) -> Vec<Element<'a, Message>> {
    let Some(shown) = &app.shown else {
        return Vec::new();
    };
    let mut all = Vec::new();
    let placed = placed(page.name);
    for group in &page.groups {
        let title = group.title.and_then(|title| app.words.get(title));
        let mut rows = Vec::new();
        let mut lists = Vec::new();
        let entries = || {
            let entries = group.settings.iter();
            entries.filter(|entry| !placed.contains(&entry.id))
        };
        // Pictures on some lines only would push their names aside.
        let has_pictures = entries().all(|entry| {
            shown.get(entry.id).is_none_or(|setting| {
                entry.opens.is_some()
                    || setting.kind == Kind::Action && !matches!(setting.value, Value::Bool(_))
            })
        });
        for entry in entries() {
            match shown.get(entry.id) {
                Some(setting) if setting.kind == Kind::Collection && entry.opens.is_none() => {
                    lists.extend(collection(app, entry, setting));
                }
                Some(setting) => {
                    rows.extend(of_entry(app, title, entry, setting, has_pictures));
                }
                None => {}
            }
        }
        if rows.is_empty() && lists.is_empty() {
            continue;
        }
        if let Some(title) = title {
            all.push(heading(app, title));
        }
        if !rows.is_empty() {
            all.push(card(app, rows));
        }
        all.extend(lists);
    }
    if let Some(permission) = page.permission()
        && !app.askers.is_empty()
    {
        let rows = app.askers.iter().map(|asker| {
            let control = toggler(&app.on_panel, asker.is_allowed).on_toggle(move |allowed| {
                Message::Do(Action::Allow(permission, asker.id.clone(), allowed))
            });
            row(app, asker.name.as_str(), None, control)
        });
        all.push(card(app, rows.collect()));
    }
    if all.is_empty() && is_alone && app.loading.is_none() {
        all.push(hint(app, app.text().nothing_here));
    }
    all
}

/// Name and sentence of a setting, from the texts of Windows or from its module.
fn told<'a>(
    app: &'a App,
    entry: &Entry,
    setting: &'a Setting,
) -> (Option<&'a str>, Option<&'a str>) {
    let name = entry
        .name
        .as_ref()
        .and_then(|name| app.words.get(name))
        .or_else(|| Some(setting.label.as_str()).filter(|label| is_sentence(label)));
    let detail = if setting.is_locked {
        app.words.get(known::MANAGED)
    } else {
        let sentence = entry.detail.as_ref().and_then(|name| app.words.get(name));
        sentence.or_else(|| {
            let told = [setting.detail.as_str(), setting.label.as_str()];
            told.into_iter()
                .find(|text| is_sentence(text) && Some(*text) != name)
        })
    };
    (name, detail.filter(|detail| !detail.contains("%1")))
}

/// Modules sometimes answer with the name of a text that does not exist.
fn is_sentence(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with("SystemSettings")
        && !text.contains("%1")
        && !text.contains("!S-1-")
}

fn of_entry<'a>(
    app: &'a App,
    group: Option<&'a str>,
    entry: &'a Entry,
    setting: &'a Setting,
    has_picture: bool,
) -> Option<Element<'a, Message>> {
    let (mut name, detail) = told(app, entry, setting);
    if entry.id == "SystemSettings_MusUpdate_ContinuousInnovationOptin2" {
        name = name.or(Some(app.text().early_updates));
    }
    if let Some(page) = entry.opens {
        let name = name?.to_owned();
        let state = match &setting.value {
            Value::Text(text) if is_sentence(text) => Some(text.clone()),
            _ => detail.map(ToOwned::to_owned),
        };
        let open = Message::Enter(page, name.clone());
        let icon = CATALOGUE.pages[page].icon;
        let picture = icon.map_or_else(
            || glyph(Icon::Sliders, 16.0, app.tokens.palette.text_primary),
            |icon| windows_glyph(icon, 18.0, app.tokens.palette.text_primary),
        );
        let control = switch_of(app, setting);
        let picture = has_picture.then_some(picture);
        return Some(line_with_control(app, picture, name, state, control, open));
    }
    // Some switches only have the heading above them, or their explanation.
    let (name, detail) = match (name, setting.kind) {
        (None, Kind::Switch | Kind::List | Kind::Range) => (detail.or(group), None),
        _ => (name, detail),
    };
    if setting.kind == Kind::Action {
        return Some(action(app, name?, detail, setting, entry.id, has_picture));
    }
    of_setting(app, name, detail, setting, entry.id)
}

/// Switch of a setting that is one, or an action with a state.
pub fn switch_of<'a>(app: &App, setting: &Setting) -> Option<Element<'a, Message>> {
    let Value::Bool(is_on) = setting.value else {
        return None;
    };
    let handle = setting.handle;
    let can_change = setting.is_enabled && !setting.is_locked;
    let control = toggler(&app.on_panel, is_on).on_toggle_maybe(
        can_change.then_some(move |on| Message::SetWindows(handle, Value::Bool(on))),
    );
    Some(control.into())
}

fn of_setting<'a>(
    app: &'a App,
    name: Option<&'a str>,
    detail: Option<&'a str>,
    setting: &'a Setting,
    id: &str,
) -> Option<Element<'a, Message>> {
    let handle = setting.handle;
    let can_change = setting.is_enabled && !setting.is_locked;
    match setting.kind {
        Kind::Switch => Some(row(app, name?, detail, switch_of(app, setting)?)),
        // Pictures tell what words do not.
        Kind::Range | Kind::List if !known::choices(id).is_empty() => {
            crate::choices::view(app, name, setting, id)
        }
        Kind::Range => {
            let (least, most) = setting.range.filter(|(least, most)| least < most)?;
            let Value::Number(now) = setting.value else {
                return None;
            };
            #[allow(clippy::cast_possible_truncation)] // Drawn on a few hundred pixels.
            let control = slider(
                &app.on_panel,
                least as f32..=most as f32,
                now as f32,
                move |value| Message::SetWindows(handle, Value::Number(f64::from(value.round()))),
            )
            .step(1.0)
            .width(SLIDER);
            let number = container(value(app, now.round().to_string())).width(34.0);
            Some(row(
                app,
                name?,
                detail,
                app.line(vec![number.into(), control.into()]).spacing(8.0),
            ))
        }
        Kind::List => {
            if let Some(colors) = colors(app, setting, id) {
                return Some(stacked(app, name?, detail, colors));
            }
            let now = setting
                .selected
                .and_then(|index| setting.choices.get(index));
            let now = fit(
                now.map_or("…", |now| app.words.choice(now)),
                Typography::CAPTION,
                260.0,
            );
            if setting.choices.iter().all(String::is_empty) {
                return None;
            }
            let control = if can_change {
                select(app, now, Choice::Windows(handle))
            } else {
                value(app, now)
            };
            Some(row(app, name?, detail, control))
        }
        Kind::Info | Kind::Input => {
            let Value::Text(content) = &setting.value else {
                return None;
            };
            // Paths of pictures and the like are not for the user.
            let is_told = is_sentence(content) && !content.contains(":\\");
            (is_told && name.is_some()).then(|| {
                row(
                    app,
                    name.unwrap_or_default(),
                    detail,
                    value(app, content.as_str()),
                )
            })
        }
        Kind::Text => {
            let content = match &setting.value {
                Value::Text(text) if is_sentence(text) => text.as_str(),
                _ => name?,
            };
            if content.chars().count() > SENTENCE {
                return Some(sentence_line(app, content));
            }
            Some(row(
                app,
                content,
                detail.filter(|detail| *detail != content),
                space(),
            ))
        }
        Kind::Action => Some(action(app, name?, detail, setting, id, false)),
        Kind::Custom | Kind::Collection => None,
    }
}

/// Colors to choose from, that Windows gives as numbers.
fn colors<'a>(app: &App, setting: &Setting, id: &str) -> Option<Element<'a, Message>> {
    const DOT: f32 = 26.0;
    if !id.contains("Color") {
        return None;
    }
    let p = app.tokens.palette;
    let numbers = setting.choices.iter().map(|choice| choice.parse::<u32>());
    let numbers: Vec<u32> = numbers.collect::<Result<_, _>>().ok()?;
    let handle = setting.handle;
    let can_change = setting.is_enabled && !setting.is_locked;
    let dots = numbers.into_iter().enumerate().map(|(index, number)| {
        let [red, green, blue, _] = number.to_le_bytes();
        let color = Color::from_rgb8(red, green, blue);
        let ring = if setting.selected == Some(index) {
            p.text_primary
        } else {
            Color::TRANSPARENT
        };
        #[allow(clippy::cast_precision_loss)] // Short lists.
        let value = Value::Number(index as f64);
        button(space().width(DOT - 6.0).height(DOT - 6.0))
            .padding(3.0)
            .on_press_maybe(can_change.then_some(Message::SetWindows(handle, value)))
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
    Some(Row::with_children(dots).spacing(7.0).wrap().into())
}

/// Setting whose control needs the whole width.
pub fn stacked<'a>(
    app: &App,
    name: &'a str,
    detail: Option<&'a str>,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    column![names(app, name, detail), control]
        .spacing(10.0)
        .padding([11.0, 12.0])
        .width(Length::Fill)
        .align_x(app.leading())
        .into()
}

/// Line that opens or does something.
fn action<'a>(
    app: &'a App,
    name: &'a str,
    detail: Option<&'a str>,
    setting: &'a Setting,
    id: &str,
    has_picture: bool,
) -> Element<'a, Message> {
    /// Said by Windows once the user has seen a warning: here it comes first.
    const LOSES_SOMETHING: [&str; 11] = [
        "Reset",
        "Clear",
        "Delete",
        "Remove",
        "Restart",
        "Format",
        "Uninstall",
        "Erase",
        "Reinstall",
        "InPlaceUpgrade",
        "ExecuteNow",
    ];
    let handle = setting.handle;
    if let Some(control) = switch_of(app, setting) {
        return row(app, name, detail, control);
    }
    if !setting.is_enabled {
        return row(app, name, detail, space());
    }
    let press = if LOSES_SOMETHING.iter().any(|word| id.contains(word)) {
        Message::AskPress(name.to_owned(), name.to_owned(), handle)
    } else {
        Message::Press(handle)
    };
    let picture = glyph(Icon::Open, 14.0, app.tokens.palette.text_secondary);
    line_to(
        app,
        has_picture.then_some(picture),
        name.to_owned(),
        detail.map(ToOwned::to_owned),
        press,
    )
}

/// Devices, applications, networks: a card of their own.
fn collection<'a>(
    app: &'a App,
    entry: &'a Entry,
    setting: &'a Setting,
) -> Vec<Element<'a, Message>> {
    let mut all = Vec::new();
    let filter = rexplorer_core::i18n::fold(app.filter.trim());
    let rows: Vec<_> = setting
        .children
        .iter()
        .filter(|child| {
            filter.is_empty() || rexplorer_core::i18n::fold(&child.label).contains(&filter)
        })
        .take(MOST)
        .filter_map(|child| of_child(app, child))
        .collect();
    let is_long = setting.children.len() > LONG;
    if rows.is_empty() && !is_long {
        return all;
    }
    let name = entry.name.as_ref().and_then(|name| app.words.get(name));
    if let Some(name) = name {
        all.push(heading(app, name));
    }
    if is_long {
        let placeholder = app.strings().files.search;
        all.push(
            search_input(&app.on_panel, placeholder, &app.filter, Message::Filter)
                .width(Length::Fill)
                .into(),
        );
    }
    if rows.is_empty() {
        all.push(hint(app, app.strings().files.no_results));
    } else {
        all.push(card(app, rows));
    }
    all
}

fn of_child<'a>(app: &'a App, child: &'a Setting) -> Option<Element<'a, Message>> {
    let name = Some(child.label.as_str()).filter(|label| is_sentence(label))?;
    let detail =
        Some(child.detail.as_str()).filter(|detail| is_sentence(detail) && *detail != name);
    let handle = child.handle;
    // A line with its own lines.
    let lines: Vec<_> = child
        .children
        .iter()
        .filter_map(|child| of_child(app, child))
        .collect();
    if !lines.is_empty() {
        let is_open = app.unfolded.contains(&handle);
        let head = line_with(app, None, names(app, name, detail), chevron(app, is_open));
        let head = pressed(app, head, Message::Unfold(handle));
        let mut all = column![head];
        if is_open {
            all = all.push(container(column(lines)).padding(Padding::from([0.0, 18.0])));
        }
        return Some(all.into());
    }
    match child.kind {
        Kind::Action | Kind::Custom | Kind::Collection => {
            let mut controls = Vec::new();
            controls.extend(switch_of(app, child));
            if !child.acts.is_empty() {
                let only = match &child.acts[..] {
                    [act] if act.kind != ActKind::Remove && act.kind != ActKind::Uninstall => app
                        .words
                        .get(name_of(act.kind))
                        .map(|name| (name, act.handle)),
                    _ => None,
                };
                let (label, press) = only.map_or_else(
                    || ("…", Message::Choose(Choice::Acts(handle))),
                    |(name, act)| (name, Message::Press(act)),
                );
                controls.push(small_button(
                    app,
                    label,
                    ButtonVariant::Secondary,
                    Some(press),
                ));
            }
            let control = app.line(controls).spacing(8.0);
            Some(row(app, name, detail, control))
        }
        _ => of_setting(app, Some(name), detail, child, &child.id),
    }
}
