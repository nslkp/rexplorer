//! Look of the sign-in page. Elements are found by the names Microsoft gave them, and only their
//! appearance changes: what is typed or shown in them is never read.

use std::collections::HashSet;

use windows::Win32::Foundation::E_POINTER;
use windows::core::{Error, Result};

use crate::lens;
use crate::xaml::{
    BORDER_COLORS, BORDER_FRAME, CONTENT_FRAME, CONTROL_CORNERS, Element, FILL, FONT_FAMILY,
    FONT_SIZE, FONT_WEIGHT, FOREGROUND, GRID_FRAME, GRID_PADDING, MARGIN, OPACITY, PLACE, Property,
    SHOWN_HEIGHT, VISIBILITY, Value,
};

const BORDER: &str = "Windows.UI.Xaml.Controls.Border";
const BUTTON: &str = "Windows.UI.Xaml.Controls.Button";
const TEXT_BLOCK: &str = "Windows.UI.Xaml.Controls.TextBlock";
const SHAPE: &str = "Windows.UI.Xaml.Shapes.Rectangle";
const PANEL: &str = "Windows.UI.Xaml.Controls.Grid";
const CONTENT: &str = "Windows.UI.Xaml.Controls.ContentPresenter";

/// A model holding the values, and those to take from it.
type Look<'a> = (&'a str, &'a str, &'a [Property]);

const TEXT: &[Property] = &[FONT_FAMILY, FONT_WEIGHT, FONT_SIZE, OPACITY];
const FADED: Look = ("Border", "Opacity=\"0.85\"", &[OPACITY]);

/// Elements that only change a few properties.
const LOOKS: [(&str, Look); 6] = [
    (
        "TimeText",
        (
            "TextBlock",
            "FontFamily=\"Segoe UI Variable Display\" FontWeight=\"SemiBold\" FontSize=\"112\" Opacity=\"0.92\"",
            TEXT,
        ),
    ),
    (
        "DayOfWeekText",
        (
            "TextBlock",
            "FontFamily=\"Segoe UI Variable Display\" FontWeight=\"SemiBold\" FontSize=\"24\" Opacity=\"0.88\"",
            TEXT,
        ),
    ),
    (
        "DisplayName",
        (
            "TextBlock",
            "FontFamily=\"Segoe UI Variable Display\" FontWeight=\"SemiBold\" FontSize=\"22\" Opacity=\"1\"",
            TEXT,
        ),
    ),
    // The veil that hides the picture: our glass needs something to bend.
    (
        "LogonBackgroundBackdrop",
        ("Border", "Opacity=\"0.35\"", &[OPACITY]),
    ),
    ("CapsLockWarning", FADED),
    ("CredentialCapsLockWarning", FADED),
];

/// The clock of the lock screen is a little bigger than the one of Windows, which already follows the
/// size of the screen.
const CLOCK: [(&str, f64); 2] = [("Time", 1.2), ("Date", 1.1)];
const CLOCK_TEXT: &[Property] = &[FONT_FAMILY, FONT_WEIGHT, FONT_SIZE, FOREGROUND];

/// Everything under this element belongs to the lock screen, whose buttons have a look of their own.
const LOCK: &str = "LockRootGrid";
/// The network panel, a page shared with the rest of Windows: it stays as it is.
const FOREIGN: &str = "LogonFrameGrid";
/// Taller buttons are not made to be seen: they cover the page to close what is open.
const TALLEST_BUTTON: f64 = 80.0;
/// Dots over the picture that tell more about it, their bubbles and their shadows.
const SPOT: &str = "SpotRectangle";
const BUBBLE: &str = "ExpandoBackground";
const SHADOWS: [&str; 2] = ["SpotDropShadow", "ExpandoDropShadow"];
/// Weather and other cards, then the music being played.
const CARDS: [&str; 2] = ["WidgetFrameGrid", "MediaTransportControls"];

/// Frame of the text fields, the password included. It holds no text.
const FIELD: &str = "BorderElement";
/// Buttons that go with a text field, already on its glass: they only get a light disc.
const ARROWS: [&str; 2] = ["SubmitButton", "PasswordBoxSubmitButton"];
const DISC: &str =
    "Width=\"24\" Height=\"24\" CornerRadius=\"12\" Background=\"#38FFFFFF\" Grid.ColumnSpan=\"9\"";

