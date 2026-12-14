# Mixer Strips Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Steps use checkbox syntax.

**Goal:** Three mixer strips with live level bars and mute.
**Architecture:** `share_audio` keeps one peak level per source; `main.rs` draws it.
**Tech Stack:** Rust, eframe 0.38, WASAPI.
**Spec:** docs/superpowers/specs/2026-12-14-mixer-strips-design.md

## Global Constraints
- Windows, GPL-3.0-or-later. No new dependencies.

## Review Focus
- Speakers or mic unplugged mid-party: fall back to the default device.
- App closed while shared: its bar drops to zero.
- Party ends: friends and mic bars drop to zero.
- Window at minimum size: all three cards and buttons visible.
- M pressed while a picker is open: only mutes, breaks nothing.

### Task 1: Levels and friends mute
**Files:** Modify and test: `pc/src/share_audio.rs`
**Produces:** `meter(pcm: &[u8]) -> f32` (0..1); `enum Source { Friends, Mic, Music }`; `level(Source) -> f32` (reading clears it); `friends_muted() -> bool`; `set_friends_muted(bool)`.
- [ ] Tests `meter_reads_decibels`, `muted_sources_read_zero`; watch them fail; implement; watch them pass.

### Task 2: The window
**Files:** Modify: `pc/src/main.rs`, `pc/src/session.rs`
**Consumes:** Task 1. **Produces:** `Session::speakers()/set_speakers(Option<String>)`.
- [ ] Three cards, pickers, bars, buttons, M key, "Try again"; `cargo build --release`.
- [ ] Screenshot at default and minimum size; move party and back with mic muted.
