#!/usr/bin/env bash
# Builds build/Murmur.app: the Rust engine, the SwiftUI app, the bundle, the signature.
# Usage: scripts/build-app.sh [--install]   (--install copies it to ~/Applications)
#
# Signing: MURMUR_SIGN_IDENTITY if set, else a "Murmur Local Signing" certificate
# (scripts/make-signing-cert.sh), else the first "Apple Development" identity.
# Without any the app is ad-hoc signed, and macOS asks for Accessibility again
# after every rebuild.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
app="$root/build/Murmur.app"

echo "==> Rust engine"
cargo build --release -p murmur-core

echo "==> SwiftUI app"
bin="$(swift build -c release --package-path app --show-bin-path)/Murmur"
# SwiftPM does not track the Rust library as an input: relink when it changed.
if [[ -f "$bin" && target/release/libmurmur_core.a -nt "$bin" ]]; then
  rm -f "$bin"
fi
swift build -c release --package-path app

echo "==> Bundle"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/Murmur"
cp app/Resources/Info.plist "$app/Contents/Info.plist"
icon="$root/build/AppIcon.icns"
if [[ ! -f "$icon" || scripts/make-icon.swift -nt "$icon" ]]; then
  swift scripts/make-icon.swift "$icon"
fi
cp "$icon" "$app/Contents/Resources/AppIcon.icns"

identity="${MURMUR_SIGN_IDENTITY:-}"
if [[ -z "$identity" ]]; then
  # Without -v: the self-signed certificate is not trusted, but signs fine.
  identity=$(security find-identity -p codesigning 2>/dev/null \
    | awk -F'"' '/"Murmur Local Signing"/ {print $2; exit}')
fi
if [[ -z "$identity" ]]; then
  identity=$(security find-identity -v -p codesigning 2>/dev/null \
    | awk -F'"' '/Apple Development/ {print $2; exit}')
fi
echo "==> Sign (${identity:-ad-hoc})"
# Hardened runtime: stops other processes injecting code that would inherit the
# Microphone and Accessibility grants. Works with ad-hoc and self-signed identities too.
codesign --force --sign "${identity:--}" --timestamp=none --options runtime \
  --entitlements app/Resources/Murmur.entitlements "$app"
codesign --verify "$app"

if [[ "${1:-}" == "--install" ]]; then
  dest="$HOME/Applications/Murmur.app"
  mkdir -p "$HOME/Applications"
  osascript -e 'quit app id "dev.sandbox.murmur"' 2>/dev/null || true
  rm -rf "$dest"
  cp -R "$app" "$dest"
  echo "Installed $dest"
else
  echo "Built $app"
fi