/// More than any element needs: the ends are then fully round.
const ROUND: f32 = 100.0;
const SOFT: f32 = 22.0;

/// Shows nothing, but still catches the pointer.
const FLAT: &str =
    "Background=\"#00FFFFFF\" BorderBrush=\"#00FFFFFF\" BorderThickness=\"0\" CornerRadius=\"100\"";
const PLAIN: &str = "Background=\"#24FFFFFF\" BorderBrush=\"#66FFFFFF\" BorderThickness=\"1\"";
const BARE: &str = "Background=\"#00FFFFFF\" BorderBrush=\"#00FFFFFF\" BorderThickness=\"0\"";
const CLEAR: Look = ("Border", FLAT, &BORDER_COLORS);
const CLEAR_SHAPE: Look = ("Rectangle", "Fill=\"#00FFFFFF\"", &[FILL]);
const CLEAR_CARD: Look = (
    "Grid",
    "Background=\"#00FFFFFF\" BorderBrush=\"#00FFFFFF\" CornerRadius=\"22\"",
    &GRID_FRAME,
);
const EVERYWHERE: &str = "Grid.ColumnSpan=\"9\" Grid.RowSpan=\"9\"";

/// Keeps the text away from the round end of the glass.
const INSIDE: Look = ("Border", "Margin=\"8,0,0,0\"", &[MARGIN]);
const HIDDEN: Look = ("Border", "Opacity=\"0\"", &[OPACITY]);
const GONE: Look = ("Border", "Visibility=\"Collapsed\"", &[VISIBILITY]);

enum Change {
    Property(Element, Property, Value),
    Glass(Element),
    Child(Element, Element),
}

#[derive(Default)]
pub struct Painter {
    /// Elements already seen to. Those we changed are kept in `changes`, which keeps their identity;
    /// `LogonUI.exe` closes at each sign-in and takes everything with it.
    done: HashSet<usize>,
    kept: Vec<Element>,
    changes: Vec<Change>,
    /// An element that fades, the glass put under it, and the last opacity given to this glass.
    fading: Vec<(Element, Element, Option<f64>)>,
}

impl Painter {
    /// Dresses what is new under `root`. An element that refuses keeps the look of Windows: it is
    /// given to `refused` with the reason.
    pub fn visit(&mut self, root: &Element, refused: &mut dyn FnMut(&str, &Error)) {
        let mut waiting = vec![(root.clone(), false)];
        while let Some((element, locked)) = waiting.pop() {
            let name = element.name();
            if name == FOREIGN {
                continue;
            }
            let locked = locked || name == LOCK;
            let dressed = if locked {
                self.dress_lock(&element, &name)
            } else {
                self.dress_logon(&element, &name)
            };
            if let Err(err) = dressed {
                let name = if name.is_empty() {
                    element.kind()
                } else {
                    name
                };
                refused(&name, &err);
            }
            waiting.extend(element.children().into_iter().map(|child| (child, locked)));
        }
        for (element, glass, last) in &mut self.fading {
            if let Ok(opacity) = element.get(OPACITY)
                && opacity.number() != *last
                && glass.set(OPACITY, &opacity).is_ok()
            {
                *last = opacity.number();
            }
        }
    }

    fn dress_logon(&mut self, element: &Element, name: &str) -> Result<()> {
        let kind = element.kind();
        if kind == BUTTON {
            // Without a height, it is not shown yet: a next visit will do.
            let height = element.get(SHOWN_HEIGHT)?.number().unwrap_or_default();
            if height <= 0.0 || height > TALLEST_BUTTON {
                return Ok(());
            }
            let arrow = ARROWS.contains(&name) || beside_field(element);
            return match content(element) {
                Some((content, panel)) if self.is_new(&content) => {
                    // Windows flattens the corners that are larger than the button.
                    let corners = format!("CornerRadius=\"{:.0}\"", (height / 2.0).floor());
                    self.dress_content(&content, panel.as_ref(), arrow, &corners)?;
                    // The line around the button that has the focus follows this.
                    self.apply(element, &("Button", &corners, &[CONTROL_CORNERS]))
                }
                _ => Ok(()),
            };
        }
        if let Some((_, look)) = LOOKS.iter().find(|(other, _)| *other == name) {
            if self.is_new(element) {
                return self.apply(element, look);
            }
        } else if name == FIELD && kind == BORDER && self.is_new(element) {
            return self.dress_field(element);
        }
        Ok(())
    }

