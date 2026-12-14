// SPDX-License-Identifier: GPL-3.0-or-later
// Taken from NectarLink (https://github.com/thtbee/nectarlink, GPL-3.0-or-later).
//! The PC's speakers and microphones.
#![allow(unsafe_code)]

use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
            eCapture, eConsole, eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            CoUninitialize, STGM_READ,
        },
    },
    core::{GUID, PWSTR},
};

/// `PKEY_Device_FriendlyName` (`{a45c254e-df1c-4efd-8020-67d146a850e0}, 14`).
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

pub(super) struct ComGuard(bool);

impl ComGuard {
    pub(super) fn new() -> Self {
        // SAFETY: Initializes COM on the current thread if not already initialized.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Matches a successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

pub(super) fn device_id_string(device: &IMMDevice) -> Option<String> {
    // SAFETY: `GetId` returns a task-allocated wide string freed with `CoTaskMemFree`.
    unsafe {
        let raw: PWSTR = device.GetId().ok()?;
        if raw.is_null() {
            return None;
        }
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        s.filter(|id| !id.is_empty())
    }
}

fn device_friendly_name(device: &IMMDevice) -> Option<String> {
    // SAFETY: Reads `PKEY_Device_FriendlyName` from the read-only property store.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let prop = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok()?;
        let s = prop.to_string();
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }
}

/// Lists active audio render (output) endpoints on this PC, marking the current
/// default console output (`is_default: true`) and sorting the default first.
pub fn output_devices() -> Vec<crate::core::AudioOutputDevice> {
    endpoints(eRender, eConsole, "Speakers")
}

/// Lists active microphones on this PC, the default communications one
/// (what calls record when none is chosen) first and marked `is_default`.
pub fn input_devices() -> Vec<crate::core::AudioOutputDevice> {
    endpoints(eCapture, windows::Win32::Media::Audio::eCommunications, "Microphone")
}

fn endpoints(flow: EDataFlow, role: ERole, unnamed: &str) -> Vec<crate::core::AudioOutputDevice> {
    let _com = ComGuard::new();
    // SAFETY: Enumerates active endpoints via `IMMDeviceEnumerator`.
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let default_id =
            enumerator.GetDefaultAudioEndpoint(flow, role).ok().and_then(|d| device_id_string(&d));
        let Ok(collection) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let count = collection.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(dev) = collection.Item(i) else { continue };
            let Some(id) = device_id_string(&dev) else { continue };
            let name = device_friendly_name(&dev).unwrap_or_else(|| unnamed.into());
            let is_default = default_id.as_deref() == Some(id.as_str());
            out.push(crate::core::AudioOutputDevice { id, name, is_default });
        }
        out.sort_by(|a, b| b.is_default.cmp(&a.is_default).then_with(|| a.name.cmp(&b.name)));
        out
    }
}
