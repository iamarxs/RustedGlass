//! The splitter between the picture and the playlist pane: hit testing, the sizing
//! cursor and the drag that moves the split point.

use std::cell::Cell;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, LoadCursorW, SetCursor, IDC_SIZEWE};

use super::*;

thread_local! {
    /// True between the press on the band and its release.
    static DRAGGING: Cell<bool> = const { Cell::new(false) };
    /// The last press on the band, for the double-click reset to half.
    static LAST_PRESS: Cell<Option<(Instant, i32)>> = const { Cell::new(None) };
}

/// Two presses on the band within this long are a double click.
const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(500);

/// True when the pointer is on the splitter band of a visible playlist.
pub(super) fn hit(hwnd: HWND, x: i32) -> bool {
    let (width, _) = unsafe { w32::client_size(hwnd) };
    state::read_state(|state| {
        state.playlist_visible && (x - super::split_x(width as i32, state)).abs() <= 3
    })
    .unwrap_or(false)
}

/// Starts the drag when the press lands on the band; a double press there instead
/// resets the pane to half. True when either handled the press. The list's own
/// procedure forwards presses on its left edge here, so both sides of the seam work.
pub(crate) fn begin(hwnd: HWND, x: i32) -> bool {
    if !hit(hwnd, x) {
        return false;
    }
    let double = LAST_PRESS.with(|press| {
        press
            .get()
            .is_some_and(|(at, at_x)| at.elapsed() < DOUBLE_CLICK && (at_x - x).abs() <= 4)
    });
    LAST_PRESS.with(|press| press.set(Some((Instant::now(), x))));
    if double {
        // The window class has no CS_DBLCLKS, so the reset is its own second press.
        state::with_state(|state| state.set_playlist_percent(50.0));
        super::refresh(hwnd);
        return true;
    }
    DRAGGING.with(|drag| drag.set(true));
    unsafe {
        let _ = SetCapture(hwnd);
    }
    true
}

/// Moves the split to the pointer while a drag is running; true when handled.
pub(super) fn move_drag(hwnd: HWND, x: i32) -> bool {
    if !DRAGGING.with(Cell::get) {
        return false;
    }
    let (width, _) = unsafe { w32::client_size(hwnd) };
    state::with_state(|state| {
        state.set_playlist_percent(x as f64 / width as f64 * 100.0);
    });
    super::refresh(hwnd);
    true
}

/// Finishes the drag, keeping the share the pointer left behind.
pub(super) fn end() {
    DRAGGING.with(|drag| drag.set(false));
}

/// Shows the west-east sizing arrow while the pointer hovers the band — the list's
/// own procedure calls this too, for its edge of the seam.
pub(crate) fn set_cursor(hwnd: HWND) -> bool {
    let mut point = POINT::default();
    // GetCursorPos reports screen coordinates; the band test wants the window's own.
    if unsafe { GetCursorPos(&mut point) }.is_err()
        || !unsafe { ScreenToClient(hwnd, &mut point) }.as_bool()
        || !hit(hwnd, point.x)
    {
        return false;
    }
    if let Ok(arrow) = unsafe { LoadCursorW(None, IDC_SIZEWE) } {
        unsafe { SetCursor(Some(arrow)) };
    }
    true
}
