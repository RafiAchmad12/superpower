use std::sync::Arc;

use tokio::sync::Mutex;

use crate::{
    backend::{
        capture::PortalScreenCapture, ei_input::EiInputDriver,
        portal_session::establish_portal_session, traits::BackendError,
    },
    config::AppPaths,
};

struct ActiveSession {
    capture: Arc<PortalScreenCapture>,
    input: Arc<EiInputDriver>,
}

/// Coordinates lazy 1-time portal initialization and provides capture + input drivers.
#[derive(Clone)]
pub struct UbuntuBackend {
    paths: AppPaths,
    session: Arc<Mutex<Option<ActiveSession>>>,
}

impl UbuntuBackend {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            session: Arc::new(Mutex::new(None)),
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

        let input = Arc::new(EiInputDriver::connect(handles.eis_fd).await?);
        *guard = Some(ActiveSession {
            capture: Arc::clone(&capture),
            input: Arc::clone(&input),
        });
        Ok((capture, input))
    }

    pub async fn is_connected(&self) -> bool {
        self.session.lock().await.is_some()
    }
}
