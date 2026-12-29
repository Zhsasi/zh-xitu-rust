//! Window-local integration. No global hotkeys, clipboard polling, or app pointers in Win32.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::Cell, ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr, sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::{
        Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE},
        Gdi::InvalidateRect,
    },
    System::{
        DataExchange::*,
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP},
    },
    UI::{
        Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT, VK_V},
        Shell::{DefSubclassProc, DragQueryFileW, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

thread_local! {
    static MOVING: Cell<bool> = const { Cell::new(false) };
    static MOVE_SIZE: Cell<Option<(i32,i32)>> = const { Cell::new(None) };
    static PASTE: Cell<Option<(u32,bool)>> = const { Cell::new(None) };
    static ACCEPT_IMAGES: Cell<bool> = const { Cell::new(false) };
}
fn hwnd(window: &impl HasWindowHandle) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get() as HWND),
        _ => None,
    }
}
pub fn install(window: &impl HasWindowHandle) -> bool {
    hwnd(window).is_some_and(|w| unsafe { SetWindowSubclass(w, Some(window_proc), 1, 0) != 0 })
}
pub fn title_theme(window: &impl HasWindowHandle, dark: bool) {
    if let Some(w) = hwnd(window) {
        let flag = i32::from(dark);
        // On older Windows builds the attribute is unsupported; the client theme still works.
        unsafe {
            DwmSetWindowAttribute(
                w,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                ptr::from_ref(&flag).cast(),
                4,
            );
        }
    }
}
pub fn input_mode(allow_images: bool) {
    ACCEPT_IMAGES.set(allow_images);
}
pub fn take_paste() -> Option<(u32, bool)> {
    PASTE.take()
}
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
fn png_format() -> u32 {
    static FORMAT: OnceLock<u32> = OnceLock::new();
    *FORMAT.get_or_init(|| unsafe { RegisterClipboardFormatA(c"PNG".as_ptr().cast()) })
}
fn available(fmt: u32) -> bool {
    fmt != 0 && unsafe { IsClipboardFormatAvailable(fmt) != 0 }
}
fn image_shortcut() -> bool {
    ACCEPT_IMAGES.get()
        && [
            CF_HDROP.into(),
            png_format(),
            CF_DIBV5.into(),
            CF_DIB.into(),
            CF_BITMAP.into(),
        ]
        .into_iter()
        .any(available)
}
fn move_only(flags: u32, size: (i32, i32), original: Option<(i32, i32)>) -> bool {
    flags & (SWP_NOMOVE | SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_HIDEWINDOW) == 0
        && (flags & SWP_NOSIZE != 0 || original == Some(size))
}
unsafe extern "system" fn window_proc(
    w: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match msg {
        // Let Windows own the caption drag, without winit's synthetic mouse move to (0,0).
        WM_NCLBUTTONDOWN if wp == HTCAPTION as usize => return DefWindowProcW(w, msg, wp, lp),
        WM_ENTERSIZEMOVE => {
            MOVING.set(false);
            let mut rect = std::mem::zeroed();
            MOVE_SIZE.set(
                (GetWindowRect(w, &mut rect) != 0)
                    .then_some((rect.right - rect.left, rect.bottom - rect.top)),
            );
        }
        WM_MOVING if MOVE_SIZE.get().is_some() => MOVING.set(true),
        WM_SIZING | WM_DPICHANGED | WM_SIZE => {
            MOVING.set(false);
            MOVE_SIZE.set(None);
        }
        WM_WINDOWPOSCHANGED if MOVING.get() && lp != 0 => {
            let pos = &*(lp as *const WINDOWPOS);
            if move_only(pos.flags, (pos.cx, pos.cy), MOVE_SIZE.get()) {
                return DefWindowProcW(w, msg, wp, lp);
            }
            if pos.flags & (SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_HIDEWINDOW) != 0
                || pos.flags & SWP_NOSIZE == 0
            {
                MOVING.set(false);
                MOVE_SIZE.set(None);
            }
        }
        // Background jobs, caret blinks and spinners can still request frames inside
        // the modal move loop. Validate without a GPU present; DWM moves the last frame.
        WM_PAINT if MOVING.get() => return DefWindowProcW(w, msg, wp, lp),
        WM_EXITSIZEMOVE => {
            MOVE_SIZE.set(None);
            if MOVING.replace(false) {
                InvalidateRect(w, ptr::null(), 0);
            }
        }
        // egui-winit turns Ctrl+V into a text-only paste before App::update. Intercept
        // image pastes here, but leave normal text and other shortcuts to the framework.
        WM_KEYDOWN
            if wp == VK_V as usize
                && GetKeyState(VK_CONTROL.into()) < 0
                && GetKeyState(VK_MENU.into()) >= 0
                && image_shortcut() =>
        {
            if lp & (1 << 30) == 0 {
                PASTE.set(Some((sequence(), GetKeyState(VK_SHIFT.into()) < 0)));
                InvalidateRect(w, ptr::null(), 0);
            }
            return 0;
        }
        WM_NCDESTROY => {
            MOVING.set(false);
            MOVE_SIZE.set(None);
            RemoveWindowSubclass(w, Some(window_proc), id);
        }
        _ => (),
    }
    DefSubclassProc(w, msg, wp, lp)
}

