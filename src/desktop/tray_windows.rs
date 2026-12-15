//! Native Windows system tray icon (Shell_NotifyIconW) with Burninator Ink dragon HICON.
//! Callbacks only queue navigation/panel actions; routing never runs on the Win32 tray thread.
use super::{Action, Dashboard};
use crate::icon;
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::c_void,
    ptr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, Ordering},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, HBITMAP,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
            DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
            HICON, ICON_BIG, ICONINFO, IsWindow, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
            PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SendMessageW,
            SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
            TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
            WM_NULL, WM_RBUTTONUP, WM_SETICON, WNDCLASSW,
        },
    },
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_UPDATE_TRAY: u32 = WM_APP + 2;
const WM_STOP_TRAY: u32 = WM_APP + 3;
const TRAY_ID: u32 = 1;

const CMD_TOGGLE: usize = 1001;
const CMD_ACCOUNTS: usize = 1002;
const CMD_RESETS: usize = 1007;
const CMD_MAESTRO: usize = 1008;
const CMD_ROUTING: usize = 1003;
const CMD_HANDOFFS: usize = 1004;
const CMD_SETTINGS: usize = 1005;
const CMD_REFRESH: usize = 1006;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Desired {
    tooltip: String,
    heat: u8,
    theme: trogdor::model::DesktopTheme,
}

struct Shared {
    desired: Mutex<Desired>,
    actions: Mutex<VecDeque<Action>>,
    hwnd: AtomicIsize,
    taskbar_created: AtomicIsize,
    stop_requested: AtomicBool,
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| Shared {
        desired: Mutex::new(Desired {
            tooltip: "Trogdor · account graphs and routing status".into(),
            heat: 0,
            theme: trogdor::model::DesktopTheme::Graphite,
        }),
        actions: Mutex::new(VecDeque::new()),
        hwnd: AtomicIsize::new(0),
        taskbar_created: AtomicIsize::new(0),
        stop_requested: AtomicBool::new(false),
    })
}

struct Handle {
    alive: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    last: Desired,
}

impl Handle {
    fn is_dead(&self) -> bool {
        !self.alive.load(Ordering::Acquire)
            || self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

struct ExitGuard(Arc<AtomicBool>);

impl Drop for ExitGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        shared().stop_requested.store(true, Ordering::SeqCst);
        let raw = shared().hwnd.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_STOP_TRAY, 0, 0);
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

static TRAY: Mutex<Option<Handle>> = Mutex::new(None);
static TASKBAR_ICONS: OnceLock<Mutex<BTreeMap<isize, isize>>> = OnceLock::new();

fn taskbar_icons() -> &'static Mutex<BTreeMap<isize, isize>> {
    TASKBAR_ICONS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn push_action(action: Action) {
    if let Ok(mut queue) = shared().actions.lock()
        && queue.len() < 16
    {
        queue.push_back(action);
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16()
        .filter(|&u| u != 0)
        .chain(std::iter::once(0))
        .collect()
}

fn fill_tip(dst: &mut [u16; 128], text: &str) {
    dst.fill(0);
    let mut pos = 0usize;
    let mut buf = [0u16; 2];
    for ch in text.chars().filter(|c| !c.is_control()) {
        let encoded = ch.encode_utf16(&mut buf);
        if pos + encoded.len() > 127 {
            break;
        }
        dst[pos..pos + encoded.len()].copy_from_slice(encoded);
        pos += encoded.len();
    }
}

unsafe fn create_hicon_from_rgba(size: i32, rgba: &[u8]) -> HICON {
    if size <= 0 || rgba.len() != (size as usize) * (size as usize) * 4 {
        return ptr::null_mut();
    }
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = size;
    // Negative height selects a top-down 32-bit DIB.
    info.bmiHeader.biHeight = -size;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = ptr::null_mut();
    let color_bmp: HBITMAP = unsafe {
        CreateDIBSection(
            ptr::null_mut(),
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            ptr::null_mut(),
            0,
        )
    };
    if color_bmp.is_null() || bits.is_null() {
        return ptr::null_mut();
    }
    let bgra =
        unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), (size * size * 4) as usize) };
    for (dst, src) in bgra
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(rgba.as_chunks::<4>().0.iter())
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    let row_bytes = (size as usize).div_ceil(16) * 2;
    let mask_bits = vec![0u8; row_bytes * size as usize];
    let mask_bmp: HBITMAP = unsafe { CreateBitmap(size, size, 1, 1, mask_bits.as_ptr().cast()) };
    if mask_bmp.is_null() {
        unsafe {
            DeleteObject(color_bmp);
        }
        return ptr::null_mut();
    }
    let icon_info = ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let hicon = unsafe { CreateIconIndirect(&icon_info) };
    unsafe {
        DeleteObject(color_bmp);
        DeleteObject(mask_bmp);
    }
    hicon
}

unsafe fn create_hicon(heat: u8, theme: trogdor::model::DesktopTheme) -> HICON {
    let size = 32i32;
    let rgba = icon::tray_rgba(size as u32, heat.min(4) as f32 / 4.0, theme);
    unsafe { create_hicon_from_rgba(size, &rgba) }
}