    fn dress_lock(&mut self, element: &Element, name: &str) -> Result<()> {
        if let Some((_, scale)) = CLOCK.iter().find(|(other, _)| *other == name) {
            if element.kind() == TEXT_BLOCK && self.is_new(element) {
                return self.dress_clock(element, *scale);
            }
        } else if SHADOWS.contains(&name) {
            if self.is_new(element) {
                return self.apply(element, &GONE);
            }
        } else if CARDS.contains(&name) {
            if element.kind() == PANEL && self.is_new(element) {
                return self.dress_card(element);
            }
        } else if (name == SPOT || name == BUBBLE) && self.is_new(element) {
            return self.dress_spot(element, if name == SPOT { ROUND } else { SOFT });
        }
        Ok(())
    }

    fn is_new(&mut self, element: &Element) -> bool {
        let new = self.done.insert(element.id());
        if new {
            self.kept.push(element.clone());
        }
        new
    }

    fn dress_clock(&mut self, text: &Element, scale: f64) -> Result<()> {
        let size = text.get(FONT_SIZE)?.number().ok_or(E_POINTER)? * scale;
        let values = format!(
            "FontFamily=\"Segoe UI Variable Display\" FontWeight=\"SemiBold\" FontSize=\"{size:.0}\" Foreground=\"#EBFFFFFF\""
        );
        self.apply(text, &("TextBlock", &values, CLOCK_TEXT))
    }

    /// What such an element holds would be hidden by a glass drawn over it: the glass then goes under
    /// it, at the same place, and fades with it.
    fn dress_spot(&mut self, spot: &Element, radius: f32) -> Result<()> {
        let kind = spot.kind();
        if kind != BORDER && kind != SHAPE {
            return Ok(());
        }
        if spot.children().is_empty() {
            self.glaze(spot, radius)?;
        } else {
            let panel = spot.parent()?;
            if panel.kind() != PANEL {
                return Ok(());
            }
            let glass = self.put_under(&panel, EVERYWHERE)?;
            for property in PLACE {
                glass.set(property, &spot.get(property)?)?;
            }
            self.glaze(&glass, radius)?;
            self.fading.push((spot.clone(), glass, None));
        }
        self.apply(spot, if kind == SHAPE { &CLEAR_SHAPE } else { &CLEAR })
    }

    /// The edge of some cards is drawn by an empty element beside them.
    fn dress_card(&mut self, card: &Element) -> Result<()> {
        let sides = card.get(GRID_PADDING)?.sides().unwrap_or_default();
        let [left, top, right, bottom] = sides.map(|side| -side);
        let attributes = format!("{EVERYWHERE} Margin=\"{left},{top},{right},{bottom}\"");
        let glass = self.put_under(card, &attributes)?;
        self.glaze(&glass, SOFT)?;
        self.apply(card, &CLEAR_CARD)?;
        for other in card.parent()?.children() {
            if other.kind() == BORDER && other.children().is_empty() && self.is_new(&other) {
                self.apply(&other, &CLEAR)?;
            }
        }
        Ok(())
    }

    /// The page draws a second frame around the field and its button: the glass takes its place, so
    /// that there is only one.
    fn dress_field(&mut self, field: &Element) -> Result<()> {
        let Some(around) = surroundings(field) else {
            self.glaze(field, ROUND)?;
            return self.apply(field, &("Border", FLAT, &BORDER_FRAME));
        };
        let glass = self.put_under(&around.panel, EVERYWHERE)?;
        self.glaze(&glass, ROUND)?;
        self.apply(&around.frame, &CLEAR)?;
        self.apply(field, &HIDDEN)?;
        self.apply(&around.control, &INSIDE)
    }

