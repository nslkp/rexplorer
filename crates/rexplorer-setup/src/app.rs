//! Installer window: Welcome, options, progress and result screens.

use iced::keyboard::{self, Key, key::Named};
use iced::widget::{column, container, mouse_area, row, scrollable, space, svg, text};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Padding, Size, Subscription, Task,
    Theme, window,
};
use rexplorer_core::{admin, config, session};
use rexplorer_ui::tokens::with_alpha;
use rexplorer_ui::{
    BadgeTone, ButtonVariant, DesignTokens, GlassButton, Icon, RadiusTokens, Spacing, Spring,
    Typography, badge, button, glass_panel, logo_svg_handle, progress_bar, rasterize_svg_rgba,
    scrollable_style, separator, to_iced_theme, toggler, window_controls, window_effects,
    window_style,
};

use crate::engine::{self, Event};
use crate::plan::{Component, Selection, Step};

const ICON_SVG: &[u8] = include_bytes!("../assets/icon.svg");
const WINDOW_SIZE: Size = Size::new(720.0, 600.0);
/// Distance a new screen travels while settling into place.
const ENTRANCE: f32 = 22.0;

/// Screen shown when the window opens.
#[derive(Debug, Clone)]
pub enum Start {
    Welcome,
    Install(Selection),
    AfterRestart,
}

