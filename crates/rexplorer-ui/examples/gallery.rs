//! Interactive gallery for the `rexplorer-ui` design system.
//!
//! The window is genuinely translucent: move it over other windows to judge the glass.
//!
//! Run with:
//! `cargo run -p rexplorer-ui --example gallery`

use std::path::PathBuf;

use iced::widget::{column, container, mouse_area, row, scrollable, space, stack, svg, text};
use iced::window::Direction;
use iced::{Alignment, Element, Length, Padding, Size, Subscription, Task, Theme, mouse, window};
use rexplorer_core::context_menu::{
    ActionId, ContextTarget, MenuAction, MenuItem, default_items_for_target,
};
use rexplorer_core::dwm::BackdropType;
use rexplorer_core::i18n::Language;
use rexplorer_ui::{
    BackdropPreset, BackdropTexture, BadgeTone, ButtonVariant, DesignTokens, Icon, ResolvedTheme,
    Spacing, Typography, backdrop_wallpaper, badge, button, context_menu, glass_panel,
    liquid_glass_canvas, logo_svg_handle, nav_item, progress_bar, rasterize_logo_rgba,
    scrollable_style, search_input, segmented, separator, separator_vertical, slider, text_input,
    to_iced_theme, toggler, window_controls, window_effects, window_style,
};

const MATERIALS: [BackdropType; 4] = [
    BackdropType::Acrylic,
    BackdropType::Mica,
    BackdropType::Tabbed,
    BackdropType::None,
];
const SIDEBAR_WIDTH: f32 = 212.0;
const CONTENT_WIDTH: f32 = 720.0;
const RESIZE_GRIP: f32 = 5.0;

fn main() -> iced::Result {
    if std::env::var_os("RUST_LOG").is_some() {
        let _ = rexplorer_core::logs::init(&rexplorer_core::logs::LogConfig::for_app(
            "rexplorer-gallery",
        ));
    }

    let icon = rasterize_logo_rgba(64)
        .and_then(|(rgba, width, height)| window::icon::from_rgba(rgba, width, height).ok());

    iced::application(Gallery::boot, Gallery::update, Gallery::view)
        .title("Rexplorer UI")
        .theme(Gallery::theme)
        .style(Gallery::style)
        .subscription(Gallery::subscription)
        .default_font(Typography::FONT)
        .window(window::Settings {
            size: Size::new(1000.0, 700.0),
            min_size: Some(Size::new(820.0, 520.0)),
            transparent: true,
            decorations: false,
            icon,
            ..window::Settings::default()
        })
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Appearance,
    Controls,
    Fields,
    Menus,
    Optics,
}

