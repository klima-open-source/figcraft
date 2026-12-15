#!/usr/bin/env bash
# Build, sign and (optionally) notarize the macOS release artifacts:
#
#   $DIST/kligma-<version>-macos-<arch>.dmg          Kligma.app on a drag-to-Applications DMG
#   $DIST/kligma-cli-<version>-macos-<arch>.zip      the headless CLI, kligma-cli (when apps/figcraft-cli exists)
#
# Usage: packaging/macos/package.sh [--arch universal|aarch64|x86_64] [--skip-build]
#
# Signing (env):
#   MACOS_SIGN_IDENTITY   codesign identity (name or SHA-1). Default "-" = ad-hoc (local testing;
#                         Gatekeeper will reject the result on other Macs). In CI, import-cert.sh sets it.
#   MACOS_KEYCHAIN        keychain holding the identity (optional)
# Notarization (env; a real identity, and either of):
#   NOTARY_PROFILE        a `xcrun notarytool store-credentials` keychain profile (local releases:
#                         the password stays in the keychain, never in the environment)
#   APPLE_ID, APPLE_PASSWORD (app-specific password), APPLE_TEAM_ID (CI)
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"
HERE="$ROOT/packaging/macos"
# shellcheck source=dmg.sh
. "$HERE/dmg.sh"

ARCH=universal
SKIP_BUILD=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch) ARCH="$2"; shift 2 ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    -h | --help) sed -n '2,16p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
case "$ARCH" in
  universal) TARGETS=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  aarch64) TARGETS=(aarch64-apple-darwin) ;;
  x86_64) TARGETS=(x86_64-apple-darwin) ;;
  *) echo "unknown --arch $ARCH" >&2; exit 2 ;;
esac

# Keep in sync with LSMinimumSystemVersion in Info.plist.in.
export MACOSX_DEPLOYMENT_TARGET=11.0
IDENTITY="${MACOS_SIGN_IDENTITY:--}"
SHORT_VERSION="${VERSION%%-*}"
WORK="$CARGO_TARGET_DIR/macos-package"
APP="$WORK/Kligma.app"
DMG="$DIST/$DIST_STEM-$VERSION-macos-$ARCH.dmg"
CLI_ZIP="$DIST/$DIST_STEM-cli-$VERSION-macos-$ARCH.zip"

NOTARIZE=0
if [[ "$IDENTITY" = "-" ]]; then
  warn "macOS: ad-hoc signing (no MACOS_SIGN_IDENTITY); artifacts are not notarized"
elif [[ -n "${NOTARY_PROFILE:-}" ]]; then
  NOTARIZE=1
  NOTARY_AUTH=(--keychain-profile "$NOTARY_PROFILE")
