//! Process that talks to the modules behind the settings of Windows.
//!
//! Windows gives every one of its settings a module that knows how to read and change it, listed
//! in the registry. They are the ones its own Settings application uses, so that rights, policies
//! and side effects stay what Windows wants. They run here, away from the interface: one that
//! crashes or hangs only takes this process with it.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use windows::Foundation::Collections::ValueSet;
use windows::Foundation::{IPropertyValue, PropertyType, PropertyValue};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    SetUnhandledExceptionFilter,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows::Win32::System::WinRT::{HSTRING_HEADER, WindowsCreateStringReference};
use windows::Win32::UI::Shell::{IOpenControlPanel, OpenControlPanel};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage,
};
use windows::core::{HRESULT, HSTRING, IInspectable, Interface, PCSTR, PCWSTR};

use self::interfaces::{Area, IObjects, ISettingItem, ISettings, ISettingsView};
use super::{Act, ActKind, Kind, Order, Reply, Setting, Value};
use crate::desktop::to_wide_null;
use crate::registry::{self, Hive, RegistryValue};

const SETTINGS_KEY: &str = r"SOFTWARE\Microsoft\SystemSettings\SettingId";
/// Pause between two looks at the settings on screen.
const REFRESH: Duration = Duration::from_millis(700);
/// Longest list worth showing.
const LONGEST: u32 = 600;
/// Lists inside lists stop there.
const DEEPEST: u8 = 3;

/// Where the modules put the name of a device or an application, best first.
const NAMES: [&str; 7] = [
    "DisplayName",
    "Name",
    "DeviceName",
    "AppName",
    "CategoryName",
    "FriendlyName",
    "UpdateName",
];
/// Where they put its state.
const DETAILS: [&str; 10] = [
    "DeviceStatus",
    "Status",
    "PackageSize",
    "Publisher",
    "DiskSpaceUsage",
    "SubDescription",
    "ActionDescription",
    "AdditionalDescription",
    "LastUsedDate",
    "UpdateInstallDate",
];
/// Where they put what can be done with it.
const ACTS: [(&str, ActKind); 9] = [
    ("ConnectDevice", ActKind::Connect),
    ("DisconnectDevice", ActKind::Disconnect),
    ("OpenPrintQueueHandler", ActKind::Queue),
    ("ManageAction", ActKind::Manage),
    ("ModifyAction", ActKind::Modify),
    ("MoveAction", ActKind::Move),
    ("RemoveAction", ActKind::Remove),
    ("RemoveDevice", ActKind::Remove),
    ("UninstallAction", ActKind::Uninstall),
];

/// Settings that open a control panel with a right that only the application of Windows has:
/// name of the panel, then its page.
const PANELS: [(&str, &str, &str); 4] = [
    (
        "SystemSettings_XLinks_CPL_Sound_Link",
        "Microsoft.Sound",
        "",
    ),
    (
        "SystemSettings_Accessibility_MouseLinkLegacy",
        "Microsoft.Mouse",
        "",
    ),
    (
        "SystemSettings_XLinks_CPL_DeviceManager_Link",
        "Microsoft.DeviceManager",
        "",
    ),
    (
        "SystemSettings_XLinks_CPL_Sound_Sounds_Link",
        "Microsoft.Sound",
        "2",
    ),
];

/// Settings that tell which screen the rest of their page is about. Their modules name one from the
/// start, but say nothing about it until it is chosen.
const SCREENS: [&str; 2] = [
    "SystemSettings_Display_AdvancedDisplaySettingsTargetSelection",
    "SystemSettings_Display_ColorProfileSettingsTargetSelection",
];
/// A page that takes longer shows what is ready.
const PARTIAL: Duration = Duration::from_millis(250);

type GetSetting = unsafe extern "system" fn(
    id: *mut c_void,
    setting: *mut *mut c_void,
    unused: *mut c_void,
) -> HRESULT;

