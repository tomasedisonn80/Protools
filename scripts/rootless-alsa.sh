#!/usr/bin/env bash
# Prepare a user-local ALSA runtime so the UI crate builds and tests on a Linux host without
# libasound2-dev or root. The package is unpacked under .agent/alsa and never installed system-wide.
#
# Usage:
#   eval "$(scripts/rootless-alsa.sh)"    # prints exports for this shell
#   . scripts/rootless-alsa.sh            # or source it to export directly
#
# `ALSA_VERSION` selects the Ubuntu package version. Install `dpkg-deb` and `curl` first if missing.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
dir=${ROOTLESS_ALSA_DIR:-"$root/.agent/alsa"}
version=${ALSA_VERSION:-1.2.11-1build2}
arch=$(uname -m)
case "$arch" in
    x86_64) deb_arch=amd64 ;;
    aarch64 | arm64) deb_arch=arm64 ;;
    *) echo "rootless-alsa: unsupported architecture $arch" >&2; exit 1 ;;
esac

if pkg-config --exists alsa 2>/dev/null; then
    echo "rootless-alsa: system ALSA development files are already available" >&2
    exit 0
fi

lib="$dir/root/usr/lib/$arch-linux-gnu/libasound.so.2"
if [[ ! -f "$lib" ]]; then
    mkdir -p "$dir"
    deb="$dir/libasound2t64_${version}_${deb_arch}.deb"
    if [[ ! -f "$deb" ]]; then
        curl -fL --retry 2 -o "$deb" \
            "https://launchpad.net/ubuntu/+archive/primary/+files/libasound2t64_${version}_${deb_arch}.deb"
    fi
    rm -rf "$dir/root"
    dpkg-deb -x "$deb" "$dir/root"
fi

mkdir -p "$dir/lib" "$dir/pkgconfig"
ln -sfn "$lib" "$dir/lib/libasound.so"
cat > "$dir/pkgconfig/alsa.pc" <<EOF
prefix=$dir/root/usr
exec_prefix=\${prefix}
libdir=$dir/lib
includedir=\${prefix}/include

Name: alsa
Description: Advanced Linux Sound Architecture (rootless runtime stub)
Version: ${version%%-*}
Libs: -L\${libdir} -lasound
Cflags: -I\${includedir}
EOF

pkg_config_path="$dir/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
ld_library_path="$dir/root/usr/lib/$arch-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    cat <<EOF
export PKG_CONFIG_PATH="$pkg_config_path"
export LD_LIBRARY_PATH="$ld_library_path"
EOF
else
    export PKG_CONFIG_PATH="$pkg_config_path"
    export LD_LIBRARY_PATH="$ld_library_path"
    echo "rootless-alsa: ready ($dir)" >&2
fi