impl Page {
    const ALL: [(Self, Icon, &'static str); 5] = [
        (Self::Appearance, Icon::Palette, "Appearance"),
        (Self::Controls, Icon::Sliders, "Controls"),
        (Self::Fields, Icon::Rename, "Fields"),
        (Self::Menus, Icon::ClassicMenu, "Menus"),
        (Self::Optics, Icon::Lens, "Optics"),
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Controls => "Controls",
            Self::Fields => "Fields",
            Self::Menus => "Menus",
            Self::Optics => "Optics",
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    WindowReady(window::Id, u64),
    WindowResized,
    WallpaperLoaded(BackdropTexture),
    Drag,
    Resize(Direction),
    Minimize,
    Zoom,
    Close,
    Open(Page),
    SetTheme(usize),
    SetMaterial(usize),
    SetVeil(f32),
    SetSurface(f32),
    SetRadius(f32),
    SetSpecular(f32),
    SetRefraction(f32),
    SetDispersion(f32),
    SetBlur(f32),
    SetScene(usize),
    FillWindow(bool),
    Reset,
    Pressed,
    Toggle(bool),
    Volume(f32),
    Advance(f32),
    Search(String),
    Edit(String),
    SetMenu(usize),
    ReplayMenu,
    MenuAction(ActionId),
}

struct Gallery {
    tokens: DesignTokens,
    window: Option<(window::Id, u64)>,
    dwm_error: Option<String>,
    page: Page,
    wallpaper: Option<BackdropTexture>,
    grid: BackdropTexture,
    scene: usize,
    fill_window: bool,
    toggle: bool,
    volume: f32,
    progress: f32,
    search: String,
    name: String,
    menu: usize,
    menu_generation: u64,
    last_action: Option<ActionId>,
}

impl Gallery {
    fn boot() -> (Self, Task<Message>) {
        let state = Self {
            tokens: DesignTokens::new(ResolvedTheme::Dark),
            window: None,
            dwm_error: None,
            page: Page::Appearance,
            wallpaper: None,
            grid: BackdropTexture::from_preset(BackdropPreset::OpticalGrid),
            scene: 0,
            fill_window: false,
            toggle: true,
            volume: 68.0,
            progress: 0.64,
            search: String::new(),
            name: "Documents".to_owned(),
            menu: 0,
            menu_generation: 1,
            last_action: None,
        };

        let window = window::oldest().and_then(|id| {
            window::raw_id::<Message>(id).map(move |raw| Message::WindowReady(id, raw))
        });
        // Decoding a 4K wallpaper takes a while; keep it on the async runtime.
        let wallpaper = Task::perform(
            async { BackdropTexture::from_desktop_wallpaper() },
            Message::WallpaperLoaded,
        );
        (state, Task::batch([window, wallpaper]))
    }

    fn subscription(_state: &Self) -> Subscription<Message> {
        window::resize_events().map(|_| Message::WindowResized)
    }

    fn apply_dwm(&mut self) {
        if let Some((_, raw)) = self.window {
            self.dwm_error = window_effects::hide_caption_buttons(raw)
                .and_then(|()| window_effects::apply_to_raw_id(raw, &self.tokens))
                .err()
                .map(|err| err.to_string());
        }
    }

    fn scene_texture(&self) -> &BackdropTexture {
        match (&self.wallpaper, self.scene) {
            (Some(wallpaper), 0) => wallpaper,
            _ => &self.grid,
        }
    }

    fn sync_backdrop(&mut self) {
        self.tokens.backdrop = self.fill_window.then(|| self.scene_texture().clone());
    }

    fn with_window(&self, task: impl FnOnce(window::Id) -> Task<Message>) -> Task<Message> {
        self.window.map_or_else(Task::none, |(id, _)| task(id))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowReady(id, raw) => {
                self.window = Some((id, raw));
                self.apply_dwm();
            }
            Message::WindowResized => {
                if let Some((_, raw)) = self.window {
                    window_effects::refresh_transparency(raw);
                    self.dwm_error = window_effects::hide_caption_buttons(raw)
                        .err()
                        .map(|err| err.to_string());
                }
            }
            Message::WallpaperLoaded(texture) => {
                self.wallpaper = Some(texture);
                self.sync_backdrop();
            }
            Message::Drag => return self.with_window(window::drag),
            Message::Resize(direction) => {
                return self.with_window(|id| window::drag_resize(id, direction));
            }
            Message::Minimize => return self.with_window(|id| window::minimize(id, true)),
            Message::Zoom => return self.with_window(window::toggle_maximize),
            Message::Close => return self.with_window(window::close),
            Message::Open(page) => self.page = page,
            Message::SetTheme(index) => {
                self.tokens.set_mode(if index == 0 {
                    ResolvedTheme::Dark
                } else {
                    ResolvedTheme::Light
                });
                self.apply_dwm();
            }
            Message::SetMaterial(index) => {
                if let Some(&material) = MATERIALS.get(index) {
                    self.tokens.glass.backdrop = material;
                    self.apply_dwm();
                }
            }
            Message::SetVeil(value) => self.tokens.glass.veil_opacity = value,
            Message::SetSurface(value) => self.tokens.glass.surface_opacity = value,
            Message::SetRadius(value) => self.tokens.radius.card = value,
            Message::SetSpecular(value) => self.tokens.glass.specular_strength = value,
            Message::SetRefraction(value) => self.tokens.glass.refraction_strength = value,
            Message::SetDispersion(value) => self.tokens.glass.dispersion_strength = value,
            Message::SetBlur(value) => self.tokens.glass.blur_strength = value,
            Message::SetScene(index) => {
                self.scene = index;
                self.sync_backdrop();
            }
            Message::FillWindow(on) => {
                self.fill_window = on;
                self.sync_backdrop();
            }
            Message::Reset => {
                self.tokens = DesignTokens::new(self.tokens.mode);
                self.sync_backdrop();
                self.apply_dwm();
            }
            Message::Pressed => {}
            Message::Toggle(on) => self.toggle = on,
            Message::Volume(value) => self.volume = value,
            Message::Advance(delta) => {
                self.progress = (self.progress + delta).clamp(0.0, 1.0);
            }
            Message::Search(value) => self.search = value,
            Message::Edit(value) => self.name = value,
            Message::SetMenu(index) => {
                self.menu = index;
                self.menu_generation += 1;
            }
            Message::ReplayMenu => self.menu_generation += 1,
            Message::MenuAction(action) => self.last_action = Some(action),
        }
        Task::none()
    }

    fn theme(&self) -> Theme {
        to_iced_theme(&self.tokens)
    }

    fn style(&self, _theme: &Theme) -> iced::theme::Style {
        window_style(&self.tokens)
    }

    fn view(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let page = match self.page {
            Page::Appearance => self.appearance(),
            Page::Controls => self.controls(),
            Page::Fields => self.fields(),
            Page::Menus => self.menus(),
            Page::Optics => self.optics(),
        };

        let title = mouse_area(
            container(
                text(self.page.title())
                    .size(Typography::TITLE)
                    .font(Typography::FONT_STRONG)
                    .color(t.palette.text_primary),
            )
            .width(Length::Fill)
            .padding(Padding::from([18.0, 28.0])),
        )
        .on_press(Message::Drag)
        .on_double_click(Message::Zoom);

        let body = scrollable(
            container(container(page).max_width(CONTENT_WIDTH))
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 24.0,
                    bottom: 28.0,
                    left: 24.0,
                }),
        )
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6.0)
                .scroller_width(6.0)
                .margin(3.0),
        ))
        .style(|_, status| scrollable_style(t, status));

        let window = row![
            self.sidebar(),
            separator_vertical(t),
            column![title, body].width(Length::Fill),
        ];

        let mut layers = stack![].width(Length::Fill).height(Length::Fill);
        if t.backdrop.is_some() {
            layers = layers.push(backdrop_wallpaper(t));
        }
        layers.push(window).push(resize_frame()).into()
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let controls = mouse_area(
            container(window_controls(
                t,
                Message::Close,
                Message::Minimize,
                Some(Message::Zoom),
            ))
            .width(Length::Fill)
            .padding(Padding::from([10.0, 8.0])),
        )
        .on_press(Message::Drag);

        let brand = row![
            svg(logo_svg_handle()).width(26.0).height(26.0),
            text("Rexplorer UI")
                .size(Typography::HEADING)
                .font(Typography::FONT_STRONG)
                .color(t.palette.text_primary),
        ]
        .spacing(10.0)
        .align_y(Alignment::Center);

        let pages = Page::ALL.into_iter().map(|(page, icon, label)| {
            nav_item(t, icon, label, self.page == page, Message::Open(page)).into()
        });

        column![
            controls,
            container(brand).padding(Padding::from([10.0, 8.0])),
            column(pages).spacing(2.0),
        ]
        .spacing(4.0)
        .padding(10.0)
        .width(SIDEBAR_WIDTH)
        .into()
    }

    fn appearance(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let glass = &t.glass;
        let material = MATERIALS
            .iter()
            .position(|&m| m == glass.backdrop)
            .unwrap_or(0);

        let mut window_rows = vec![
            self.setting(
                "Theme",
                segmented(
                    t,
                    ["Dark", "Light"],
                    usize::from(!t.is_dark()),
                    Message::SetTheme,
                )
                .width(160.0),
            ),
            self.setting(
                "Material",
                segmented(
                    t,
                    ["Acrylic", "Mica", "Tabbed", "Clear"],
                    material,
                    Message::SetMaterial,
                )
                .width(320.0),
            ),
        ];
        // Mica and Tabbed bring their own system tint.
        if matches!(glass.backdrop, BackdropType::Acrylic | BackdropType::None) {
            window_rows.push(self.percent("Window tint", glass.veil_opacity, Message::SetVeil));
        }

        let mut page = column![
            self.group("Window", window_rows),
            self.group(
                "Surfaces",
                vec![
                    self.percent("Fill", glass.surface_opacity, Message::SetSurface),
                    self.percent("Edge light", glass.specular_strength, Message::SetSpecular),
                    self.setting(
                        "Corner radius",
                        self.readout(
                            slider(t, 0.0..=32.0, t.radius.card, Message::SetRadius).step(1.0),
                            format!("{:.0} px", t.radius.card),
                        ),
                    ),
                ],
            ),
            row![
                space::horizontal(),
                button(t, label("Reset to defaults"), ButtonVariant::Secondary)
                    .on_press(Message::Reset),
            ]
            .padding([0.0, 4.0]),
        ]
        .spacing(Spacing::XL);
        if let Some(error) = &self.dwm_error {
            page = page.push(
                text(error)
                    .size(Typography::CAPTION)
                    .color(t.palette.warning),
            );
        }
        page.into()
    }

    fn controls(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let variants = [
            ("Primary", ButtonVariant::Primary),
            ("Secondary", ButtonVariant::Secondary),
            ("Ghost", ButtonVariant::Ghost),
            ("Delete", ButtonVariant::Destructive),
        ];
        let buttons = |enabled: bool| {
            row(variants.map(|(name, variant)| {
                button(t, label(name), variant)
                    .on_press_maybe(enabled.then_some(Message::Pressed))
                    .into()
            }))
            .spacing(Spacing::SM)
        };

        column![
            self.group(
                "Buttons",
                vec![
                    self.setting("Enabled", buttons(true)),
                    self.setting("Disabled", buttons(false)),
                ],
            ),
            self.group(
                "Switches",
                vec![
                    self.setting(
                        "Show dock on all displays",
                        toggler(t, self.toggle).on_toggle(Message::Toggle),
                    ),
                    self.setting("Managed by your administrator", toggler(t, true)),
                ],
            ),
            self.group(
                "Values",
                vec![
                    self.setting(
                        "Volume",
                        self.readout(
                            slider(t, 0.0..=100.0, self.volume, Message::Volume).step(1.0),
                            format!("{:.0}%", self.volume),
                        ),
                    ),
                    self.setting(
                        "Copying files",
                        row![
                            button(t, label("−"), ButtonVariant::Ghost)
                                .padding([4.0, 10.0])
                                .on_press(Message::Advance(-0.1)),
                            button(t, label("+"), ButtonVariant::Ghost)
                                .padding([4.0, 10.0])
                                .on_press(Message::Advance(0.1)),
                            self.readout(
                                progress_bar(t, 0.0..=1.0, self.progress).length(240.0),
                                format!("{:.0}%", self.progress * 100.0),
                            ),
                        ]
                        .spacing(Spacing::XS)
                        .align_y(Alignment::Center),
                    ),
                ],
            ),
        ]
        .spacing(Spacing::XL)
        .into()
    }

    fn fields(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        column![
            container(search_input(
                t,
                "Search apps, files and settings",
                &self.search,
                Message::Search
            ))
            .padding([0.0, 4.0]),
            self.group(
                "Text",
                vec![
                    self.setting(
                        "Folder name",
                        text_input(t, "Untitled folder", &self.name)
                            .on_input(Message::Edit)
                            .width(300.0),
                    ),
                    self.setting(
                        "Location (read-only)",
                        text_input(t, "", "C:\\Users\\Public").width(300.0),
                    ),
                ],
            ),
            self.group(
                "Badges",
                vec![
                    self.setting("Service", badge(t, "Running", BadgeTone::Success)),
                    self.setting("Update", badge(t, "Restart required", BadgeTone::Warning)),
                    self.setting("Injection", badge(t, "Blocked", BadgeTone::Danger)),
                    self.setting("Channel", badge(t, "Preview", BadgeTone::Accent)),
                    self.setting("Version", badge(t, "0.1.0", BadgeTone::Neutral)),
                ],
            ),
        ]
        .spacing(Spacing::XL)
        .into()
    }

    fn menus(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let items = self.menu_items();
        let status = self
            .last_action
            .as_ref()
            .map_or_else(String::new, |action| format!("Last action: {action:?}"));

        column![
            row![
                segmented(t, ["File", "Desktop"], self.menu, Message::SetMenu).width(180.0),
                button(t, label("Replay"), ButtonVariant::Secondary).on_press(Message::ReplayMenu),
                space::horizontal(),
                text(status)
                    .size(Typography::CAPTION)
                    .color(t.palette.text_secondary),
            ]
            .spacing(Spacing::SM)
            .align_y(Alignment::Center),
            container(
                context_menu(t, &items, Message::MenuAction)
                    .open_generation(self.menu_generation)
                    .width(280.0),
            )
            .center_x(Length::Fill)
            .padding([Spacing::XL, 0.0]),
        ]
        .spacing(Spacing::LG)
        .into()
    }

    fn optics(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let glass = &t.glass;
        column![
            container(liquid_glass_canvas(t, self.scene_texture().clone()))
                .width(Length::Fill)
                .height(320.0)
                .padding([0.0, 4.0]),
            self.group(
                "Scene",
                vec![
                    self.setting(
                        "Image",
                        segmented(
                            t,
                            ["Your wallpaper", "Test grid"],
                            self.scene,
                            Message::SetScene,
                        )
                        .width(240.0),
                    ),
                    self.setting(
                        "Fill the window with this image",
                        toggler(t, self.fill_window).on_toggle(Message::FillWindow),
                    ),
                ],
            ),
            self.group(
                "Lens",
                vec![
                    self.percent(
                        "Refraction",
                        glass.refraction_strength,
                        Message::SetRefraction,
                    ),
                    self.percent(
                        "Dispersion",
                        glass.dispersion_strength,
                        Message::SetDispersion,
                    ),
                    self.percent("Frost", glass.blur_strength, Message::SetBlur),
                ],
            ),
        ]
        .spacing(Spacing::XL)
        .into()
    }

    /// Titled glass card holding separated setting rows.
    fn group<'a>(
        &self,
        title: &'static str,
        rows: Vec<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let t = &self.tokens;
        let mut list = column![];
        for (index, item) in rows.into_iter().enumerate() {
            if index > 0 {
                list = list.push(separator(t));
            }
            list = list.push(item);
        }
        column![
            container(
                text(title)
                    .size(Typography::HEADING)
                    .font(Typography::FONT_STRONG)
                    .color(t.palette.text_primary),
            )
            .padding(Padding::from([0.0, 4.0])),
            glass_panel(t, list)
                .padding([4.0, 18.0])
                .width(Length::Fill),
        ]
        .spacing(Spacing::SM)
        .into()
    }

    fn setting<'a>(
        &self,
        name: &'static str,
        control: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        row![
            text(name)
                .size(Typography::BODY)
                .color(self.tokens.palette.text_primary),
            space::horizontal(),
            control.into(),
        ]
        .height(48.0)
        .spacing(Spacing::LG)
        .align_y(Alignment::Center)
        .into()
    }

    fn percent<'a>(
        &self,
        name: &'static str,
        value: f32,
        on_change: impl Fn(f32) -> Message + 'a,
    ) -> Element<'a, Message> {
        self.setting(
            name,
            self.readout(
                slider(&self.tokens, 0.0..=1.0, value, on_change).step(0.01),
                format!("{:.0}%", value * 100.0),
            ),
        )
    }

    /// A control followed by its value in a fixed-width column, so rows line up.
    fn readout<'a>(
        &self,
        control: impl Into<Element<'a, Message>>,
        value: String,
    ) -> Element<'a, Message> {
        row![
            control.into(),
            text(value)
                .size(Typography::CAPTION)
                .color(self.tokens.palette.text_secondary)
                .width(40.0)
                .align_x(Alignment::End),
        ]
        .spacing(Spacing::SM)
        .align_y(Alignment::Center)
        .into()
    }

    fn menu_items(&self) -> Vec<MenuItem> {
        let text = &Language::system().strings().menu;
        if self.menu == 1 {
            return default_items_for_target(&ContextTarget::Desktop, text);
        }
        let target = ContextTarget::File(PathBuf::from("C:\\Program Files\\Rexplorer\\app.exe"));
        let mut items = default_items_for_target(&target, text);
        // Shows the disabled state.
        items.insert(
            1,
            MenuItem::Action(MenuAction {
                id: ActionId::Custom("paste".to_owned()),
                label: "Paste".to_owned(),
                shortcut: Some("Ctrl+V".to_owned()),
                destructive: false,
                enabled: false,
            }),
        );
        items
    }
}

