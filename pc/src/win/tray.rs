// SPDX-License-Identifier: GPL-3.0-or-later
//! The tray icon, the one running copy of EQcall, and showing or hiding its
//! window from outside the window's own loop, which sleeps while hidden.

#![allow(unsafe_code)]

use std::{
    cell::RefCell,
    sync::{atomic::AtomicIsize, atomic::Ordering, mpsc},
};

use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateMutexW, GetCurrentProcessId},
        },
        UI::{
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::{
                ASFW_ANY, AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
                DestroyMenu, DispatchMessageW, FindWindowExW, FindWindowW, GetCursorPos, GetMessageW,
                GetWindowThreadProcessId, IsIconic, IsWindowVisible, LoadIconW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
                RegisterClassW, RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow,
                ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE,
                WM_APP, WM_CLOSE, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
            },
        },
    },
    core::{PCWSTR, w},
};

const CLASS: PCWSTR = w!("EQcallTray");
const CLICKED: u32 = WM_APP + 1;
/// Another copy was started: show this one.
const SHOW: u32 = WM_APP + 2;

/// What was chosen on the icon or its menu.
#[derive(Debug, Clone, Copy)]
pub enum Pick {
    Open,
    Mic,
    Deafen,
    Quit,
}

type On = Box<dyn FnMut(Pick)>;

thread_local! {
    static ON: RefCell<Option<On>> = const { RefCell::new(None) };
}

/// The tray's hidden window, 0 while there's no icon.
static TRAY: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_BACK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

fn pick(chosen: Pick) {
    ON.with(|on| {
        if let Ok(mut on) = on.try_borrow_mut()
            && let Some(on) = on.as_mut()
        {
            on(chosen);
        }
    });
}

fn icon(window: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: CLICKED,
        ..Default::default()
    };
    for (to, from) in data.szTip.iter_mut().zip("EQcall".encode_utf16()) {
        *to = from;
    }
    // SAFETY: icon 1 is in this program's own resources (eqcall.rc).
    data.hIcon = unsafe {
        GetModuleHandleW(None)
            .and_then(|module| LoadIconW(Some(HINSTANCE(module.0)), PCWSTR(1 as *const u16)))
            .unwrap_or_default()
    };
    data
}

fn menu(window: HWND) {
    // SAFETY: a menu made, shown and destroyed here, on the window's thread.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open EQcall"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Mute or unmute mic"));
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Mute or unmute mobile"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 4, w!("Quit"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu stays up after clicking elsewhere.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = DestroyMenu(menu);
        chosen.0
    };
    match chosen {
        1 => pick(Pick::Open),
        2 => pick(Pick::Mic),
        3 => pick(Pick::Deafen),
        4 => pick(Pick::Quit),
        _ => {}
    }
}

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        CLICKED if lparam.0 as u32 == WM_LBUTTONUP => pick(Pick::Open),
        CLICKED if lparam.0 as u32 == WM_RBUTTONUP => menu(window),
        SHOW => pick(Pick::Open),
        // Explorer restarted and forgot the icons.
        _ if TASKBAR_BACK.get() == Some(&message) => {
            // SAFETY: the same icon again.
            let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &icon(window)) };
        }
        // SAFETY: the rest is Windows' to handle.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Puts the icon in the tray, and calls `on` for what's chosen there. False if
/// Windows wouldn't, so the window must not be hidden.
pub fn start(on: impl FnMut(Pick) + Send + 'static) -> bool {
    let (ready, started) = mpsc::channel();
    std::thread::spawn(move || {
        ON.with(|cell| *cell.borrow_mut() = Some(Box::new(on)));
        // SAFETY: a window class and hidden window of this thread's, and its message loop.
        unsafe {
            TASKBAR_BACK.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
            let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: CLASS, ..Default::default() };
            RegisterClassW(&class);
            let made = CreateWindowExW(
                WINDOW_EX_STYLE(0), CLASS, PCWSTR::null(), WS_OVERLAPPED, 0, 0, 0, 0, None, None, None, None,
            );
            let added = made.is_ok_and(|window| {
                let added = Shell_NotifyIconW(NIM_ADD, &icon(window)).as_bool();
                TRAY.store(window.0 as isize, Ordering::Release);
                added
            });
            let _ = ready.send(added);
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    });
    started.recv().unwrap_or(false)
}

/// Takes the icon out of the tray.
pub fn remove() {
    let window = TRAY.swap(0, Ordering::AcqRel);
    if window != 0 {
        // SAFETY: removes the icon added for that window.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &icon(HWND(window as *mut _))) };
    }
}

/// True for the first copy of EQcall. The mark stays until [`release`].
pub fn only_copy() -> bool {
    // SAFETY: a named mutex held for as long as the program runs.
    unsafe {
        let Ok(mutex) = CreateMutexW(None, false, w!("Local\\EQcall")) else { return true };
        let first = GetLastError() != ERROR_ALREADY_EXISTS;
        MUTEX.store(mutex.0 as isize, Ordering::Release);
        first
    }
}

static MUTEX: AtomicIsize = AtomicIsize::new(0);

/// Lets another copy take over, before starting it.
pub fn release() {
    let mutex = MUTEX.swap(0, Ordering::AcqRel);
    if mutex != 0 {
        // SAFETY: the handle only_copy made.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(mutex as *mut _)) };
    }
}

/// Asks the copy already running to show itself.
pub fn show_other() {
    // SAFETY: finds the other copy's tray window and posts to it.
    unsafe {
        if let Ok(window) = FindWindowW(CLASS, PCWSTR::null()) {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = PostMessageW(Some(window), SHOW, WPARAM(0), LPARAM(0));
        }
    }
}

/// This program's own window.
fn window() -> Option<HWND> {
    let mut after = None;
    loop {
        // SAFETY: walks the windows with our title.
        let found = unsafe { FindWindowExW(None, after, PCWSTR::null(), w!("EQcall")) }.ok()?;
        let mut pid = 0;
        // SAFETY: a query on the window just found.
        unsafe { GetWindowThreadProcessId(found, Some(&mut pid)) };
        // SAFETY: no arguments.
        if pid == unsafe { GetCurrentProcessId() } {
            return Some(found);
        }
        after = Some(found);
    }
}

pub fn show() {
    if let Some(window) = window() {
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(window, if IsIconic(window).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(window);
        }
    }
}

pub fn hide() {
    if let Some(window) = window() {
        // SAFETY: our own window.
        let _ = unsafe { ShowWindow(window, SW_HIDE) };
    }
}

/// Whether the window is on screen, not hidden in the tray or minimized.
pub fn showing() -> bool {
    // SAFETY: queries on our own window.
    window().is_some_and(|window| unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() })
}

/// Closes the window, shown first so its loop wakes to notice.
pub fn close() {
    show();
    if let Some(window) = window() {
        // SAFETY: our own window.
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}
