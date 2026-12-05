#!/bin/sh
# Packages a release build for Windows or Linux into dist/.
#   Windows: Vega-<version>-windows-x86_64.zip (vega.exe, libmpv-2.dll, plugins)
#   Linux:   vega-<version>-linux-x86_64.tar.gz (vega, plugins; needs the system libmpv)
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
mkdir -p dist

case "$(uname -s)" in
MINGW* | MSYS* | CYGWIN*)
    stage="target/stage/Vega"
    rm -rf target/stage && mkdir -p "$stage"
    cp target/release/vega.exe "$stage/"
    cp "${MPV_LIB_DIR:?set MPV_LIB_DIR to the libmpv folder}/libmpv-2.dll" "$stage/"
    cp -R plugins "$stage/plugins"
    (cd target/stage && 7z a -tzip "../../dist/Vega-$version-windows-x86_64.zip" Vega >/dev/null)
    ;;
Linux)
    stage="target/stage/vega-$version"
    rm -rf target/stage && mkdir -p "$stage"
    cp target/release/vega "$stage/"
    cp -R plugins "$stage/plugins"
    tar -C target/stage -czf "dist/vega-$version-linux-x86_64.tar.gz" "vega-$version"
    ;;
*)
    echo "package-portable.sh is for Windows and Linux; use scripts/package.sh on macOS" >&2
    exit 1
    ;;
esac
ls -l dist
