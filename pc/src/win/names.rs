// SPDX-License-Identifier: GPL-3.0-or-later
// Taken from NectarLink (https://github.com/thtbee/nectarlink, GPL-3.0-or-later).
//! What a running program calls itself.
#![allow(unsafe_code)]

use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW},
    },
    core::{HSTRING, PWSTR, w},
};

/// # Safety
/// `handle` is an open process handle with query rights.
pub(super) unsafe fn image_path(handle: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: the buffer's length is passed and bounds what's written.
    unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len) }
        .ok()?;
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

pub(super) fn exe_version_string(path: &str) -> Option<String> {
    let wide = HSTRING::from(path);
    let mut handle = 0u32;
    // SAFETY: GetFileVersionInfoSizeW reads a NUL-terminated path and writes `handle`.
    let size = unsafe { GetFileVersionInfoSizeW(&wide, Some(&mut handle)) };
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` has `size` writable bytes.
    unsafe { GetFileVersionInfoW(&wide, Some(handle), size, data.as_mut_ptr().cast()) }.ok()?;

    let mut trans_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut trans_len = 0u32;
    // SAFETY: `VerQueryValueW` returns a pointer into `data` valid while `data` lives.
    let (lang, cp) = if unsafe {
        VerQueryValueW(data.as_ptr().cast(), w!(r"\VarFileInfo\Translation"), &mut trans_ptr, &mut trans_len)
    }
    .as_bool()
        && !trans_ptr.is_null()
        && trans_len >= 4
    {
        // SAFETY: `trans_ptr` points to at least 4 readable bytes inside `data`.
        let bytes = unsafe { std::slice::from_raw_parts(trans_ptr.cast::<u8>(), 4) };
        (u16::from_le_bytes([bytes[0], bytes[1]]), u16::from_le_bytes([bytes[2], bytes[3]]))
    } else {
        (0x0409u16, 0x04B0u16)
    };

    for field in ["FileDescription", "ProductName"] {
        let query = HSTRING::from(format!(r"\StringFileInfo\{lang:04x}{cp:04x}\{field}"));
        let mut val_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut val_len = 0u32;
        // SAFETY: `VerQueryValueW` returns a pointer into `data` of `val_len` UTF-16 units.
        let ok =
            unsafe { VerQueryValueW(data.as_ptr().cast(), &query, &mut val_ptr, &mut val_len) }.as_bool();
        if ok && !val_ptr.is_null() && val_len > 0 {
            let byte_len = (val_len as usize).saturating_mul(2);
            // SAFETY: `val_ptr` points to `val_len` UTF-16 code units inside `data`.
            let raw = unsafe { std::slice::from_raw_parts(val_ptr.cast::<u8>(), byte_len) };
            let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            let trimmed = text.trim();
            if !trimmed.is_empty() && !trimmed.chars().any(char::is_control) {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}
