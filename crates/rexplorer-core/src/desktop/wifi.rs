//! Wi-Fi: networks around, connection and radio.
//!
//! Passwords only pass through: they go to Windows, which keeps them, and never to the logs.

use std::ffi::c_void;

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA_PSK,
    DOT11_AUTH_ALGO_WPA3_SAE, DOT11_AUTH_ALGORITHM, WLAN_API_VERSION_2_0, WLAN_AVAILABLE_NETWORK,
    WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE,
    WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST,
    WLAN_PHY_RADIO_STATE, WLAN_RADIO_STATE, WlanCloseHandle, WlanConnect, WlanDeleteProfile,
    WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList,
    WlanOpenHandle, WlanQueryInterface, WlanScan, WlanSetInterface, WlanSetProfile,
    dot11_BSS_type_infrastructure, dot11_radio_state_off, dot11_radio_state_on,
    wlan_connection_mode_profile, wlan_intf_opcode_radio_state,
};
use windows::core::{GUID, PCWSTR};

use crate::desktop::to_wide_null;
use crate::error::{CoreError, Result};

/// How a network is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    Open,
    /// With a password.
    Wpa,
    Wpa2,
    Wpa3,
    /// Company networks and old protections, which need the settings of Windows.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub name: String,
    /// `0..=100`.
    pub signal: u32,
    pub protection: Protection,
    pub is_connected: bool,
    /// Name under which Windows remembers how to connect.
    pub profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wifi {
    /// No Wi-Fi card.
    Absent,
    Off,
    /// Windows hides the networks around from applications without access to the location.
    Hidden,
    On(Vec<Network>),
}

/// Reads the Wi-Fi. The networks come from the last [`scan`] of Windows.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows does not answer.
pub fn read() -> Result<Wifi> {
    // The service is missing from PCs without Wi-Fi.
    let Ok(client) = Client::open() else {
        return Ok(Wifi::Absent);
    };
    let Some(card) = client.card()? else {
        return Ok(Wifi::Absent);
    };
    if !client.radio(&card).is_none_or(|radio| is_on(&radio)) {
        return Ok(Wifi::Off);
    }
    let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
    // SAFETY: `list` receives memory that `Memory` frees.
    let status =
        unsafe { WlanGetAvailableNetworkList(client.0, &raw const card, 0, None, &raw mut list) };
    if status == ERROR_ACCESS_DENIED.0 {
        return Ok(Wifi::Hidden);
    }
    check("WlanGetAvailableNetworkList", status)?;
    let list = Memory(list);
    // SAFETY: Windows filled `dwNumberOfItems` entries after the header.
    let found = unsafe {
        let first = (&raw const (*list.0).Network).cast::<WLAN_AVAILABLE_NETWORK>();
        let count = usize::try_from((*list.0).dwNumberOfItems).unwrap_or_default();
        std::slice::from_raw_parts(first, count)
    };
    Ok(Wifi::On(merge(found.iter().filter_map(network).collect())))
}

/// Looks for networks. They come a few seconds later.
///
/// # Errors
/// Returns [`CoreError::Win32`] if there is no Wi-Fi or if Windows refuses.
pub fn scan() -> Result<()> {
    with_card(|client, card| {
        // SAFETY: Valid handle and card.
        check("WlanScan", unsafe {
            WlanScan(client.0, card, None, None, None)
        })
    })
}

/// Turns the Wi-Fi on or off.
///
/// # Errors
/// Returns [`CoreError::Win32`] if there is no Wi-Fi or if Windows refuses.
pub fn set_enabled(enabled: bool) -> Result<()> {
    with_card(|client, card| {
        let radio = client
            .radio(card)
            .ok_or(CoreError::InvalidArgument("no Wi-Fi radio"))?;
        for part in parts(&radio) {
            let wanted = WLAN_PHY_RADIO_STATE {
                dwPhyIndex: part.dwPhyIndex,
                dot11SoftwareRadioState: if enabled {
                    dot11_radio_state_on
                } else {
                    dot11_radio_state_off
                },
                ..WLAN_PHY_RADIO_STATE::default()
            };
            let size = u32::try_from(size_of::<WLAN_PHY_RADIO_STATE>()).unwrap_or_default();
            // SAFETY: `wanted` is readable and has the announced size.
            check("WlanSetInterface(radio)", unsafe {
                WlanSetInterface(
                    client.0,
                    card,
                    wlan_intf_opcode_radio_state,
                    size,
                    (&raw const wanted).cast(),
                    None,
                )
            })?;
        }
        Ok(())
    })
}

