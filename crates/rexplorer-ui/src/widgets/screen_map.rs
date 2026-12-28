//! Map of the screens, to pick one or drag it where it stands on the desk.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer, text};
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Size, Theme, Vector, alignment, mouse,
};

use super::draw_text_line;
use crate::glass_renderer::{GlassSurfaceSpec, draw_glass};
use crate::tokens::{DesignTokens, Typography, with_alpha};

const HEIGHT: f32 = 226.0;
/// Free room around the screens, to drag them out.
const ROOM: f32 = 34.0;
/// A press that moves less than that only picks the screen.
const STILL: f32 = 4.0;

/// One screen of the map.
#[derive(Debug, Clone)]
pub struct MapScreen {
    pub label: String,
    /// Smaller, under the label.
    pub name: String,
    /// On the desktop, in its own unit.
    pub area: Rectangle,
    pub is_selected: bool,
}

#[derive(Debug, Default)]
struct State {
    drag: Option<Drag>,
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    index: usize,
    from: Point,
    by: Vector,
    has_moved: bool,
}

/// See [`screen_map`].
pub struct ScreenMap<'a, Message> {
    tokens: DesignTokens,
    screens: Vec<MapScreen>,
    on_pick: Box<dyn Fn(usize) -> Message + 'a>,
    on_drop: Box<dyn Fn(usize, Point) -> Message + 'a>,
}

/// Map of `screens`. `on_drop` tells where the corner of one was left, on the desktop.
#[must_use]
pub fn screen_map<'a, Message>(
    tokens: &DesignTokens,
    screens: Vec<MapScreen>,
    on_pick: impl Fn(usize) -> Message + 'a,
    on_drop: impl Fn(usize, Point) -> Message + 'a,
) -> ScreenMap<'a, Message> {
    ScreenMap {
        tokens: tokens.clone(),
        screens,
        on_pick: Box::new(on_pick),
        on_drop: Box::new(on_drop),
    }
}

/// How the desktop is drawn on the map.
#[derive(Debug, Clone, Copy)]
struct Scale {
    factor: f32,
    origin: Point,
}

impl Scale {
    /// Fits every screen in `bounds`, in the middle.
    fn new(screens: &[MapScreen], bounds: Rectangle) -> Option<Self> {
        let all = screens
            .iter()
            .map(|screen| screen.area)
            .reduce(|all, area| all.union(&area))?;
        let factor = ((bounds.width - ROOM * 2.0) / all.width)
            .min((bounds.height - ROOM * 2.0) / all.height);
        (factor.is_finite() && factor > 0.0).then(|| Self {
            factor,
            origin: Point::new(
                bounds.center_x() - all.center_x() * factor,
                bounds.center_y() - all.center_y() * factor,
            ),
        })
    }

    fn place(self, area: Rectangle) -> Rectangle {
        let area = area * self.factor;
        Rectangle::new(area.position() + (self.origin - Point::ORIGIN), area.size())
    }
}

impl<Message> ScreenMap<'_, Message> {
    fn at(&self, bounds: Rectangle, point: Point) -> Option<usize> {
        let scale = Scale::new(&self.screens, bounds)?;
        self.screens
            .iter()
            .position(|screen| scale.place(screen.area).contains(point))
    }

    fn react(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(from) = cursor.position_over(bounds)
                    && let Some(index) = self.at(bounds, from)
                {
                    state.drag = Some(Drag {
                        index,
                        from,
                        by: Vector::ZERO,
                        has_moved: false,
                    });
                    shell.publish((self.on_pick)(index));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let (Some(drag), Some(now)) = (&mut state.drag, cursor.land().position()) {
                    drag.by = now - drag.from;
                    drag.has_moved |= drag.by.x.hypot(drag.by.y) > STILL;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(drag) = state.drag.take() {
                    if drag.has_moved
                        && let Some(screen) = self.screens.get(drag.index)
                        && let Some(scale) = Scale::new(&self.screens, bounds)
                    {
                        let moved = drag.by * (1.0 / scale.factor);
                        shell.publish((self.on_drop)(drag.index, screen.area.position() + moved));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            _ => {}
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for ScreenMap<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(HEIGHT))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, HEIGHT, Size::ZERO))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        self.react(state, event, layout.bounds(), cursor, shell);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        if tree.state.downcast_ref::<State>().drag.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor
            .position_over(bounds)
            .is_some_and(|point| self.at(bounds, point).is_some())
        {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(scale) = Scale::new(&self.screens, bounds) else {
            return;
        };
        let drag = tree.state.downcast_ref::<State>().drag;
        let held = drag.filter(|drag| drag.has_moved).map(|drag| drag.index);
        // The one being dragged goes over the others.
        let order = (0..self.screens.len())
            .filter(|index| Some(*index) != held)
            .chain(held);
        for index in order {
            let screen = &self.screens[index];
            let mut place = scale.place(screen.area);
            if let Some(drag) = drag.filter(|_| held == Some(index)) {
                place = place + drag.by;
            }
            self.draw_screen(
                renderer,
                screen,
                place,
                viewport,
                cursor,
                held == Some(index),
            );
        }
    }
}

impl<Message> ScreenMap<'_, Message> {
    fn draw_screen(
        &self,
        renderer: &mut iced::Renderer,
        screen: &MapScreen,
        place: Rectangle,
        viewport: &Rectangle,
        cursor: mouse::Cursor,
        is_held: bool,
    ) {
        let p = self.tokens.palette;
        let mut glass = GlassSurfaceSpec::droplet(&self.tokens);
        glass.corner_radius = self.tokens.radius.control();
        glass.inset = 2.0;
        glass.hover_t = if is_held { 1.0 } else { 0.0 };
        let ink = if screen.is_selected {
            glass.tint = with_alpha(p.accent, 0.92);
            p.on_accent
        } else {
            p.text_primary
        };
        draw_glass(renderer, place, viewport, cursor, glass);
        let Some(visible) = place.intersection(viewport) else {
            return;
        };
        let line = |y: f32, height: f32| Rectangle {
            x: place.x + 6.0,
            y: place.center_y() + y,
            width: place.width - 12.0,
            height,
        };
        let has_name = !screen.name.is_empty() && place.height > 62.0;
        let mut write = |content: &str, size: f32, color: Color, bounds: Rectangle| {
            draw_text_line(
                renderer,
                content,
                size,
                color,
                bounds,
                text::Alignment::Center,
                alignment::Vertical::Center,
                visible,
            );
        };
        let rise = if has_name { -26.0 } else { -16.0 };
        write(&screen.label, 24.0, ink, line(rise, 32.0));
        if has_name {
            let name = super::fit(&screen.name, Typography::MICRO, place.width - 16.0);
            write(
                &name,
                Typography::MICRO,
                with_alpha(ink, 0.8),
                line(7.0, 16.0),
            );
        }
    }
}

