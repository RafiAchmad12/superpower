use std::{
    fs::File,
    io::{Read, Write},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use ashpd::desktop::{
    Session,
    clipboard::{Clipboard as PortalClipboardProxy, SetSelectionOptions},
    remote_desktop::RemoteDesktop,
};
use futures_util::StreamExt;
use tokio::{io::AsyncWriteExt, process::Command, sync::Mutex, task::AbortHandle};

use crate::backend::traits::{BackendError, BoxFuture, Clipboard};

const TEXT_UTF8_MIME: &str = "text/plain;charset=utf-8";
const TEXT_PLAIN_MIME: &str = "text/plain";
const CLIPBOARD_IO_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
struct PortalClipboardContext {
    proxy: Arc<PortalClipboardProxy>,
    session: Arc<Session<RemoteDesktop>>,
    shared_text: Arc<Mutex<String>>,
}

/// Reads and writes clipboard text via XDG Portal Clipboard (when enabled on the
/// RemoteDesktop session), falling back cleanly to `wl-copy`/`wl-paste` or `xclip`/`xsel`.
pub struct DesktopClipboard {
    portal: Mutex<Option<PortalClipboardContext>>,
    listener_task: Mutex<Option<AbortHandle>>,
}

impl Drop for DesktopClipboard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.listener_task.try_lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

impl DesktopClipboard {
    pub fn new() -> Self {
        Self {
            portal: Mutex::new(None),
            listener_task: Mutex::new(None),
        }
    }

    /// Attaches an active Portal `Clipboard` + `RemoteDesktop` session and starts the
    /// background transfer handler so `set_selection` serves paste requests seamlessly.
    pub async fn attach_portal(
        &self,
        proxy: PortalClipboardProxy,
        session: Arc<Session<RemoteDesktop>>,
    ) {
        if let Some(prev) = self.listener_task.lock().await.take() {
            prev.abort();
        }

        let proxy = Arc::new(proxy);
        let shared_text = Arc::new(Mutex::new(String::new()));

        let listener_proxy = Arc::clone(&proxy);
        let listener_session = Arc::clone(&session);
        let listener_text = Arc::clone(&shared_text);

        let handle = tokio::spawn(async move {
            let Ok(stream) = listener_proxy
                .receive_selection_transfer::<RemoteDesktop>()
                .await
            else {
                return;
            };
            tokio::pin!(stream);
            while let Some((_sess, mime, serial)) = stream.next().await {
                let text = listener_text.lock().await.clone();
                if let Ok(Ok(fd)) = tokio::time::timeout(
                    CLIPBOARD_IO_TIMEOUT,
                    listener_proxy.selection_write(&listener_session, serial),
                )
                .await
                {
                    let std_fd: std::os::fd::OwnedFd = fd.into();
                    let ok = tokio::time::timeout(
                        CLIPBOARD_IO_TIMEOUT,
                        tokio::task::spawn_blocking(move || {
                            let mut f = File::from(std_fd);
                            f.write_all(text.as_bytes()).is_ok()
                        }),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(false);
                    let _ = tokio::time::timeout(
                        CLIPBOARD_IO_TIMEOUT,
                        listener_proxy.selection_write_done(&listener_session, serial, ok),
                    )
                    .await;
                    tracing::debug!(mime, ok, "served portal clipboard transfer");
                }
            }
        });

        *self.listener_task.lock().await = Some(handle.abort_handle());
        *self.portal.lock().await = Some(PortalClipboardContext {
            proxy,
            session,
            shared_text,
        });
    }
}

impl Clipboard for DesktopClipboard {
    fn get_text(&self) -> BoxFuture<'_, String> {
        Box::pin(async move {
            if let Some(ctx) = self.portal.lock().await.clone() {
                for mime in [TEXT_UTF8_MIME, TEXT_PLAIN_MIME] {
                    if let Ok(Ok(fd)) = tokio::time::timeout(
                        CLIPBOARD_IO_TIMEOUT,
                        ctx.proxy.selection_read(&ctx.session, mime),
                    )
                    .await
                    {
                        let std_fd: std::os::fd::OwnedFd = fd.into();
                        let read_res = tokio::time::timeout(
                            CLIPBOARD_IO_TIMEOUT,
                            tokio::task::spawn_blocking(move || {
                                let mut f = File::from(std_fd);
                                let mut buf = String::new();
                                f.read_to_string(&mut buf).map(|_| buf)
                            }),
                        )
                        .await;
                        if let Ok(Ok(Ok(text))) = read_res {
                            return Ok(text);
                        }
                    }
                }
            }

            if let Some(text) = read_cmd_stdout("wl-paste", &["--no-newline"]).await {
                return Ok(text);
            }
            if let Some(text) = read_cmd_stdout("xclip", &["-o", "-selection", "clipboard"]).await {
                return Ok(text);
            }
            if let Some(text) = read_cmd_stdout("xsel", &["--clipboard", "--output"]).await {
                return Ok(text);
            }

            Err(BackendError::Unavailable(
                "no clipboard backend available (portal clipboard disabled and wl-paste/xclip missing)"
                    .into(),
            ))
        })
    }

    fn set_text(&self, text: &str) -> BoxFuture<'_, ()> {
        let owned = text.to_string();
        Box::pin(async move {
            if let Some(ctx) = self.portal.lock().await.clone() {
                *ctx.shared_text.lock().await = owned.clone();
                if matches!(
                    tokio::time::timeout(
                        CLIPBOARD_IO_TIMEOUT,
                        ctx.proxy.set_selection(
                            &ctx.session,
                            SetSelectionOptions::default()
                                .set_mime_types(&[TEXT_UTF8_MIME, TEXT_PLAIN_MIME]),
                        ),
                    )
                    .await,
                    Ok(Ok(()))
                ) {
                    return Ok(());
                }
            }

            if write_cmd_stdin("wl-copy", &[], &owned).await {
                return Ok(());
            }
            if write_cmd_stdin("xclip", &["-i", "-selection", "clipboard"], &owned).await {
                return Ok(());
            }
            if write_cmd_stdin("xsel", &["--clipboard", "--input"], &owned).await {
                return Ok(());
            }

            Err(BackendError::Unavailable(
                "no clipboard backend available (portal clipboard disabled and wl-copy/xclip missing)"
                    .into(),
            ))
        })
    }
}

async fn read_cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(CLIPBOARD_IO_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

async fn write_cmd_stdin(bin: &str, args: &[&str], input: &str) -> bool {
    let Ok(mut child) = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let write_ok =
            tokio::time::timeout(CLIPBOARD_IO_TIMEOUT, stdin.write_all(input.as_bytes()))
                .await
                .is_ok_and(|r| r.is_ok());
        drop(stdin);
        if !write_ok {
            let _ = child.kill().await;
            return false;
        }
    }
    tokio::time::timeout(CLIPBOARD_IO_TIMEOUT, child.wait())
        .await
        .ok()
        .and_then(Result::ok)
        .is_some_and(|s| s.success())
}
