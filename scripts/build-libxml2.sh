#!/usr/bin/env bash
# Builds libxml2 from source as a static library, without ICU, lzma or zlib, so the
# hurl-tools binary needs nothing beyond glibc (no libstdc++ from ICU). Used for the Linux
# builds in a manylinux_2_28 container, whose libxml2 package has no static archive.
#
# Usage: scripts/build-libxml2.sh <prefix>
# Prints KEY=VALUE lines for $GITHUB_ENV (or `export` them) that point pkg-config at it.
set -euo pipefail

prefix="${1:?usage: build-libxml2.sh <prefix>}"
version="${LIBXML2_VERSION:-v2.13.8}"
src="$(mktemp -d)"

git clone --quiet --depth 1 --branch "$version" https://github.com/GNOME/libxml2.git "$src" >&2
cmake -S "$src" -B "$src/build" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DBUILD_SHARED_LIBS=OFF \
  -DLIBXML2_WITH_ICU=OFF -DLIBXML2_WITH_LZMA=OFF -DLIBXML2_WITH_ZLIB=OFF \
  -DLIBXML2_WITH_PYTHON=OFF -DLIBXML2_WITH_TESTS=OFF -DLIBXML2_WITH_PROGRAMS=OFF \
  -DLIBXML2_WITH_HTTP=OFF >&2
cmake --build "$src/build" --parallel >&2
cmake --install "$src/build" >&2
rm -rf "$src"

[ -f "$prefix/lib/libxml2.a" ] || { echo "libxml2.a was not built" >&2; exit 1; }
echo "PKG_CONFIG_PATH=$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
echo "PKG_CONFIG_ALL_STATIC=1"
