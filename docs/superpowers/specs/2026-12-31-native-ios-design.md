# TUNR as a native iPhone and iPad app

Replaces the approach in `2026-12-31-iphone-ipad-design.md`: its first test, the Windows interface
inside the iPhone app, looked like a Windows app. Decided by the user: recreate everything as an iOS app.

## Approaches
1. **Native SwiftUI screens over TUNR's own engine (picked):** every screen is Apple's; importing,
   library, guide and playback stay the same code as on Windows, tested once.
2. Restyle the web pages for a phone: never quite an iOS app.
3. Rewrite the engine in Swift too: months of work for nothing a person would see.

## What a person sees
- Apple's tab bar at its full size: Home, Live TV, Movies, Series, Settings. Real Liquid Glass from iOS 26,
  Apple's earlier material before that. iOS 16 or later.
- Live TV, Movies, Series: a button at the top left opens the categories, a glass panel from the left.
  Choosing one filters the page and closes it; on iPad it can stay open beside the page. Search at the top.
- A channel plays at the top of Live TV with the list below; turning the phone fills the screen.
- Films and series have a page of their own with Play or the episodes, and play full screen.
- On other pages what plays shrinks to a small player above the tab bar.
- Settings are the system's grouped lists; sources are added there.

## How
- `src-tauri/src/engine.rs`: commands by name with JSON, events back, images. No web page is opened.
- `ios/`: the Swift app; `ios/project.yml` makes the Xcode project. `scripts/ios/app.sh` builds both.
- The player draws into one Metal layer of a fixed 16:9 size that Swift moves and scales.
- `ios/TUNR/Trial.swift` + `scripts/ios/simulator.sh`: the app uses itself on a simulated iPhone.

## Not in the first version
Programme guide grid, playlist files, picture-in-picture, sound in the background, downloads,
recordings, casting, parental PIN, multi-view.

## Constraints
TLS checks stay on. No credentials in logs. No personal data in the repository or the app.
