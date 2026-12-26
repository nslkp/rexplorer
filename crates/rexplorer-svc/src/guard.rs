//! Safety net: gives a target back to Windows at the first problem.
//!
//! The decision is written down before each attempt. If the attempt takes the whole PC down, the
//! next start finds the trace and leaves the target alone.

use rexplorer_core::Result;
use rexplorer_core::ipc::{BlockReason, Target};
use rexplorer_core::registry::{self, Hive, RegistryValue};
use rexplorer_core::service::SERVICE_STATE_SUBKEY;
use serde::{Deserialize, Serialize};

/// What is remembered about a target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Guard {
    pub enabled: bool,
    /// Versions being tried, until they have proved stable.
    trial: Option<String>,
    blocked: Option<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Block {
    versions: String,
    reason: BlockReason,
}

impl Guard {
    /// Reads the state of `target`. It lives in a key only administrators can write.
    pub fn load(target: Target) -> Self {
        let stored = registry::read_value(Hive::Hklm, SERVICE_STATE_SUBKEY, target.name());
        match stored {
            Ok(Some(RegistryValue::Sz(json))) => {
                serde_json::from_str(&json).unwrap_or_else(|err| {
                    tracing::warn!(%err, %target, "Unreadable state, target left disabled");
                    Self::default()
                })
            }
            Ok(_) => Self::default(),
            Err(err) => {
                tracing::warn!(%err, %target, "Could not read the state, target left disabled");
                Self::default()
            }
        }
    }

    pub fn save(&self, target: Target) -> Result<()> {
        registry::write_value(
            Hive::Hklm,
            SERVICE_STATE_SUBKEY,
            target.name(),
            &RegistryValue::Sz(serde_json::to_string(self)?),
        )
    }

    /// Looks for an attempt the previous run never finished. Call it once at start.
    pub fn recover(&mut self) {
        if let Some(versions) = self.trial.take() {
            self.blocked = Some(Block {
                versions,
                reason: BlockReason::Interrupted,
            });
        }
    }

    /// The user's choice. Enabling again also gives a blocked target another chance.
    pub fn set_enabled(&mut self, enabled: bool) {
        *self = Self {
            enabled,
            ..Self::default()
        };
    }

    /// Reason to stay away from the target with these `versions` of Windows and Rexplorer.
    pub fn blocked(&self, versions: &str) -> Option<&BlockReason> {
        self.blocked
            .as_ref()
            .filter(|block| block.versions == versions)
            .map(|block| &block.reason)
    }

    pub fn allows(&self, versions: &str) -> bool {
        self.enabled && self.blocked(versions).is_none()
    }

    /// Save it before touching the process.
    pub fn begin(&mut self, versions: &str) {
        self.trial = Some(versions.to_owned());
    }

    /// The attempt went well, or ended for an ordinary reason. Returns whether anything changed.
    pub fn succeed(&mut self) -> bool {
        self.trial.take().is_some()
    }

    pub fn fail(&mut self, versions: &str, reason: BlockReason) {
        self.trial = None;
        self.blocked = Some(Block {
            versions: versions.to_owned(),
            reason,
        });
    }
}

/// Whether a process that ended with `code` crashed.
///
/// Crashes end with an error status: `0xC…` for Windows itself, `0x8…` and `0xE…` for libraries.
/// `dwm.exe` uses `0xD…` to leave with its session.
pub const fn is_crash(code: u32) -> bool {
    matches!(code >> 28, 0x8 | 0xC | 0xE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Guard {
        let mut guard = Guard::default();
        guard.set_enabled(true);
        guard
    }

    #[test]
    fn nothing_happens_until_the_user_asks() {
        assert!(!Guard::default().allows("v1"));
        assert!(enabled().allows("v1"));
    }

    #[test]
    fn one_failure_blocks_until_an_update_or_a_new_choice() {
        let mut guard = enabled();
        guard.begin("v1");
        guard.fail("v1", BlockReason::Crashed);
        assert!(!guard.allows("v1"));
        assert!(guard.allows("v2"));
        guard.set_enabled(true);
        assert!(guard.allows("v1"));
    }

    #[test]
    fn an_attempt_that_took_the_pc_down_is_not_repeated() {
        let mut guard = enabled();
        guard.begin("v1");
        // What the next start reads back.
        let json = serde_json::to_string(&guard).unwrap();
        let mut guard: Guard = serde_json::from_str(&json).unwrap();
        guard.recover();
        assert_eq!(guard.blocked("v1"), Some(&BlockReason::Interrupted));

        let mut stable = enabled();
        stable.begin("v1");
        assert!(stable.succeed());
        stable.recover();
        assert!(stable.allows("v1"));
    }

    #[test]
    fn leaving_a_session_is_not_a_crash() {
        assert!(!is_crash(0));
        assert!(!is_crash(1));
        assert!(!is_crash(0xD000_02FE));
        assert!(is_crash(0xC000_0005));
        assert!(is_crash(0xC000_0409));
        assert!(is_crash(0x8898_009B));
    }
}
