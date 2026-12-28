//! Notifications received by Windows, for Rexplorer to draw them.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
use windows::core::w;

use crate::error::{CoreError, Result};

/// Notification of an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub id: u32,
    /// Application ID, to open it and find its icon.
    pub app_id: String,
    pub app_name: String,
    pub title: String,
    pub body: String,
}

/// What changed since the last call to `follow`.
#[derive(Debug, Clone)]
pub enum Change {
    /// Just arrived.
    New(Notice),
    /// Everything Windows holds, newest first.
    All(Vec<Notice>),
}

/// Reports the notifications for as long as `tell` returns `true`. Blocks the thread.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows does not let this user read them.
pub fn follow(mut tell: impl FnMut(Change) -> bool) -> Result<()> {
    const PAUSE: Duration = Duration::from_millis(300);
    /// Reading everything takes Windows a while: about 25 ms for each notification.
    const FULL_READ: Duration = Duration::from_secs(4);
    /// In case Windows writes somewhere else one day.
    const DOUBT: Duration = Duration::from_secs(60);

    let failed = |err| CoreError::from_windows("notifications", &err);
    let listener = UserNotificationListener::Current().map_err(failed)?;
    if listener.GetAccessStatus().map_err(failed)? == UserNotificationListenerAccessStatus::Denied {
        return Err(CoreError::InvalidArgument("notifications are not shared"));
    }
    let mut trace = store_trace();
    let mut known = read_all(&listener).map_err(failed)?;
    if !tell(newest_first(&known)) {
        return Ok(());
    }
    let mut read_at = Instant::now();
    let mut is_stale = false;
    loop {
        thread::sleep(PAUSE);
        let now = store_trace();
        if now != trace {
            trace = now;
            is_stale = true;
            for notice in newer(&listener, &known) {
                known.insert(notice.id, notice.clone());
                if !tell(Change::New(notice)) {
                    return Ok(());
                }
            }
        }
        // Also tells the interface to stop when nobody listens anymore.
        if read_at.elapsed() > if is_stale { FULL_READ } else { DOUBT } {
            is_stale = false;
            match read_all(&listener) {
                Ok(all) => {
                    let missed: Vec<_> = all
                        .iter()
                        .filter(|(id, _)| known.last_key_value().is_none_or(|(last, _)| *id > last))
                        .map(|(_, notice)| Change::New(notice.clone()))
                        .collect();
                    known = all;
                    for change in missed.into_iter().chain([newest_first(&known)]) {
                        if !tell(change) {
                            return Ok(());
                        }
                    }
                }
                Err(err) => tracing::warn!(%err, "Could not read the notifications"),
            }
            read_at = Instant::now();
        }
    }
}

/// Removes the notification `id` from Windows as well.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses.
pub fn remove(id: u32) -> Result<()> {
    UserNotificationListener::Current()
        .and_then(|listener| listener.RemoveNotification(id))
        .map_err(|err| CoreError::from_windows("RemoveNotification", &err))
}

/// Removes every notification.
///
/// # Errors
/// Returns [`CoreError::Win32`] if Windows refuses.
pub fn clear() -> Result<()> {
    UserNotificationListener::Current()
        .and_then(|listener| listener.ClearNotifications())
        .map_err(|err| CoreError::from_windows("ClearNotifications", &err))
}

/// Plays the sound that Windows is set to use.
pub fn chime() {
    // SAFETY: the name is a literal, and the sound plays on its own.
    let _ = unsafe {
        PlaySoundW(
            w!("Notification.Default"),
            None,
            SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
        )
    };
}

fn newest_first(known: &BTreeMap<u32, Notice>) -> Change {
    Change::All(known.values().rev().cloned().collect())
}

/// Changes whenever Windows writes a notification down: it does not tell programs like this one.
fn store_trace() -> Option<(u64, SystemTime)> {
    let store: PathBuf =
        dirs::data_local_dir()?.join(r"Microsoft\Windows\Notifications\wpndatabase.db-wal");
    let data = store.metadata().ok()?;
    Some((data.len(), data.modified().ok()?))
}

fn read_all(listener: &UserNotificationListener) -> windows::core::Result<BTreeMap<u32, Notice>> {
    let list = listener
        .GetNotificationsAsync(NotificationKinds::Toast)?
        .join()?;
    Ok((&list)
        .into_iter()
        .filter_map(|item| read(&item).ok())
        .map(|notice| (notice.id, notice))
        .collect())
}

/// Tries the numbers that follow the last one, which is much faster than reading everything.
fn newer(listener: &UserNotificationListener, known: &BTreeMap<u32, Notice>) -> Vec<Notice> {
    const AHEAD: u32 = 8;
    let Some((&last, _)) = known.last_key_value() else {
        return Vec::new();
    };
    (last.saturating_add(1)..=last.saturating_add(AHEAD))
        .filter_map(|id| read(&listener.GetNotification(id).ok()?).ok())
        .collect()
}

fn read(item: &UserNotification) -> windows::core::Result<Notice> {
    let app = item.AppInfo()?;
    let texts = item
        .Notification()?
        .Visual()?
        .GetBinding(&KnownNotificationBindings::ToastGeneric()?)?
        .GetTextElements()?;
    let mut lines = (&texts)
        .into_iter()
        .filter_map(|text| text.Text().ok())
        .map(|text| text.to_string_lossy().trim().to_owned())
        .filter(|text| !text.is_empty());
    Ok(Notice {
        id: item.Id()?,
        app_id: app.AppUserModelId()?.to_string_lossy(),
        app_name: app
            .DisplayInfo()
            .and_then(|info| info.DisplayName())
            .map_or_else(|_| String::new(), |name| name.to_string_lossy()),
        title: lines.next().unwrap_or_default(),
        body: lines.collect::<Vec<_>>().join(" · "),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads the notifications of the user"]
    fn reads_without_showing() {
        let mut count = None;
        follow(|change| {
            if let Change::All(all) = change {
                assert!(all.is_sorted_by(|a, b| a.id > b.id));
                assert!(all.iter().all(|notice| !notice.app_id.is_empty()));
                count = Some(all.len());
            }
            false
        })
        .unwrap();
        println!("{count:?} notifications");
    }
}