fn label(content: &str) -> iced::widget::Text<'_> {
    text(content).size(Typography::BODY)
}

/// Invisible grips restoring edge resizing on the undecorated window.
fn resize_frame<'a>() -> Element<'a, Message> {
    let grip = |direction, interaction, width, height| {
        mouse_area(space().width(width).height(height))
            .interaction(interaction)
            .on_press(Message::Resize(direction))
    };
    let edge = Length::Fixed(RESIZE_GRIP);
    let fill = Length::Fill;
    let (nwse, nesw) = (
        mouse::Interaction::ResizingDiagonallyDown,
        mouse::Interaction::ResizingDiagonallyUp,
    );
    let (ew, ns) = (
        mouse::Interaction::ResizingHorizontally,
        mouse::Interaction::ResizingVertically,
    );
    column![
        row![
            grip(Direction::NorthWest, nwse, edge, edge),
            grip(Direction::North, ns, fill, edge),
            grip(Direction::NorthEast, nesw, edge, edge),
        ],
        row![
            grip(Direction::West, ew, edge, fill),
            space::horizontal(),
            grip(Direction::East, ew, edge, fill),
        ]
        .height(fill),
        row![
            grip(Direction::SouthWest, nesw, edge, edge),
            grip(Direction::South, ns, fill, edge),
            grip(Direction::SouthEast, nwse, edge, edge),
        ],
    ]
    .into()
}
