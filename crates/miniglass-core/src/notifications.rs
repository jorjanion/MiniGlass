//! Windows notification history through the WinRT `UserNotificationListener`.
//!
//! The listener only works when Windows grants access, which in practice requires an app with
//! package identity (MSIX). When MiniGlass runs unpackaged, or the user denies access, the
//! service degrades quietly: the snapshot reports `access_available == false` and the UI can
//! offer a shortcut to the native notification center instead.
//!
//! The background thread sleeps while the service is disabled, so it costs no CPU at idle.

use std::collections::HashSet;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use windows::core::HSTRING;
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// Maximum number of notifications kept in a snapshot.
const MAX_ITEMS: usize = 50;
/// Poll interval while access is granted and the service is enabled.
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// How often a denied or unavailable listener is asked for access again.
const RETRY_ACCESS_INTERVAL: Duration = Duration::from_secs(60);
/// Seconds between 1601-01-01 (Windows `DateTime` epoch) and 1970-01-01.
const WINDOWS_TO_UNIX_EPOCH_SECS: i64 = 11_644_473_600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationItem {
    pub id: u32,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub timestamp_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotificationsSnapshot {
    /// Newest first.
    pub items: Vec<NotificationItem>,
    pub unread_count: usize,
    /// `false` when Windows denied access or the app has no package identity.
    pub access_available: bool,
}

enum Command {
    Dismiss(u32),
    ClearAll,
}

struct Control {
    enabled: bool,
    stop: bool,
    refresh: bool,
    commands: Vec<Command>,
}

struct State {
    items: Vec<NotificationItem>,
    seen: HashSet<u32>,
    access_available: bool,
}

struct Shared {
    control: Mutex<Control>,
    wake: Condvar,
    state: Mutex<State>,
}

pub struct NotificationService {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// Converts a WinRT `DateTime` (100 ns ticks since 1601) to Unix seconds.
pub fn windows_ticks_to_unix(ticks: i64) -> i64 {
    ticks / 10_000_000 - WINDOWS_TO_UNIX_EPOCH_SECS
}

/// Number of items that are not in the `seen` set.
fn count_unread(items: &[NotificationItem], seen: &HashSet<u32>) -> usize {
    items.iter().filter(|i| !seen.contains(&i.id)).count()
}

impl NotificationService {
    /// Starts the (initially disabled) background thread.
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                enabled: false,
                stop: false,
                refresh: false,
                commands: Vec::new(),
            }),
            wake: Condvar::new(),
            state: Mutex::new(State {
                items: Vec::new(),
                seen: HashSet::new(),
                access_available: false,
            }),
        });
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("miniglass-notifications".into())
            .spawn(move || worker_loop(worker))
            .ok();
        Self { shared, thread }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut ctl = self.shared.control.lock();
        if ctl.enabled != enabled {
            ctl.enabled = enabled;
            self.shared.wake.notify_all();
        }
    }

    /// Asks the worker to read the notification list now instead of waiting for the next poll.
    pub fn refresh(&self) {
        let mut ctl = self.shared.control.lock();
        ctl.refresh = true;
        self.shared.wake.notify_all();
    }

    pub fn snapshot(&self) -> NotificationsSnapshot {
        let state = self.shared.state.lock();
        NotificationsSnapshot {
            items: state.items.clone(),
            unread_count: count_unread(&state.items, &state.seen),
            access_available: state.access_available,
        }
    }

    /// Marks everything currently listed as read (for example when the flyout opens).
    pub fn mark_all_read(&self) {
        let mut state = self.shared.state.lock();
        let ids: Vec<u32> = state.items.iter().map(|i| i.id).collect();
        state.seen.extend(ids);
    }

    /// Removes one notification from the Windows history and from the local snapshot.
    pub fn dismiss_notification(&self, id: u32) {
        self.shared.state.lock().items.retain(|i| i.id != id);
        let mut ctl = self.shared.control.lock();
        ctl.commands.push(Command::Dismiss(id));
        self.shared.wake.notify_all();
    }

    /// Clears the whole Windows notification history.
    pub fn clear_all(&self) {
        {
            let mut state = self.shared.state.lock();
            state.items.clear();
            state.seen.clear();
        }
        let mut ctl = self.shared.control.lock();
        ctl.commands.push(Command::ClearAll);
        self.shared.wake.notify_all();
    }
}

