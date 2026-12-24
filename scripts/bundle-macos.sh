#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PROFILE="${1:-release}"
EXPLICIT_SIGN_IDENTITY="${MACOS_SIGN_IDENTITY:-}"
SIGN_IDENTITY="$EXPLICIT_SIGN_IDENTITY"

if [[ -z "$SIGN_IDENTITY" ]]; then
  # Prefer a real Developer ID or Apple Development certificate so macOS TCC
  # (Accessibility) binds to a stable designated requirement across rebuilds
  # instead of an ad-hoc CDHash that invalidates permission grants on every build.
  SIGN_IDENTITY="$(
    security find-identity -v -p codesigning 2>/dev/null \
      | awk '
          /"Developer ID Application:/ { if (!prod) prod = $2 }
          /"Apple Development:/        { if (!dev)  dev  = $2 }
          END { if (prod) print prod; else if (dev) print dev }
        '
  )"
  if [[ -z "$SIGN_IDENTITY" ]]; then
    SIGN_IDENTITY="-"
  fi
fi

TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
if [[ "$PROFILE" == "release" ]]; then
  cargo build --release --locked --bin scratchpad
  BIN_PATH="$TARGET_DIR/release/scratchpad"
else
  cargo build --locked --bin scratchpad
  BIN_PATH="$TARGET_DIR/debug/scratchpad"
fi

VERSION="$(awk '/^\[workspace\.package\]/{p=1} p && /^version[[:space:]]*=/{gsub(/"/, "", $3); print $3; exit}' Cargo.toml)"
PLIST_SRC="$REPO_ROOT/packaging/macos/Info.plist"
PLIST_SHORT="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$PLIST_SRC")"
PLIST_BUILD="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$PLIST_SRC")"
if [[ "$PLIST_SHORT" != "$VERSION" || "$PLIST_BUILD" != "$VERSION" ]]; then
  echo "Error: packaging/macos/Info.plist ($PLIST_SHORT / $PLIST_BUILD) does not match Cargo.toml ($VERSION)" >&2
  exit 1
fi

APP_DIR="$REPO_ROOT/dist/Scratchpad.app"

rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/Scratchpad"
chmod +x "$APP_DIR/Contents/MacOS/Scratchpad"
cp "$REPO_ROOT/crates/scratchpad-app/assets/scratchpad.icns" "$APP_DIR/Contents/Resources/scratchpad.icns"
cp "$PLIST_SRC" "$APP_DIR/Contents/Info.plist"

if [[ "$SIGN_IDENTITY" == "-" ]]; then
  if [[ "${REQUIRE_SIGNING:-false}" == "true" ]]; then
    echo "Error: REQUIRE_SIGNING=true but no macOS signing identity is available." >&2
    exit 1
  fi
  codesign --force --deep --sign - "$APP_DIR"
  echo "Signed: ad-hoc (note: macOS Accessibility grants reset when rebuilding an ad-hoc binary)"
elif codesign --force --deep --sign "$SIGN_IDENTITY" "$APP_DIR"; then
  echo "Signed: $SIGN_IDENTITY"
elif [[ -z "$EXPLICIT_SIGN_IDENTITY" && "${REQUIRE_SIGNING:-false}" != "true" ]]; then
  echo "Warning: signing with $SIGN_IDENTITY failed; falling back to ad-hoc signature" >&2
  codesign --force --deep --sign - "$APP_DIR"
else
  exit 1
fi

echo "Bundled: $APP_DIR (version $VERSION)"
