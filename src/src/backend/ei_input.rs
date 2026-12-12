use std::{
    collections::HashSet,
    io::Read,
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use enumflags2::BitFlags;
use futures_util::StreamExt;
use reis::{
    ei,
    event::{Connection, Device, DeviceCapability, EiEvent},
};
use tokio::sync::{Mutex, Notify};

use crate::backend::{
    keymap::{EVDEV_LEFTSHIFT, EVDEV_RIGHTALT, KeyMapLookup, modifier_to_evdev},
    traits::{BackendError, BoxFuture, CoordMapper, InputDriver, KeyModifier, MouseButton},
};

struct EiDevices {
    connection: Option<Connection>,
    pointer_abs_dev: Option<(Device, ei::PointerAbsolute)>,
    button_dev: Option<(Device, ei::Button)>,
    scroll_dev: Option<(Device, ei::Scroll)>,
    keyboard_dev: Option<(Device, ei::Keyboard)>,
    keymap: KeyMapLookup,
    logical_bounds: Option<CoordMapper>,
    pressed_buttons: HashSet<MouseButton>,
    paused: bool,
    disconnected: bool,
}

impl Default for EiDevices {
    fn default() -> Self {
        Self {
            connection: None,
            pointer_abs_dev: None,
            button_dev: None,
            scroll_dev: None,
            keyboard_dev: None,
            keymap: KeyMapLookup::default(),
            logical_bounds: None,
            pressed_buttons: HashSet::new(),
            // EIS devices start paused until the server emits `DeviceResumed`.
            paused: true,
            disconnected: false,
        }
    }
}

impl EiDevices {
    fn is_ready(&self) -> bool {
        self.connection.is_some()
            && !self.paused
            && !self.disconnected
            && (self.pointer_abs_dev.is_some() || self.keyboard_dev.is_some())
    }
}

/// Pure-Rust Wayland Emulated Input (`libei` / `reis`) driver over `tokio`.
pub struct EiInputDriver {
    state: Arc<Mutex<EiDevices>>,
    sequence: AtomicU64,
    cursor_x: Mutex<f64>,
    cursor_y: Mutex<f64>,
}

impl EiInputDriver {
    /// Connects to an EIS Unix socket FD from `RemoteDesktop::connect_to_eis()`.
    pub async fn connect(eis_fd: std::os::fd::OwnedFd) -> Result<Self, BackendError> {
        let stream = UnixStream::from(eis_fd);
        stream
            .set_nonblocking(true)
            .map_err(|e| BackendError::Internal(format!("set_nonblocking on EIS socket: {e}")))?;

        let context = ei::Context::new(stream)
            .map_err(|e| BackendError::Unavailable(format!("initializing ei::Context: {e}")))?;

        let state = Arc::new(Mutex::new(EiDevices::default()));
        let ready_notify = Arc::new(Notify::new());
        let (handshake_tx, handshake_rx) =
            tokio::sync::oneshot::channel::<Result<(), BackendError>>();

        let bg_state = Arc::clone(&state);
        let bg_notify = Arc::clone(&ready_notify);

        // `EiConvertEventStream` is `!Send`; run handshake + stream on a dedicated single-thread runtime.
        std::thread::Builder::new()
            .name("ei-event-loop".to_string())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = handshake_tx.send(Err(BackendError::Internal(
                        "failed to create EIS runtime".into(),
                    )));
                    return;
                };
                let local = tokio::task::LocalSet::new();
                local.block_on(&rt, async move {
                    let (connection, mut events) = match context
                        .handshake_tokio("superpower-mcp", ei::handshake::ContextType::Sender)
                        .await
                    {
                        Ok(res) => res,
                        Err(e) => {
                            let _ = handshake_tx.send(Err(BackendError::Unavailable(format!(
                                "EIS handshake failed: {e}"
                            ))));
                            return;
                        }
                    };
                    bg_state.lock().await.connection = Some(connection);
                    let _ = handshake_tx.send(Ok(()));

                    while let Some(item) = events.next().await {
                        match item {
                            Ok(EiEvent::SeatAdded(evt)) => {
                                evt.seat.bind_capabilities(
                                    DeviceCapability::PointerAbsolute
                                        | DeviceCapability::Button
                                        | DeviceCapability::Scroll
                                        | DeviceCapability::Keyboard
                                        | DeviceCapability::Pointer,
                                );
                                let guard = bg_state.lock().await;
                                if let Some(conn) = &guard.connection {
                                    let _ = conn.flush();
                                }
                            }
                            Ok(EiEvent::DeviceAdded(evt)) => {
                                let mut guard = bg_state.lock().await;
                                if let Some(pa) = evt.device.interface::<ei::PointerAbsolute>() {
                                    if let Some(region) = evt.device.regions().first() {
                                        guard.logical_bounds =
                                            Some(CoordMapper::from_logical_bounds(
                                                region.x as i32,
                                                region.y as i32,
                                                region.width,
                                                region.height,
                                            ));
                                    }
                                    guard.pointer_abs_dev = Some((evt.device.clone(), pa));
                                }
                                if let Some(btn) = evt.device.interface::<ei::Button>() {
                                    guard.button_dev = Some((evt.device.clone(), btn));
                                }
                                if let Some(scr) = evt.device.interface::<ei::Scroll>() {
                                    guard.scroll_dev = Some((evt.device.clone(), scr));
                                }
                                if let Some(kbd) = evt.device.interface::<ei::Keyboard>() {
                                    if let Some(km) = evt.device.keymap()
                                        && let Ok(parsed) =
                                            read_keymap_fd(km.fd.try_clone().ok(), km.size)
                                    {
                                        guard.keymap = parsed;
                                    }
                                    guard.keyboard_dev = Some((evt.device.clone(), kbd));
                                }
                                if guard.is_ready() {
                                    bg_notify.notify_waiters();
                                }
                            }
                            Ok(EiEvent::DevicePaused(_)) => {
                                let mut guard = bg_state.lock().await;
                                guard.paused = true;
                                guard.pressed_buttons.clear();
                                tracing::info!("EIS devices paused by compositor/user");
                                bg_notify.notify_waiters();
                            }
                            Ok(EiEvent::DeviceResumed(_)) => {
                                let mut guard = bg_state.lock().await;
                                guard.paused = false;
                                tracing::info!("EIS devices resumed");
                                bg_notify.notify_waiters();
                            }
                            Ok(EiEvent::Disconnected(_)) => {
                                let mut guard = bg_state.lock().await;
                                guard.disconnected = true;
                                bg_notify.notify_waiters();
                                break;
                            }
                            Ok(_) => {}
                            Err(err) => {
                                tracing::warn!(error = %err, "EIS event stream error");
                                let mut guard = bg_state.lock().await;
                                guard.disconnected = true;
                                bg_notify.notify_waiters();
                                break;
                            }
                        }
                    }
                });
            })
            .map_err(|e| BackendError::Internal(format!("spawning EIS event thread: {e}")))?;

        handshake_rx
            .await
            .map_err(|_| BackendError::Internal("EIS handshake thread exited early".into()))??;

        // Wait until devices are added AND resumed (`DeviceResumed`).
        let deadline = tokio::time::sleep(Duration::from_secs(4));
        tokio::pin!(deadline);
        loop {
            {
                let guard = state.lock().await;
                if guard.is_ready() {
                    break;
                }
                if guard.disconnected {
                    return Err(BackendError::Unavailable(
                        "EIS disconnected during setup".into(),
                    ));
                }
            }
            tokio::select! {
                () = ready_notify.notified() => {}
                () = &mut deadline => {
                    return Err(BackendError::Unavailable("timed out waiting for resumed EIS devices".into()));
                }
            }
        }

        Ok(Self {
            state,
            sequence: AtomicU64::new(1),
            cursor_x: Mutex::new(0.0),
            cursor_y: Mutex::new(0.0),
        })
    }

    fn next_seq(&self) -> u32 {
        self.sequence.fetch_add(1, Ordering::Relaxed) as u32
    }

    /// Returns the compositor logical region reported by the EIS pointer device, if any.
    pub async fn logical_bounds(&self) -> Option<CoordMapper> {
        self.state.lock().await.logical_bounds
    }

    async fn move_abs_internal(&self, x: f64, y: f64) -> Result<(), BackendError> {
        let guard = self.state.lock().await;
        if guard.disconnected {
            return Err(BackendError::Unavailable("EIS connection closed".into()));
        }
        if guard.paused {
            return Err(BackendError::PermissionDenied(
                "EIS input paused by user/compositor".into(),
            ));
        }
        let conn = guard
            .connection
            .as_ref()
            .ok_or_else(|| BackendError::Unavailable("EIS not connected".into()))?;
        let (dev, pa) = guard
            .pointer_abs_dev
            .as_ref()
            .ok_or_else(|| BackendError::Unavailable("no EIS absolute pointer device".into()))?;

        let serial = conn.serial();
        dev.device().start_emulating(self.next_seq(), serial);
        pa.motion_absolute(x as f32, y as f32);
        dev.device().frame(serial, now_micros());
        dev.device().stop_emulating(serial);
        conn.flush()
            .map_err(|e| BackendError::Internal(format!("EIS flush: {e}")))?;

        *self.cursor_x.lock().await = x;
        *self.cursor_y.lock().await = y;
        Ok(())
    }

    async fn button_event(&self, button: MouseButton, pressed: bool) -> Result<(), BackendError> {
        let mut guard = self.state.lock().await;
        if guard.disconnected {
            return Err(BackendError::Unavailable("EIS connection closed".into()));
        }
        if guard.paused && pressed {
            return Err(BackendError::PermissionDenied(
                "EIS input paused by user/compositor".into(),
            ));
        }
        let conn = guard
            .connection
            .as_ref()
            .ok_or_else(|| BackendError::Unavailable("EIS not connected".into()))?
            .clone();
        let (dev, btn) = guard
            .button_dev
            .as_ref()
            .ok_or_else(|| BackendError::Unavailable("no EIS button device".into()))?
            .clone();

        if pressed {
            guard.pressed_buttons.insert(button);
        } else {
            guard.pressed_buttons.remove(&button);
        }

        let serial = conn.serial();
        let state = if pressed {
            ei::button::ButtonState::Press
        } else {
            ei::button::ButtonState::Released
        };
        dev.device().start_emulating(self.next_seq(), serial);
        btn.button(button.to_evdev(), state);
        dev.device().frame(serial, now_micros());
        dev.device().stop_emulating(serial);
        conn.flush()
            .map_err(|e| BackendError::Internal(format!("EIS flush: {e}")))?;
        Ok(())
    }

    async fn send_key(&self, evdev_code: u32, pressed: bool) -> Result<(), BackendError> {
        let guard = self.state.lock().await;
        if guard.disconnected {
            return Err(BackendError::Unavailable("EIS connection closed".into()));
        }
        if guard.paused && pressed {
            return Err(BackendError::PermissionDenied(
                "EIS input paused by user/compositor".into(),
            ));
        }
        let conn = guard
            .connection
            .as_ref()
            .ok_or_else(|| BackendError::Unavailable("EIS not connected".into()))?;
        let (dev, kbd) = guard
            .keyboard_dev
            .as_ref()
            .ok_or_else(|| BackendError::Unavailable("no EIS keyboard device".into()))?;

        let serial = conn.serial();
        let state = if pressed {
            ei::keyboard::KeyState::Press
        } else {
            ei::keyboard::KeyState::Released
        };
        dev.device().start_emulating(self.next_seq(), serial);
        kbd.key(evdev_code, state);
        dev.device().frame(serial, now_micros());
        dev.device().stop_emulating(serial);
        conn.flush()
            .map_err(|e| BackendError::Internal(format!("EIS flush: {e}")))?;
        Ok(())
    }

    async fn tap_evdev(&self, evdev_code: u32) -> Result<(), BackendError> {
        self.send_key(evdev_code, true).await?;
        self.send_key(evdev_code, false).await
    }

    async fn type_unicode_hex(&self, ch: char) -> Result<(), BackendError> {
        let hex = format!("{:x}", ch as u32);
        self.press_keys("ctrl+shift+u", 1).await?;
        for digit in hex.chars() {
            let key = {
                let guard = self.state.lock().await;
                guard.keymap.resolve_char(digit)
            }
            .ok_or_else(|| {
                BackendError::Internal(format!("hex key '{digit}' missing in keymap"))
            })?;
            self.tap_evdev(key.evdev_code).await?;
        }
        self.press_keys("Return", 1).await
    }

    async fn with_modifiers(
        &self,
        modifiers: &[KeyModifier],
        pressed: bool,
    ) -> Result<(), BackendError> {
        let iter: Box<dyn Iterator<Item = &KeyModifier> + Send> = if pressed {
            Box::new(modifiers.iter())
        } else {
            Box::new(modifiers.iter().rev())
        };
        for &m in iter {
            self.send_key(modifier_to_evdev(m), pressed).await?;
        }
        Ok(())
    }

    /// Returns true if the EIS socket has disconnected.
    pub async fn is_disconnected(&self) -> bool {
        self.state.lock().await.disconnected
    }

    /// Returns true if the compositor paused emulated input due to user activity.
    pub async fn is_paused(&self) -> bool {
        self.state.lock().await.paused
    }

    /// Moves the pointer smoothly along a subtle ease-out curve from current position to `(x, y)`.
    pub async fn move_pointer_human(
        &self,
        target_x: f64,
        target_y: f64,
    ) -> Result<(), BackendError> {
        let sx = *self.cursor_x.lock().await;
        let sy = *self.cursor_y.lock().await;
        let dx = target_x - sx;
        let dy = target_y - sy;
        let dist = dx.hypot(dy);
        if dist < 8.0 {
            return self.move_abs_internal(target_x, target_y).await;
        }
        let steps = ((dist / 120.0).ceil() as usize).clamp(4, 8);
        // Slight natural orthogonal arc proportional to distance, capped at 8px.
        let arc = (dist * 0.015).min(8.0);
        let nx = -dy / dist;
        let ny = dx / dist;
        for step in 1..steps {
            let t = step as f64 / steps as f64;
            let ease = 1.0 - (1.0 - t).powi(2);
            let curve = (t * std::f64::consts::PI).sin() * arc;
            let ix = sx + dx * ease + nx * curve;
            let iy = sy + dy * ease + ny * curve;
            self.move_abs_internal(ix, iy).await?;
            tokio::time::sleep(Duration::from_millis(12)).await;
        }
        self.move_abs_internal(target_x, target_y).await?;
        tokio::time::sleep(Duration::from_millis(18)).await;
        Ok(())
    }

    /// Clicks at `(x, y)` using optional smooth human-like cursor interpolation.
    pub async fn click_with_mode(
        &self,
        x: f64,
        y: f64,
        button: MouseButton,
        count: u8,
        modifiers: &[KeyModifier],
        human_like: bool,
    ) -> Result<(), BackendError> {
        if human_like {
            self.move_pointer_human(x, y).await?;
        } else {
            self.move_abs_internal(x, y).await?;
        }
        self.with_modifiers(modifiers, true).await?;
        for _ in 0..count.max(1) {
            self.button_event(button, true).await?;
            if human_like {
                tokio::time::sleep(Duration::from_millis(18)).await;
            }
            self.button_event(button, false).await?;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        self.with_modifiers(modifiers, false).await?;
        Ok(())
    }

    /// Types text with optional human-like per-character cadence (`14..22ms` delay).
    pub async fn type_text_with_mode(
        &self,
        text: &str,
        human_like: bool,
    ) -> Result<(), BackendError> {
        for (idx, ch) in text.chars().enumerate() {
            self.type_char_internal(ch).await?;
            if human_like {
                // Deterministic pseudo-jitter between 14ms and 24ms without needing rand crate.
                let delay = 14 + ((idx as u64 * 7 + ch as u64) % 11);
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
        }
        Ok(())
    }

    async fn type_char_internal(&self, ch: char) -> Result<(), BackendError> {
        let resolved = {
            let guard = self.state.lock().await;
            guard.keymap.resolve_char(ch)
        };
        if let Some(k) = resolved {
            if k.needs_altgr {
                self.send_key(EVDEV_RIGHTALT, true).await?;
            }
            if k.needs_shift {
                self.send_key(EVDEV_LEFTSHIFT, true).await?;
            }
            self.tap_evdev(k.evdev_code).await?;
            if k.needs_shift {
                self.send_key(EVDEV_LEFTSHIFT, false).await?;
            }
            if k.needs_altgr {
                self.send_key(EVDEV_RIGHTALT, false).await?;
            }
            Ok(())
        } else {
            self.type_unicode_hex(ch).await
        }
    }
}

impl InputDriver for EiInputDriver {
    fn move_pointer(&self, x: f64, y: f64) -> BoxFuture<'_, ()> {
        Box::pin(self.move_abs_internal(x, y))
    }

    fn click(
        &self,
        x: f64,
        y: f64,
        button: MouseButton,
        count: u8,
        modifiers: &[KeyModifier],
    ) -> BoxFuture<'_, ()> {
        let mods = modifiers.to_vec();
        Box::pin(async move {
            self.click_with_mode(x, y, button, count, &mods, false)
                .await
        })
    }

    fn drag(
        &self,
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
        button: MouseButton,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.move_abs_internal(start_x, start_y).await?;
            self.button_event(button, true).await?;
            const STEPS: usize = 12;
            for step in 1..=STEPS {
                let t = step as f64 / STEPS as f64;
                let ix = start_x + (end_x - start_x) * t;
                let iy = start_y + (end_y - start_y) * t;
                if let Err(err) = self.move_abs_internal(ix, iy).await {
                    let _ = self.button_event(button, false).await;
                    return Err(err);
                }
                tokio::time::sleep(Duration::from_millis(12)).await;
            }
            self.button_event(button, false).await?;
            Ok(())
        })
    }

    fn mouse_down(&self, button: MouseButton, pos: Option<(f64, f64)>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some((x, y)) = pos {
                self.move_abs_internal(x, y).await?;
            }
            self.button_event(button, true).await
        })
    }

    fn mouse_up(&self, button: MouseButton, pos: Option<(f64, f64)>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some((x, y)) = pos {
                self.move_abs_internal(x, y).await?;
            }
            self.button_event(button, false).await
        })
    }

    fn scroll(&self, horizontal: i32, vertical: i32, pos: Option<(f64, f64)>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some((x, y)) = pos {
                self.move_abs_internal(x, y).await?;
            }
            let guard = self.state.lock().await;
            if guard.disconnected {
                return Err(BackendError::Unavailable("EIS connection closed".into()));
            }
            if guard.paused {
                return Err(BackendError::PermissionDenied(
                    "EIS input paused by user/compositor".into(),
                ));
            }
            let conn = guard
                .connection
                .as_ref()
                .ok_or_else(|| BackendError::Unavailable("EIS not connected".into()))?;
            let (dev, scr) = guard
                .scroll_dev
                .as_ref()
                .ok_or_else(|| BackendError::Unavailable("no EIS scroll device".into()))?;

            let serial = conn.serial();
            dev.device().start_emulating(self.next_seq(), serial);
            scr.scroll_discrete(horizontal.saturating_mul(120), vertical.saturating_mul(120));
            dev.device().frame(serial, now_micros());
            dev.device().stop_emulating(serial);
            conn.flush()
                .map_err(|e| BackendError::Internal(format!("EIS flush: {e}")))?;
            Ok(())
        })
    }

    fn cursor_position(&self) -> BoxFuture<'_, (f64, f64)> {
        Box::pin(async move {
            let x = *self.cursor_x.lock().await;
            let y = *self.cursor_y.lock().await;
            Ok((x, y))
        })
    }

    fn type_text(&self, text: &str) -> BoxFuture<'_, ()> {
        let owned = text.to_string();
        Box::pin(async move { self.type_text_with_mode(&owned, false).await })
    }

    fn press_keys(&self, keys: &str, repeat: u32) -> BoxFuture<'_, ()> {
        let chord = keys.to_string();
        Box::pin(async move {
            let (mut mods, resolved) = {
                let guard = self.state.lock().await;
                guard.keymap.parse_chord(&chord)?
            };
            if resolved.needs_shift && !mods.contains(&KeyModifier::Shift) {
                mods.push(KeyModifier::Shift);
            }

            self.with_modifiers(&mods, true).await?;
            if resolved.needs_altgr {
                self.send_key(EVDEV_RIGHTALT, true).await?;
            }
            for _ in 0..repeat.max(1) {
                self.tap_evdev(resolved.evdev_code).await?;
            }
            if resolved.needs_altgr {
                self.send_key(EVDEV_RIGHTALT, false).await?;
            }
            self.with_modifiers(&mods, false).await?;
            Ok(())
        })
    }

    fn hold_keys(&self, keys: &str, seconds: f64) -> BoxFuture<'_, ()> {
        let chord = keys.to_string();
        Box::pin(async move {
            let (mut mods, resolved) = {
                let guard = self.state.lock().await;
                guard.keymap.parse_chord(&chord)?
            };
            if resolved.needs_shift && !mods.contains(&KeyModifier::Shift) {
                mods.push(KeyModifier::Shift);
            }

            self.with_modifiers(&mods, true).await?;
            self.send_key(resolved.evdev_code, true).await?;
            tokio::time::sleep(Duration::from_secs_f64(seconds.clamp(0.0, 10.0))).await;
            self.send_key(resolved.evdev_code, false).await?;
            self.with_modifiers(&mods, false).await?;
            Ok(())
        })
    }
}

fn read_keymap_fd(
    fd: Option<std::os::fd::OwnedFd>,
    size: u32,
) -> Result<KeyMapLookup, BackendError> {
    let Some(fd) = fd else {
        return Ok(KeyMapLookup::us_qwerty_fallback());
    };
    let mut file = std::fs::File::from(fd);
    let mut buf = vec![0u8; size as usize];
    file.read_exact(&mut buf)
        .map_err(|e| BackendError::Internal(format!("reading keymap fd: {e}")))?;
    while buf.last() == Some(&0) {
        buf.pop();
    }
    KeyMapLookup::from_xkb_bytes(&buf)
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

#[allow(dead_code)]
fn _check_bitflags(_: BitFlags<DeviceCapability>) {}
