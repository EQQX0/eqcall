// SPDX-License-Identifier: GPL-3.0-or-later
//! What the files taken from NectarLink expect to find.

/// Party sound both ways: 16 kHz mono 16-bit PCM.
pub const CALLS_AUDIO_RATE: u32 = 16_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}
