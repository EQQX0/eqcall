# EQcall

Move a PS party from your Android phone to your Windows PC. You hear your friends on the PC, talk with the PC's microphone, and can share one PC app's sound (music) into the party.

The phone needs USB debugging or wireless debugging turned on, and Android 13 or newer. Tested on a Galaxy S22 with Android 16.

## Use

1. Join a party in PS App on your phone.
2. Open EQcall on your PC and press **Move party to PC**.

**Mobile** (your friends, from the phone), **Your mic** and **PC** (the app you share) each have a level bar, a volume slider and a **Mute** button. The level bars are green, then yellow, then red as the sound gets loud. **Voice mixer**, under them, changes how your friends hear you: an equaliser, high-pass, noise reduction, gate, compressor, de-esser, de-popper and limiter. Each has a **?** that explains it. **Test voice** plays your voice back to you through the mixer (use headphones). EQcall remembers your volumes and mixer settings. To stop sharing an app, pick **Share an app** at the top of its list. The list holds the apps playing sound, then your other open apps. Each action also has a two-key shortcut (to start with: Alt + M mutes your mic, Alt + D mutes Mobile, Alt + End mutes PC, Alt + Enter moves the party, Alt + F fills the window with the phone and undoes it) that works while a game is in front; click a key in the window to change it.

## Settings, the tray and updates

**Settings** holds the shortcuts and these switches:

- **Run EQcall when Windows starts**, and whether it starts in the tray without the window.
- **Keep running in the tray when closed.** Click the tray icon to bring the window back; its menu mutes your mic or Mobile, and quits.
- **Update automatically.** EQcall looks at this repository's releases when it starts and every six hours. A new version is downloaded and EQcall restarts into it right away, so a party or music on the PC stops and has to be started again. The old version is then deleted. The PC app also updates the phone app over adb.

A release is a tag such as `v0.2.0` with two files, `EQcall.exe` and `EQcall.apk`.

## Screen

**Screen** puts your phone's screen beside the controls, so what plays in PS App shows on the PC. EQcall opens with it once it finds your phone. Move your mouse onto the picture and use the phone: click, drag and hold as you would with a finger, turn the wheel to scroll (on the home screen it turns pages), and right-click for Back. A small ring on the phone shows where you are. **Back**, **Home** and **Recents** are under the picture, **Rotate** turns the phone on its side and back. **Fill window** does the same and gives the phone the whole EQcall window, which takes the phone's shape; Esc brings the controls back and turns the phone as it was. Apps that only work upright, such as the home screen, stay upright. It needs [ffmpeg](https://ffmpeg.org) (`winget install Gyan.FFmpeg`). The phone must be unlocked. Some apps block screen recording and show black.

## Mute and the party

**Mute** under Mobile turns your friends off. Your mic stays on, so they still hear you; mute it with its own button.

## The phone app

EQcall on the phone is a remote for the PC app. It shows where the party is and has the same controls: move the party or send it back, and mute Mobile, your mic or PC. No sound goes through it.

**Without a cable:** in **Settings**, press **Pair with QR code**, then on the phone open Developer options, Wireless debugging, **Pair device with QR code** and scan it. Both need the same Wi-Fi.

**Set it up from the PC:** turn on USB or wireless debugging on the phone, then open **Settings** in EQcall on the PC and press **Set up**. It installs the app, allows its notification and lets it run in the background.

It stays connected while closed, with a quiet notification, and comes back after the phone restarts. Tap **Keep running in the background** in the app and allow it, so the phone doesn't put it to sleep. To turn it off, force stop EQcall in the phone's app settings.

Install it, open EQcall on the PC with the phone plugged in, then open it on the phone. The PC links to it over adb with a secret that changes each time you start EQcall.

EQcall needs `adb.exe` from Android platform-tools.

## Build

The PC app: `cd pc`, then `cargo build --release`.

The phone helper (`pc/helper.jar`, already built): set `ANDROID_TOOLS` to a folder holding `bt` (build-tools 36) and `platform` (platform 36), then run `sh phone/helper/build.sh`.

The phone app: set `ANDROID_TOOLS` as above, run `sh phone/app/build.sh` (needs a JDK, Python and the Android debug key), then `adb install -r phone/app/EQcall.apk`.

The pictures are in `art/`: the `.vectorcraft` sources and the PNGs both apps use. After changing `art/eqcall.ico`, rebuild `pc/eqcall.res` with the Windows SDK: `rc /fo eqcall.res eqcall.rc` in `pc/`.

## Credit

The sound code comes from [NectarLink](https://github.com/thtbee/nectarlink). The voice mixer's noise gate and compressor are ported from [OBS Studio](https://github.com/obsproject/obs-studio) (GPL-2.0-or-later). EQcall is GPL-3.0-or-later.
