//! Raising a window of the program over the others, on behalf of the window
//! where the user acted (see [`crate::App::take`]).
//!
//! winit raises a window with `focus_window`, which does nothing on Wayland:
//! there a window is raised with a token of xdg-activation that the
//! compositor grants to the window being used (that window's surface given,
//! KWin grants it; it refuses one asked for by the window to raise, and has
//! that one only ask for attention). winit asks for one only for windows it
//! opens, so it is asked here, on winit's own connection to the compositor.

use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use winit::window::Window;

/// Raises `to` over the other windows, on behalf of `from` (the window
/// where the user acted, which has the focus): on Wayland through
/// xdg-activation (see [`Wayland`]), elsewhere as winit does.
pub(crate) fn raise(wayland: &mut Option<Result<Wayland, String>>, from: &Window, to: &Window) -> Result<(), String> {
    let display = from.display_handle().map_err(|e| e.to_string())?.as_raw();
    #[cfg(all(unix, not(any(target_os = "redox", target_family = "wasm", target_os = "android", target_os = "ios", target_os = "macos"))))]
    if let RawDisplayHandle::Wayland(d) = display {
        // SAFETY: the display is winit's, open as long as its windows are.
        let wayland = wayland.get_or_insert_with(|| unsafe { Wayland::new(d.display.as_ptr()) });
        return wayland.as_mut().map_err(|e| e.clone())?.activate(from, to);
    }
    let _ = (display, wayland);
    to.set_minimized(false);
    to.focus_window();
    Ok(())
}

#[cfg(not(all(unix, not(any(target_os = "redox", target_family = "wasm", target_os = "android", target_os = "ios", target_os = "macos")))))]
pub(crate) struct Wayland;

#[cfg(all(unix, not(any(target_os = "redox", target_family = "wasm", target_os = "android", target_os = "ios", target_os = "macos"))))]
pub(crate) use wayland::Wayland;

#[cfg(all(unix, not(any(target_os = "redox", target_family = "wasm", target_os = "android", target_os = "ios", target_os = "macos"))))]
mod wayland {
    use super::*;

    use wayland_client::backend::{Backend, ObjectId};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry::WlRegistry;
    use wayland_client::protocol::wl_surface::WlSurface;
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{self, XdgActivationTokenV1};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    /// xdg-activation, on winit's connection to the compositor: a queue of
    /// events of its own, read only while a token is waited for.
    pub(crate) struct Wayland {
        conn: Connection,
        queue: EventQueue<Token>,
        activation: XdgActivationV1,
    }

    /// The token granted, once the compositor sent it.
    #[derive(Default)]
    struct Token(Option<String>);

    /// The most round trips a token is waited for.
    const TRIPS: usize = 4;

    impl Wayland {
        /// xdg-activation on the connection of `display` (a `wl_display`
        /// open as long as this is).
        pub(crate) unsafe fn new(display: *mut std::ffi::c_void) -> Result<Wayland, String> {
            // SAFETY: as the caller says.
            let backend = unsafe { Backend::from_foreign_display(display.cast()) };
            let conn = Connection::from_backend(backend);
            let (globals, queue) = registry_queue_init::<Token>(&conn).map_err(|e| format!("cannot read the compositor's globals: {e}"))?;
            let activation = globals.bind(&queue.handle(), 1..=1, ()).map_err(|e| format!("the compositor has no xdg-activation: {e}"))?;
            Ok(Wayland { conn, queue, activation })
        }

        /// Raises `to` with a token granted to `from`.
        pub(crate) fn activate(&mut self, from: &Window, to: &Window) -> Result<(), String> {
            let (from_surface, to_surface) = (self.surface(from)?, self.surface(to)?);
            let request = self.activation.get_activation_token(&self.queue.handle(), ());
            request.set_surface(&from_surface);
            request.commit();
            let mut token = Token::default();
            for _ in 0..TRIPS {
                self.queue.roundtrip(&mut token).map_err(|e| format!("lost the compositor: {e}"))?;
                if token.0.is_some() {
                    break;
                }
            }
            request.destroy();
            let token = token.0.ok_or("the compositor gave no token to raise the window with")?;
            self.activation.activate(token, &to_surface);
            self.conn.flush().map_err(|e| format!("lost the compositor: {e}"))
        }

        /// The surface of a window of winit, on this connection.
        fn surface(&self, window: &Window) -> Result<WlSurface, String> {
            let RawWindowHandle::Wayland(h) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else {
                return Err("not a window of Wayland".into());
            };
            // SAFETY: the surface is winit's, alive as long as its window.
            let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), h.surface.as_ptr().cast()) }.map_err(|_| "not a surface of Wayland")?;
            WlSurface::from_id(&self.conn, id).map_err(|_| "a surface no longer there".into())
        }
    }

    impl Dispatch<WlRegistry, GlobalListContents> for Token {
        fn event(_: &mut Token, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Token>) {}
    }

    impl Dispatch<XdgActivationV1, ()> for Token {
        fn event(_: &mut Token, _: &XdgActivationV1, _: <XdgActivationV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Token>) {}
    }

    impl Dispatch<XdgActivationTokenV1, ()> for Token {
        fn event(token: &mut Token, _: &XdgActivationTokenV1, event: xdg_activation_token_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Token>) {
            if let xdg_activation_token_v1::Event::Done { token: t } = event {
                token.0 = Some(t);
            }
        }
    }
}
