//! Native Win32 overlay: borderless, always on top, click-through, transparent background.
//!
//! No external crates (the few API calls needed are declared by hand), so the whole thing builds
//! with a plain `cargo build --release`. The watcher thread wakes this window with a posted
//! message the instant a cascade is read; there is no UI-side polling.
#![allow(non_snake_case, non_camel_case_types, clippy::upper_case_acronyms, clippy::too_many_arguments)]
#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::c_void;
use std::iter::once;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use cascade_tile_scanner::tiles::{rate, total, Rating, Tile};

use crate::SharedTiles;

// ---- layout (logical pixels, scaled by the system DPI) -------------------------------------
const WIDTH: f64 = 260.0;
const HEADER_H: f64 = 78.0;
const GAP: f64 = 6.0;
const ROW_H: f64 = 34.0;
const ROW_GAP: f64 = 4.0;
const TOP_MARGIN: f64 = 20.0;
const PAD: f64 = 12.0;

// ---- colours (COLORREF is 0x00BBGGRR) ---------------------------------------------------------
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}
/// Anything painted in this colour is see-through (LWA_COLORKEY).
const KEY: u32 = rgb(0, 0, 1);
const PANEL_BG: u32 = rgb(0x0d, 0x0d, 0x0d);
const WHITE: u32 = rgb(0xff, 0xff, 0xff);
const LABEL: u32 = rgb(0x9d, 0xa5, 0xb4);
const VALUE: u32 = rgb(0x7e, 0xc8, 0xe3);
const GOOD: u32 = rgb(0x4c, 0xaf, 0x50);
const MEDIUM: u32 = rgb(0xff, 0xd5, 0x4f);
const BAD: u32 = rgb(0xf4, 0x43, 0x36);

// ---- Win32 types and constants ---------------------------------------------------------------
type HWND = isize;
type HDC = isize;
type HBRUSH = isize;
type HFONT = isize;
type HGDIOBJ = isize;
type HINSTANCE = isize;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;

#[repr(C)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    wParam: WPARAM,
    lParam: LPARAM,
    time: u32,
    pt: POINT,
}

#[repr(C)]
struct PAINTSTRUCT {
    hdc: HDC,
    fErase: i32,
    rcPaint: RECT,
    fRestore: i32,
    fIncUpdate: i32,
    rgbReserved: [u8; 32],
}

type WNDPROC = Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>;

#[repr(C)]
struct WNDCLASSEXW {
    cbSize: u32,
    style: u32,
    lpfnWndProc: WNDPROC,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HINSTANCE,
    hIcon: isize,
    hCursor: isize,
    hbrBackground: HBRUSH,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
    hIconSm: isize,
}

const WM_DESTROY: u32 = 0x0002;
const WM_PAINT: u32 = 0x000F;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_TIMER: u32 = 0x0113;
const WM_APP_UPDATE: u32 = 0x8000 + 1;

const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

const LWA_COLORKEY: u32 = 0x1;
const SW_SHOWNOACTIVATE: i32 = 4;
const HWND_TOPMOST: isize = -1;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOACTIVATE: u32 = 0x10;
const SM_CXSCREEN: i32 = 0;
const LOGPIXELSX: i32 = 88;
const TRANSPARENT: i32 = 1;

const DT_CENTER: u32 = 0x1;
const DT_RIGHT: u32 = 0x2;
const DT_VCENTER: u32 = 0x4;
const DT_SINGLELINE: u32 = 0x20;
const DT_NOPREFIX: u32 = 0x800;
const DT_END_ELLIPSIS: u32 = 0x8000;

const FW_NORMAL: i32 = 400;
const FW_BOLD: i32 = 700;
const DEFAULT_CHARSET: u32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;