/// Opens the installer window and runs it until it is closed.
pub fn run(start: Start, dry_run: bool) -> iced::Result {
    let icon = rasterize_svg_rgba(ICON_SVG, 64)
        .and_then(|(rgba, width, height)| window::icon::from_rgba(rgba, width, height).ok());

    iced::application(
        move || Setup::boot(start.clone(), dry_run),
        Setup::update,
        Setup::view,
    )
    .title("Installation de Rexplorer")
    .theme(|setup: &Setup| to_iced_theme(&setup.tokens))
    .style(|setup: &Setup, _theme: &Theme| window_style(&setup.tokens))
    .subscription(Setup::subscription)
    .default_font(Typography::FONT)
    .window(window::Settings {
        size: WINDOW_SIZE,
        position: window::Position::Centered,
        resizable: false,
        transparent: true,
        decorations: false,
        exit_on_close_request: false,
        icon,
        ..window::Settings::default()
    })
    .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepState {
    Waiting,
    Running,
    Done,
    Failed,
}

#[derive(Debug)]
enum Outcome {
    Running,
    Installed,
    Failed(String),
    RollingBack,
    RolledBack(Vec<String>),
}

#[derive(Debug)]
struct Progress {
    steps: Vec<(Step, StepState)>,
    outcome: Outcome,
}

impl Progress {
    fn is_busy(&self) -> bool {
        matches!(self.outcome, Outcome::Running | Outcome::RollingBack)
    }

    fn modified_windows(&self) -> bool {
        self.steps
            .iter()
            .any(|(step, state)| step.modifies_windows() && *state != StepState::Waiting)
    }

    #[allow(clippy::cast_precision_loss)]
    fn fraction(&self) -> f32 {
        let done = self
            .steps
            .iter()
            .filter(|(_, state)| *state == StepState::Done)
            .count();
        done as f32 / self.steps.len().max(1) as f32
    }
}

#[derive(Debug)]
enum Screen {
    Welcome,
    Options,
    Progress(Progress),
    AfterRestart,
}

#[derive(Debug, Clone)]
pub enum Message {
    WindowReady(window::Id, u64),
    Drag,
    Minimize,
    Close,
    Frame(std::time::Instant),
    Key(Named),
    Back,
    ShowOptions,
    Toggle(Component, bool),
    Install,
    Relaunched(Result<(), String>),
    Engine(Event),
    RollBack,
    RolledBack(Vec<String>),
    Restart,
    RestartFailed(String),
}

struct Setup {
    tokens: DesignTokens,
    dry_run: bool,
    window: Option<(window::Id, u64)>,
    screen: Screen,
    entrance: Spring,
    selection: Selection,
    notice: Option<String>,
    waiting_for_elevation: bool,
}

impl Setup {
    fn boot(start: Start, dry_run: bool) -> (Self, Task<Message>) {
        let mut state = Self {
            tokens: DesignTokens::from_core_config(&config::load().unwrap_or_default()),
            dry_run,
            window: None,
            screen: Screen::Welcome,
            entrance: Spring::smooth(0.0),
            selection: Selection::recommended(dry_run),
            notice: None,
            waiting_for_elevation: false,
        };
        state.entrance.set_target(1.0);

        let work = match start {
            Start::Welcome => Task::none(),
            Start::AfterRestart => {
                state.screen = Screen::AfterRestart;
                Task::none()
            }
            Start::Install(selection) => {
                state.selection = selection;
                state.start_install()
            }
        };
        let window = window::oldest().and_then(|id| {
            window::raw_id::<Message>(id).map(move |raw| Message::WindowReady(id, raw))
        });
        (state, Task::batch([window, work]))
    }

    fn subscription(&self) -> Subscription<Message> {
        let keys = keyboard::listen().filter_map(|event| match event {
            keyboard::Event::KeyPressed {
                key: Key::Named(named @ (Named::Enter | Named::Escape)),
                repeat: false,
                ..
            } => Some(Message::Key(named)),
            _ => None,
        });
        let mut all = vec![keys, window::close_requests().map(|_| Message::Close)];
        if self.entrance.is_animating() {
            all.push(window::frames().map(Message::Frame));
        }
        Subscription::batch(all)
    }

    fn go_to(&mut self, screen: Screen) {
        self.screen = screen;
        self.notice = None;
        self.entrance.snap_to(0.0);
        self.entrance.set_target(1.0);
    }

    fn is_busy(&self) -> bool {
        matches!(&self.screen, Screen::Progress(progress) if progress.is_busy())
    }

    fn start_install(&mut self) -> Task<Message> {
        self.go_to(Screen::Progress(Progress {
            steps: self
                .selection
                .steps()
                .into_iter()
                .map(|step| (step, StepState::Waiting))
                .collect(),
            outcome: Outcome::Running,
        }));
        Task::run(
            engine::install(self.selection.clone(), self.dry_run),
            Message::Engine,
        )
    }

    /// Asks Windows for administrator rights only now, when they are needed.
    fn install(&mut self) -> Task<Message> {
        if self.selection.is_empty() || self.waiting_for_elevation {
            return Task::none();
        }
        if self.dry_run || admin::is_elevated().unwrap_or(false) {
            return self.start_install();
        }
        self.waiting_for_elevation = true;
        self.notice = None;
        let options = self.selection.to_arg();
        blocking(
            move || {
                admin::relaunch_elevated(Some(&["--apply", &options]))
                    .map_err(|err| err.to_string())
            },
            Message::Relaunched,
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowReady(id, raw) => {
                self.window = Some((id, raw));
                if let Err(err) = window_effects::hide_caption_buttons(raw)
                    .and_then(|()| window_effects::apply_to_raw_id(raw, &self.tokens))
                {
                    tracing::warn!(%err, "Could not apply the window material");
                }
            }
            Message::Drag => {
                if let Some((id, _)) = self.window {
                    return window::drag(id);
                }
            }
            Message::Minimize => {
                if let Some((id, _)) = self.window {
                    return window::minimize(id, true);
                }
            }
            // Never leave Windows half modified.
            Message::Close => {
                if !self.is_busy() {
                    return iced::exit();
                }
            }
            Message::Frame(now) => {
                self.entrance.tick(now);
            }
            Message::Key(key) => {
                if let Some(next) = self.shortcut(key) {
                    return self.update(next);
                }
            }
            Message::Back => self.go_to(Screen::Welcome),
            Message::ShowOptions => self.go_to(Screen::Options),
            Message::Toggle(component, on) => self.selection.set(component, on),
            Message::Install => return self.install(),
            Message::Relaunched(Ok(())) => return iced::exit(),
            Message::Relaunched(Err(error)) => {
                tracing::warn!(%error, "Elevation refused");
                self.waiting_for_elevation = false;
                self.notice =
                    Some("Autorisation refusée. Rien n'a été modifié sur ton PC.".to_owned());
            }
            Message::Engine(event) => self.on_engine(event),
            Message::RollBack => {
                if let Screen::Progress(progress) = &mut self.screen {
                    progress.outcome = Outcome::RollingBack;
                    return blocking(
                        || match engine::roll_back() {
                            Ok(report) => report.failures,
                            Err(err) => vec![err.to_string()],
                        },
                        Message::RolledBack,
                    );
                }
            }
            Message::RolledBack(failures) => {
                if let Screen::Progress(progress) = &mut self.screen {
                    progress.outcome = Outcome::RolledBack(failures);
                }
            }
            Message::Restart => {
                if self.dry_run {
                    self.go_to(Screen::AfterRestart);
                } else {
                    return blocking(
                        || session::restart_windows().map_err(|err| err.to_string()),
                        |result| match result {
                            Ok(()) => Message::Close,
                            Err(error) => Message::RestartFailed(error),
                        },
                    );
                }
            }
            Message::RestartFailed(error) => {
                tracing::warn!(%error, "Restart refused");
                self.notice = Some("Windows a refusé de redémarrer. Fais-le à la main.".to_owned());
            }
        }
        Task::none()
    }

    fn on_engine(&mut self, event: Event) {
        let Screen::Progress(progress) = &mut self.screen else {
            return;
        };
        let (index, state) = match event {
            Event::Started(index) => (index, StepState::Running),
            Event::Finished(index) => (index, StepState::Done),
            Event::Failed(index, error) => {
                progress.outcome = Outcome::Failed(error);
                (index, StepState::Failed)
            }
            Event::Completed => {
                progress.outcome = Outcome::Installed;
                return;
            }
        };
        if let Some(step) = progress.steps.get_mut(index) {
            step.1 = state;
        }
    }

    /// Enter confirms and Escape goes back. Neither triggers a restart or a rollback.
    fn shortcut(&self, key: Named) -> Option<Message> {
        match (&self.screen, key) {
            (Screen::Welcome, Named::Enter) => Some(Message::ShowOptions),
            (Screen::Options, Named::Enter) => Some(Message::Install),
            (Screen::Options, Named::Escape) => Some(Message::Back),
            (Screen::AfterRestart, Named::Enter) => Some(Message::Close),
            _ => None,
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let screen = match &self.screen {
            Screen::Welcome => self.hero(
                "Rexplorer",
                "Un meilleur bureau pour Windows.",
                "Commencer",
                Message::ShowOptions,
            ),
            Screen::Options => self.options(),
            Screen::Progress(progress) => self.progress(progress),
            Screen::AfterRestart => self.hero(
                "Bienvenue dans Rexplorer",
                "Tout est en place.",
                "C'est parti",
                Message::Close,
            ),
        };
        let offset = (1.0 - self.entrance.value).max(0.0) * ENTRANCE;
        column![
            self.title_bar(),
            container(screen)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding::ZERO.top(offset)),
        ]
        .into()
    }

    fn title_bar(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let mut bar = row![
            window_controls(t, Message::Close, Message::Minimize, None),
            space::horizontal(),
        ]
        .height(22.0)
        .align_y(Alignment::Center);
        if self.dry_run {
            bar = bar.push(badge(t, "Simulation", BadgeTone::Accent));
        }
        mouse_area(container(bar).padding([14.0, 18.0]))
            .on_press(Message::Drag)
            .into()
    }

    fn hero<'a>(
        &self,
        title: &'a str,
        subtitle: &'a str,
        action: &'a str,
        on_press: Message,
    ) -> Element<'a, Message> {
        let p = self.tokens.palette;
        container(
            column![
                svg(logo_svg_handle()).width(112.0).height(112.0),
                space().height(Spacing::MD),
                text(title)
                    .size(34.0)
                    .font(Typography::FONT_STRONG)
                    .color(p.text_primary),
                text(subtitle).size(15.0).color(p.text_secondary),
                space().height(Spacing::XL),
                self.action(action, ButtonVariant::Primary)
                    .padding([10.0, 34.0])
                    .on_press(on_press),
            ]
            .spacing(Spacing::SM)
            .align_x(Alignment::Center),
        )
        .center(Length::Fill)
        // Optical centering: makes up for the title bar.
        .padding(Padding::ZERO.bottom(50.0))
        .into()
    }

    fn options(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let groups = [
            ("Avant de commencer", &Component::ALL[..2]),
            ("Bureau", &Component::ALL[2..5]),
            ("Apparence de Windows", &Component::ALL[5..]),
        ];
        let mut list = column![].spacing(Spacing::XL);
        for (title, components) in groups {
            let mut rows = column![];
            for (index, &component) in components.iter().enumerate() {
                if index > 0 {
                    rows = rows.push(separator(t));
                }
                rows = rows.push(self.option(component));
            }
            list = list.push(
                column![
                    container(self.strong(title, Typography::HEADING)).padding([0.0, 4.0]),
                    glass_panel(t, rows)
                        .padding([4.0, 18.0])
                        .width(Length::Fill),
                ]
                .spacing(Spacing::SM),
            );
        }

        let ready = !self.selection.is_empty() && !self.waiting_for_elevation;
        column![
            container(self.strong("Choisis ce que tu installes", Typography::TITLE))
                .padding(Padding::from([4.0, 32.0]).bottom(18.0)),
            scrollable(container(list).padding(Padding::from([0.0, 28.0]).bottom(20.0)))
                .height(Length::Fill)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(6.0)
                        .scroller_width(6.0)
                        .margin(3.0),
                ))
                .style(|_, status| scrollable_style(t, status)),
            separator(t),
            self.footer(
                self.notice.as_deref().unwrap_or_default(),
                row![
                    self.action("Retour", ButtonVariant::Secondary)
                        .on_press(Message::Back),
                    self.action("Installer", ButtonVariant::Primary)
                        .on_press_maybe(ready.then_some(Message::Install)),
                ],
            ),
        ]
        .into()
    }

    fn option(&self, component: Component) -> Element<'_, Message> {
        let t = &self.tokens;
        let ready = self.dry_run || component.is_ready();
        let p = t.palette;
        let mut line = row![
            column![
                text(component.title())
                    .size(Typography::BODY)
                    .color(if ready {
                        p.text_primary
                    } else {
                        p.text_secondary
                    }),
                text(component.detail())
                    .size(Typography::CAPTION)
                    .color(p.text_secondary),
            ]
            .spacing(2.0)
            .width(Length::Fill),
        ]
        .spacing(Spacing::LG)
        .padding([11.0, 0.0])
        .align_y(Alignment::Center);
        line = if ready {
            line.push(
                toggler(t, self.selection.contains(component))
                    .on_toggle(move |on| Message::Toggle(component, on)),
            )
        } else {
            line.push(badge(t, "Bientôt", BadgeTone::Neutral))
        };
        line.into()
    }

    fn progress<'a>(&'a self, progress: &'a Progress) -> Element<'a, Message> {
        let t = &self.tokens;
        let p = t.palette;
        let (title, detail) = match &progress.outcome {
            Outcome::Running => ("Installation en cours", "Garde ton PC allumé."),
            Outcome::Installed if self.dry_run => {
                ("Simulation terminée", "Rien n'a été modifié sur ton PC.")
            }
            Outcome::Installed => (
                "Rexplorer est installé",
                "Redémarre pour que tout soit pris en compte.",
            ),
            Outcome::Failed(_) if progress.modified_windows() => (
                "L'installation s'est arrêtée",
                "Tu peux annuler ce qui a déjà été fait.",
            ),
            Outcome::Failed(_) => (
                "L'installation s'est arrêtée",
                "Rien n'a été modifié sur ton PC.",
            ),
            Outcome::RollingBack => ("Annulation en cours", "Garde ton PC allumé."),
            Outcome::RolledBack(failures) if failures.is_empty() => {
                ("Tout est annulé", "Windows est revenu à son état d'avant.")
            }
            Outcome::RolledBack(_) => (
                "Annulation incomplète",
                "Windows a refusé certains éléments. Le reste est restauré.",
            ),
        };

        let mut steps = column![].spacing(Spacing::MD);
        for &(step, state) in &progress.steps {
            let color = match state {
                StepState::Waiting => p.text_secondary,
                _ => p.text_primary,
            };
            steps = steps.push(
                row![
                    self.marker(state),
                    text(step.label()).size(Typography::BODY).color(color),
                ]
                .spacing(Spacing::MD)
                .align_y(Alignment::Center),
            );
        }
        let errors = match &progress.outcome {
            Outcome::Failed(error) => error.clone(),
            Outcome::RolledBack(failures) => failures.join("\n"),
            _ => String::new(),
        };
        if !errors.is_empty() {
            steps = steps.push(text(errors).size(Typography::CAPTION).color(p.warning));
        }

        column![
            column![
                self.strong(title, Typography::DISPLAY),
                text(detail)
                    .size(Typography::HEADING)
                    .color(p.text_secondary),
                space().height(Spacing::SM),
                progress_bar(t, 0.0..=1.0, progress.fraction()).length(Length::Fill),
            ]
            .spacing(Spacing::XS)
            .padding(Padding::from([4.0, 32.0]).bottom(20.0)),
            scrollable(
                container(
                    glass_panel(t, steps)
                        .padding([18.0, 20.0])
                        .width(Length::Fill)
                )
                .padding(Padding::from([0.0, 28.0]).bottom(20.0))
            )
            .height(Length::Fill)
            .style(|_, status| scrollable_style(t, status)),
            self.footer(
                self.notice.as_deref().unwrap_or_default(),
                self.progress_actions(progress),
            ),
        ]
        .into()
    }

    fn progress_actions(&self, progress: &Progress) -> iced::widget::Row<'_, Message> {
        let close = |label| {
            self.action(label, ButtonVariant::Secondary)
                .on_press(Message::Close)
        };
        match &progress.outcome {
            Outcome::Running | Outcome::RollingBack => row![],
            Outcome::Installed => row![
                close("Plus tard"),
                self.action("Redémarrer", ButtonVariant::Primary)
                    .on_press(Message::Restart),
            ],
            Outcome::Failed(_) if progress.modified_windows() => row![
                close("Fermer"),
                self.action("Tout annuler", ButtonVariant::Primary)
                    .on_press(Message::RollBack),
            ],
            Outcome::Failed(_) => row![
                close("Fermer"),
                self.action("Retour aux options", ButtonVariant::Primary)
                    .on_press(Message::ShowOptions),
            ],
            Outcome::RolledBack(_) => row![close("Fermer")],
        }
    }

    fn footer<'a>(
        &self,
        notice: &'a str,
        actions: iced::widget::Row<'a, Message>,
    ) -> Element<'a, Message> {
        container(
            row![
                text(notice)
                    .size(Typography::CAPTION)
                    .color(self.tokens.palette.warning)
                    .width(Length::Fill),
                actions.spacing(Spacing::SM),
            ]
            .spacing(Spacing::LG)
            .height(36.0)
            .align_y(Alignment::Center),
        )
        .padding([14.0, 28.0])
        .into()
    }

    /// Round status mark in front of a step.
    fn marker<'a>(&self, state: StepState) -> Element<'a, Message> {
        let p = self.tokens.palette;
        let (fill, icon) = match state {
            StepState::Waiting => (Color::TRANSPARENT, None),
            StepState::Running => (with_alpha(p.accent, 0.28), None),
            StepState::Done => (p.accent, Some(Icon::Check)),
            StepState::Failed => (p.danger, Some(Icon::Alert)),
        };
        let ring = match state {
            StepState::Waiting => p.border_subtle,
            StepState::Running => p.accent,
            _ => fill,
        };
        let content: Element<'a, Message> = icon.map_or_else(
            || space().into(),
            |icon| {
                svg(icon.handle())
                    .width(12.0)
                    .height(12.0)
                    .style(|_: &Theme, _| svg::Style {
                        color: Some(Color::WHITE),
                    })
                    .into()
            },
        );
        container(content)
            .center(20.0)
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Color(fill)),
                border: Border {
                    color: ring,
                    width: 1.5,
                    radius: RadiusTokens::pill().into(),
                },
                ..container::Style::default()
            })
            .into()
    }

    fn strong<'a>(&self, content: &'a str, size: f32) -> iced::widget::Text<'a> {
        text(content)
            .size(size)
            .font(Typography::FONT_STRONG)
            .color(self.tokens.palette.text_primary)
    }

    fn action<'a>(&self, label: &'a str, variant: ButtonVariant) -> GlassButton<'a, Message> {
        button(&self.tokens, text(label).size(Typography::BODY), variant)
    }
}

/// Runs blocking system work on its own thread, away from the interface.
fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    let (sender, receiver) = iced::futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        let _ = sender.unbounded_send(work());
    });
    Task::run(receiver, done)
}
