//! Conversion progress on the app's launcher icon (Swift `DockProgressUpdater`
//! draws it on the macOS Dock tile).
//!
//! On Linux this emits the Unity `com.canonical.Unity.LauncherEntry.Update`
//! D-Bus signal, which Ubuntu's dock, Dash to Dock, Plank and KDE's task
//! manager show as a progress bar on the launcher. Signals go out from one
//! worker thread, in order; without a session bus nothing happens.

/// Desktop file the launcher entry belongs to (`packaging/linux`). Flatpak
/// installs it under the app id instead.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DESKTOP_FILE_ID: &str = "aagedal-media-converter";

/// `application://<desktop file>` URI that identifies the app to the dock.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn launcher_app_uri(flatpak_id: Option<&str>) -> String {
    let id = flatpak_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(DESKTOP_FILE_ID);
    format!("application://{id}.desktop")
}

/// What the launcher shows: `None` hides the bar, `Some(p)` is whole percent.
fn launcher_state(progress: Option<f64>) -> Option<u8> {
    progress.map(|p| {
        let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
        (p * 100.0).round() as u8
    })
}

/// Sends launcher progress updates, skipping ones that wouldn't change it.
pub(crate) struct LauncherProgress {
    #[cfg(target_os = "linux")]
    tx: Option<std::sync::mpsc::Sender<Option<u8>>>,
    last: Option<Option<u8>>,
}

impl LauncherProgress {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            tx: linux::spawn_worker(),
            last: None,
        }
    }

    /// Shows `Some(fraction)` (0–1) on the launcher, or hides the bar.
    pub(crate) fn set(&mut self, progress: Option<f64>) {
        let state = launcher_state(progress);
        // Never sent yet and nothing to show: the launcher is already clear.
        if self.last.is_none() && state.is_none() {
            return;
        }
        if self.last == Some(state) {
            return;
        }
        self.last = Some(state);
        #[cfg(target_os = "linux")]
        if let Some(tx) = &self.tx
            && tx.send(state).is_err()
        {
            self.tx = None;
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::collections::HashMap;
    use std::future::Future;
    use std::sync::{Arc, mpsc};
    use std::task::{Poll, Wake};
    use std::time::{Duration, Instant};
    use zbus::zvariant::Value;

    const OBJECT_PATH: &str = "/com/canonical/unity/launcherentry/aagedal_media_converter";
    const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

    /// Runs `fut` on this thread until it finishes or `timeout` passes. zbus
    /// (with `async-io`) drives its I/O on its own threads, so parking here is
    /// enough and no async runtime is needed.
    fn block_on_with_timeout<F: Future>(fut: F, timeout: Duration) -> Option<F::Output> {
        struct ThreadWaker(std::thread::Thread);
        impl Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Arc::new(ThreadWaker(std::thread::current())).into();
        let mut cx = std::task::Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);
        let deadline = Instant::now() + timeout;
        loop {
            if let Poll::Ready(out) = fut.as_mut().poll(&mut cx) {
                return Some(out);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            std::thread::park_timeout(deadline - now);
        }
    }

    pub(super) fn spawn_worker() -> Option<mpsc::Sender<Option<u8>>> {
        let (tx, rx) = mpsc::channel::<Option<u8>>();
        let app_uri = launcher_app_uri(std::env::var("FLATPAK_ID").ok().as_deref());
        std::thread::Builder::new()
            .name("amc-launcher-progress".into())
            .spawn(move || {
                let mut connection: Option<zbus::Connection> = None;
                let mut bus_unavailable = false;
                while let Ok(mut state) = rx.recv() {
                    // Only the newest state matters.
                    while let Ok(next) = rx.try_recv() {
                        state = next;
                    }
                    if bus_unavailable {
                        continue;
                    }
                    if connection.is_none() {
                        match block_on_with_timeout(
                            zbus::Connection::session(),
                            Duration::from_secs(5),
                        ) {
                            Some(Ok(conn)) => connection = Some(conn),
                            Some(Err(err)) => {
                                tracing::debug!("launcher progress: no session bus: {err}");
                                bus_unavailable = true;
                                continue;
                            }
                            None => continue,
                        }
                    }
                    let Some(conn) = connection.as_ref() else {
                        continue;
                    };
                    let sent = block_on_with_timeout(
                        emit_update(conn, &app_uri, state),
                        Duration::from_secs(5),
                    );
                    if !matches!(sent, Some(Ok(()))) {
                        // Reconnect on the next update.
                        connection = None;
                    }
                }
            })
            .ok()
            .map(|_| tx)
    }

    async fn emit_update(
        conn: &zbus::Connection,
        app_uri: &str,
        state: Option<u8>,
    ) -> zbus::Result<()> {
        let mut props: HashMap<&str, Value<'_>> = HashMap::new();
        props.insert(
            "progress",
            Value::from(f64::from(state.unwrap_or(0)) / 100.0),
        );
        props.insert("progress-visible", Value::from(state.is_some()));
        conn.emit_signal(
            None::<zbus::names::BusName<'_>>,
            OBJECT_PATH,
            INTERFACE,
            "Update",
            &(app_uri, props),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn app_uri_uses_the_installed_desktop_file() {
        assert_eq!(
            launcher_app_uri(None),
            "application://aagedal-media-converter.desktop"
        );
        assert_eq!(
            launcher_app_uri(Some("com.aagedal.MediaConverter")),
            "application://com.aagedal.MediaConverter.desktop"
        );
        assert_eq!(
            launcher_app_uri(Some("  ")),
            "application://aagedal-media-converter.desktop"
        );
    }

    #[cfg(target_os = "linux")]
    #[::core::prelude::v1::test]
    fn set_sends_only_changes_in_whole_percent() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut launcher = LauncherProgress {
            tx: Some(tx),
            last: None,
        };
        // Progress is pushed on every notify, so repeats must not reach D-Bus.
        launcher.set(None);
        launcher.set(Some(0.421));
        launcher.set(Some(0.4249));
        launcher.set(Some(0.43));
        launcher.set(Some(0.43));
        launcher.set(None);
        launcher.set(None);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![Some(42), Some(43), None]);
    }

    #[::core::prelude::v1::test]
    fn launcher_state_rounds_to_whole_percent() {
        assert_eq!(launcher_state(None), None);
        assert_eq!(launcher_state(Some(0.4249)), Some(42));
        assert_eq!(launcher_state(Some(1.7)), Some(100));
        assert_eq!(launcher_state(Some(f64::NAN)), Some(0));
    }
}