struct TrayRuntime {
    hicon: HICON,
    heat: u8,
    theme: trogdor::model::DesktopTheme,
    added: bool,
}

impl TrayRuntime {
    unsafe fn apply(&mut self, hwnd: HWND, add: bool) {
        let desired = shared()
            .desired
            .lock()
            .map(|d| d.clone())
            .unwrap_or(Desired {
                tooltip: "Trogdor".into(),
                heat: 0,
                theme: trogdor::model::DesktopTheme::Graphite,
            });
        if self.hicon.is_null() || self.heat != desired.heat || self.theme != desired.theme {
            let next = unsafe { create_hicon(desired.heat, desired.theme) };
            if !next.is_null() {
                if !self.hicon.is_null() {
                    unsafe {
                        DestroyIcon(self.hicon);
                    }
                }
                self.hicon = next;
                self.heat = desired.heat;
                self.theme = desired.theme;
            }
        }
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ID;
        nid.uFlags = NIF_MESSAGE | NIF_TIP | if !self.hicon.is_null() { NIF_ICON } else { 0 };
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = self.hicon;
        fill_tip(&mut nid.szTip, &desired.tooltip);
        let op = if add || !self.added {
            NIM_ADD
        } else {
            NIM_MODIFY
        };
        if unsafe { Shell_NotifyIconW(op, &nid) } != 0 {
            self.added = true;
        }
    }

