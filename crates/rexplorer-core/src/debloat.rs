//! Quiets the promotional parts of Windows through documented policies and user settings.
//!
//! No application is removed. Every value belongs to [`backup::default_tracked_targets`], so a
//! rollback brings the previous state back.

use crate::error::Result;
use crate::registry::{self, Hive, RegistryValue};

const CONTENT_DELIVERY: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";

/// Settings to apply. `TaskbarDa` is left out on purpose: Windows blocks writes to it, and the
/// `AllowNewsAndInterests` policy already turns widgets off.
const SETTINGS: [(Hive, &str, &str, u32); 7] = [
    (
        Hive::Hklm,
        r"SOFTWARE\Policies\Microsoft\Dsh",
        "AllowNewsAndInterests",
        0,
    ),
    (
        Hive::Hklm,
        r"SOFTWARE\Policies\Microsoft\Windows\CloudContent",
        "DisableWindowsConsumerFeatures",
        1,
    ),
    (
        Hive::Hkcu,
        CONTENT_DELIVERY,
        "SubscribedContent-338388Enabled",
        0,
    ),
    (
        Hive::Hkcu,
        CONTENT_DELIVERY,
        "SubscribedContent-338389Enabled",
        0,
    ),
    (
        Hive::Hkcu,
        CONTENT_DELIVERY,
        "SystemPaneSuggestionsEnabled",
        0,
    ),
    (
        Hive::Hkcu,
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "ShowCopilotButton",
        0,
    ),
    (
        Hive::Hkcu,
        r"Software\Microsoft\Windows\CurrentVersion\Search",
        "BingSearchEnabled",
        0,
    ),
];

/// Turns off widgets, suggested content, the Copilot button and web results in search.
///
/// Call it only after a backup was saved. Requires administrator privileges.
///
/// # Errors
/// Returns the first registry error, such as a refused write when not elevated.
pub fn apply() -> Result<()> {
    for (hive, subkey, name, value) in SETTINGS {
        registry::write_value(hive, subkey, name, &RegistryValue::Dword(value))?;
    }
    tracing::info!(count = SETTINGS.len(), "Applied debloat settings");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{RegistryTarget, default_tracked_targets};

    #[test]
    fn every_setting_is_covered_by_the_backup() {
        let tracked = default_tracked_targets();
        for (hive, subkey, name, _) in SETTINGS {
            assert!(
                tracked.contains(&RegistryTarget::new(hive, subkey, name)),
                "{name} is not backed up"
            );
        }
    }
}