/// Connects to a network that Windows remembers under `profile`.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses. The connection itself takes a few seconds.
pub fn connect(profile: &str) -> Result<()> {
    with_card(|client, card| {
        let profile = to_wide_null(profile);
        let wanted = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(profile.as_ptr()),
            dot11BssType: dot11_BSS_type_infrastructure,
            ..WLAN_CONNECTION_PARAMETERS::default()
        };
        // SAFETY: `wanted` and the name it points to outlive the call.
        check("WlanConnect", unsafe {
            WlanConnect(client.0, card, &raw const wanted, None)
        })
    })
}

/// Has Windows remember `network`, then connects to it.
///
/// # Errors
/// Returns [`CoreError::InvalidArgument`] if this kind of network is not supported, or
/// [`CoreError::Win32`] if Windows refuses, for instance because of the length of the password.
pub fn join(network: &Network, password: &str) -> Result<()> {
    let profile = profile_of(network, password)
        .ok_or(CoreError::InvalidArgument("unsupported Wi-Fi protection"))?;
    with_card(|client, card| {
        let profile = to_wide_null(&profile);
        let mut reason = 0;
        // SAFETY: `profile` is NUL-terminated and outlives the call.
        check("WlanSetProfile", unsafe {
            WlanSetProfile(
                client.0,
                card,
                0,
                PCWSTR(profile.as_ptr()),
                PCWSTR::null(),
                true,
                None,
                &raw mut reason,
            )
        })
    })?;
    connect(&network.name)
}

/// Leaves the current network.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses.
pub fn disconnect() -> Result<()> {
    with_card(|client, card| {
        // SAFETY: Valid handle and card.
        check("WlanDisconnect", unsafe {
            WlanDisconnect(client.0, card, None)
        })
    })
}

/// Has Windows forget `profile` and its password.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses.
pub fn forget(profile: &str) -> Result<()> {
    with_card(|client, card| {
        let profile = to_wide_null(profile);
        // SAFETY: `profile` is NUL-terminated and outlives the call.
        check("WlanDeleteProfile", unsafe {
            WlanDeleteProfile(client.0, card, PCWSTR(profile.as_ptr()), None)
        })
    })
}

/// Connection to the Wi-Fi service.
struct Client(HANDLE);

impl Client {
    fn open() -> Result<Self> {
        let (mut version, mut handle) = (0, HANDLE::default());
        // SAFETY: Two valid out-pointers. The handle is closed on drop.
        check("WlanOpenHandle", unsafe {
            WlanOpenHandle(
                WLAN_API_VERSION_2_0,
                None,
                &raw mut version,
                &raw mut handle,
            )
        })?;
        Ok(Self(handle))
    }

    /// First Wi-Fi card.
    fn card(&self) -> Result<Option<GUID>> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: `list` receives memory that `Memory` frees.
        check("WlanEnumInterfaces", unsafe {
            WlanEnumInterfaces(self.0, None, &raw mut list)
        })?;
        let list = Memory(list);
        // SAFETY: The first entry is only read when there is one.
        Ok(unsafe {
            ((*list.0).dwNumberOfItems > 0).then(|| (*list.0).InterfaceInfo[0].InterfaceGuid)
        })
    }

    fn radio(&self, card: &GUID) -> Option<WLAN_RADIO_STATE> {
        let (mut size, mut data) = (0, std::ptr::null_mut::<c_void>());
        // SAFETY: `data` receives memory that `Memory` frees, of the type of the question.
        let status = unsafe {
            WlanQueryInterface(
                self.0,
                card,
                wlan_intf_opcode_radio_state,
                None,
                &raw mut size,
                &raw mut data,
                None,
            )
        };
        if status != ERROR_SUCCESS.0 || data.is_null() {
            return None;
        }
        let data = Memory(data.cast::<WLAN_RADIO_STATE>());
        // SAFETY: Windows filled this structure.
        Some(unsafe { *data.0 })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: Opened by `open`, closed once.
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

/// Memory that belongs to the Wi-Fi service.
struct Memory<T>(*mut T);

impl<T> Drop for Memory<T> {
    fn drop(&mut self) {
        // SAFETY: Allocated by the service, freed once.
        unsafe { WlanFreeMemory(self.0.cast()) };
    }
}

fn with_card<T>(work: impl FnOnce(&Client, &GUID) -> Result<T>) -> Result<T> {
    let client = Client::open()?;
    let card = client
        .card()?
        .ok_or(CoreError::InvalidArgument("no Wi-Fi card"))?;
    work(&client, &card)
}

fn check(context: &'static str, status: u32) -> Result<()> {
    if status == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(CoreError::from_win32_code(context, status))
    }
}

fn parts(radio: &WLAN_RADIO_STATE) -> &[WLAN_PHY_RADIO_STATE] {
    let count = usize::try_from(radio.dwNumberOfPhys).unwrap_or_default();
    &radio.PhyRadioState[..count.min(radio.PhyRadioState.len())]
}