const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6; // (DWORD)-10
const ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;
const ENABLE_EXTENDED_FLAGS: u32 = 0x0080;

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
    fn GetStdHandle(which: u32) -> isize;
    fn GetConsoleMode(handle: isize, mode: *mut u32) -> i32;
    fn SetConsoleMode(handle: isize, mode: u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn SetProcessDPIAware() -> i32;
    fn RegisterClassExW(class: *const WNDCLASSEXW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: HWND,
        menu: isize,
        instance: HINSTANCE,
        param: *mut c_void,
    ) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
    fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const MSG) -> i32;
    fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    fn PostMessageW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> i32;
    fn PostQuitMessage(code: i32);
    fn ShowWindow(hwnd: HWND, cmd: i32) -> i32;
    fn SetLayeredWindowAttributes(hwnd: HWND, key: u32, alpha: u8, flags: u32) -> i32;
    fn SetWindowPos(hwnd: HWND, after: HWND, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn SetTimer(hwnd: HWND, id: usize, ms: u32, proc_: isize) -> usize;
    fn GetSystemMetrics(index: i32) -> i32;
    fn BeginPaint(hwnd: HWND, ps: *mut PAINTSTRUCT) -> HDC;
    fn EndPaint(hwnd: HWND, ps: *const PAINTSTRUCT) -> i32;
    fn InvalidateRect(hwnd: HWND, rect: *const RECT, erase: i32) -> i32;
    fn GetClientRect(hwnd: HWND, rect: *mut RECT) -> i32;
    fn FillRect(dc: HDC, rect: *const RECT, brush: HBRUSH) -> i32;
    fn DrawTextW(dc: HDC, text: *const u16, count: i32, rect: *mut RECT, format: u32) -> i32;
    fn GetDC(hwnd: HWND) -> HDC;
    fn ReleaseDC(hwnd: HWND, dc: HDC) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateSolidBrush(color: u32) -> HBRUSH;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike_out: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> HFONT;
    fn SelectObject(dc: HDC, object: HGDIOBJ) -> HGDIOBJ;
    fn DeleteObject(object: HGDIOBJ) -> i32;
    fn SetTextColor(dc: HDC, color: u32) -> u32;
    fn SetBkMode(dc: HDC, mode: i32) -> i32;
    fn GetDeviceCaps(dc: HDC, index: i32) -> i32;
}

// ---- state shared with the window procedure --------------------------------------------------
struct Ui {
    tiles: SharedTiles,
    scale: f64,
}

static UI: OnceLock<Ui> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(once(0)).collect()
}

/// A click in the console window must never freeze the scanner: with Quick Edit on, selecting
/// text in a Windows console pauses any program that writes to it.
pub fn disable_quick_edit() {
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        if handle == 0 || handle == -1 {
            return;
        }
        let mut mode = 0u32;
        if GetConsoleMode(handle, &mut mode) == 0 {
            return;
        }
        SetConsoleMode(handle, (mode & !ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS);
    }
}

/// Wake the overlay so it repaints. Safe to call from any thread.
pub fn notify(hwnd: usize) {
    unsafe {
        PostMessageW(hwnd as HWND, WM_APP_UPDATE, 0, 0);
    }
}

