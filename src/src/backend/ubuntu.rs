use std::sync::Arc;

use tokio::sync::Mutex;

use crate::{
    backend::{
        capture::PortalScreenCapture,
        clipboard::DesktopClipboard,
        ei_input::EiInputDriver,
        portal_session::establish_portal_session,
        traits::{BackendError, InputDriver},
        windows_gnome::UbuntuWindowManager,
    },
    config::AppPaths,
    perception::atspi_tree::AtspiInspector,
};

struct ActiveSession {
    capture: Arc<PortalScreenCapture>,
    input: Arc<EiInputDriver>,
}

/// Coordinates lazy 1-time portal initialization and provides capture, input,
/// window management, clipboard, and AT-SPI2 semantic inspection.
#[derive(Clone)]
pub struct UbuntuBackend {
    paths: AppPaths,
    session: Arc<Mutex<Option<ActiveSession>>>,
    clipboard: Arc<DesktopClipboard>,
    windows: Arc<UbuntuWindowManager>,
    inspector: Arc<AtspiInspector>,
}

impl UbuntuBackend {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            session: Arc::new(Mutex::new(None)),
            clipboard: Arc::new(DesktopClipboard::new()),
            windows: Arc::new(UbuntuWindowManager::new()),
            inspector: Arc::new(AtspiInspector::new()),
        }
    }

    /// Ensures the combined `RemoteDesktop` + `ScreenCast` + `libei` session is connected.
    pub async fn ensure_session(
        &self,
    ) -> Result<(Arc<PortalScreenCapture>, Arc<EiInputDriver>), BackendError> {
        let mut guard = self.session.lock().await;
        if let Some(active) = guard.as_ref()
            && !active.input.is_disconnected().await
        {
            return Ok((Arc::clone(&active.capture), Arc::clone(&active.input)));
        }

        let handles = establish_portal_session(&self.paths).await?;
        let capture = Arc::new(PortalScreenCapture::new());
        if let Some(stream) = &handles.stream
            && let Some((w, h)) = stream.size()
            && w > 0
            && h > 0
        {
            capture.start_pipewire_stream(
                handles.pipewire_fd,
                stream.pipe_wire_node_id(),
                w as u32,
                h as u32,
            );
        }

        if let Some((cb_proxy, shared_session)) = handles.clipboard {
            self.clipboard.attach_portal(cb_proxy, shared_session).await;
        }

        let input = Arc::new(EiInputDriver::connect(handles.eis_fd).await?);
        let dyn_input: Arc<dyn InputDriver> = input.clone();
        self.windows.attach_input(dyn_input).await;

        *guard = Some(ActiveSession {
            capture: Arc::clone(&capture),
            input: Arc::clone(&input),
        });
        Ok((capture, input))
    }

    pub fn clipboard(&self) -> &Arc<DesktopClipboard> {
        &self.clipboard
    }

    pub fn windows(&self) -> &Arc<UbuntuWindowManager> {
        &self.windows
    }

    pub fn inspector(&self) -> &Arc<AtspiInspector> {
        &self.inspector
    }

    pub async fn is_connected(&self) -> bool {
        self.session.lock().await.is_some()
    }
}
