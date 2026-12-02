#!/bin/sh
# Builds Vega.app. With --dist it also bundles libmpv, signs, optionally
# notarizes, and writes dist/ (zip, dmg, latest.txt) for a GitHub release.
set -eu
export PATH="$HOME/.cargo/bin:$HOME/.homebrew/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
cd "$(dirname "$0")/.."

dist=no
[ "${1:-}" = "--dist" ] && dist=yes

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
repository=$(sed -n 's/^repository = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
identity="${CODESIGN_IDENTITY:--}"
app="target/Vega.app"

cargo build --release

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
cp target/release/vega "$app/Contents/MacOS/vega"
sed "s/__VERSION__/$version/g" assets/Info.plist > "$app/Contents/Info.plist"
cp -R plugins "$app/Contents/Resources/plugins"

if [ -f assets/AppIcon.png ]; then
    iconset="target/AppIcon.iconset"
    rm -rf "$iconset"
    mkdir -p "$iconset"
    for size in 16 32 128 256 512; do
        sips -z "$size" "$size" assets/AppIcon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
        double=$((size * 2))
        sips -z "$double" "$double" assets/AppIcon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
fi

if [ "$dist" = yes ]; then
    dylibbundler -od -b -cd \
        -x "$app/Contents/MacOS/vega" \
        -d "$app/Contents/Frameworks/" \
        -p @executable_path/../Frameworks/ >/dev/null
fi

if [ "$identity" = "-" ]; then
    sign_flags="--force --sign -"
else
    sign_flags="--force --sign $identity --options runtime --timestamp --entitlements assets/Vega.entitlements"
fi
xattr -cr "$app"
find "$app/Contents/Frameworks" -name '*.dylib' -exec codesign $sign_flags {} \;
codesign $sign_flags "$app"
codesign --verify --deep --strict "$app"

if [ "$dist" = no ]; then
    echo "Built $app ($version)"
    exit 0
fi

rm -rf dist
mkdir -p dist
zip="dist/Vega-$version-arm64.zip"
ditto -c -k --keepParent "$app" "$zip"

if [ -n "${NOTARY_APPLE_ID:-}" ]; then
    xcrun notarytool submit "$zip" --wait \
        --apple-id "$NOTARY_APPLE_ID" --team-id "$NOTARY_TEAM_ID" --password "$NOTARY_PASSWORD"
    xcrun stapler staple "$app"
    rm -f "$zip"
    ditto -c -k --keepParent "$app" "$zip"
fi

staging="target/dmg"
rm -rf "$staging"
mkdir -p "$staging"
cp -R "$app" "$staging/"
ln -s /Applications "$staging/Applications"
hdiutil create -volname "Vega" -srcfolder "$staging" -ov -format UDZO "dist/Vega-$version.dmg" >/dev/null

sha=$(shasum -a 256 "$zip" | cut -d ' ' -f 1)
cat > dist/latest.txt <<MANIFEST
version=$version
url=$repository/releases/download/v$version/Vega-$version-arm64.zip
sha256=$sha
notes=$repository/releases/tag/v$version
MANIFEST

echo "Release files:"
ls -lh dist
