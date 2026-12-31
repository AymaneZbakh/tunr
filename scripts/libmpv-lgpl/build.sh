#!/usr/bin/env bash
# Builds the LGPL libmpv TUNR ships (see README.md beside this file) and puts it,
# with the libraries it needs, into src-tauri/vendor/mpv.
#
# Run from the repository root, in MSYS2's UCRT64 environment:
#   C:\msys64\usr\bin\env.exe MSYSTEM=UCRT64 CHERE_INVOKING=1 /usr/bin/bash -lc ./scripts/libmpv-lgpl/build.sh
# (or: npm run build:libmpv)
set -euo pipefail

FFMPEG_TAG=n9.1
MPV_TAG=v0.42.0
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
WORK="${LIBMPV_WORK:-$HOME/lgpl}"
PREFIX="$WORK/prefix"
P=mingw-w64-ucrt-x86_64

pacman -S --needed --noconfirm git make diffutils patch $P-gcc $P-meson $P-ninja $P-nasm $P-pkgconf \
  $P-cmake $P-python $P-libass $P-freetype $P-harfbuzz $P-fribidi $P-libplacebo $P-shaderc \
  $P-spirv-cross $P-vulkan-headers $P-vulkan-loader $P-dav1d $P-lcms2 $P-libjpeg-turbo $P-zlib \
  $P-uchardet $P-libiconv $P-libunibreak

mkdir -p "$WORK"
cd "$WORK"
[ -d ffmpeg ] || git -c advice.detachedHead=false clone --depth 1 --branch "$FFMPEG_TAG" https://github.com/FFmpeg/FFmpeg.git ffmpeg
[ -d mpv ] || git -c advice.detachedHead=false clone --depth 1 --branch "$MPV_TAG" https://github.com/mpv-player/mpv.git mpv

cd "$WORK/ffmpeg"
git apply --check "$HERE/ffmpeg-http-unknown-length-eof.patch" 2>/dev/null && git apply "$HERE/ffmpeg-http-unknown-length-eof.patch"
./configure --prefix="$PREFIX" --enable-static --disable-shared --disable-programs --disable-doc \
  --disable-debug --disable-autodetect --enable-libdav1d --enable-zlib --enable-iconv --enable-d3d11va \
  --enable-dxva2 --enable-mediafoundation --enable-schannel --enable-w32threads | tee configure.out
grep -q "^License: LGPL version 2.1 or later" configure.out || { echo "FFmpeg is not LGPL: stopping" >&2; exit 1; }
make -j"$(nproc)"
make install

cd "$WORK/mpv"
rm -rf build
PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig" meson setup build --prefer-static --buildtype=release \
  -Ddefault_library=shared -Dgpl=false -Dlibmpv=true -Dcplayer=false -Dtests=false -Dlua=disabled \
  -Djavascript=disabled -Dlibarchive=disabled -Dlibbluray=disabled -Ddvdnav=disabled -Dcdda=disabled \
  -Drubberband=disabled -Dvapoursynth=disabled -Dzimg=disabled -Dlibcurl=disabled -Dlibavdevice=disabled \
  -Dsubrandr=disabled -Dsdl2-audio=disabled -Dsdl2-video=disabled -Dsdl2-gamepad=disabled -Dd3d11=enabled \
  -Dd3d-hwaccel=enabled -Dwasapi=enabled -Dshaderc=enabled -Dspirv-cross=enabled -Dlcms2=enabled \
  -Duchardet=enabled -Diconv=enabled -Djpeg=enabled -Dzlib=enabled -Dmanpage-build=disabled -Dhtml-build=disabled
meson compile -C build

DEST="$ROOT/src-tauri/vendor/mpv"
mkdir -p "$DEST"
cp build/libmpv-2.dll "$DEST/"
for d in libgcc_s_seh-1.dll libstdc++-6.dll libwinpthread-1.dll libshaderc_shared.dll libspirv-cross-c-shared.dll vulkan-1.dll; do
  cp "/ucrt64/bin/$d" "$DEST/"
done
echo "LGPL libmpv installed to $DEST"
