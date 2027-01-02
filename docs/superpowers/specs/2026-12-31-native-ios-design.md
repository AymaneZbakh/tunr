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
- TUNR's own logo: drawn stroke by stroke as the app opens, on the first page, on Home, at the top of the
  left menu, and its t where a channel has no logo.
- With no source, a first page that adds one (file, link, Xtream, portal) and shows the import's progress.
  A pasted link that holds an Xtream login fills in the Xtream form by itself; one tap keeps it a playlist.
- Live TV, Movies, Series: a button at the top left opens the categories, a glass menu from the top of the
  screen whose own button, as high as the first, closes it. An iPad's page moves over for it; on an iPhone
  it slides over the page and leaves once a category is chosen. Posters keep their size. Search at the top.
- Everything plays full screen; the arrow down leaves a small player above the tab bar, still playing.
- The player's settings are a glass menu: audio, subtitles and their look, speed, picture size, HDR,
  advanced, stream details; only what the stream has.
- Settings are cards of Liquid Glass over the theme's light, with the Windows app's settings; sources are
  added there. Long lists (categories, groups) stay system lists, which only make the rows on the screen.
- A series in several languages lists and plays one of them, remembered for each series, as on Windows.
- Downloads: an arrow on films and episodes, a page from Home and Settings. Saving is allowed per source
  first. They go on while TUNR is open (and about half a minute after), and resume when it is back.
- The position's thumb: the picture follows once the finger rests, and always when it is lifted.
- Live TV has Channels and Guide: a timeline by channel, a week back and ahead, each day with the night after it (to six), with replay where the source keeps programmes.
  Without a guide the page says why and how to add one.
- Movies, Series and Live TV: the search is at the top of the page and leaves with the title when it is scrolled. It then
  waits at the bottom, above what plays and above the keyboard. Only the sidebar's button stays at the top; in the guide, the hours too.
- The search stays at the top of Live TV, Movies and Series; its keyboard closes when something opens.

## How
- `src-tauri/src/engine.rs`: commands by name with JSON, events back, images. No web page is opened.
- `ios/`: the Swift app; `ios/project.yml` makes the Xcode project. `scripts/ios/app.sh` builds both.
- The player draws into one Metal layer of a fixed 16:9 size that Swift moves and scales.
- `ios/TUNR/Trial.swift` + `scripts/ios/simulator.sh`: the app uses itself on a simulated iPhone.

## Not in the first version
Reminders for programmes, picture-in-picture, sound in the background, downloads while TUNR is closed, recordings, casting,
multi-view, subtitle files and addresses in the player.

## Constraints
TLS checks stay on. No credentials in logs. No personal data in the repository or the app.
