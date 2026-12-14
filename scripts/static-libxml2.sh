#!/usr/bin/env bash
# Prepares a private pkg-config directory so the libxml crate links libxml2 statically.
#
# The pkg-config crate never links a library statically from a system directory such
# as /usr/lib, so we copy the system static archives (libxml2.a and its dependencies)
# into a private directory and point pkg-config at a .pc file that references it.
#
# Usage: eval "$(scripts/static-libxml2.sh /tmp/static-libxml2)"
# Prints the environment variables to export. Requires the libxml2 development
# package with static archives (Debian/Ubuntu: libxml2-dev libicu-dev zlib1g-dev
# liblzma-dev; Alpine: libxml2-static icu-static zlib-static xz-static).
set -euo pipefail

dest="${1:?usage: static-libxml2.sh <dir>}"
mkdir -p "$dest/lib" "$dest/pkgconfig"

libdir="$(pkg-config --variable=libdir libxml-2.0)"
includedir="$(pkg-config --variable=includedir libxml-2.0)"
version="$(pkg-config --modversion libxml-2.0)"
private=()
needs_cxx=false

for flag in $(pkg-config --static --libs-only-l libxml-2.0); do
  name="${flag#-l}"
  case "$name" in
    # libc parts stay dynamic and Rust links them already (on glibc, libm.a is a
    # linker script, not an archive).
    m|c|dl|pthread|rt) continue ;;
  esac
  if [ -f "$libdir/lib$name.a" ]; then
    cp "$libdir/lib$name.a" "$dest/lib/"
  elif [ -f "/usr/lib/lib$name.a" ]; then
    cp "/usr/lib/lib$name.a" "$dest/lib/"
  fi
  case "$name" in icu*) needs_cxx=true ;; esac
  [ "$name" != "xml2" ] && private+=("-l$name")
done

[ -f "$dest/lib/libxml2.a" ] || { echo "libxml2.a not found in $libdir" >&2; exit 1; }
$needs_cxx && private+=("-lstdc++")

cat > "$dest/pkgconfig/libxml-2.0.pc" <<PC
Name: libXML
Version: $version
Description: libXML library version2, static archives
Libs: -L$dest/lib -lxml2
Libs.private: ${private[*]}
Cflags: -I$includedir/libxml2
PC

# Expanded here, so the output also works as KEY=VALUE lines for $GITHUB_ENV.
echo "export PKG_CONFIG_PATH=$dest/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
echo "export PKG_CONFIG_ALL_STATIC=1"