/// Serves the orders of the interface until it goes away.
pub fn run() {
    // Some modules are bound to crash here: the interface goes on without them. Windows would
    // otherwise spend minutes reporting it.
    // SAFETY: both only concern this process.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        SetUnhandledExceptionFilter(Some(die));
    }
    // SAFETY: first COM call of this thread, that lives as long as the process.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let (sender, orders) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let Ok(order) = serde_json::from_str::<Order>(&line) else {
                break;
            };
            if sender.send(order).is_err() {
                break;
            }
        }
        // The interface is gone.
        stop(0);
    });
    Host::default().serve(&orders);
}

unsafe extern "system" fn die(_: *const EXCEPTION_POINTERS) -> i32 {
    stop(1);
    0
}

/// Ends this process at once. A regular exit would wait for modules that may hang.
fn stop(code: u32) {
    // SAFETY: this very process, that holds nothing to save.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), code) };
}

#[derive(Default)]
struct Host {
    page: u64,
    /// Settings on screen, by name.
    roots: Vec<(String, ISettingItem)>,
    /// Everything that was shown, to be found again when the user changes it.
    known: HashMap<u64, ISettingItem>,
    shown: Vec<Setting>,
    /// Whether some modules may still be busy with the page.
    is_loading: bool,
}

impl Host {
    fn serve(&mut self, orders: &Receiver<Order>) {
        let mut last = Instant::now();
        loop {
            match orders.try_recv() {
                Ok(order) => {
                    self.obey(order);
                    last = Instant::now();
                    continue;
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            pump();
            if last.elapsed() >= REFRESH {
                let was_loading = std::mem::take(&mut self.is_loading);
                self.look(was_loading);
                last = Instant::now();
            }
        }
    }

    fn obey(&mut self, order: Order) {
        match order {
            Order::Show {
                page,
                settings,
                screen,
            } => {
                self.page = page;
                self.show(settings, screen);
            }
            Order::Set { handle, value } => {
                let result = self.known.get(&handle).map(|item| change(item, &value));
                self.answer(handle, result);
            }
            Order::Invoke { handle, window } => {
                let result = self.known.get(&handle).map(|item| press(item, window));
                self.answer(handle, result);
            }
        }
    }

    fn show(&mut self, mut settings: Vec<String>, screen: usize) {
        self.roots.clear();
        self.known.clear();
        self.shown.clear();
        self.is_loading = true;
        let start = Instant::now();
        // The screen first: choosing it takes long once the others are there to follow. Then what
        // the modules of videos are slow to prepare comes last.
        let is_slow = |id: &str| id.starts_with("SystemSettings_Video_");
        settings.sort_by_key(|id| (!SCREENS.contains(&id.as_str()), is_slow(id)));
        let mut last = Instant::now();
        let mut is_waiting = true;
        for id in settings {
            let is_first_slow = is_slow(&id) && std::mem::take(&mut is_waiting);
            if !self.roots.is_empty() && (is_first_slow || last.elapsed() >= PARTIAL) {
                self.look(false);
                last = Instant::now();
            }
            say(&Reply::Working(id.clone()));
            match find(&id) {
                Ok(setting) => {
                    if SCREENS.contains(&id.as_str()) {
                        choose_screen(&setting, screen);
                    }
                    self.roots.push((id, setting));
                }
                Err(err) => tracing::debug!(id, %err, "Setting without an answer"),
            }
        }
        // Slow modules go on with what is left once they get to handle their events.
        self.is_loading = start.elapsed() >= PARTIAL;
        self.look(true);
    }

    fn answer(&mut self, handle: u64, result: Option<windows::core::Result<()>>) {
        let error = match result {
            Some(Ok(())) => None,
            Some(Err(err)) => Some(err.message()),
            None => Some(String::new()),
        };
        say(&Reply::Done { handle, error });
        pump();
        self.look(false);
    }

    /// Reads the settings on screen, and tells what changed.
    fn look(&mut self, is_first: bool) {
        let mut known = HashMap::new();
        let mut settings = Vec::with_capacity(self.roots.len());
        for (id, item) in &self.roots {
            if is_first {
                say(&Reply::Working(id.clone()));
            }
            if let Some(mut setting) = read(item, 0, &mut known) {
                setting.id.clone_from(id);
                settings.push(setting);
            }
        }
        self.known = known;
        if is_first || settings != self.shown {
            self.shown.clone_from(&settings);
            say(&Reply::Page {
                page: self.page,
                settings,
                is_complete: !self.is_loading,
            });
        }
    }
}

/// Tells the module of [`SCREENS`] which one the page is about, once it knows them all.
fn choose_screen(setting: &ISettingItem, place: usize) {
    const LONGEST: Duration = Duration::from_secs(2);
    let start = Instant::now();
    let is_ready = || get(setting, "PossibleValues").is_some_and(|all| !items(&all).is_empty());
    while !is_ready() && start.elapsed() < LONGEST {
        pump();
    }
    #[allow(clippy::cast_precision_loss)] // A few screens.
    let place = Value::Number(place as f64);
    if let Err(err) = change(setting, &place) {
        tracing::debug!(%err, "Screen not chosen");
    }
}

/// Lets the modules work: they expect the thread of a window.
fn pump() {
    // SAFETY: plain message loop, with a message that outlives the calls.
    unsafe {
        MsgWaitForMultipleObjects(None, false, 40, QS_ALLINPUT);
        let mut message = MSG::default();
        while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
}

fn say(reply: &Reply) {
    if let Ok(mut line) = serde_json::to_vec(reply) {
        line.push(b'\n');
        let mut out = std::io::stdout().lock();
        // The interface is gone: the end of its orders stops this process.
        let _ = out.write_all(&line).and_then(|()| out.flush());
    }
}

fn failed(code: i32) -> windows::core::Error {
    HRESULT(code).into()
}

/// Asks the module of the setting `id` for it.
fn find(id: &str) -> windows::core::Result<ISettingItem> {
    const NOT_FOUND: i32 = 0x8007_0490_u32.cast_signed();
    let key = format!(r"{SETTINGS_KEY}\{id}");
    let Ok(Some(RegistryValue::Sz(module) | RegistryValue::ExpandSz(module))) =
        registry::read_value(Hive::Hklm, &key, "DllPath")
    else {
        return Err(failed(NOT_FOUND));
    };
    let module = to_wide_null(&module);
    let id = HSTRING::from(id);
    let none = HSTRING::new();
    let mut raw = std::ptr::null_mut();
    // SAFETY: the module comes from a key that only administrators write. It stays loaded, and
    // every module listed there exports this function with this signature.
    unsafe {
        let module = LoadLibraryW(PCWSTR(module.as_ptr()))?;
        let entry = GetProcAddress(module, PCSTR(c"GetSetting".as_ptr().cast()))
            .ok_or_else(|| failed(NOT_FOUND))?;
        let get = std::mem::transmute::<unsafe extern "system" fn() -> isize, GetSetting>(entry);
        get(
            std::mem::transmute_copy(&id),
            &raw mut raw,
            std::mem::transmute_copy(&none),
        )
        .ok()?;
        if raw.is_null() {
            return Err(failed(NOT_FOUND));
        }
        // Lists of devices come back as something else.
        IInspectable::from_raw(raw).cast()
    }
}

/// State of `item`, unless this PC has no use for it.
fn read(item: &ISettingItem, depth: u8, known: &mut HashMap<u64, ISettingItem>) -> Option<Setting> {
    let is = |value: i32| value & 0xFF != 0;
    if !is(number(|out| unsafe { item.IsApplicable(out) })) {
        return None;
    }
    let handle = item.as_raw() as u64;
    known.insert(handle, item.clone());
    let kind = Kind::from_windows(number(|out| unsafe { item.Type(out) }));
    let mut setting = Setting {
        id: string(|out| unsafe { item.Id(out) }),
        handle,
        kind,
        label: string(|out| unsafe { item.Description(out) }),
        is_enabled: is(number(|out| unsafe { item.IsEnabled(out) })),
        is_locked: is(number(|out| unsafe { item.IsSetByGroupPolicy(out) })),
        is_updating: is(number(|out| unsafe { item.IsUpdating(out) })),
        ..Setting::default()
    };
    // Past updates call themselves switches, without being any.
    if depth > 0
        && kind == Kind::Switch
        && let Some(Value::Text(title)) = get(item, "Title").map(|title| simple(&title))
    {
        setting.kind = Kind::Custom;
        setting.detail = std::mem::replace(&mut setting.label, title);
        return Some(setting);
    }
    let is_own = kind == Kind::Custom && depth == 0;
    if is_own {
        // Windows only draws these its own way: most are a switch or a list.
        setting.kind = match get(item, "Value").map(|value| simple(&value)) {
            Some(Value::Bool(_)) => Kind::Switch,
            Some(_) if get(item, "PossibleValues").is_some_and(|all| !items(&all).is_empty()) => {
                Kind::List
            }
            _ => kind,
        };
    }
    let kind = setting.kind;
    if matches!(kind, Kind::Action | Kind::Custom) {
        if depth > 0 {
            describe(item, &mut setting, known);
        }
        // The switch of an application is not its value, but one of its properties.
        match property(item, "Value").map(|value| simple(&value)) {
            Some(value @ Value::Bool(_)) => setting.value = value,
            // Same for the size of texts.
            Some(value @ Value::Number(_)) if depth == 0 => {
                setting.range = range(|name| property(item, name));
                if setting.range.is_some() {
                    setting.kind = Kind::Range;
                    setting.value = value;
                }
            }
            _ => {}
        }
        return Some(setting);
    }
    if kind == Kind::Collection {
        // Devices have a list of their own.
        let lists = ["Value", "DeviceList"];
        let children = lists
            .iter()
            .filter(|_| depth < DEEPEST)
            .filter_map(|name| get(item, name))
            .map(|list| items(&list))
            .find(|children| !children.is_empty());
        for child in children.unwrap_or_default() {
            if let Ok(child) = child.cast::<ISettingItem>() {
                setting.children.extend(read(&child, depth + 1, known));
            }
        }
        return Some(setting);
    }
    let Some(value) = get(item, "Value") else {
        return Some(setting);
    };
    setting.value = match simple(&value) {
        // A sentence to show, not a choice to compare.
        Value::Text(text) if matches!(kind, Kind::Info | Kind::Text) => {
            Value::Text(readable(&text))
        }
        value => value,
    };
    if kind == Kind::Range {
        setting.range = range(|name| get(item, name));
    }
    if kind == Kind::List
        && let Some(choices) = get(item, "PossibleValues")
    {
        let choices = items(&choices);
        setting.selected = choices
            .iter()
            .position(|choice| is_same(choice, &value))
            .or(match setting.value {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // An index.
                Value::Number(index) if index >= 0.0 => Some(index as usize),
                _ => None,
            })
            .filter(|index| *index < choices.len());
        setting.choices = choices.iter().map(name_of).collect();
    }
    Some(setting)
}

/// Ends of a slider.
fn range(read: impl Fn(&str) -> Option<IInspectable>) -> Option<(f64, f64)> {
    let bound = |name| match simple(&read(name)?) {
        Value::Number(value) => Some(value),
        _ => None,
    };
    bound("MinValue").zip(bound("MaxValue"))
}

/// Adds what a device or an application tells about itself.
fn describe(item: &ISettingItem, setting: &mut Setting, known: &mut HashMap<u64, ISettingItem>) {
    let first = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| match simple(&property(item, name)?) {
                Value::Text(text) if !text.trim().is_empty() => Some(readable(&text)),
                _ => None,
            })
    };
    if setting.label.is_empty() {
        setting.label = first(&NAMES).unwrap_or_default();
    }
    setting.detail = first(&DETAILS).unwrap_or_default();
    if let Some(device) =
        property(item, "DeviceExtendedProperties").and_then(|device| device.cast::<ValueSet>().ok())
    {
        describe_device(item, &device, setting, known);
    }
    for (name, kind) in ACTS {
        if let Some(act) = property(item, name)
            && let Ok(act) = act.cast::<ISettingItem>()
            && number(|out| unsafe { act.IsApplicable(out) }) & 0xFF != 0
            && number(|out| unsafe { act.IsEnabled(out) }) & 0xFF != 0
        {
            let handle = act.as_raw() as u64;
            setting.acts.push(Act { kind, handle });
            known.insert(handle, act);
        }
    }
}

/// Same for a Bluetooth or USB device, that has everything on one card.
fn describe_device(
    item: &ISettingItem,
    device: &ValueSet,
    setting: &mut Setting,
    known: &mut HashMap<u64, ISettingItem>,
) {
    let told = |name: &str| match simple(&device.Lookup(&HSTRING::from(name)).ok()?) {
        Value::Text(text) if !text.trim().is_empty() => Some(text),
        _ => None,
    };
    if let Some(name) = told("FriendlyName") {
        setting.label = name;
    }
    let state = [told("DeviceStatusProviderText"), told("BatteryLife")];
    let state: Vec<String> = state.into_iter().flatten().collect();
    if !state.is_empty() {
        setting.detail = state.join(" · ");
    }
    // One button for both, that changes its name.
    if let Some(act) = property(item, "ConnectHandler")
        && let Ok(act) = act.cast::<ISettingItem>()
        && number(|out| unsafe { act.IsApplicable(out) }) & 0xFF != 0
    {
        let handle = act.as_raw() as u64;
        let name = string(|out| unsafe { act.Description(out) });
        let kind = if name.contains("Disconnect") {
            ActKind::Disconnect
        } else {
            ActKind::Connect
        };
        setting.acts.push(Act { kind, handle });
        known.insert(handle, act);
    }
}

/// Without the marks of direction and the like, that some fonts draw as boxes.
fn visible(text: &str) -> String {
    let is_mark = |c: char| {
        c.is_control() && c != '\n'
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
    };
    text.chars().filter(|c| !is_mark(*c)).collect()
}

/// Modules often give the name of a text instead of the text.
fn readable(text: &str) -> String {
    let text = visible(text);
    let text = text.trim_matches(|c: char| c == ':' || c.is_whitespace());
    if ["SystemSettings", "BatterySaver_", "RECOMMENDED_"]
        .iter()
        .any(|prefix| text.starts_with(prefix))
    {
        super::text(text)
            .or_else(|| super::text(&format!("{text}/Text")))
            .unwrap_or_default()
    } else {
        text.to_owned()
    }
}

/// Name of a choice, that is either a text or a setting itself.
fn name_of(choice: &IInspectable) -> String {
    if let Ok(item) = choice.cast::<ISettingItem>() {
        let label = string(|out| unsafe { item.Description(out) });
        if !label.is_empty() {
            return readable(&label);
        }
        if let Some(Value::Text(text)) = get(&item, "Value").map(|value| simple(&value))
            && !text.is_empty()
        {
            return readable(&text);
        }
        return readable(&string(|out| unsafe { item.Id(out) }));
    }
    match simple(choice) {
        Value::Text(text) => readable(&text),
        Value::Number(number) => number.to_string(),
        Value::Bool(_) | Value::None => String::new(),
    }
}

fn is_same(choice: &IInspectable, value: &IInspectable) -> bool {
    if choice == value {
        return true;
    }
    match (simple(choice), simple(value)) {
        (Value::None, Value::None) => {
            let id = |object: &IInspectable| {
                let item = object.cast::<ISettingItem>().ok()?;
                Some(string(|out| unsafe { item.Id(out) })).filter(|id| !id.is_empty())
            };
            id(choice).is_some_and(|choice| id(value) == Some(choice))
        }
        (choice, value) => choice == value,
    }
}

fn press(item: &ISettingItem, window: u64) -> windows::core::Result<()> {
    let id = string(|out| unsafe { item.Id(out) });
    if let Some((_, panel, page)) = PANELS.iter().find(|(name, ..)| *name == id) {
        let page = (!page.is_empty()).then(|| HSTRING::from(*page));
        let page = page
            .as_ref()
            .map_or(PCWSTR::null(), |page| PCWSTR(page.as_ptr()));
        // SAFETY: COM is ready on this thread, and the texts outlive the call.
        return unsafe {
            let panels: IOpenControlPanel =
                CoCreateInstance(&OpenControlPanel, None, CLSCTX_INPROC_SERVER)?;
            panels.Open(&HSTRING::from(*panel), page, None)
        };
    }
    let owner = (window != 0).then(|| owner::of(window));
    let owner = owner
        .as_ref()
        .map_or(std::ptr::null_mut(), Interface::as_raw);
    // SAFETY: the module takes its own reference to the owner if it keeps it, and allows none;
    // the area only places what opens.
    unsafe { item.Invoke(owner, Area::default()) }.ok()
}

fn change(item: &ISettingItem, wanted: &Value) -> windows::core::Result<()> {
    const BAD_VALUE: i32 = 0x8007_0057_u32.cast_signed();
    let kind = Kind::from_windows(number(|out| unsafe { item.Type(out) }));
    let current = if kind == Kind::Action {
        property(item, "Value")
    } else {
        get(item, "Value")
    };
    let value = match (kind, wanted) {
        (Kind::List | Kind::Custom, Value::Number(index)) => {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // An index.
            let index = *index as usize;
            let choices = get(item, "PossibleValues").map(|choices| items(&choices));
            if choices.as_ref().is_none_or(Vec::is_empty)
                && let Some(Value::Number(_)) = current.as_ref().map(simple)
            {
                // Only the application of Windows names these choices: the module knows places.
                let place = boxed(wanted, current.as_ref())?;
                // SAFETY: both arguments outlive the call.
                return lend("Value", |name| unsafe {
                    item.SetValue(name, place.as_raw())
                })
                .ok();
            }
            let choice = choices
                .and_then(|choices| choices.into_iter().nth(index))
                .ok_or_else(|| failed(BAD_VALUE))?;
            // Some lists want the choice itself, others its place.
            match current.as_ref().map(simple) {
                Some(Value::Number(_)) if !matches!(simple(&choice), Value::Number(_)) => {
                    #[allow(clippy::cast_precision_loss)] // Short lists.
                    boxed(&Value::Number(index as f64), current.as_ref())?
                }
                _ => choice,
            }
        }
        _ => boxed(wanted, current.as_ref())?,
    };
    // SAFETY: both arguments outlive the call.
    lend("Value", |name| unsafe {
        if kind == Kind::Action {
            item.SetProperty(name, value.as_raw()).ok()?;
            // A size only takes effect once applied.
            if matches!(wanted, Value::Number(_)) {
                item.Invoke(std::ptr::null_mut(), Area::default()).ok()?;
            }
            Ok(())
        } else {
            item.SetValue(name, value.as_raw()).ok()
        }
    })
}

/// `value` with the type that the setting already has.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Within the range of the setting.
fn boxed(value: &Value, current: Option<&IInspectable>) -> windows::core::Result<IInspectable> {
    let kind = current
        .and_then(|value| value.cast::<IPropertyValue>().ok())
        .and_then(|value| value.Type().ok());
    match value {
        Value::Bool(value) => PropertyValue::CreateBoolean(*value),
        Value::Text(value) => PropertyValue::CreateString(&HSTRING::from(value)),
        Value::Number(value) => match kind {
            Some(PropertyType::UInt8) => PropertyValue::CreateUInt8(*value as u8),
            Some(PropertyType::Int16) => PropertyValue::CreateInt16(*value as i16),
            Some(PropertyType::UInt16) => PropertyValue::CreateUInt16(*value as u16),
            Some(PropertyType::UInt32) => PropertyValue::CreateUInt32(*value as u32),
            Some(PropertyType::Int64) => PropertyValue::CreateInt64(*value as i64),
            Some(PropertyType::UInt64) => PropertyValue::CreateUInt64(*value as u64),
            Some(PropertyType::Single) => PropertyValue::CreateSingle(*value as f32),
            Some(PropertyType::Double) => PropertyValue::CreateDouble(*value),
            _ => PropertyValue::CreateInt32(*value as i32),
        },
        Value::None => PropertyValue::CreateEmpty(),
    }
}

fn get(item: &ISettingItem, name: &str) -> Option<IInspectable> {
    named(name, |name, value| unsafe { item.GetValue(name, value) })
}

fn property(item: &ISettingItem, name: &str) -> Option<IInspectable> {
    named(name, |name, value| unsafe { item.GetProperty(name, value) })
}

fn named(
    name: &str,
    read: impl FnOnce(*mut c_void, *mut *mut c_void) -> HRESULT,
) -> Option<IInspectable> {
    lend(name, |name| {
        let mut raw = std::ptr::null_mut();
        read(name, &raw mut raw).ok().ok()?;
        // SAFETY: Windows hands over a reference it counted for us.
        (!raw.is_null()).then(|| unsafe { IInspectable::from_raw(raw) })
    })
}

/// Calls `call` with `text` as a string of Windows.
///
/// Some modules release the strings they are given, although these are not theirs. Doing so to
/// this one has no effect, where it would free any other twice.
fn lend<T>(text: &str, call: impl FnOnce(*mut c_void) -> T) -> T {
    let wide = to_wide_null(text);
    let length = u32::try_from(wide.len() - 1).unwrap_or_default();
    let mut header = HSTRING_HEADER::default();
    let mut string = std::mem::ManuallyDrop::new(HSTRING::new());
    // SAFETY: the text and the header stay in place until the end of the call.
    unsafe {
        let _ = WindowsCreateStringReference(
            PCWSTR(wide.as_ptr()),
            length,
            &raw mut header,
            &raw mut *string,
        );
        call(std::mem::transmute_copy(&*string))
    }
}

#[allow(clippy::cast_precision_loss)] // Shown to the user.
fn simple(value: &IInspectable) -> Value {
    let Ok(value) = value.cast::<IPropertyValue>() else {
        return Value::None;
    };
    let number = match value.Type() {
        Ok(PropertyType::Boolean) => return value.GetBoolean().map_or(Value::None, Value::Bool),
        Ok(PropertyType::String) => {
            return value
                .GetString()
                .map_or(Value::None, |text| Value::Text(text.to_string_lossy()));
        }
        Ok(PropertyType::UInt8) => value.GetUInt8().map(f64::from),
        Ok(PropertyType::Int16) => value.GetInt16().map(f64::from),
        Ok(PropertyType::UInt16) => value.GetUInt16().map(f64::from),
        Ok(PropertyType::Int32) => value.GetInt32().map(f64::from),
        Ok(PropertyType::UInt32) => value.GetUInt32().map(f64::from),
        Ok(PropertyType::Int64) => value.GetInt64().map(|value| value as f64),
        Ok(PropertyType::UInt64) => value.GetUInt64().map(|value| value as f64),
        Ok(PropertyType::Single) => value.GetSingle().map(f64::from),
        Ok(PropertyType::Double) => value.GetDouble(),
        _ => return Value::None,
    };
    number.map_or(Value::None, Value::Number)
}

/// Content of a list, whatever the way Windows made it.
fn items(list: &IInspectable) -> Vec<IInspectable> {
    macro_rules! collect {
        ($list:expr) => {{
            let list = $list;
            let mut count = 0;
            // SAFETY: valid interface and out-pointers. Items come with their own reference.
            unsafe {
                let _ = list.Size(&raw mut count);
                (0..count.min(LONGEST))
                    .filter_map(|index| {
                        let mut raw = std::ptr::null_mut();
                        list.GetAt(index, &raw mut raw).ok().ok()?;
                        (!raw.is_null()).then(|| IInspectable::from_raw(raw))
                    })
                    .collect()
            }
        }};
    }
    if let Ok(list) = list.cast::<ISettings>() {
        collect!(list)
    } else if let Ok(list) = list.cast::<IObjects>() {
        collect!(list)
    } else if let Ok(list) = list.cast::<ISettingsView>() {
        collect!(list)
    } else {
        Vec::new()
    }
}

fn number(read: impl FnOnce(*mut i32) -> HRESULT) -> i32 {
    let mut value = 0;
    let _ = read(&raw mut value);
    value
}

fn string(read: impl FnOnce(*mut *mut c_void) -> HRESULT) -> String {
    let mut raw = std::ptr::null_mut();
    if read(&raw mut raw).is_err() {
        return String::new();
    }
    // SAFETY: Windows hands over the string; null is an empty one.
    let text: HSTRING = unsafe { std::mem::transmute(raw) };
    visible(&text.to_string_lossy()).trim().to_owned()
}

/// Window of the interface, given to the modules the way they ask for it.
#[allow(clippy::inline_always)] // Written by the macro.
mod owner {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::{ICoreWindowInterop, ICoreWindowInterop_Impl};