    unsafe fn remove(&mut self, hwnd: HWND) {
        if self.added {
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_ID;
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if !self.hicon.is_null() {
            unsafe {
                DestroyIcon(self.hicon);
            }
            self.hicon = ptr::null_mut();
        }
    }
}

thread_local! {
    static RUNTIME: std::cell::RefCell<TrayRuntime> = const {
        std::cell::RefCell::new(TrayRuntime {
            hicon: ptr::null_mut(),
            heat: 255,
            theme: trogdor::model::DesktopTheme::Graphite,
            added: false,
        })
    };
}

unsafe fn show_context_menu(hwnd: HWND) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    for (id, label) in [
        (CMD_TOGGLE, "Show / Hide Status Panel"),
        (0, ""),
        (CMD_ACCOUNTS, "Open Accounts"),
        (CMD_RESETS, "Resets"),
        (CMD_MAESTRO, "Maestro"),
        (CMD_ROUTING, "Policies"),
        (CMD_HANDOFFS, "Continue handoff"),
        (CMD_SETTINGS, "Settings"),
        (0, ""),
        (CMD_REFRESH, "Refresh now"),
    ] {
        if id == 0 {
            unsafe {
                AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
            }
        } else {
            let text = wide_null(label);
            unsafe {
                AppendMenuW(menu, MF_STRING, id, text.as_ptr());
            }
        }
    }
    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
    }
    let chosen = unsafe {
        TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            hwnd,
            ptr::null(),
        )
    } as usize;
    unsafe {
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }
    let action = match chosen {
        CMD_TOGGLE => Some(Action::TogglePanel),
        CMD_ACCOUNTS => Some(Action::Accounts),
        CMD_RESETS => Some(Action::Resets),
        CMD_MAESTRO => Some(Action::Maestro),
        CMD_ROUTING => Some(Action::Routing),
        CMD_HANDOFFS => Some(Action::Handoffs),
        CMD_SETTINGS => Some(Action::Settings),
        CMD_REFRESH => Some(Action::Refresh),
        _ => None,
    };
    if let Some(action) = action {
        push_action(action);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = std::panic::catch_unwind(|| {
        let taskbar = shared().taskbar_created.load(Ordering::Relaxed) as u32;
        if taskbar != 0 && msg == taskbar {
            RUNTIME.with(|rt| {
                if let Ok(mut rt) = rt.try_borrow_mut() {
                    unsafe {
                        rt.apply(hwnd, true);
                    }
                }
            });
            return Some(0);
        }
        match msg {
            WM_UPDATE_TRAY => {
                RUNTIME.with(|rt| {
                    if let Ok(mut rt) = rt.try_borrow_mut() {
                        unsafe {
                            rt.apply(hwnd, false);
                        }
                    }
                });
                Some(0)
            }
            WM_STOP_TRAY => {
                RUNTIME.with(|rt| {
                    if let Ok(mut rt) = rt.try_borrow_mut() {
                        unsafe {
                            rt.remove(hwnd);
                        }
                    }
                });
                unsafe {
                    DestroyWindow(hwnd);
                    PostQuitMessage(0);
                }
                Some(0)
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                Some(0)
            }
            WM_TRAY => {
                let event = (lparam as u32) & 0xFFFF;
                if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                    push_action(Action::TogglePanel);
                } else if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                    unsafe {
                        show_context_menu(hwnd);
                    }
                }
                Some(0)
            }
            _ => None,
        }
    });
    match handled {
        Ok(Some(res)) => res,
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn spawn_tray() -> Option<(Arc<AtomicBool>, JoinHandle<()>)> {
    shared().stop_requested.store(false, Ordering::SeqCst);
    let alive = Arc::new(AtomicBool::new(true));
    let worker_alive = Arc::clone(&alive);
    let thread = thread::Builder::new()
        .name("trogdor-win-tray".into())
        .spawn(move || unsafe {
            let _exit = ExitGuard(worker_alive);
            if shared().stop_requested.load(Ordering::SeqCst) {
                return;
            }
            let hinst = GetModuleHandleW(ptr::null());
            let class_name = wide_null("TrogdorTrayWindow");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: ptr::null_mut(),
                hCursor: ptr::null_mut(),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);
            let taskbar_msg = wide_null("TaskbarCreated");
            shared().taskbar_created.store(
                RegisterWindowMessageW(taskbar_msg.as_ptr()) as isize,
                Ordering::Relaxed,
            );
            let title = wide_null("Trogdor Tray");
            // Invisible top-level window (never shown) receives TaskbarCreated broadcasts
            // and supports SetForegroundWindow for TrackPopupMenuEx dismissal.
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                hinst,
                ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            shared().hwnd.store(hwnd as isize, Ordering::SeqCst);
            if shared().stop_requested.load(Ordering::SeqCst) {
                shared().hwnd.store(0, Ordering::SeqCst);
                DestroyWindow(hwnd);
                return;
            }
            RUNTIME.with(|rt| {
                if let Ok(mut rt) = rt.try_borrow_mut() {
                    rt.apply(hwnd, true);
                }
            });
            let mut msg: MSG = std::mem::zeroed();
            while !shared().stop_requested.load(Ordering::SeqCst)
                && GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0
            {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            RUNTIME.with(|rt| {
                if let Ok(mut rt) = rt.try_borrow_mut() {
                    rt.remove(hwnd);
                }
            });
            shared().hwnd.store(0, Ordering::SeqCst);
            DestroyWindow(hwnd);
        })
        .ok()?;
    Some((alive, thread))
}

pub(super) fn update(enabled: bool, model: &Dashboard, heat: u8) {
    let Ok(mut guard) = TRAY.lock() else {
        return;
    };
    if !enabled {
        guard.take();
        return;
    }
    if guard.as_ref().is_some_and(Handle::is_dead) {
        guard.take();
    }
    let desired = Desired {
        tooltip: format!("Trogdor · {}", model.summary),
        heat: heat.min(4),
        theme: model.theme,
    };
    if let Ok(mut slot) = shared().desired.lock() {
        *slot = desired.clone();
    }
    if let Some(handle) = guard.as_mut() {
        let mut post_failed = false;
        if handle.last != desired {
            let raw = shared().hwnd.load(Ordering::Acquire);
            if raw != 0 {
                let posted = unsafe { PostMessageW(raw as HWND, WM_UPDATE_TRAY, 0, 0) };
                if posted != 0 {
                    handle.last = desired.clone();
                } else {
                    post_failed = true;
                }
            }
        }
        if !post_failed && !handle.is_dead() {
            return;
        }
        guard.take();
    }
    if let Some((alive, thread)) = spawn_tray() {
        *guard = Some(Handle {
            alive,
            thread: Some(thread),
            last: desired,
        });
    }
}

pub(super) fn take_action() -> Option<Action> {
    shared().actions.lock().ok()?.pop_front()
}

/// Update the Windows taskbar icon (`WM_SETICON` / `ICON_BIG`) with the live Burninator Ink icon.
///
/// # Safety
/// `hwnd` must be null or a valid Win32 `HWND` owned by the current process (e.g. extracted from a
/// live `raw_window_handle::Win32WindowHandle`).
pub(crate) unsafe fn set_taskbar_icon(hwnd: *mut c_void, rgba: &[u8]) {
    if hwnd.is_null() || unsafe { IsWindow(hwnd as HWND) } == 0 {
        return;
    }
    let next = unsafe { create_hicon_from_rgba(icon::ICON_SIZE as i32, rgba) };
    if next.is_null() {
        return;
    }
    let mut icons = taskbar_icons().lock().unwrap_or_else(|e| e.into_inner());
    if unsafe { IsWindow(hwnd as HWND) } == 0 {
        unsafe {
            DestroyIcon(next);
        }
        return;
    }
    unsafe {
        SendMessageW(hwnd as HWND, WM_SETICON, ICON_BIG as WPARAM, next as LPARAM);
    }
    if let Some(prev) = icons.insert(hwnd as isize, next as isize)
        && prev != 0
        && prev != next as isize
    {
        unsafe {
            DestroyIcon(prev as HICON);
        }
    }
}

pub(super) fn shutdown() {
    if let Ok(mut guard) = TRAY.lock() {
        guard.take();
    }
    let mut icons = taskbar_icons().lock().unwrap_or_else(|e| e.into_inner());
    for (hwnd_raw, icon_raw) in std::mem::take(&mut *icons) {
        if icon_raw != 0 {
            unsafe {
                if hwnd_raw != 0 && IsWindow(hwnd_raw as HWND) != 0 {
                    SendMessageW(hwnd_raw as HWND, WM_SETICON, ICON_BIG as WPARAM, 0);
                }
                DestroyIcon(icon_raw as HICON);
            }
        }
    }
}