impl Default for NotificationService {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for NotificationService {
    fn drop(&mut self) {
        {
            let mut ctl = self.shared.control.lock();
            ctl.stop = true;
            self.shared.wake.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Opens the native Windows notification center (`Win+N`) as a fallback when the listener is
/// not available.
pub fn open_native_notification_center() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_LWIN};
    crate::virtual_desktops::send_key_chord(&[VK_LWIN, VIRTUAL_KEY(b'N' as u16)])
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

fn request_listener() -> Option<UserNotificationListener> {
    let listener = UserNotificationListener::Current().ok()?;
    let status = listener
        .RequestAccessAsync()
        .ok()
        .and_then(|op| op.get().ok())
        .or_else(|| listener.GetAccessStatus().ok())?;
    (status == UserNotificationListenerAccessStatus::Allowed).then_some(listener)
}

fn read_notifications(listener: &UserNotificationListener) -> Option<Vec<NotificationItem>> {
    let list = listener
        .GetNotificationsAsync(NotificationKinds::Toast)
        .ok()?
        .get()
        .ok()?;
    let toast_generic = KnownNotificationBindings::ToastGeneric().unwrap_or_else(|_| HSTRING::new());
    let mut items = Vec::new();
    for notification in list {
        let id = notification.Id().unwrap_or(0);
        let app_name = notification
            .AppInfo()
            .and_then(|a| a.DisplayInfo())
            .and_then(|d| d.DisplayName())
            .map(|n| n.to_string())
            .unwrap_or_default();
        let timestamp_unix = notification
            .CreationTime()
            .map(|t| windows_ticks_to_unix(t.UniversalTime))
            .unwrap_or(0);
        let mut title = String::new();
        let mut body = String::new();
        if let Ok(binding) = notification
            .Notification()
            .and_then(|n| n.Visual())
            .and_then(|v| v.GetBinding(&toast_generic))
        {
            if let Ok(texts) = binding.GetTextElements() {
                let mut lines = texts.into_iter().filter_map(|t| t.Text().ok());
                title = lines.next().map(|t| t.to_string()).unwrap_or_default();
                body = lines.map(|t| t.to_string()).collect::<Vec<_>>().join("\n");
            }
        }
        items.push(NotificationItem {
            id,
            app_name,
            title,
            body,
            timestamp_unix,
        });
    }
    items.sort_by_key(|a| std::cmp::Reverse(a.timestamp_unix));
    items.truncate(MAX_ITEMS);
    Some(items)
}

fn worker_loop(shared: Arc<Shared>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut listener: Option<UserNotificationListener> = None;
    let mut next_access_attempt = std::time::Instant::now();

    loop {
        // Collect work under the lock, then release it before touching WinRT.
        let (enabled, commands, force_refresh) = {
            let mut ctl = shared.control.lock();
            if ctl.stop {
                break;
            }
            if !ctl.enabled && ctl.commands.is_empty() {
                // Disabled: sleep until something changes.
                shared.wake.wait(&mut ctl);
                if ctl.stop {
                    break;
                }
            }
            (
                ctl.enabled,
                std::mem::take(&mut ctl.commands),
                std::mem::take(&mut ctl.refresh),
            )
        };

        if !enabled {
            continue;
        }

        if listener.is_none() && (force_refresh || std::time::Instant::now() >= next_access_attempt) {
            listener = request_listener();
            next_access_attempt = std::time::Instant::now() + RETRY_ACCESS_INTERVAL;
        }

        match &listener {
            Some(l) => {
                for cmd in commands {
                    match cmd {
                        Command::Dismiss(id) => {
                            let _ = l.RemoveNotification(id);
                        }
                        Command::ClearAll => {
                            let _ = l.ClearNotifications();
                        }
                    }
                }
                match read_notifications(l) {
                    Some(items) => {
                        let mut state = shared.state.lock();
                        state.access_available = true;
                        let ids: HashSet<u32> = items.iter().map(|i| i.id).collect();
                        state.seen.retain(|id| ids.contains(id));
                        state.items = items;
                    }
                    None => {
                        // The listener went away (access revoked); ask again later.
                        listener = None;
                        let mut state = shared.state.lock();
                        state.access_available = false;
                        state.items.clear();
                    }
                }
            }
            None => {
                let mut state = shared.state.lock();
                state.access_available = false;
                state.items.clear();
            }
        }

        let wait = if listener.is_some() {
            POLL_INTERVAL
        } else {
            RETRY_ACCESS_INTERVAL
        };
        let mut ctl = shared.control.lock();
        if !ctl.stop && ctl.enabled && ctl.commands.is_empty() && !ctl.refresh {
            let _ = shared.wake.wait_for(&mut ctl, wait);
        }
    }
    unsafe {
        CoUninitialize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32) -> NotificationItem {
        NotificationItem {
            id,
            app_name: "App".into(),
            title: "Title".into(),
            body: "Body".into(),
            timestamp_unix: 0,
        }
    }

    #[test]
    fn converts_windows_ticks_to_unix_seconds() {
        // 1970-01-01T00:00:00Z expressed as Windows ticks.
        assert_eq!(windows_ticks_to_unix(116_444_736_000_000_000), 0);
        assert_eq!(windows_ticks_to_unix(116_444_736_010_000_000), 1);
    }

    #[test]
    fn unread_count_ignores_seen_ids() {
        let items = vec![item(1), item(2), item(3)];
        let seen: HashSet<u32> = [2].into_iter().collect();
        assert_eq!(count_unread(&items, &seen), 2);
    }

    #[test]
    fn disabled_service_reports_no_access_and_stops_cleanly() {
        let svc = NotificationService::new();
        let snap = svc.snapshot();
        assert!(!snap.access_available);
        assert!(snap.items.is_empty());
        assert_eq!(snap.unread_count, 0);
        svc.dismiss_notification(7);
        svc.clear_all();
        drop(svc);
    }

    #[test]
    fn enabled_service_degrades_without_panicking() {
        let svc = NotificationService::new();
        svc.set_enabled(true);
        svc.refresh();
        std::thread::sleep(Duration::from_millis(300));
        // Whether access is granted depends on the host, but the snapshot must stay coherent.
        let snap = svc.snapshot();
        assert!(snap.unread_count <= snap.items.len());
        if !snap.access_available {
            assert!(snap.items.is_empty());
        }
        drop(svc);
    }
}