elif [[ -n "${APPLE_ID:-}" ]] && [[ -n "${APPLE_PASSWORD:-}" ]] && [[ -n "${APPLE_TEAM_ID:-}" ]]; then
  NOTARIZE=1
  NOTARY_AUTH=(--apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID")
else
  warn "macOS: no NOTARY_PROFILE and APPLE_ID / APPLE_PASSWORD / APPLE_TEAM_ID incomplete; signed but not notarized"
fi

echo "==> FigCraft $VERSION for macOS ($ARCH; ${BINS[*]}), identity: $IDENTITY, notarize: $NOTARIZE"

# ---- build -------------------------------------------------------------------------------------
if [[ "$SKIP_BUILD" = 0 ]]; then
  args=()
  for t in "${TARGETS[@]}"; do args+=(--target "$t"); done
  (cd "$ROOT" && cargo build --release --locked "${CARGO_PKGS[@]}" "${args[@]}")
fi

rm -rf "$WORK"
mkdir -p "$WORK/bin"
for bin in "${BINS[@]}"; do
  inputs=()
  for t in "${TARGETS[@]}"; do inputs+=("$CARGO_TARGET_DIR/$t/release/$bin"); done
  if [[ "${#inputs[@]}" -eq 1 ]]; then
    cp "${inputs[0]}" "$WORK/bin/$bin"
  else
    lipo -create -output "$WORK/bin/$bin" "${inputs[@]}"
  fi
  lipo -info "$WORK/bin/$bin"
  assert_macho_archs "$WORK/bin/$bin" "$ARCH"
done

# ---- signing helpers ---------------------------------------------------------------------------
sign() {
  # Hardened runtime + secure timestamp for a real identity; ad-hoc can't be timestamped.
  local ts=(--timestamp)
  [[ "$IDENTITY" = "-" ]] && ts=(--timestamp=none)
  local kc=()
  [[ -n "${MACOS_KEYCHAIN:-}" ]] && kc=(--keychain "$MACOS_KEYCHAIN")
  if [[ "$IDENTITY" = "-" ]]; then
    codesign --force --sign "$IDENTITY" ${kc[@]+"${kc[@]}"} "${ts[@]}" "$@"
    return
  fi
  # Apple's timestamp service fails now and then: codesign then exits with "A timestamp was
  # expected but was not found" (or leaves the file unsigned). Sign again until the signature
  # holds a timestamp, a few times.
  retry signed_with_timestamp ${kc[@]+"${kc[@]}"} "${ts[@]}" "$@"
}

# Sign with the real identity (`$@` = codesign options, then the file last) and check the
# signature it left: valid and timestamped.
signed_with_timestamp() {
  local info
  codesign --force --sign "$IDENTITY" "$@" && codesign --verify --strict "${@: -1}" &&
    info="$(codesign -dv "${@: -1}" 2>&1)" &&
    # Read whole, not piped into `grep -q`: under pipefail, grep leaving early fails the pipe
    # (SIGPIPE, 141) whenever codesign has more to print, as it does for the app bundle.
    grep -q '^Timestamp=' <<<"$info"
}

notarize() {
  local file="$1" out id status
  echo "==> notarizing $(basename "$file") (this can take a few minutes)"
  out="$(xcrun notarytool submit "$file" "${NOTARY_AUTH[@]}" --wait --timeout 1h --output-format json)" || true
  echo "$out"
  id="$(printf '%s' "$out" | plutil -extract id raw -o - - 2>/dev/null || true)"
  status="$(printf '%s' "$out" | plutil -extract status raw -o - - 2>/dev/null || true)"
  if [[ "$status" != "Accepted" ]]; then
    if [[ -n "$id" ]]; then
      xcrun notarytool log "$id" "${NOTARY_AUTH[@]}" || true
    fi
    echo "error: notarization of $(basename "$file") failed (status: ${status:-unknown})" >&2
    exit 1
  fi
}

# ---- icon --------------------------------------------------------------------------------------
# The .icns is generated here from the committed PNGs (assets/app-icon/figcraft-<size>.png, made by
# `cargo xtask icon`); it is never committed.
ICONS="$ROOT/assets/app-icon"
ICONSET="$WORK/FigCraft.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  cp "$ICONS/figcraft-$s.png" "$ICONSET/icon_${s}x${s}.png"
  cp "$ICONS/figcraft-$((s * 2)).png" "$ICONSET/icon_${s}x${s}@2x.png"
done
iconutil -c icns -o "$WORK/FigCraft.icns" "$ICONSET"

# ---- Kligma.app ------------------------------------------------------------------------------
echo "==> assembling $APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
# Executable and icon carry the display name (CFBundleExecutable / CFBundleIconFile).
cp "$WORK/bin/figcraft" "$APP/Contents/MacOS/FigCraft"
# The CLI beside the main executable: Klima Hub registers `<stem>-cli` from there with the
# craft-ai-mcp gateway, so Claude Code and Claude Desktop reach Kligma over MCP (the ArtCraft
# Launcher finds it there too).
# It is kligma-cli; figcraft-cli, its name before, stays as a link for configurations made then.
if [[ "$HAS_CLI" = 1 ]]; then
  cp "$WORK/bin/figcraft-cli" "$APP/Contents/MacOS/$CLI_NAME"
  ln -s "$CLI_NAME" "$APP/Contents/MacOS/figcraft-cli"
fi
cp "$WORK/FigCraft.icns" "$APP/Contents/Resources/FigCraft.icns"
# The licences, the notice and the asset credits, as the nightly app has them (nightly_copy_notices).
cp "$ROOT/LICENSE-MIT" "$ROOT/LICENSE-APACHE" "$ROOT/NOTICE" "$ROOT/ATTRIBUTION.md" \
  "$APP/Contents/Resources/"
# Licences of the embedded craft-fonts fonts (only when built with CRAFT_FONTS_DIR).
if [[ -n "${CRAFT_FONTS_DIR:-}" ]]; then
  mkdir -p "$APP/Contents/Resources/Licenses"
  copy_font_licences "$APP/Contents/Resources/Licenses"
fi
sed -e "s/@VERSION@/$VERSION/g" -e "s/@SHORT_VERSION@/$SHORT_VERSION/g" \
  -e "s/@BUILD_SHA@/${FIGCRAFT_BUILD_SHA:-unknown}/g" \
  "$HERE/Info.plist.in" >"$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"
printf 'APPL????' >"$APP/Contents/PkgInfo"

# Sign inside-out: nested code first, then the bundle itself (no --deep on the final signature).
# The bundled CLI is nested executable code, signed like the CLI zip's copy before the bundle is sealed.
if [[ "$HAS_CLI" = 1 ]]; then
  sign --options runtime --identifier ai.storyteller.figcraft-cli "$APP/Contents/MacOS/$CLI_NAME"
fi
sign --options runtime --entitlements "$HERE/entitlements.plist" "$APP/Contents/MacOS/FigCraft"
sign --options runtime --entitlements "$HERE/entitlements.plist" "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"

if [[ "$NOTARIZE" = 1 ]]; then
  ditto -c -k --keepParent "$APP" "$WORK/FigCraft-notarize.zip"
  notarize "$WORK/FigCraft-notarize.zip"
  retry xcrun stapler staple "$APP"
  retry xcrun stapler validate "$APP"
  spctl --assess --type execute -vvv "$APP"
fi

# ---- DMG ---------------------------------------------------------------------------------------
echo "==> building $DMG"
STAGE="$WORK/dmg"
mkdir -p "$STAGE"
ditto "$APP" "$STAGE/Kligma.app"
ln -s /Applications "$STAGE/Applications"
create_dmg "$STAGE" "$DMG"
sign "$DMG"
codesign --verify --strict --verbose=2 "$DMG"
if [[ "$NOTARIZE" = 1 ]]; then
  notarize "$DMG"
  retry xcrun stapler staple "$DMG"
  retry xcrun stapler validate "$DMG"
  spctl --assess --type open --context context:primary-signature -vvv "$DMG"
fi

verify_dmg_app "$DMG" "$NOTARIZE" "$ARCH"

# ---- CLI ---------------------------------------------------------------------------------------
if [[ "$HAS_CLI" = 1 ]]; then
  echo "==> building $CLI_ZIP"
  CLI_DIR="$WORK/$DIST_STEM-cli-$VERSION-macos-$ARCH"
  mkdir -p "$CLI_DIR"
  cp "$WORK/bin/figcraft-cli" "$CLI_DIR/$CLI_NAME"
  ln -s "$CLI_NAME" "$CLI_DIR/figcraft-cli"
  copy_docs "$CLI_DIR"
  # Same Developer ID and hardened runtime as the app, with an explicit reverse-DNS identifier
  # (codesign would otherwise use the bare file name).
  sign --options runtime --identifier ai.storyteller.figcraft-cli "$CLI_DIR/$CLI_NAME"
  codesign --verify --strict --verbose=2 "$CLI_DIR/$CLI_NAME"
  rm -f "$CLI_ZIP"
  ditto -c -k --keepParent "$CLI_DIR" "$CLI_ZIP"
  # notarytool accepts a zip of the bare binary. A bare Mach-O can't carry a stapled ticket, so
  # Gatekeeper looks the notarization up online when a quarantined copy first runs.
  if [[ "$NOTARIZE" = 1 ]]; then notarize "$CLI_ZIP"; fi
  smoke_version "$WORK/bin/figcraft-cli" "$ARCH"
else
  warn "apps/figcraft-cli is not in this workspace: no CLI zip"
  rm -f "$CLI_ZIP"
fi

smoke_version "$WORK/bin/figcraft" "$ARCH"
echo "==> done (check the artifacts as shipped with packaging/macos/verify.sh --arch $ARCH)"
ls -lh "$DIST"/"$DIST_STEM"*-"$VERSION"-macos-"$ARCH".*