    /// Puts a new element in a panel, under the rest.
    fn put_under(&mut self, panel: &Element, attributes: &str) -> Result<Element> {
        let under = Element::new("Border", attributes)?;
        panel.insert_first(&under)?;
        self.changes
            .push(Change::Child(panel.clone(), under.clone()));
        Ok(under)
    }

    /// A glass drawn over a button would hide its symbol. It goes in the panel, under the rest; a
    /// button that has none only gets a light background.
    fn dress_content(
        &mut self,
        content: &Element,
        panel: Option<&Element>,
        arrow: bool,
        corners: &str,
    ) -> Result<()> {
        let Some(panel) = panel else {
            let look = format!("{PLAIN} {corners}");
            return self.apply(content, &("ContentPresenter", &look, &CONTENT_FRAME));
        };
        if arrow {
            self.put_under(panel, DISC)?;
        } else {
            let glass = self.put_under(panel, EVERYWHERE)?;
            self.glaze(&glass, ROUND)?;
        }
        // Windows still lights it up under the pointer.
        let look = format!("{BARE} {corners}");
        self.apply(content, &("ContentPresenter", &look, &CONTENT_FRAME))
    }

    fn glaze(&mut self, element: &Element, radius: f32) -> Result<()> {
        let glass = lens::build(&element.visual()?, radius)?;
        element.cover(Some(&glass))?;
        self.changes.push(Change::Glass(element.clone()));
        Ok(())
    }

    fn apply(&mut self, element: &Element, (kind, values, properties): &Look) -> Result<()> {
        let model = Element::new(kind, values)?;
        for property in *properties {
            let value = model.get(*property)?;
            let old = element.get(*property)?;
            element.set(*property, &value)?;
            self.changes
                .push(Change::Property(element.clone(), *property, old));
        }
        Ok(())
    }

    /// Gives every element its first look back, the last change first.
    pub fn restore(&mut self) -> Result<()> {
        let mut result = Ok(());
        while let Some(change) = self.changes.pop() {
            result = result.and(match change {
                Change::Property(element, property, old) => element.put_back(property, &old),
                Change::Glass(element) => element.cover(None),
                Change::Child(panel, glass) => panel.remove(&glass),
            });
        }
        self.done.clear();
        self.kept.clear();
        self.fading.clear();
        lens::forget();
        result
    }
}

/// What the page puts around the frame of a text field.
struct Surroundings {
    control: Element,
    panel: Element,
    frame: Element,
}

fn surroundings(field: &Element) -> Option<Surroundings> {
    let mut control = field.parent().ok()?;
    while control.kind() == PANEL {
        control = control.parent().ok()?;
    }
    let panel = control.parent().ok()?;
    let frame = panel.parent().ok()?;
    (panel.kind() == PANEL && frame.kind() == BORDER).then_some(Surroundings {
        control,
        panel,
        frame,
    })
}

/// Whether a button belongs to a text field.
fn beside_field(button: &Element) -> bool {
    button.parent().is_ok_and(|panel| {
        panel.children().iter().any(|other| {
            let kind = other.kind();
            kind.ends_with("PasswordBox") || kind.ends_with("EditField")
        })
    })
}

/// The content of a button, and the panel around it if there is one.
fn content(button: &Element) -> Option<(Element, Option<Element>)> {
    let is_content = |element: &Element| element.kind() == CONTENT;
    let first = button.children().into_iter().next()?;
    if is_content(&first) {
        return Some((first, None));
    }
    if first.kind() != PANEL {
        return None;
    }
    let content = first.children().into_iter().find(is_content)?;
    Some((content, Some(first)))
}

/// Type and name of everything under `root`, to complete the lists above.
pub fn describe(root: &Element) -> String {
    let mut text = String::new();
    let mut waiting = vec![(root.clone(), 0)];
    while let Some((element, depth)) = waiting.pop() {
        let line = format!(
            "{}{} [{}]\n",
            "  ".repeat(depth),
            element.kind(),
            element.name()
        );
        text.push_str(&line);
        waiting.extend(
            element
                .children()
                .into_iter()
                .rev()
                .map(|child| (child, depth + 1)),
        );
    }
    text
}
