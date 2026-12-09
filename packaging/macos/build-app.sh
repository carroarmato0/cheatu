#!/usr/bin/env bash
# Assemble dist/cheatu.app from a release build of the GUI.
#
# The bundle gives the Dock and Finder a real icon from the start, including for
# the root instance that "Elevate & attach" relaunches (a bare binary run as
# root keeps the generic "exec" icon). Uses only tools that ship with macOS.
#
# Usage: packaging/macos/build-app.sh [version]
#
# UNIVERSAL=1 builds for Apple Silicon and Intel and joins them with lipo
# (needs `rustup target add aarch64-apple-darwin x86_64-apple-darwin`).
# ZIP=1 also packs the bundle as dist/cheatu-<version>-macos-universal.zip.
# DMG=1 also builds dist/cheatu-<version>-macos-universal.dmg (app + /Applications link).
# Each zip/dmg gets a <file>.sha256 next to it.
set -euo pipefail

cd "$(dirname "$0")/../.."
VERSION="${1:-$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')}"
APP=dist/cheatu.app
SVG=packaging/assets/io.github.carroarmato0.cheatu.svg

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [ "${UNIVERSAL:-0}" = 1 ]; then
	for target in aarch64-apple-darwin x86_64-apple-darwin; do
		cargo build --release --locked -p cheatu-gui -p cheatu-cli --target "$target"
	done
	# cheatu-gui is the app's executable; cheatu is the CLI shipped alongside it.
	for bin in cheatu-gui cheatu; do
		lipo -create -output "$APP/Contents/MacOS/$bin" \
			"target/aarch64-apple-darwin/release/$bin" \
			"target/x86_64-apple-darwin/release/$bin"
		chmod 755 "$APP/Contents/MacOS/$bin"
	done
else
	cargo build --release --locked -p cheatu-gui -p cheatu-cli
	install -m755 target/release/cheatu-gui "$APP/Contents/MacOS/cheatu-gui"
	install -m755 target/release/cheatu "$APP/Contents/MacOS/cheatu"
fi
sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist >"$APP/Contents/Info.plist"

# Rasterise the SVG into an .iconset (sips handles SVG) and pack it as .icns.
ICONSET="$(mktemp -d)/cheatu.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
	sips -s format png -z "$size" "$size" "$SVG" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
	double=$((size * 2))
	sips -s format png -z "$double" "$double" "$SVG" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/cheatu.icns"
rm -rf "$(dirname "$ICONSET")"

# Ad-hoc sign so the bundle (not just the binary) has a valid signature.
# codesign does not seal secondary executables in Contents/MacOS, so sign the CLI
# first, then the bundle (which signs the main executable and seals the rest).
codesign --force --sign - "$APP/Contents/MacOS/cheatu"
codesign --force --sign - "$APP"

echo "Built $APP ($VERSION): $(lipo -archs "$APP/Contents/MacOS/cheatu-gui")"

if [ "${ZIP:-0}" = 1 ]; then
	ZIPFILE="dist/cheatu-$VERSION-macos-universal.zip"
	[ "${UNIVERSAL:-0}" = 1 ] || ZIPFILE="dist/cheatu-$VERSION-macos-$(uname -m).zip"
	rm -f "$ZIPFILE"
	# ditto keeps the signature and permissions, unlike plain zip.
	ditto -c -k --keepParent "$APP" "$ZIPFILE"
	(cd dist && shasum -a 256 "$(basename "$ZIPFILE")") >"$ZIPFILE.sha256"
	echo "Packed $ZIPFILE"
fi

if [ "${DMG:-0}" = 1 ]; then
	DMGFILE="dist/cheatu-$VERSION-macos-universal.dmg"
	[ "${UNIVERSAL:-0}" = 1 ] || DMGFILE="dist/cheatu-$VERSION-macos-$(uname -m).dmg"
	rm -f "$DMGFILE"
	STAGE="$(mktemp -d)"
	ditto "$APP" "$STAGE/cheatu.app"
	ln -s /Applications "$STAGE/Applications"
	# CI runners sometimes fail with "Resource busy"; try a few times.
	for attempt in 1 2 3; do
		if hdiutil create -volname cheatu -srcfolder "$STAGE" -format UDZO -ov "$DMGFILE"; then
			break
		fi
		if [ "$attempt" -eq 3 ]; then
			echo "hdiutil create failed $attempt times" >&2
			rm -rf "$STAGE"
			exit 1
		fi
		echo "hdiutil create failed (attempt $attempt); retrying" >&2
		sleep 5
	done
	rm -rf "$STAGE"
	(cd dist && shasum -a 256 "$(basename "$DMGFILE")") >"$DMGFILE.sha256"
	echo "Packed $DMGFILE"
fi
