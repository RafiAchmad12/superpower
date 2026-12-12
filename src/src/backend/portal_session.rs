use std::{os::fd::OwnedFd, sync::Arc};

use ashpd::desktop::{
    CreateSessionOptions, PersistMode, Session,
    clipboard::{Clipboard as PortalClipboard, RequestClipboardOptions},
    remote_desktop::{
        ConnectToEISOptions, DeviceType, RemoteDesktop, SelectDevicesOptions, StartOptions,
    },
    screencast::{
        CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType, Stream,
    },
};

use crate::{
    backend::traits::BackendError,
    config::{AppPaths, PersistedState},
};

/// Active Ubuntu/GNOME XDG portal session holding EIS, PipeWire, and optional Clipboard handles.
pub struct PortalSessionHandles {
    pub eis_fd: OwnedFd,
    pub pipewire_fd: OwnedFd,
    pub stream: Option<Stream>,
    pub restored_from_token: bool,
    pub clipboard: Option<(PortalClipboard, Arc<Session<RemoteDesktop>>)>,
}

/// Establishes a combined `RemoteDesktop` + `ScreenCast` portal session with
/// `PersistMode::ExplicitlyRevoked` (`2`) and rotates `restore_token` atomically.
pub async fn establish_portal_session(
    paths: &AppPaths,
) -> Result<PortalSessionHandles, BackendError> {
    let mut state = paths
        .load_state()
        .map_err(|e| BackendError::Internal(format!("loading state: {e}")))?;

    let prior_token = state.restore_token.clone();
    let had_prior_token = prior_token.is_some();

    let remote_desktop = RemoteDesktop::new()
        .await
        .map_err(|e| BackendError::Unavailable(format!("RemoteDesktop portal unavailable: {e}")))?;
    let screencast = Screencast::new()
        .await
        .map_err(|e| BackendError::Unavailable(format!("ScreenCast portal unavailable: {e}")))?;

    let session = remote_desktop
        .create_session(CreateSessionOptions::default())
        .await
        .map_err(|e| BackendError::Unavailable(format!("portal CreateSession failed: {e}")))?;

    // Per xdg-desktop-portal spec, persist_mode + restore_token belong ONLY on RemoteDesktop.
    let mut dev_opts = SelectDevicesOptions::default()
        .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    if let Some(ref token) = prior_token {
        dev_opts = dev_opts.set_restore_token(token.as_str());
    }

    remote_desktop
        .select_devices(&session, dev_opts)
        .await
        .map_err(|e| BackendError::Unavailable(format!("portal SelectDevices failed: {e}")))?;

    screencast
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::EMBEDDED)
                .set_sources(SourceType::MONITOR)
                .set_multiple(false),
        )
        .await
        .map_err(|e| BackendError::Unavailable(format!("portal SelectSources failed: {e}")))?;

    let clipboard_proxy = match PortalClipboard::new().await {
        Ok(cb) => match cb
            .request(&session, RequestClipboardOptions::default())
            .await
        {
            Ok(()) => Some(cb),
            Err(err) => {
                tracing::debug!(error = %err, "portal clipboard request not supported");
                None
            }
        },
        Err(err) => {
            tracing::debug!(error = %err, "portal clipboard interface unavailable");
            None
        }
    };

    let response = remote_desktop
        .start(&session, None, StartOptions::default())
        .await
        .map_err(|e| BackendError::PermissionDenied(format!("portal Start failed: {e}")))?
        .response()
        .map_err(|e| {
            BackendError::PermissionDenied(format!("portal permission denied or cancelled: {e}"))
        })?;

    // Rotate restore_token immediately — GNOME invalidates the previous token once consumed.
    if let Some(new_token) = response.restore_token() {
        state = PersistedState {
            restore_token: Some(new_token.to_string()),
            active_backend: Some("xdg-portal-eis".to_string()),
        };
        if let Err(err) = paths.save_state(&state) {
            tracing::warn!(error = %err, "failed to persist rotated restore_token");
        }
    }

    let clipboard = if response.is_clipboard_enabled() {
        let shared_session = Arc::new(session);
        let cb_handle = clipboard_proxy.map(|cb| (cb, Arc::clone(&shared_session)));
        let pipewire_fd = screencast
            .open_pipe_wire_remote(&shared_session, OpenPipeWireRemoteOptions::default())
            .await
            .map_err(|e| BackendError::Unavailable(format!("OpenPipeWireRemote failed: {e}")))?;
        let eis_fd = remote_desktop
            .connect_to_eis(&shared_session, ConnectToEISOptions::default())
            .await
            .map_err(|e| {
                BackendError::Unavailable(format!(
                    "ConnectToEIS failed (compositor may lack libei support): {e}"
                ))
            })?;
        let stream = response.streams().first().cloned();
        tracing::info!(
            had_prior_token,
            clipboard_enabled = cb_handle.is_some(),
            stream_node = stream.as_ref().map(|s| s.pipe_wire_node_id()),
            "portal RemoteDesktop + ScreenCast session active"
        );
        return Ok(PortalSessionHandles {
            eis_fd,
            pipewire_fd,
            stream,
            restored_from_token: had_prior_token,
            clipboard: cb_handle,
        });
    } else {
        None
    };

    let stream = response.streams().first().cloned();
    let pipewire_fd = screencast
        .open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default())
        .await
        .map_err(|e| BackendError::Unavailable(format!("OpenPipeWireRemote failed: {e}")))?;

    let eis_fd = remote_desktop
        .connect_to_eis(&session, ConnectToEISOptions::default())
        .await
        .map_err(|e| {
            BackendError::Unavailable(format!(
                "ConnectToEIS failed (compositor may lack libei support): {e}"
            ))
        })?;

    tracing::info!(
        had_prior_token,
        clipboard_enabled = false,
        stream_node = stream.as_ref().map(|s| s.pipe_wire_node_id()),
        "portal RemoteDesktop + ScreenCast session active"
    );

    Ok(PortalSessionHandles {
        eis_fd,
        pipewire_fd,
        stream,
        restored_from_token: had_prior_token,
        clipboard,
    })
}
