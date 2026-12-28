//! Quiets the promotional parts of Windows through documented policies and user settings.
//!
//! No application is removed. Every value belongs to [`backup::default_tracked_targets`], so a
//! rollback brings the previous state back.

use crate::error::Result;
use crate::registry::{self, Hive, RegistryValue};

const CONTENT_DELIVERY: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";

/// Settings to apply. `TaskbarDa` is left out on purpose: Windows blocks writes to it. Its UCPD
/// driver also guards `AllowNewsAndInterests` on recent versions, see [`apply`].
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
/// Returns the settings Windows protects and refused to change. They are left as they are: none of
/// them is worth stopping an installation.
///
/// # Errors
/// Returns the first registry error other than a refused access.
pub fn apply() -> Result<Vec<&'static str>> {
    apply_with(|hive, subkey, name, value| {
        registry::write_value(hive, subkey, name, &RegistryValue::Dword(value))
    })
}

fn apply_with(
    mut write: impl FnMut(Hive, &str, &str, u32) -> Result<()>,
) -> Result<Vec<&'static str>> {
    let mut refused = Vec::new();
    for (hive, subkey, name, value) in SETTINGS {
        match write(hive, subkey, name, value) {
            Err(err) if err.is_access_denied() => {
                tracing::warn!(name, "Windows protects this setting; left as it is");
                refused.push(name);
            }
            result => result?,
        }
    }
    tracing::info!(
        applied = SETTINGS.len() - refused.len(),
        refused = refused.len(),
        "Applied debloat settings"
    );
    Ok(refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{RegistryTarget, default_tracked_targets};
    use crate::error::CoreError;

    #[test]
    fn a_protected_setting_does_not_stop_the_others() {
        let mut written = 0;
        let refused = apply_with(|_, _, name, _| {
            if name == "AllowNewsAndInterests" {
                return Err(CoreError::from_win32_code("RegSetValueExW", 5));
            }
            written += 1;
            Ok(())
        });
        assert_eq!(refused.unwrap(), ["AllowNewsAndInterests"]);
        assert_eq!(written, SETTINGS.len() - 1);

        let broken = apply_with(|_, _, _, _| Err(CoreError::from_win32_code("RegSetValueExW", 8)));
        assert!(broken.is_err());
    }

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
