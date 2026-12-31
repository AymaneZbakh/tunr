# TUNR brand pack

Start with **TUNR brand guidelines.pdf**: it shows which logo to use where, the colours, and the type.

| You need | Use |
| --- | --- |
| The logo on a dark background | `logo/wordmark/tunr-wordmark-on-dark.svg` |
| The logo on a light background | `logo/wordmark/tunr-wordmark-on-light.svg` |
| One colour only | `tunr-wordmark-white.svg` or `tunr-wordmark-black.svg` |
| A picture instead of SVG | `logo/wordmark/png` (transparent) |
| Just the t | `logo/mark` |
| The logo animated | `logo/motion/tunr-wordmark-animated.svg` (made for dark backgrounds) |
| The app icon | `icon/tunr.ico` (Windows), `icon/tunr.icns` (macOS), `icon/png` |
| A website icon | `icon/favicon.ico` and `icon/favicon.svg` |
| Profile pictures, banners, link previews | `social` |
| Wallpapers | `wallpaper` |
| The colours | `colour` |
| The typeface (Manrope) | `type` |

To install Manrope on a computer, get it from Google Fonts: the files here are for websites.

Every file except the macOS icon and this page is made by `source/build.mjs`, which also writes the app's own icon:

    node branding/source/build.mjs "C:/path/to/chrome.exe"