/// Creates the window, hands its handle to `on_ready`, and runs the message loop until the
/// window is destroyed.
pub fn run(tiles: SharedTiles, on_ready: impl FnOnce(usize)) -> Result<(), String> {
    unsafe {
        SetProcessDPIAware();

        let screen_dc = GetDC(0);
        let dpi = if screen_dc != 0 { GetDeviceCaps(screen_dc, LOGPIXELSX) } else { 96 };
        if screen_dc != 0 {
            ReleaseDC(0, screen_dc);
        }
        let scale = if dpi > 0 { dpi as f64 / 96.0 } else { 1.0 };

        if UI.set(Ui { tiles, scale }).is_err() {
            return Err("overlay already running".into());
        }

        let instance = GetModuleHandleW(null());
        let class_name = wide("CascadeTileScannerOverlay");
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: 0,
            hCursor: 0,
            hbrBackground: 0,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: 0,
        };
        if RegisterClassExW(&class) == 0 {
            return Err("RegisterClassExW failed".into());
        }

        let width = (WIDTH * scale).round() as i32;
        let height = ((HEADER_H + GAP + 3.0 * ROW_H + 2.0 * ROW_GAP) * scale).round() as i32;
        let x = (GetSystemMetrics(SM_CXSCREEN) - width) / 2; // horizontally centred
        let y = (TOP_MARGIN * scale).round() as i32; // near the top

        let title = wide("Cascade Tile Scanner");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            0,
            0,
            instance,
            null_mut(),
        );
        if hwnd == 0 {
            return Err("CreateWindowExW failed".into());
        }

        if SetLayeredWindowAttributes(hwnd, KEY, 0, LWA_COLORKEY) == 0 {
            return Err("SetLayeredWindowAttributes failed".into());
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Re-assert "always on top" every second: the game window can win it back after alt+tab.
        SetTimer(hwnd, 1, 1000, 0);

        on_ready(hwnd as usize);

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            if dc != 0 {
                if let Some(ui) = UI.get() {
                    draw(dc, hwnd, ui);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_APP_UPDATE => {
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_TIMER => {
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn make_font(px: i32, bold: bool) -> HFONT {
    let face = wide("Segoe UI");
    CreateFontW(
        -px,
        0,
        0,
        0,
        if bold { FW_BOLD } else { FW_NORMAL },
        0,
        0,
        0,
        DEFAULT_CHARSET,
        0,
        0,
        ANTIALIASED_QUALITY,
        0,
        face.as_ptr(),
    )
}

unsafe fn text(dc: HDC, s: &str, mut rect: RECT, flags: u32, color: u32, font: HFONT) {
    let old = SelectObject(dc, font);
    SetTextColor(dc, color);
    let w = wide(s);
    DrawTextW(dc, w.as_ptr(), -1, &mut rect, flags | DT_SINGLELINE | DT_NOPREFIX);
    SelectObject(dc, old);
}

unsafe fn draw(dc: HDC, hwnd: HWND, ui: &Ui) {
    let s = ui.scale;
    let px = |v: f64| (v * s).round() as i32;
    let data: Option<[Tile; 3]> = *ui.tiles.lock().unwrap_or_else(|e| e.into_inner());

    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    GetClientRect(hwnd, &mut client);
    let right = client.right;

    // transparent background
    let key_brush = CreateSolidBrush(KEY);
    FillRect(dc, &client, key_brush);
    DeleteObject(key_brush);

    // panels
    let panel = CreateSolidBrush(PANEL_BG);
    let header = RECT { left: 0, top: 0, right, bottom: px(HEADER_H) };
    FillRect(dc, &header, panel);
    let row_rect = |i: usize| {
        let top = px(HEADER_H + GAP + i as f64 * (ROW_H + ROW_GAP));
        RECT { left: 0, top, right, bottom: top + px(ROW_H) }
    };
    for i in 0..3 {
        FillRect(dc, &row_rect(i), panel);
    }
    DeleteObject(panel);

    SetBkMode(dc, TRANSPARENT);
    let small = make_font(px(12.0), true);
    let big = make_font(px(34.0), true);
    let row_font = make_font(px(15.0), false);
    let row_bold = make_font(px(15.0), true);

    // header: label + total, coloured by rating
    text(
        dc,
        "EXO VALUE",
        RECT { left: 0, top: px(6.0), right, bottom: px(24.0) },
        DT_CENTER,
        LABEL,
        small,
    );
    let (total_text, total_color) = match &data {
        Some(t) => {
            let sum = total(t);
            let color = match rate(sum) {
                Rating::Good => GOOD,
                Rating::Medium => MEDIUM,
                Rating::Bad => BAD,
            };
            (sum.to_string(), color)
        }
        None => ("-".to_string(), LABEL),
    };
    text(
        dc,
        &total_text,
        RECT { left: 0, top: px(24.0), right, bottom: px(HEADER_H - 4.0) },
        DT_CENTER | DT_VCENTER,
        total_color,
        big,
    );

    // rows, in the order the tiles appear in the log (never sorted)
    for i in 0..3 {
        let r = row_rect(i);
        let (name, value) = match &data {
            Some(t) => (t[i].name.to_string(), t[i].value.to_string()),
            None => ("-".to_string(), String::new()),
        };
        text(
            dc,
            &name,
            RECT { left: px(PAD), top: r.top, right: r.right - px(48.0), bottom: r.bottom },
            DT_VCENTER | DT_END_ELLIPSIS,
            WHITE,
            row_font,
        );
        text(
            dc,
            &value,
            RECT { left: r.left, top: r.top, right: r.right - px(PAD), bottom: r.bottom },
            DT_RIGHT | DT_VCENTER,
            VALUE,
            row_bold,
        );
    }

    DeleteObject(small);
    DeleteObject(big);
    DeleteObject(row_font);
    DeleteObject(row_bold);
}