    #[windows::core::implement(ICoreWindowInterop)]
    struct Owner(u64);

    impl ICoreWindowInterop_Impl for Owner_Impl {
        fn WindowHandle(&self) -> windows::core::Result<HWND> {
            Ok(HWND(self.0 as *mut std::ffi::c_void))
        }

        fn SetMessageHandled(&self, _value: u8) -> windows::core::Result<()> {
            Ok(())
        }
    }

    pub fn of(window: u64) -> ICoreWindowInterop {
        Owner(window).into()
    }
}

/// Not documented by Microsoft, but the same since the first Windows 10.
#[allow(non_snake_case, clippy::missing_safety_doc)]
mod interfaces {
    use std::ffi::c_void;

    use windows::core::{HRESULT, IUnknown, interface};

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct Area {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    }

    #[interface("40c037cc-d8bf-489e-8697-d66baa3221bf")]
    pub unsafe trait ISettingItem: IUnknown {
        // The methods of `IInspectable`, that every object of Windows Runtime begins with.
        fn GetIids(&self, count: *mut u32, ids: *mut *mut c_void) -> HRESULT;
        fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT;
        fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
        pub fn Id(&self, id: *mut *mut c_void) -> HRESULT;
        pub fn Type(&self, kind: *mut i32) -> HRESULT;
        pub fn IsSetByGroupPolicy(&self, value: *mut i32) -> HRESULT;
        pub fn IsEnabled(&self, value: *mut i32) -> HRESULT;
        pub fn IsApplicable(&self, value: *mut i32) -> HRESULT;
        pub fn Description(&self, text: *mut *mut c_void) -> HRESULT;
        pub fn IsUpdating(&self, value: *mut i32) -> HRESULT;
        pub fn GetValue(&self, name: *mut c_void, value: *mut *mut c_void) -> HRESULT;
        pub fn SetValue(&self, name: *mut c_void, value: *mut c_void) -> HRESULT;
        pub fn GetProperty(&self, name: *mut c_void, value: *mut *mut c_void) -> HRESULT;
        pub fn SetProperty(&self, name: *mut c_void, value: *mut c_void) -> HRESULT;
        pub fn Invoke(&self, window: *mut c_void, area: Area) -> HRESULT;
    }

