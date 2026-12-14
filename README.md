# EQcall

Move a PS party from your Android phone to your Windows PC. You hear your friends on the PC, talk with the PC's microphone, and can share one PC app's sound (music) into the party.

The phone needs USB debugging or wireless debugging turned on, and Android 13 or newer. Tested on a Galaxy S22 with Android 16.

## Use

1. Join a party in PS App on your phone.
2. Open EQcall on your PC and press **Move party to PC**.

Friends, your mic and music each have a level bar, a volume slider and a button to mute or stop. Each action also has a two-key shortcut (Ctrl + F9 to F12 to start with) that works while a game is in front; click a key in the window to change it.

EQcall needs `adb.exe` from Android platform-tools.

## Build

The PC app: `cd pc`, then `cargo build --release`.

The phone helper (`pc/helper.jar`, already built): set `ANDROID_TOOLS` to a folder holding `bt` (build-tools 36) and `platform` (platform 36), then run `sh phone/helper/build.sh`.

## Credit

The sound code comes from [NectarLink](https://github.com/thtbee/nectarlink). EQcall is GPL-3.0-or-later.
