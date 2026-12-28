//! What Store applications may use: microphone, camera, location, files.
//!
//! Windows keeps the answers of the user in their own part of the registry, one key for each
//! permission and application.

use crate::desktop::apps;
use crate::error::Result;
use crate::registry::{self, Hive, RegistryValue};

const ANSWERS: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
/// Where desktop applications are: Windows allows them all, or none.
const DESKTOP: &str = "NonPackaged";
const ANSWER: &str = "Value";
const ALLOW: &str = "Allow";
const DENY: &str = "Deny";

/// Application that asked for a permission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    /// Family name of its package.
    pub id: String,
    pub name: String,
    pub is_allowed: bool,
}

/// Applications that asked for `capability`, such as `microphone`, sorted by name.
///
/// # Errors
/// Returns an error if the answers or the names of the applications cannot be read.
pub fn askers(capability: &str) -> Result<Vec<Asker>> {
    let key = format!(r"{ANSWERS}\{capability}");
    let packages = registry::subkey_names(Hive::Hkcu, &key)?;
    if packages.is_empty() {
        return Ok(Vec::new());
    }
    let installed = apps::installed()?;
    let mut askers: Vec<Asker> = packages
        .into_iter()
        .filter(|id| id != DESKTOP)
        .filter_map(|id| {
            let answer = registry::read_value(Hive::Hkcu, &format!(r"{key}\{id}"), ANSWER);
            let RegistryValue::Sz(answer) = answer.ok()?? else {
                return None;
            };
            // Those that left, or that Windows does not show, have no name.
            let app = installed.iter().find(|app| {
                app.id
                    .split_once('!')
                    .is_some_and(|(package, _)| package.eq_ignore_ascii_case(&id))
            })?;
            Some(Asker {
                name: app.name.clone(),
                is_allowed: answer == ALLOW,
                id,
            })
        })
        .collect();
    askers.sort_by_cached_key(|asker| asker.name.to_lowercase());
    Ok(askers)
}

/// Lets the application `id` use `capability`, or no longer.
///
/// # Errors
/// Returns an error if Windows refuses the change.
pub fn allow(capability: &str, id: &str, allowed: bool) -> Result<()> {
    let answer = if allowed { ALLOW } else { DENY };
    registry::write_value(
        Hive::Hkcu,
        &format!(r"{ANSWERS}\{capability}\{id}"),
        ANSWER,
        &RegistryValue::Sz(answer.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_permission_has_no_application() {
        assert_eq!(askers("rexplorer-nothing").unwrap(), []);
    }
}
