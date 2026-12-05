#!/bin/sh
# Fetches shinchiro's libmpv build for Windows (the one mpv.io links to) and
# makes the MSVC import library Vega links against. Run from Git Bash in a
# Visual Studio developer environment; prints the folder for MPV_LIB_DIR.
set -eu
dir="${1:-target/libmpv}"
mkdir -p "$dir"
gh release download --repo shinchiro/mpv-winbuild-cmake --pattern 'mpv-dev-x86_64-20*.7z' --dir "$dir" --clobber
7z x -y -o"$dir" "$dir"/mpv-dev-x86_64-*.7z >/dev/null
cd "$dir"
if [ ! -f mpv.def ]; then
    { echo EXPORTS; dumpbin -nologo -exports libmpv-2.dll | awk '$4 ~ /^mpv_/ { print $4 }'; } > mpv.def
fi
lib -nologo -def:mpv.def -name:libmpv-2.dll -out:mpv.lib -machine:x64 >/dev/null
pwd -W
