# libmpv, LGPL build

TUNR ships an LGPL build of libmpv (no GPL code), built from source with MSYS2 (UCRT64).
This file, with the patch beside it, is how to rebuild the exact DLL (and is what the
LGPL source offer points to).

## Versions
- mpv **v0.42.0** — https://github.com/mpv-player/mpv (tag `v0.42.0`)
- FFmpeg **n9.1** — https://github.com/FFmpeg/FFmpeg (tag `n9.1`), plus
  `ffmpeg-http-unknown-length-eof.patch` (backport of FFmpeg master: a clean end of a
  response of unknown length, e.g. chunked, is EOF, not a reason to reconnect forever)
- Other libraries: MSYS2 UCRT64 packages (libass, freetype, harfbuzz, fribidi, libplacebo,
  shaderc, spirv-cross, vulkan-loader, dav1d, lcms2, libjpeg-turbo, zlib, uchardet, libiconv)

## FFmpeg (LGPL 2.1+)
```sh
git apply ffmpeg-http-unknown-length-eof.patch
./configure --prefix=$HOME/lgpl/prefix --enable-static --disable-shared --disable-programs \
  --disable-doc --disable-debug --disable-autodetect --enable-libdav1d --enable-zlib \
  --enable-iconv --enable-d3d11va --enable-dxva2 --enable-mediafoundation --enable-schannel \
  --enable-w32threads
make -j && make install
```
configure must report `License: LGPL version 2.1 or later` (no --enable-gpl / --enable-nonfree).

## mpv (LGPL 2.1+, `-Dgpl=false`)
```sh
PKG_CONFIG_PATH=$HOME/lgpl/prefix/lib/pkgconfig meson setup build --prefer-static \
  --buildtype=release -Ddefault_library=shared -Dgpl=false -Dlibmpv=true -Dcplayer=false \
  -Dtests=false -Dlua=disabled -Djavascript=disabled -Dlibarchive=disabled -Dlibbluray=disabled \
  -Ddvdnav=disabled -Dcdda=disabled -Drubberband=disabled -Dvapoursynth=disabled -Dzimg=disabled \
  -Dlibcurl=disabled -Dlibavdevice=disabled -Dsubrandr=disabled -Dsdl2-audio=disabled \
  -Dsdl2-video=disabled -Dsdl2-gamepad=disabled -Dd3d11=enabled -Dd3d-hwaccel=enabled \
  -Dwasapi=enabled -Dshaderc=enabled -Dspirv-cross=enabled -Dlcms2=enabled -Duchardet=enabled \
  -Diconv=enabled -Djpeg=enabled -Dzlib=enabled -Dmanpage-build=disabled -Dhtml-build=disabled
meson compile -C build
```

## Shipped next to libmpv-2.dll (from MSYS2 ucrt64/bin)
libgcc_s_seh-1.dll, libstdc++-6.dll (GCC runtime exception), libwinpthread-1.dll (MIT),
libshaderc_shared.dll, libspirv-cross-c-shared.dll, vulkan-1.dll (Apache-2.0).
