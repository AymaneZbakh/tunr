# TUNR for iPhone and iPad

## Why
TUNR is a Windows player. The same library and player should run on an iPhone and an iPad.
It is built from a Windows PC, so the iOS build runs on a rented Mac (GitHub Actions, private repository).

## Agreed
- One code base for Windows, iPhone and iPad (Tauri), with a new player surface for iOS.
- iPhone: tabs at the bottom; the video goes full screen when the phone is turned.
- iPad: close to the Windows layout, with touch-sized buttons.
- The Windows app stays as it is. iOS work lives on the `ios` branch.
- Not in the first version: multi-view, picture-in-picture window, downloads and recordings.

## Approaches
1. **Reuse TUNR through Tauri (picked):** the library, guide, search and sources carry over; only the
   surface, controls, password storage and layout are new.
2. Separate Swift app: the most native, but everything is written and maintained twice.
3. Web page: quickest, but many IPTV streams do not play in Safari.

## First test (throwaway where marked)
TUNR opens on an iPhone, a playlist can be added, one channel plays with picture and sound.
- libmpv from MPVKit's LGPL build, as a dynamic framework loaded at run time, as on Windows.
- It draws into a Metal layer in a native view placed where the page says the video is.
- Passwords go to the iOS Keychain, never to the database or logs.
- Throwaway: the desktop layout shown scaled down, and no controls lying on the picture.
- Delivered as an unsigned .ipa, installed with Sideloadly.

## After the test, each designed on its own
Touch controls over the picture; iPhone layout; iPad layout; background audio and system
picture-in-picture; App Store requirements (signing, LGPL terms, review rules).

## Constraints
TLS checks stay on. No credentials in logs. No personal data in the repository or the app.