impl<'a, Message: 'a> From<ScreenMap<'a, Message>> for Element<'a, Message> {
    fn from(map: ScreenMap<'a, Message>) -> Self {
        Self::new(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_is_picked_then_dragged() {
        let screen = |x| MapScreen {
            label: String::new(),
            name: String::new(),
            area: Rectangle::new(Point::new(x, 0.0), Size::new(1920.0, 1080.0)),
            is_selected: false,
        };
        let tokens = DesignTokens::default();
        let map = screen_map(
            &tokens,
            vec![screen(0.0), screen(1920.0)],
            |index| (index, None),
            |index, at| (index, Some(at)),
        );
        let bounds = Rectangle::new(Point::new(40.0, 40.0), Size::new(700.0, HEIGHT));
        let scale = Scale::new(&map.screens, bounds).unwrap();
        let mut state = State::default();
        let mut send = |event: mouse::Event, at: Point| {
            let mut told = Vec::new();
            let cursor = mouse::Cursor::Available(at);
            let mut shell = Shell::new(&mut told);
            map.react(&mut state, &Event::Mouse(event), bounds, cursor, &mut shell);
            told
        };
        let nothing: [(usize, Option<Point>); 0] = [];
        let button = mouse::Button::Left;
        let start = scale.place(map.screens[1].area).center();
        let moved = |position| mouse::Event::CursorMoved { position };
        assert_eq!(
            send(mouse::Event::ButtonPressed(button), start),
            [(1, None)]
        );
        // A trembling hand does not move it.
        let near = start + Vector::new(2.0, 1.0);
        assert_eq!(send(moved(near), near), nothing);
        assert_eq!(send(mouse::Event::ButtonReleased(button), near), nothing);

        assert_eq!(
            send(mouse::Event::ButtonPressed(button), start),
            [(1, None)]
        );
        // Even out of the map.
        let far = start + Vector::new(-30.0, 400.0);
        assert_eq!(send(moved(far), far), nothing);
        let told = send(mouse::Event::ButtonReleased(button), far);
        let [(1, Some(at))] = told[..] else {
            panic!("{told:?}");
        };
        assert!((at.x - (1920.0 - 30.0 / scale.factor)).abs() < 1.0);
        assert!((at.y - 400.0 / scale.factor).abs() < 1.0);
        // Nothing left in hand, and nothing under the pointer.
        assert_eq!(send(mouse::Event::ButtonReleased(button), far), nothing);
        assert_eq!(send(mouse::Event::ButtonPressed(button), far), nothing);
    }

    #[test]
    fn the_map_holds_every_screen() {
        let screen = |x, y, width, height| MapScreen {
            label: String::new(),
            name: String::new(),
            area: Rectangle {
                x,
                y,
                width,
                height,
            },
            is_selected: false,
        };
        let screens = [
            screen(0.0, 0.0, 2560.0, 1440.0),
            screen(2560.0, -200.0, 1920.0, 1080.0),
        ];
        let bounds = Rectangle::new(Point::new(300.0, 90.0), Size::new(700.0, HEIGHT));
        let scale = Scale::new(&screens, bounds).unwrap();
        for one in &screens {
            assert!(scale.place(one.area).is_within(&bounds));
        }
        assert!(Scale::new(&[], bounds).is_none());
    }
}