fn is_on(radio: &WLAN_RADIO_STATE) -> bool {
    parts(radio).iter().any(|part| {
        part.dot11SoftwareRadioState == dot11_radio_state_on
            && part.dot11HardwareRadioState == dot11_radio_state_on
    })
}

/// `None` for a network that hides its name.
fn network(found: &WLAN_AVAILABLE_NETWORK) -> Option<Network> {
    let ssid = &found.dot11Ssid;
    let length = usize::try_from(ssid.uSSIDLength).unwrap_or_default();
    let name = String::from_utf8_lossy(&ssid.ucSSID[..length.min(ssid.ucSSID.len())]).into_owned();
    if name.trim().is_empty() {
        return None;
    }
    let end = found
        .strProfileName
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or_default();
    Some(Network {
        name,
        signal: found.wlanSignalQuality.min(100),
        protection: if found.bSecurityEnabled.as_bool() {
            protection(found.dot11DefaultAuthAlgorithm)
        } else {
            Protection::Open
        },
        is_connected: found.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
        profile: (found.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0)
            .then(|| String::from_utf16_lossy(&found.strProfileName[..end])),
    })
}

fn protection(algorithm: DOT11_AUTH_ALGORITHM) -> Protection {
    match algorithm {
        DOT11_AUTH_ALGO_80211_OPEN => Protection::Open,
        DOT11_AUTH_ALGO_WPA_PSK => Protection::Wpa,
        DOT11_AUTH_ALGO_RSNA_PSK => Protection::Wpa2,
        DOT11_AUTH_ALGO_WPA3_SAE => Protection::Wpa3,
        _ => Protection::Other,
    }
}

/// Windows lists a network once per profile and per kind: keeps one line for each name, the
/// connected one first, then the strongest.
fn merge(found: Vec<Network>) -> Vec<Network> {
    let mut networks: Vec<Network> = Vec::new();
    for network in found {
        match networks.iter_mut().find(|other| other.name == network.name) {
            Some(other) => {
                other.signal = other.signal.max(network.signal);
                other.is_connected |= network.is_connected;
                other.profile = other.profile.take().or(network.profile);
            }
            None => networks.push(network),
        }
    }
    networks.sort_by(|a, b| {
        (b.is_connected, b.signal)
            .cmp(&(a.is_connected, a.signal))
            .then_with(|| a.name.cmp(&b.name))
    });
    networks
}

/// Description of a network in the format of Windows.
fn profile_of(network: &Network, password: &str) -> Option<String> {
    let (authentication, encryption) = match network.protection {
        Protection::Open => ("open", "none"),
        Protection::Wpa => ("WPAPSK", "TKIP"),
        Protection::Wpa2 => ("WPA2PSK", "AES"),
        Protection::Wpa3 => ("WPA3SAE", "AES"),
        Protection::Other => return None,
    };
    let key = if network.protection == Protection::Open {
        String::new()
    } else {
        format!(
            "<sharedKey><keyType>passPhrase</keyType><protected>false</protected>\
             <keyMaterial>{}</keyMaterial></sharedKey>",
            escape(password)
        )
    };
    let name = escape(&network.name);
    Some(format!(
        "<?xml version=\"1.0\"?>\
         <WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name><SSIDConfig><SSID><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
         <MSM><security><authEncryption><authentication>{authentication}</authentication>\
         <encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption>{key}\
         </security></MSM></WLANProfile>"
    ))
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(letter),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str, signal: u32) -> Network {
        Network {
            name: name.to_owned(),
            signal,
            protection: Protection::Wpa2,
            is_connected: false,
            profile: None,
        }
    }

    #[test]
    fn a_network_has_one_line() {
        let known = Network {
            is_connected: true,
            profile: Some("Home".to_owned()),
            ..named("Home", 40)
        };
        let merged = merge(vec![named("Home", 60), named("Cafe", 90), known]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "Home");
        assert_eq!(merged[0].signal, 60);
        assert!(merged[0].is_connected && merged[0].profile.is_some());
    }

    #[test]
    fn names_and_passwords_cannot_break_the_profile() {
        let profile = profile_of(&named("<Tom & Co>", 50), "a<b>&\"c'").unwrap();
        assert!(profile.contains("<name>&lt;Tom &amp; Co&gt;</name>"));
        assert!(profile.contains("<keyMaterial>a&lt;b&gt;&amp;&quot;c&apos;</keyMaterial>"));
        let open = Network {
            protection: Protection::Open,
            ..named("Cafe", 50)
        };
        assert!(!profile_of(&open, "unused").unwrap().contains("unused"));
        let company = Network {
            protection: Protection::Other,
            ..named("Work", 50)
        };
        assert!(profile_of(&company, "x").is_none());
    }

    #[test]
    fn reading_never_fails_without_wifi() {
        assert!(read().is_ok());
    }
}
