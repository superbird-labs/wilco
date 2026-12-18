//! A wlr virtual pointer on the private desk: clicks and scrolls reach only the
//! compositor behind the socket it is given, never the person's own desktop.
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};
use wayland_client::protocol::wl_registry;
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Button {
    Left,
    Right,
}

impl Button {
    fn code(self) -> u32 {
        // linux/input-event-codes.h
        match self {
            Button::Left => 0x110,
            Button::Right => 0x111,
        }
    }
}

pub struct Pointer {
    queue: EventQueue<State>,
    pointer: ZwlrVirtualPointerV1,
    born: Instant,
}

struct State;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ignore ZwlrVirtualPointerV1);

/// Notches one scroll moves.
const NOTCHES: i32 = 3;
/// What one wheel notch is worth, as wlroots counts it.
const NOTCH: f64 = 15.0;

/// A virtual pointer on the compositor at `display` (an absolute socket path).
pub fn connect(display: &Path) -> Result<Pointer, String> {
    let no = |e: String| format!("The desk would not take a pointer: {e}");
    let stream = UnixStream::connect(display).map_err(|e| no(e.to_string()))?;
    let conn = Connection::from_socket(stream).map_err(|e| no(e.to_string()))?;
    let (globals, mut queue) =
        registry_queue_init::<State>(&conn).map_err(|e| no(e.to_string()))?;
    let qh = queue.handle();
    let manager: ZwlrVirtualPointerManagerV1 = globals
        .bind(&qh, 1..=2, ())
        .map_err(|e| no(e.to_string()))?;
    let pointer = manager.create_virtual_pointer(None, &qh, ());
    queue.roundtrip(&mut State).map_err(|e| no(e.to_string()))?;
    Ok(Pointer {
        queue,
        pointer,
        born: Instant::now(),
    })
}

impl Pointer {
    fn now(&self) -> u32 {
        self.born.elapsed().as_millis() as u32
    }

    /// One frame, sent and seen by the desk, then a pause: sent all at once, clicks do not land.
    fn send(&mut self) -> Result<(), String> {
        self.pointer.frame();
        self.queue
            .roundtrip(&mut State)
            .map_err(|e| format!("The desk stopped answering the pointer: {e}"))?;
        std::thread::sleep(Duration::from_millis(100));
        Ok(())
    }

    /// Moves to (`x`, `y`) of a desk of `size`, both in the desk's own (logical) units.
    fn to(&mut self, x: u32, y: u32, (w, h): (u32, u32)) -> Result<(), String> {
        let t = self.now();
        self.pointer.motion_absolute(t, x, y, w, h);
        self.send()
    }

    pub fn click(
        &mut self,
        x: u32,
        y: u32,
        size: (u32, u32),
        button: Button,
    ) -> Result<(), String> {
        self.to(x, y, size)?;
        for state in [ButtonState::Pressed, ButtonState::Released] {
            let t = self.now();
            self.pointer.button(t, button.code(), state);
            self.send()?;
        }
        Ok(())
    }

    pub fn scroll(&mut self, x: u32, y: u32, size: (u32, u32), down: bool) -> Result<(), String> {
        self.to(x, y, size)?;
        let n = if down { NOTCHES } else { -NOTCHES };
        let t = self.now();
        self.pointer.axis_source(AxisSource::Wheel);
        self.pointer
            .axis_discrete(t, Axis::VerticalScroll, n as f64 * NOTCH, n);
        self.send()
    }
}

impl Drop for Pointer {
    fn drop(&mut self) {
        self.pointer.destroy();
        let _ = self.queue.roundtrip(&mut State);
    }
}