pub enum Clip {
    Files(Vec<PathBuf>),
    Png(Vec<u8>),
    Dib(Vec<u8>),
}
struct OpenClip;
impl Drop for OpenClip {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
// Copy only on demand. Release the clipboard before decoding or touching the disk.
pub fn read_clipboard(expected: u32, capacity: usize) -> Result<Clip, String> {
    let _guard = (0..6)
        .find_map(|i| {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            (unsafe { OpenClipboard(ptr::null_mut()) } != 0).then(|| OpenClip)
        })
        .ok_or("剪贴板正忙，请重试")?;
    if expected != 0 && sequence() != expected {
        return Err("剪贴板已变化，请重新粘贴".into());
    }
    if available(CF_HDROP.into()) {
        let drop = unsafe { GetClipboardData(CF_HDROP.into()) };
        if drop.is_null() {
            return Err("无法读取剪贴板文件".into());
        }
        let n = unsafe { DragQueryFileW(drop, u32::MAX, ptr::null_mut(), 0) };
        if n == 0 || n as usize > capacity {
            return Err(format!("本次最多可粘贴 {capacity} 张图片，未添加"));
        }
        let mut files = Vec::with_capacity(n as usize);
        for i in 0..n {
            let len = unsafe { DragQueryFileW(drop, i, ptr::null_mut(), 0) };
            if !(1..=32767).contains(&len) {
                return Err("剪贴板文件路径无效".into());
            }
            let mut path = vec![0u16; len as usize + 1];
            if unsafe { DragQueryFileW(drop, i, path.as_mut_ptr(), len + 1) } != len {
                return Err("无法读取完整文件名".into());
            }
            files.push(PathBuf::from(OsString::from_wide(&path[..len as usize])));
        }
        return Ok(Clip::Files(files));
    }
    for fmt in [png_format(), CF_DIBV5.into(), CF_DIB.into()] {
        if !available(fmt) {
            continue;
        }
        let data = unsafe { GetClipboardData(fmt) };
        if data.is_null() {
            continue;
        }
        let len = unsafe { GlobalSize(data) };
        if len == 0 || len > 160 << 20 {
            return Err("剪贴板图片为空或过大".into());
        }
        let addr = unsafe { GlobalLock(data) };
        if addr.is_null() {
            continue;
        }
        // GlobalLock pins the HGLOBAL; own the bytes before unlocking and closing it.
        let bytes = unsafe { std::slice::from_raw_parts(addr.cast::<u8>(), len) }.to_vec();
        unsafe {
            GlobalUnlock(data);
        }
        return Ok(if fmt == png_format() {
            Clip::Png(bytes)
        } else {
            Clip::Dib(bytes)
        });
    }
    Err("请先复制图片文件、网页图片或截图，再粘贴".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn move_filter_preserves_resize_and_frame_events() {
        let move_only = |flags| super::move_only(flags, (180, 80), None);
        assert!(move_only(SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE));
        assert!(super::move_only(SWP_NOZORDER, (180, 80), Some((180, 80))));
        assert!(!super::move_only(SWP_NOZORDER, (181, 80), Some((180, 80))));
        assert!(!move_only(SWP_NOZORDER));
        for flag in [SWP_NOMOVE, SWP_FRAMECHANGED, SWP_SHOWWINDOW, SWP_HIDEWINDOW] {
            assert!(!move_only(SWP_NOSIZE | flag));
        }
    }
}

#[cfg(test)]
mod window_test {
    use super::*;
    use windows_sys::Win32::Foundation::RECT;
    thread_local! {static NOTICES:Cell<usize>=const {Cell::new(0)}; static PAINTS:Cell<usize>=const {Cell::new(0)};}
    unsafe extern "system" fn count(
        w: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        if msg == WM_PAINT {
            PAINTS.set(PAINTS.get() + 1);
        }
        if msg == WM_WINDOWPOSCHANGED {
            NOTICES.set(NOTICES.get() + 1);
        }
        DefSubclassProc(w, msg, wp, lp)
    }
    // The lower subclass stands in for the winit handler that requests a frame on Moved.
    #[test]
    fn hidden_window_drag_skips_move_repaints_but_keeps_resize() {
        unsafe {
            let class: Vec<_> = "STATIC\0".encode_utf16().collect();
            let w = CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                WS_POPUP,
                0,
                0,
                180,
                80,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            assert!(!w.is_null());
            assert_ne!(SetWindowSubclass(w, Some(count), 2, 0), 0);
            assert_ne!(SetWindowSubclass(w, Some(window_proc), 1, 0), 0);
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            let mut r = RECT {
                left: 0,
                top: 0,
                right: 180,
                bottom: 80,
            };
            SendMessageW(w, WM_ENTERSIZEMOVE, 0, 0);
            PAINTS.set(0);
            for x in 1..=100 {
                r.left = x;
                r.right = x + 180;
                SendMessageW(w, WM_MOVING, 0, ptr::from_mut(&mut r) as isize);
                assert_ne!(
                    SetWindowPos(w, ptr::null_mut(), x, 0, 0, 0, flags | SWP_NOSIZE),
                    0
                );
                SendMessageW(w, WM_PAINT, 0, 0);
            }
            assert_eq!(PAINTS.get(), 0);
            assert_eq!(NOTICES.get(), 0);
            assert_ne!(GetWindowRect(w, &mut r), 0);
            assert_eq!(r.left, 100);
            SendMessageW(w, WM_EXITSIZEMOVE, 0, 0);
            SendMessageW(w, WM_PAINT, 0, 0);
            assert_eq!(PAINTS.get(), 1);
            SendMessageW(w, WM_ENTERSIZEMOVE, 0, 0);
            SendMessageW(w, WM_MOVING, 0, ptr::from_mut(&mut r) as isize);
            assert_ne!(SetWindowPos(w, ptr::null_mut(), 101, 0, 220, 90, flags), 0);
            assert_eq!(NOTICES.get(), 1);
            SendMessageW(w, WM_PAINT, 0, 0);
            assert!(PAINTS.get() >= 2);
            SendMessageW(w, WM_EXITSIZEMOVE, 0, 0);
            assert_ne!(
                SetWindowPos(w, ptr::null_mut(), 102, 0, 0, 0, flags | SWP_NOSIZE),
                0
            );
            assert_eq!(NOTICES.get(), 2);
            DestroyWindow(w);
        }
    }
}
