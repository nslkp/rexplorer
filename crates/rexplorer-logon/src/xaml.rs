//! The few public functions of XAML that we need. The `windows` crate no longer describes them:
//! identities and places come from `windows.ui.xaml.h` of the Windows SDK.
//!
//! Everything here must be called on the thread of the page.

use std::ffi::c_void;
use std::fmt::Write as _;

use windows::Foundation::IPropertyValue;
use windows::UI::Composition::Visual;
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::core::{GUID, HRESULT, HSTRING, IInspectable, IUnknown, Interface, Result};

/// A class whose shared functions we use, with the interface that holds them.
type Class = (&'static str, GUID);

/// Place of the first function of a `WinRT` interface, after those that all of them have.
const FIRST: usize = 6;

const ELEMENT: GUID = GUID::from_u128(0x676d0be9_b65c_41c6_ba40_58cf87f201c1);
const OBJECT: GUID = GUID::from_u128(0x5c526665_f60e_4912_af59_5fe0680f089d);
const FRAMEWORK_ELEMENT: GUID = GUID::from_u128(0xa391d09b_4a99_4b7c_9d8d_6fa5d01f6fbf);
const PANEL: GUID = GUID::from_u128(0xa50a4bbd_8361_469c_90da_e9a40c7474df);
const WINDOW: GUID = GUID::from_u128(0x3276167d_c9f6_462d_9de2_ae4c1fd8c2e5);

/// The host of the pages of Windows itself, `LogonUI.exe` included. The Windows SDK does not describe
/// it: identities and places are those `Windows.UI.Logon.dll` and `Windows.UI.XamlHost.dll` use.
const PRESENTER: GUID = GUID::from_u128(0x8438b07a_9ce8_4e22_ab5d_811d84699566);
const PRESENTERS: Class = (
    "Windows.UI.Xaml.Hosting.XamlPresenter",
    GUID::from_u128(0xd0c1e6c3_1d35_4770_9c3b_e3ff2eefcc25),
);

const WINDOWS: Class = (
    "Windows.UI.Xaml.Window",
    GUID::from_u128(0x93328409_4ea1_4afa_83dc_0c4e73e88bb1),
);
const FOCUS: Class = (
    "Windows.UI.Xaml.Input.FocusManager",
    GUID::from_u128(0x1eccd326_8182_4482_826a_0918e9ed9af7),
);
const TREE: Class = (
    "Windows.UI.Xaml.Media.VisualTreeHelper",
    GUID::from_u128(0xe75758c4_d25d_4b1d_971f_596f17f12baa),
);
const READER: Class = (
    "Windows.UI.Xaml.Markup.XamlReader",
    GUID::from_u128(0x9891c6bd_534f_4955_b85a_8a8dc0dca602),
);
const PREVIEW: Class = (
    "Windows.UI.Xaml.Hosting.ElementCompositionPreview",
    GUID::from_u128(0x08c92b38_ec99_4c55_bc85_a1c180b27646),
);
const PROPERTIES: Class = (
    "Windows.UI.Xaml.DependencyProperty",
    GUID::from_u128(0x49e5f28f_8259_4d5c_aae0_83d56dbb68d9),
);
const ELEMENTS: Class = (
    "Windows.UI.Xaml.UIElement",
    GUID::from_u128(0x58d3573b_f52c_45be_988b_a5869564873c),
);
const FRAMEWORK_ELEMENTS: Class = (
    "Windows.UI.Xaml.FrameworkElement",
    GUID::from_u128(0x48383032_fbeb_4f8a_aed2_ee21fb27a57b),
);
const CONTROLS: Class = (
    "Windows.UI.Xaml.Controls.Control",
    GUID::from_u128(0xaee1ca45_c910_5dab_a266_fdf50c0bedd2),
);
const PANELS: Class = (
    "Windows.UI.Xaml.Controls.Panel",
    GUID::from_u128(0xf23d6b5d_8330_47a6_a046_25f509b25232),
);
const GRIDS: Class = (
    "Windows.UI.Xaml.Controls.Grid",
    GUID::from_u128(0x2d666658_58b6_4a1b_841b_875ba93b5d6a),
);
const SHAPES: Class = (
    "Windows.UI.Xaml.Shapes.Shape",
    GUID::from_u128(0x1d7b4c55_9df3_48dc_9194_9d306faa6089),
);
const TEXTS: Class = (
    "Windows.UI.Xaml.Controls.TextBlock",
    GUID::from_u128(0x193ec042_a847_4552_b4e8_db36655b840a),
);
const BORDERS: Class = (
    "Windows.UI.Xaml.Controls.Border",
    GUID::from_u128(0xb81d1639_e911_4fd7_a4c4_b9c7f008b7fc),
);
const CONTENTS: Class = (
    "Windows.UI.Xaml.Controls.ContentPresenter",
    GUID::from_u128(0xff8be292_af28_47eb_a5c3_dc44ced40fd2),
);

/// `IReference<Thickness>`.
const SIDES: GUID = GUID::from_u128(0xa19f7ba8_d8cd_5df2_ab44_fefd26644484);

/// A link to the template of a control: writing it back is accepted, then shows nothing. What it gives
/// is kept instead.
const LINK: &str = "Windows.UI.Xaml.Data.";

/// A property, by the class that owns it and its place there.
#[derive(Clone, Copy)]
pub struct Property(Class, usize);

pub const OPACITY: Property = Property(ELEMENTS, 24);
pub const SHOWN_HEIGHT: Property = Property(FRAMEWORK_ELEMENTS, 3);
pub const VISIBILITY: Property = Property(ELEMENTS, 30);
/// Width, height, alignments and margin.
pub const PLACE: [Property; 5] = [
    Property(FRAMEWORK_ELEMENTS, 4),
    Property(FRAMEWORK_ELEMENTS, 5),
    Property(FRAMEWORK_ELEMENTS, 10),
    Property(FRAMEWORK_ELEMENTS, 11),
    MARGIN,
];
pub const FILL: Property = Property(SHAPES, 0);
pub const CONTROL_CORNERS: Property = Property(CONTROLS, 1);
/// Background, color of the edge, corners.
pub const GRID_FRAME: [Property; 3] = [Property(PANELS, 0), Property(GRIDS, 0), Property(GRIDS, 2)];
pub const GRID_PADDING: Property = Property(GRIDS, 3);
pub const FOREGROUND: Property = Property(TEXTS, 6);
pub const MARGIN: Property = Property(FRAMEWORK_ELEMENTS, 12);
pub const FONT_SIZE: Property = Property(TEXTS, 0);
pub const FONT_FAMILY: Property = Property(TEXTS, 1);
pub const FONT_WEIGHT: Property = Property(TEXTS, 2);
/// Color and width of the edge, background, corners.
pub const BORDER_FRAME: [Property; 4] = [
    Property(BORDERS, 0),
    Property(BORDERS, 1),
    Property(BORDERS, 2),
    Property(BORDERS, 3),
];
pub const BORDER_COLORS: [Property; 2] = [BORDER_FRAME[0], BORDER_FRAME[2]];
/// Color and width of the edge, corners, background.
pub const CONTENT_FRAME: [Property; 4] = [
    Property(CONTENTS, 4),
    Property(CONTENTS, 5),
    Property(CONTENTS, 6),
    Property(CONTENTS, 8),
];

/// Function at `place` of the interface `object` points to.
///
/// # Safety
/// `F` must be the type of that function.
unsafe fn function<F: Copy>(object: &IUnknown, place: usize) -> F {
    // SAFETY: Every COM object starts with the address of its table; the type is guaranteed by the
    // caller.
    unsafe {
        let table = *object.as_raw().cast::<*const *const c_void>();
        std::mem::transmute_copy(&*table.add(FIRST + place))
    }
}

/// The same object, through another of its interfaces.
fn through(object: &IUnknown, interface: &GUID) -> Result<IUnknown> {
    let mut other = std::ptr::null_mut();
    // SAFETY: The answer is an object we own.
    unsafe {
        object.query(interface, &raw mut other).ok()?;
        own(other)
    }
}

/// # Safety
/// `object` must be null or an object given to us.
unsafe fn own(object: *mut c_void) -> Result<IUnknown> {
    if object.is_null() {
        return Err(E_POINTER.into());
    }
    // SAFETY: Guaranteed by the caller.
    Ok(unsafe { IUnknown::from_raw(object) })
}

fn class((name, interface): Class) -> Result<IUnknown> {
    // SAFETY: Nothing to respect.
    let factory: IInspectable = unsafe { RoGetActivationFactory(&HSTRING::from(name)) }?;
    through(&factory.cast()?, &interface)
}

/// Calls a function that takes nothing and gives an object.
///
/// # Safety
/// The function at `place` must be one of these.
unsafe fn read(object: &IUnknown, place: usize) -> Result<IUnknown> {
    type Read = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
    let mut answer = std::ptr::null_mut();
    // SAFETY: Guaranteed by the caller.
    unsafe {
        function::<Read>(object, place)(object.as_raw(), &raw mut answer).ok()?;
        own(answer)
    }
}

/// Calls a function that takes an object and gives another one.
///
/// # Safety
/// The function at `place` must be one of these, and take this interface of `argument`.
unsafe fn ask(object: &IUnknown, place: usize, argument: *mut c_void) -> Result<IUnknown> {
    type Ask = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;
    let mut answer = std::ptr::null_mut();
    // SAFETY: Guaranteed by the caller.
    unsafe {
        function::<Ask>(object, place)(object.as_raw(), argument, &raw mut answer).ok()?;
        own(answer)
    }
}

impl Property {
    fn find(self) -> Result<IUnknown> {
        // SAFETY: Every property is given by a function of this kind.
        unsafe { read(&class(self.0)?, self.1) }
    }
}

enum Written {
    /// Nowhere on the element: the value comes from elsewhere, such as a style.
    Absent,
    Empty,
    Object(IUnknown),
}

/// Value of a property, as it was written and as it is shown.
pub struct Value {
    written: Written,
    /// None when there is nothing.
    shown: Option<IUnknown>,
}

impl Value {
    pub fn number(&self) -> Option<f64> {
        let value: IPropertyValue = self.shown.as_ref()?.cast().ok()?;
        value.GetDouble().ok()
    }

    /// Left, top, right and bottom of a margin.
    pub fn sides(&self) -> Option<[f64; 4]> {
        type Read = unsafe extern "system" fn(*mut c_void, *mut [f64; 4]) -> HRESULT;
        let value = through(self.shown.as_ref()?, &SIDES).ok()?;
        let mut sides = [0.0; 4];
        // SAFETY: The only function of this interface gives a `Thickness`, made of four numbers.
        unsafe { function::<Read>(&value, 0)(value.as_raw(), &raw mut sides) }
            .ok()
            .ok()?;
        Some(sides)
    }
}

/// Something on the page.
#[derive(Clone)]
pub struct Element(IUnknown);

impl Element {
    /// Makes the element that a text describes, as in the file of a page.
    pub fn new(kind: &str, attributes: &str) -> Result<Self> {
        const NAMES: &str = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
        let text = HSTRING::from(format!("<{kind} xmlns=\"{NAMES}\" {attributes}/>"));
        // SAFETY: `Load` takes a text, which outlives the call.
        unsafe { ask(&class(READER)?, 0, std::mem::transmute_copy(&text)) }.map(Self)
    }

    /// The top of the page shown by this thread, and how it was found. Otherwise, why it was not.
    pub fn root() -> std::result::Result<(Self, &'static str), String> {
        // SAFETY: The first function gives the host of this thread, or an error; the second one what
        // it shows.
        let by_host = || unsafe {
            let host = through(&read(&class(PRESENTERS)?, 0)?, &PRESENTER)?;
            read(&host, 0)
        };
        // SAFETY: Each function is of the kind that is called.
        let by_window = || unsafe {
            let window = through(&read(&class(WINDOWS)?, 0)?, &WINDOW)?;
            read(&window, 2)
        };
        // SAFETY: Same as above.
        let by_focus = || unsafe { read(&class(FOCUS)?, 0) };
        let ways: [(&str, &dyn Fn() -> Result<IUnknown>); 3] = [
            ("host", &by_host),
            ("window", &by_window),
            ("focus", &by_focus),
        ];
        let mut reasons = String::new();
        for (way, find) in ways {
            match find() {
                Ok(element) => {
                    let mut top = Self(element);
                    while let Ok(parent) = top.parent() {
                        top = parent;
                    }
                    return Ok((top, way));
                }
                Err(err) => {
                    let _ = write!(reasons, "{way} {:#x} ", err.code().0);
                }
            }
        }
        Err(reasons)
    }

    /// Tells an element from the others, as long as it is kept.
    pub fn id(&self) -> usize {
        self.0
            .cast::<IUnknown>()
            .map_or(0, |object| object.as_raw() as usize)
    }

    pub fn kind(&self) -> String {
        self.0
            .cast::<IInspectable>()
            .and_then(|object| object.GetRuntimeClassName())
            .map_or_else(|_| String::new(), |name| name.to_string_lossy())
    }

    /// Name given by the author of the page.
    pub fn name(&self) -> String {
        type Name = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
        let mut name = HSTRING::new();
        if let Ok(element) = through(&self.0, &FRAMEWORK_ELEMENT) {
            // SAFETY: An empty text is a null address, replaced by a text we own.
            let _ =
                unsafe { function::<Name>(&element, 27)(element.as_raw(), (&raw mut name).cast()) };
        }
        name.to_string_lossy()
    }

    pub fn parent(&self) -> Result<Self> {
        let object = through(&self.0, &OBJECT)?;
        // SAFETY: `GetParent` takes an object of the page.
        unsafe { ask(&class(TREE)?, 6, object.as_raw()) }.map(Self)
    }

    pub fn children(&self) -> Vec<Self> {
        type Count = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i32) -> HRESULT;
        type Child =
            unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut *mut c_void) -> HRESULT;
        let (Ok(tree), Ok(object)) = (class(TREE), through(&self.0, &OBJECT)) else {
            return Vec::new();
        };
        let mut count = 0;
        // SAFETY: Both functions take an object of the page; the answers are ours.
        unsafe {
            let known = function::<Count>(&tree, 5)(tree.as_raw(), object.as_raw(), &raw mut count);
            if known.is_err() {
                return Vec::new();
            }
            (0..count)
                .filter_map(|index| {
                    let mut child = std::ptr::null_mut();
                    function::<Child>(&tree, 4)(
                        tree.as_raw(),
                        object.as_raw(),
                        index,
                        &raw mut child,
                    )
                    .ok()
                    .ok()?;
                    own(child).ok().map(Self)
                })
                .collect()
        }
    }

    pub fn get(&self, property: Property) -> Result<Value> {
        let object = through(&self.0, &OBJECT)?;
        let property = property.find()?;
        // SAFETY: `ReadLocalValue` and `GetValue` take a property; the other one gives the mark of an
        // absence.
        unsafe {
            let absent = Self(read(&class(PROPERTIES)?, 0)?).id();
            let shown = ask(&object, 0, property.as_raw()).ok();
            let written = match ask(&object, 3, property.as_raw()).map(Self) {
                Ok(value) if value.id() == absent => Written::Absent,
                Ok(value) if value.kind().starts_with(LINK) => {
                    shown.clone().map_or(Written::Empty, Written::Object)
                }
                Ok(value) => Written::Object(value.0),
                Err(err) if err.code() == E_POINTER => Written::Empty,
                Err(err) => return Err(err),
            };
            Ok(Value { written, shown })
        }
    }

    /// Writes a value given by [`Element::get`].
    pub fn set(&self, property: Property, value: &Value) -> Result<()> {
        type Set = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT;
        let object = through(&self.0, &OBJECT)?;
        let property = property.find()?;
        let write = |value: Option<&IUnknown>| {
            let value = value
                .map(|value| through(value, &IInspectable::IID))
                .transpose()?;
            let value = value
                .as_ref()
                .map_or(std::ptr::null_mut(), IUnknown::as_raw);
            // SAFETY: `SetValue` takes a property and a value of any kind, or nothing.
            unsafe { function::<Set>(&object, 1)(object.as_raw(), property.as_raw(), value) }.ok()
        };
        match (&value.written, &value.shown) {
            (Written::Absent, None) => Ok(()),
            (Written::Absent, Some(shown)) => write(Some(shown)),
            (Written::Empty, _) => write(None),
            (Written::Object(object), shown) => write(Some(object))
                .or_else(|err| shown.as_ref().map_or(Err(err), |shown| write(Some(shown)))),
        }
    }

    /// Puts back a value given by [`Element::get`]. The element follows its style again when it did,
    /// but it does not get a lost link to its template back: then it keeps what this link gave.
    pub fn put_back(&self, property: Property, value: &Value) -> Result<()> {
        type Clear = unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT;
        if matches!(value.written, Written::Absent) {
            let object = through(&self.0, &OBJECT)?;
            let found = property.find()?;
            // SAFETY: `ClearValue` takes a property.
            unsafe { function::<Clear>(&object, 2)(object.as_raw(), found.as_raw()) }.ok()?;
            let id = |value: Option<IUnknown>| value.map(|value| Self(value).id());
            if id(self.get(property)?.shown) == id(value.shown.clone()) {
                return Ok(());
            }
        }
        self.set(property, value)
    }

    /// The list of what a panel holds.
    fn list(&self) -> Result<IUnknown> {
        // SAFETY: The first function of a panel gives it.
        unsafe { read(&through(&self.0, &PANEL)?, 0) }
    }

    /// Puts `child` under everything else in a panel.
    pub fn insert_first(&self, child: &Self) -> Result<()> {
        type Insert = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> HRESULT;
        let list = self.list()?;
        let child = through(&child.0, &ELEMENT)?;
        // SAFETY: `InsertAt` of a list of elements.
        unsafe { function::<Insert>(&list, 5)(list.as_raw(), 0, child.as_raw()) }.ok()
    }

    pub fn remove(&self, child: &Self) -> Result<()> {
        type Find =
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u32, *mut u8) -> HRESULT;
        type Remove = unsafe extern "system" fn(*mut c_void, u32) -> HRESULT;
        let list = self.list()?;
        let child = through(&child.0, &ELEMENT)?;
        let (mut index, mut found) = (0, 0);
        // SAFETY: `IndexOf` and `RemoveAt` of a list of elements.
        unsafe {
            function::<Find>(&list, 3)(
                list.as_raw(),
                child.as_raw(),
                &raw mut index,
                &raw mut found,
            )
            .ok()?;
            if found != 0 {
                function::<Remove>(&list, 6)(list.as_raw(), index).ok()?;
            }
        }
        Ok(())
    }

    /// What draws the element.
    pub fn visual(&self) -> Result<Visual> {
        let element = through(&self.0, &ELEMENT)?;
        // SAFETY: `GetElementVisual` takes an element.
        unsafe { ask(&class(PREVIEW)?, 0, element.as_raw()) }?.cast()
    }

    /// Draws `visual` over the element, or nothing.
    pub fn cover(&self, visual: Option<&Visual>) -> Result<()> {
        type Cover = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT;
        let element = through(&self.0, &ELEMENT)?;
        let preview = class(PREVIEW)?;
        let visual = visual.map_or(std::ptr::null_mut(), Interface::as_raw);
        // SAFETY: `SetElementChildVisual` takes an element and what to draw.
        unsafe { function::<Cover>(&preview, 2)(preview.as_raw(), element.as_raw(), visual) }.ok()
    }
}
