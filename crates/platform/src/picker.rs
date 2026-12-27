//! Read-only interactive screen window / popup picker.
//!
//! Spawns a dedicated short-lived Win32 thread displaying an invisible virtual-
//! desktop capture shield (`LWA_ALPHA = 1`, `IDC_CROSS`) paired with a click-
//! through highlight border and compact HUD pill. Because the shield absorbs
//! mouse input, clicking an annoying popup identifies its owning window and
//! process without activating or clicking the popup itself. No global hooks,
//! DLL injection, or administrator privileges are used.

use std::sync::atomic::AtomicBool;

use unis_core::OwnerWindow;

use crate::PlatformError;

/// Localized short strings rendered inside the live Win32 picker HUD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowPickerCopy {
    pub hint: String,
    pub untitled: String,
    pub move_cursor: String,
}

impl Default for WindowPickerCopy {
    fn default() -> Self {
        Self {
            hint: "Left-click to pick · Right-click or Esc to cancel".to_string(),
            untitled: "Untitled window".to_string(),
            move_cursor: "Point at any window or popup".to_string(),
        }
    }
}

/// Outcome of an interactive window-picking session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowPickOutcome {
    Picked(OwnerWindow),
    Cancelled,
}

/// Run an interactive read-only screen window picker until the user left-clicks
/// a target window or cancels via right-click, `Esc`, focus loss, or `cancel`.
pub fn pick_window_interactive(
    cancel: &AtomicBool,
    copy: WindowPickerCopy,
) -> Result<WindowPickOutcome, PlatformError> {
    #[cfg(windows)]
    {
        windows_impl::pick_window_interactive(cancel, copy)
    }
    #[cfg(not(windows))]
    {
        let _ = (cancel, copy);
        Err(PlatformError::Unsupported)
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::{
        COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreatePen,
        CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteObject, DrawTextW, EndPaint,
        FF_SWISS, FillRect, FrameRect, GetDeviceCaps, GetMonitorInfoW, HBRUSH, HGDIOBJ,
        InvalidateRect, LOGPIXELSY, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
        OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, Rectangle, SelectObject, SetBkMode,
        SetTextColor, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    use windows::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        EnumWindows, GWLP_USERDATA, GetClassNameW, GetCursorPos, GetMessageW, GetSystemMetrics,
        GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_TOPMOST,
        IDC_CROSS, IsIconic, IsWindowVisible, KillTimer, LWA_ALPHA, LWA_COLORKEY, LoadCursorW, MSG,
        PostQuitMessage, RegisterClassExW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SetCursor, SetForegroundWindow, SetLayeredWindowAttributes,
        SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW,
        WM_CANCELMODE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN,
        WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::{BOOL, PCWSTR};

    use super::{WindowPickOutcome, WindowPickerCopy};
    use crate::PlatformError;
    use crate::owner::{describe_window_hwnd, process_executable_checked};

    const TIMER_POLL_CANCEL: usize = 1;
    const COLORKEY_MAGENTA: u32 = 0x00FF_00FF;
    const BORDER_ACCENT: u32 = 0x00EB_6325; // RGB(37, 99, 235)
    const BORDER_INNER: u32 = 0x00FF_FFFF;
    const HUD_BG: u32 = 0x001B_1818; // RGB(24, 24, 27)
    const HUD_BORDER: u32 = 0x0052_525B;
    const HUD_TEXT_PRIMARY: u32 = 0x00FA_FAFA;
    const HUD_TEXT_MUTED: u32 = 0x00B8_B8C2;

    const DT_CENTER_SINGLE: u32 = 0x0000_0001 | 0x0000_0004 | 0x0000_0020 | 0x0000_8000;

    #[derive(Clone)]
    struct HoveredWindow {
        hwnd: isize,
        rect: RECT,
        summary: String,
    }

    struct PickerState<'a> {
        cancel: &'a AtomicBool,
        copy: WindowPickerCopy,
        virtual_origin: POINT,
        overlay_hwnd: HWND,
        hovered: Option<HoveredWindow>,
        picked_hwnd: Option<isize>,
        cancelled: bool,
        cursor_pos: POINT,
    }

    fn wide_nul(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn pick_window_interactive(
        cancel: &AtomicBool,
        copy: WindowPickerCopy,
    ) -> Result<WindowPickOutcome, PlatformError> {
        if cancel.load(Ordering::SeqCst) {
            return Ok(WindowPickOutcome::Cancelled);
        }
        let picked_hwnd = std::thread::scope(|scope| {
            let handle = scope.spawn(|| run_picker_loop(cancel, copy));
            handle
                .join()
                .map_err(|_| PlatformError::OwnerLookupWindows)?
        })?;
        let Some(raw_hwnd) = picked_hwnd else {
            return Ok(WindowPickOutcome::Cancelled);
        };
        let hwnd = HWND(raw_hwnd as *mut std::ffi::c_void);
        match describe_window_hwnd(hwnd, true, true) {
            Some(window) => Ok(WindowPickOutcome::Picked(window)),
            None => Ok(WindowPickOutcome::Cancelled),
        }
    }

    fn run_picker_loop(
        cancel: &AtomicBool,
        copy: WindowPickerCopy,
    ) -> Result<Option<isize>, PlatformError> {
        // SAFETY: `GetModuleHandleW(None)` returns the current executable module handle.
        let module =
            unsafe { GetModuleHandleW(None) }.map_err(|_| PlatformError::OwnerLookupWindows)?;
        let hinstance = HINSTANCE(module.0);
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let shield_class = wide_nul(&format!("UnisWindowPickerShield_{suffix}"));
        let overlay_class = wide_nul(&format!("UnisWindowPickerOverlay_{suffix}"));

        // SAFETY: loading the standard system crosshair cursor.
        let cross_cursor = unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default();

        let shield_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(shield_wnd_proc),
            hInstance: hinstance,
            hCursor: cross_cursor,
            lpszClassName: PCWSTR(shield_class.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `shield_wc` fields and class name remain valid for registration.
        if unsafe { RegisterClassExW(&shield_wc) } == 0 {
            return Err(PlatformError::OwnerLookupWindows);
        }

        let overlay_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(overlay_class.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `overlay_wc` fields and class name remain valid for registration.
        if unsafe { RegisterClassExW(&overlay_wc) } == 0 {
            // SAFETY: unregister shield class on partial failure.
            let _ = unsafe { UnregisterClassW(PCWSTR(shield_class.as_ptr()), Some(hinstance)) };
            return Err(PlatformError::OwnerLookupWindows);
        }

        // SAFETY: reading virtual desktop bounds via `GetSystemMetrics`.
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        // SAFETY: reading virtual desktop bounds via `GetSystemMetrics`.
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        // SAFETY: reading virtual desktop bounds via `GetSystemMetrics`.
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
        // SAFETY: reading virtual desktop bounds via `GetSystemMetrics`.
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);

        let mut cursor_pos = POINT::default();
        // SAFETY: `cursor_pos` is a valid stack output pointer.
        let _ = unsafe { GetCursorPos(&mut cursor_pos) };

        let mut state = Box::new(PickerState {
            cancel,
            copy,
            virtual_origin: POINT { x: vx, y: vy },
            overlay_hwnd: HWND::default(),
            hovered: None,
            picked_hwnd: None,
            cancelled: false,
            cursor_pos,
        });
        let state_ptr = (&mut *state as *mut PickerState<'_>) as isize;

        // SAFETY: creates the click-through visual highlight & HUD overlay window.
        let overlay_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE,
                PCWSTR(overlay_class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                vx,
                vy,
                vw,
                vh,
                None,
                None,
                Some(hinstance),
                None,
            )
        };
        let Ok(overlay_hwnd) = overlay_hwnd else {
            // SAFETY: unregister classes after creation error.
            let _ = unsafe { UnregisterClassW(PCWSTR(overlay_class.as_ptr()), Some(hinstance)) };
            // SAFETY: unregister shield class after creation error.
            let _ = unsafe { UnregisterClassW(PCWSTR(shield_class.as_ptr()), Some(hinstance)) };
            return Err(PlatformError::OwnerLookupWindows);
        };
        state.overlay_hwnd = overlay_hwnd;
        // SAFETY: associates stack-pinned `state` pointer for the window's lifetime.
        unsafe { SetWindowLongPtrW(overlay_hwnd, GWLP_USERDATA, state_ptr) };
        // SAFETY: sets magenta colorkey so unfilled overlay pixels are 100% transparent.
        let _ = unsafe {
            SetLayeredWindowAttributes(overlay_hwnd, COLORREF(COLORKEY_MAGENTA), 0, LWA_COLORKEY)
        };

        // SAFETY: creates the nearly invisible capture shield absorbing mouse/key input.
        let shield_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                PCWSTR(shield_class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                vx,
                vy,
                vw,
                vh,
                None,
                None,
                Some(hinstance),
                None,
            )
        };
        let Ok(shield_hwnd) = shield_hwnd else {
            // SAFETY: clean up overlay window on failure.
            let _ = unsafe { DestroyWindow(overlay_hwnd) };
            // SAFETY: clean up overlay class on failure.
            let _ = unsafe { UnregisterClassW(PCWSTR(overlay_class.as_ptr()), Some(hinstance)) };
            // SAFETY: clean up shield class on failure.
            let _ = unsafe { UnregisterClassW(PCWSTR(shield_class.as_ptr()), Some(hinstance)) };
            return Err(PlatformError::OwnerLookupWindows);
        };
        // SAFETY: associates `state` pointer with the shield window for its lifetime.
        unsafe { SetWindowLongPtrW(shield_hwnd, GWLP_USERDATA, state_ptr) };
        // SAFETY: sets 1/255 alpha so the shield is visually invisible yet captures clicks.
        let _ = unsafe { SetLayeredWindowAttributes(shield_hwnd, COLORREF(0), 1, LWA_ALPHA) };

        update_hovered(&mut state, cursor_pos);

        // SAFETY: shows the capture shield and activates it to receive Esc & clicks.
        let _ = unsafe { ShowWindow(shield_hwnd, SW_SHOWNORMAL) };
        // SAFETY: brings the capture shield to the foreground for keyboard Esc handling.
        let _ = unsafe { SetForegroundWindow(shield_hwnd) };
        // SAFETY: shows the visual highlight & HUD overlay without stealing focus.
        let _ = unsafe { ShowWindow(overlay_hwnd, SW_SHOWNOACTIVATE) };
        // SAFETY: ensures the overlay stays visually on top of the capture shield.
        let _ = unsafe {
            SetWindowPos(
                overlay_hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        // SAFETY: requests an initial paint of the highlight & HUD overlay.
        let _ = unsafe { InvalidateRect(Some(overlay_hwnd), None, true) };
        // SAFETY: starts a 60ms timer to observe external cancellation cleanly.
        let _ = unsafe { SetTimer(Some(shield_hwnd), TIMER_POLL_CANCEL, 60, None) };

        let mut msg = MSG::default();
        loop {
            // SAFETY: standard Win32 message pump for the picker thread.
            let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if status.0 <= 0 {
                break;
            }
            // SAFETY: translates virtual-key messages for the picker loop.
            let _ = unsafe { TranslateMessage(&msg) };
            // SAFETY: dispatches the message to the shield or overlay window proc.
            let _ = unsafe { DispatchMessageW(&msg) };
        }

        // SAFETY: stops the cancellation timer before destroying the shield window.
        let _ = unsafe { KillTimer(Some(shield_hwnd), TIMER_POLL_CANCEL) };
        // SAFETY: clears user data pointer before destroying windows.
        unsafe { SetWindowLongPtrW(shield_hwnd, GWLP_USERDATA, 0) };
        // SAFETY: clears user data pointer before destroying overlay window.
        unsafe { SetWindowLongPtrW(overlay_hwnd, GWLP_USERDATA, 0) };
        // SAFETY: destroys the capture shield window.
        let _ = unsafe { DestroyWindow(shield_hwnd) };
        // SAFETY: destroys the visual overlay window.
        let _ = unsafe { DestroyWindow(overlay_hwnd) };
        // SAFETY: unregisters the temporary shield class.
        let _ = unsafe { UnregisterClassW(PCWSTR(shield_class.as_ptr()), Some(hinstance)) };
        // SAFETY: unregisters the temporary overlay class.
        let _ = unsafe { UnregisterClassW(PCWSTR(overlay_class.as_ptr()), Some(hinstance)) };

        if state.cancelled {
            Ok(None)
        } else {
            Ok(state.picked_hwnd)
        }
    }

    unsafe extern "system" fn shield_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: reads the `PickerState` pointer stored in `GWLP_USERDATA`.
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut PickerState<'_>;
        if !ptr.is_null() {
            // SAFETY: `ptr` points to the live `PickerState` on the picker thread stack
            // until cleared prior to `DestroyWindow`.
            let state = unsafe { &mut *ptr };
            match msg {
                WM_SETCURSOR => {
                    // SAFETY: sets standard crosshair cursor while over the capture shield.
                    if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_CROSS) } {
                        // SAFETY: applies the loaded cursor immediately.
                        unsafe { SetCursor(Some(cursor)) };
                    }
                    return LRESULT(1);
                }
                WM_MOUSEMOVE => {
                    let mut pt = POINT::default();
                    // SAFETY: queries exact screen-space cursor position.
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        state.cursor_pos = pt;
                        if update_hovered(state, pt) {
                            // SAFETY: repaints the highlight frame & HUD for the new target.
                            let _ = unsafe { InvalidateRect(Some(state.overlay_hwnd), None, true) };
                        }
                    }
                    return LRESULT(0);
                }
                WM_LBUTTONDOWN => {
                    let mut pt = POINT::default();
                    // SAFETY: reads cursor position at the click instant.
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        update_hovered(state, pt);
                    }
                    state.picked_hwnd = state.hovered.as_ref().map(|h| h.hwnd);
                    // SAFETY: terminates the picker thread's message loop.
                    unsafe { PostQuitMessage(0) };
                    return LRESULT(0);
                }
                WM_RBUTTONDOWN | WM_CANCELMODE => {
                    state.cancelled = true;
                    // SAFETY: terminates the picker thread's message loop.
                    unsafe { PostQuitMessage(0) };
                    return LRESULT(0);
                }
                WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
                    state.cancelled = true;
                    // SAFETY: terminates the picker thread's message loop.
                    unsafe { PostQuitMessage(0) };
                    return LRESULT(0);
                }
                WM_TIMER if wparam.0 == TIMER_POLL_CANCEL => {
                    // SAFETY: read-only poll so Esc cancels even if Windows foreground
                    // lock prevented `SetForegroundWindow` on the capture shield.
                    let esc_down =
                        (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0;
                    if state.cancel.load(Ordering::SeqCst) || esc_down {
                        state.cancelled = true;
                        // SAFETY: terminates the picker thread's message loop on cancel/Esc.
                        unsafe { PostQuitMessage(0) };
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        // SAFETY: delegates unhandled messages to `DefWindowProcW`.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_PAINT {
            // SAFETY: reads the `PickerState` pointer stored in `GWLP_USERDATA`.
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const PickerState<'_>;
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: begins painting the overlay window.
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_invalid() {
                // SAFETY: creates a solid colorkey brush to clear the overlay background.
                let clear_brush = unsafe { CreateSolidBrush(COLORREF(COLORKEY_MAGENTA)) };
                // SAFETY: clears the invalid rectangle to colorkey transparent magenta.
                let _ = unsafe { FillRect(hdc, &ps.rcPaint, clear_brush) };
                // SAFETY: releases the temporary colorkey brush.
                let _ = unsafe { DeleteObject(HGDIOBJ(clear_brush.0)) };

                if !ptr.is_null() {
                    // SAFETY: `ptr` points to the live `PickerState` on the picker thread stack.
                    let state = unsafe { &*ptr };
                    paint_overlay(hdc, state);
                }
            }
            // SAFETY: completes the paint cycle started by `BeginPaint`.
            let _ = unsafe { EndPaint(hwnd, &ps) };
            return LRESULT(0);
        }
        // SAFETY: delegates unhandled messages to `DefWindowProcW`.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn paint_overlay(hdc: windows::Win32::Graphics::Gdi::HDC, state: &PickerState<'_>) {
        // SAFETY: queries display DPI so highlight border and HUD text scale cleanly on 100-200%+ displays.
        let dpi = unsafe { GetDeviceCaps(Some(hdc), LOGPIXELSY) }.max(96);
        let scale = (dpi as f32 / 96.0).clamp(1.0, 3.0);
        let scaled = |px: f32| (px * scale).round() as i32;
        let border_px = scaled(3.0).max(3);

        // 1. Draw crisp highlight rectangle around the hovered window.
        if let Some(hovered) = &state.hovered {
            let local = RECT {
                left: hovered.rect.left - state.virtual_origin.x,
                top: hovered.rect.top - state.virtual_origin.y,
                right: hovered.rect.right - state.virtual_origin.x,
                bottom: hovered.rect.bottom - state.virtual_origin.y,
            };
            // SAFETY: creates accent brush for outer highlight frame.
            let accent_brush = unsafe { CreateSolidBrush(COLORREF(BORDER_ACCENT)) };
            for inset in 0..border_px {
                let r = RECT {
                    left: local.left + inset,
                    top: local.top + inset,
                    right: local.right - inset,
                    bottom: local.bottom - inset,
                };
                if r.right > r.left && r.bottom > r.top {
                    // SAFETY: paints one 1px accent frame ring.
                    let _ = unsafe { FrameRect(hdc, &r, accent_brush) };
                }
            }
            // SAFETY: frees accent brush.
            let _ = unsafe { DeleteObject(HGDIOBJ(accent_brush.0)) };

            let inner = RECT {
                left: local.left + border_px,
                top: local.top + border_px,
                right: local.right - border_px,
                bottom: local.bottom - border_px,
            };
            if inner.right > inner.left && inner.bottom > inner.top {
                // SAFETY: creates contrasting white inner border brush.
                let inner_brush = unsafe { CreateSolidBrush(COLORREF(BORDER_INNER)) };
                // SAFETY: paints 1px white contrast ring.
                let _ = unsafe { FrameRect(hdc, &inner, inner_brush) };
                // SAFETY: frees inner brush.
                let _ = unsafe { DeleteObject(HGDIOBJ(inner_brush.0)) };
            }
        }

        // 2. Draw compact floating HUD pill at the top center of the active monitor.
        // SAFETY: finds the monitor containing the current cursor.
        let monitor = unsafe { MonitorFromPoint(state.cursor_pos, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: populates monitor work-area bounds.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return;
        }
        let work = info.rcWork;
        let hud_w = scaled(560.0).min((work.right - work.left - scaled(32.0)).max(scaled(260.0)));
        let hud_h = scaled(64.0);
        let hud_left = (work.left + work.right) / 2 - hud_w / 2 - state.virtual_origin.x;
        let hud_top = work.top + scaled(16.0) - state.virtual_origin.y;
        let hud_rect = RECT {
            left: hud_left,
            top: hud_top,
            right: hud_left + hud_w,
            bottom: hud_top + hud_h,
        };

        // SAFETY: creates dark HUD background brush.
        let bg_brush: HBRUSH = unsafe { CreateSolidBrush(COLORREF(HUD_BG)) };
        // SAFETY: creates subtle HUD border pen.
        let border_pen = unsafe { CreatePen(PS_SOLID, 1, COLORREF(HUD_BORDER)) };
        // SAFETY: selects HUD background brush into the DC.
        let old_brush = unsafe { SelectObject(hdc, HGDIOBJ(bg_brush.0)) };
        // SAFETY: selects HUD border pen into the DC.
        let old_pen = unsafe { SelectObject(hdc, HGDIOBJ(border_pen.0)) };
        // SAFETY: paints the HUD container rectangle.
        let _ = unsafe {
            Rectangle(
                hdc,
                hud_rect.left,
                hud_rect.top,
                hud_rect.right,
                hud_rect.bottom,
            )
        };
        // SAFETY: restores previous GDI brush.
        let _ = unsafe { SelectObject(hdc, old_brush) };
        // SAFETY: restores previous GDI pen.
        let _ = unsafe { SelectObject(hdc, old_pen) };
        // SAFETY: frees HUD background brush.
        let _ = unsafe { DeleteObject(HGDIOBJ(bg_brush.0)) };
        // SAFETY: frees HUD border pen.
        let _ = unsafe { DeleteObject(HGDIOBJ(border_pen.0)) };

        // SAFETY: draws text with transparent background over the HUD fill.
        let _ = unsafe { SetBkMode(hdc, TRANSPARENT) };
        let font_face = wide_nul("Segoe UI");
        // SAFETY: creates a crisp DPI-scaled UI font for primary HUD line.
        let font_primary = unsafe {
            CreateFontW(
                -scaled(15.0),
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                PCWSTR(font_face.as_ptr()),
            )
        };
        // SAFETY: creates a slightly smaller DPI-scaled UI font for hint line.
        let font_hint = unsafe {
            CreateFontW(
                -scaled(13.0),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                PCWSTR(font_face.as_ptr()),
            )
        };

        let line1 = state
            .hovered
            .as_ref()
            .map(|h| h.summary.as_str())
            .unwrap_or(state.copy.move_cursor.as_str());
        let mut line1_wide: Vec<u16> = line1.encode_utf16().collect();
        let pad_x = scaled(14.0);
        let mut line1_rect = RECT {
            left: hud_rect.left + pad_x,
            top: hud_rect.top + scaled(9.0),
            right: hud_rect.right - pad_x,
            bottom: hud_rect.top + scaled(34.0),
        };
        // SAFETY: selects primary HUD font.
        let old_font = unsafe { SelectObject(hdc, HGDIOBJ(font_primary.0)) };
        // SAFETY: sets bright foreground text color.
        let _ = unsafe { SetTextColor(hdc, COLORREF(HUD_TEXT_PRIMARY)) };
        // SAFETY: draws primary summary line centered with end-ellipsis.
        let _ = unsafe {
            DrawTextW(
                hdc,
                &mut line1_wide,
                &mut line1_rect,
                windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(DT_CENTER_SINGLE),
            )
        };

        let mut line2_wide: Vec<u16> = state.copy.hint.encode_utf16().collect();
        let mut line2_rect = RECT {
            left: hud_rect.left + pad_x,
            top: hud_rect.top + scaled(35.0),
            right: hud_rect.right - pad_x,
            bottom: hud_rect.bottom - scaled(6.0),
        };
        // SAFETY: selects hint HUD font.
        let _ = unsafe { SelectObject(hdc, HGDIOBJ(font_hint.0)) };
        // SAFETY: sets muted foreground text color.
        let _ = unsafe { SetTextColor(hdc, COLORREF(HUD_TEXT_MUTED)) };
        // SAFETY: draws hint line centered with end-ellipsis.
        let _ = unsafe {
            DrawTextW(
                hdc,
                &mut line2_wide,
                &mut line2_rect,
                windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(DT_CENTER_SINGLE),
            )
        };

        // SAFETY: restores original DC font.
        let _ = unsafe { SelectObject(hdc, old_font) };
        // SAFETY: frees primary HUD font.
        let _ = unsafe { DeleteObject(HGDIOBJ(font_primary.0)) };
        // SAFETY: frees hint HUD font.
        let _ = unsafe { DeleteObject(HGDIOBJ(font_hint.0)) };
    }

    fn update_hovered(state: &mut PickerState<'_>, pt: POINT) -> bool {
        let next = find_window_at_point(pt, std::process::id(), &state.copy.untitled);
        let changed = match (&state.hovered, &next) {
            (Some(a), Some(b)) => a.hwnd != b.hwnd || a.rect != b.rect,
            (None, None) => false,
            _ => true,
        };
        state.hovered = next;
        changed
    }

    fn find_window_at_point(
        pt: POINT,
        self_pid: u32,
        untitled_label: &str,
    ) -> Option<HoveredWindow> {
        struct HitSearch<'a> {
            pt: POINT,
            self_pid: u32,
            untitled_label: &'a str,
            found: Option<HoveredWindow>,
        }

        unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: `lparam` points to the stack-local `HitSearch` for this synchronous call.
            let search = unsafe { &mut *(lparam.0 as *mut HitSearch<'_>) };
            // SAFETY: checks whether the enumerated window is visible.
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return BOOL(1);
            }
            // SAFETY: skips minimized windows.
            if unsafe { IsIconic(hwnd) }.as_bool() {
                return BOOL(1);
            }
            let mut pid = 0_u32;
            // SAFETY: queries the owning PID of `hwnd`.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid == 0 || pid == search.self_pid {
                return BOOL(1);
            }
            if is_cloaked(hwnd) {
                return BOOL(1);
            }
            let class_name = read_class_name(hwnd);
            if matches!(class_name.as_str(), "Progman" | "WorkerW") {
                return BOOL(1);
            }
            let Some(rect) = window_visual_rect(hwnd) else {
                return BOOL(1);
            };
            if rect.right <= rect.left || rect.bottom <= rect.top {
                return BOOL(1);
            }
            if search.pt.x < rect.left
                || search.pt.x >= rect.right
                || search.pt.y < rect.top
                || search.pt.y >= rect.bottom
            {
                return BOOL(1);
            }
            let title = read_window_title(hwnd);
            let (exe, _limited) = process_executable_checked(pid);
            let proc_label = exe
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("PID {pid}"));
            let title_label = if title.is_empty() {
                search.untitled_label.to_string()
            } else {
                title
            };
            let summary = if class_name.is_empty() {
                format!("{proc_label} (PID {pid}) · {title_label}")
            } else {
                format!("{proc_label} (PID {pid}) · {title_label} [{class_name}]")
            };
            search.found = Some(HoveredWindow {
                hwnd: hwnd.0 as isize,
                rect,
                summary,
            });
            BOOL(0)
        }

        let mut search = HitSearch {
            pt,
            self_pid,
            untitled_label,
            found: None,
        };
        // SAFETY: `EnumWindows` walks top-level windows in Z-order synchronously.
        let _ = unsafe {
            EnumWindows(
                Some(visit),
                LPARAM((&mut search as *mut HitSearch<'_>) as isize),
            )
        };
        search.found
    }

    pub(crate) fn is_cloaked(hwnd: HWND) -> bool {
        let mut cloaked = 0_u32;
        // SAFETY: queries the 4-byte `DWMWA_CLOAKED` attribute on `hwnd`.
        let res = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        res.is_ok() && cloaked != 0
    }

    pub(crate) fn window_visual_rect(hwnd: HWND) -> Option<RECT> {
        let mut rect = RECT::default();
        // SAFETY: queries DWM extended frame bounds excluding invisible drop shadows.
        let dwm = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        if dwm.is_ok() {
            return Some(rect);
        }
        // SAFETY: falls back to `GetWindowRect` when DWM bounds are unavailable.
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
        Some(rect)
    }

    pub(crate) fn read_class_name(hwnd: HWND) -> String {
        let mut buf = [0_u16; 256];
        // SAFETY: `buf` is a valid UTF-16 buffer for `GetClassNameW`.
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
            .trim()
            .to_string()
    }

    pub(crate) fn read_window_title(hwnd: HWND) -> String {
        let mut buf = [0_u16; 512];
        // SAFETY: `buf` is a valid UTF-16 buffer for `GetWindowTextW`.
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
            .trim()
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_cancellation_returns_cancelled_without_creating_windows() {
        let cancel = AtomicBool::new(true);
        let outcome =
            pick_window_interactive(&cancel, WindowPickerCopy::default()).expect("cancelled");
        assert_eq!(outcome, WindowPickOutcome::Cancelled);
    }
}