    /// `IVector<ISettingItem>`
    #[interface("ca56de18-3714-5673-982e-3ea0322179bc")]
    pub unsafe trait ISettings: IUnknown {
        // The methods of `IInspectable`, that every object of Windows Runtime begins with.
        fn GetIids(&self, count: *mut u32, ids: *mut *mut c_void) -> HRESULT;
        fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT;
        fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
        pub fn GetAt(&self, index: u32, item: *mut *mut c_void) -> HRESULT;
        pub fn Size(&self, count: *mut u32) -> HRESULT;
    }

    /// `IVector<Object>`
    #[interface("b32bdca4-5e52-5b27-bc5d-d66a1a268c2a")]
    pub unsafe trait IObjects: IUnknown {
        // The methods of `IInspectable`, that every object of Windows Runtime begins with.
        fn GetIids(&self, count: *mut u32, ids: *mut *mut c_void) -> HRESULT;
        fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT;
        fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
        pub fn GetAt(&self, index: u32, item: *mut *mut c_void) -> HRESULT;
        pub fn Size(&self, count: *mut u32) -> HRESULT;
    }

    /// `IVectorView<Object>`
    #[interface("a6487363-b074-5c60-ab16-866dce4ee54d")]
    pub unsafe trait ISettingsView: IUnknown {
        // The methods of `IInspectable`, that every object of Windows Runtime begins with.
        fn GetIids(&self, count: *mut u32, ids: *mut *mut c_void) -> HRESULT;
        fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT;
        fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
        pub fn GetAt(&self, index: u32, item: *mut *mut c_void) -> HRESULT;
        pub fn Size(&self, count: *mut u32) -> HRESULT;
    }
}
