#!/bin/sh
# Builds OpenGlow-<version>-x86_64.AppImage in target/appimage.
#
# Needs linuxdeploy (https://github.com/linuxdeploy/linuxdeploy/releases) on the
# PATH, or its location in $LINUXDEPLOY.
set -eu

cd "$(dirname "$0")/../.."
out="$PWD/target/appimage"
version="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"

CARGO_TARGET_DIR="$PWD/target" cargo build --release --locked -p openglow

rm -rf "$out"
mkdir -p "$out"
cd "$out"
# NO_STRIP: the release build is already stripped, and linuxdeploy's bundled
# strip fails on the libraries of recent distributions.
NO_STRIP=1 LINUXDEPLOY_OUTPUT_VERSION="$version" "${LINUXDEPLOY:-linuxdeploy}" --appimage-extract-and-run \
    --appdir AppDir \
    --executable ../release/openglow \
    --desktop-file ../../packaging/linux/openglow.desktop \
    --icon-file "../../app/icons/128x128@2x.png" --icon-filename openglow \
    --output appimage
