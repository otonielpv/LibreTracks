#!/usr/bin/env bash
# Proves the simulator build starts and stays up on iOS 27, on an iPhone and an
# iPad: fresh launch, back from the background, a link while it runs and a link
# that launches it. Leaves screenshots, the app log and crash reports behind.
#
# Why: built with the iOS 27 SDK, UIKit traps at launch on an app without the
# scene lifecycle, and nothing in the build or in App Store Connect's
# validation says so. See vendor/tao/LIBRETRACKS_PATCH.md.
#
#   scripts/ios-launch-check.sh <dir with the .app> <output dir>
set -euo pipefail

app="$(find "$1" -maxdepth 1 -type d -name '*.app' -print -quit)"
out="$2"
[ -n "$app" ] || { echo "::error::No .app in $1"; exit 1; }
mkdir -p "$out"
bundle="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")"
echo "$bundle, built with $(/usr/libexec/PlistBuddy -c 'Print :DTSDKName' "$app/Info.plist")"
/usr/libexec/PlistBuddy -c 'Print :UIApplicationSceneManifest' "$app/Info.plist"

failed=0

check() { # udid, label
  sleep "${3:-10}"
  xcrun simctl io "$1" screenshot "$out/$2.png" >/dev/null 2>&1 || true
  if xcrun simctl spawn "$1" launchctl list | grep -q "UIKitApplication:$bundle"; then
    echo "  ok: $2"
  else
    echo "::error::The app is not running after: $2"
    failed=1
  fi
}

for family in iPhone iPad; do
  udid="$(xcrun simctl list devices available -j | jq -r --arg family "$family" '
    [.devices | to_entries[] | select(.key | test("iOS-27")) | .key as $os
     | .value[] | select(.name | startswith($family + " ")) | select(.name | test("Duo") | not)
     | {udid, name, $os}] | sort_by(.os) | last | .udid // empty')"
  if [ -z "$udid" ]; then
    echo "::error::No iOS 27 $family simulator on this runner."
    exit 1
  fi
  xcrun simctl list devices | grep "$udid"
  xcrun simctl boot "$udid"
  xcrun simctl bootstatus "$udid" -b >/dev/null
  xcrun simctl install "$udid" "$app"

  xcrun simctl launch "$udid" "$bundle"
  check "$udid" "$family-1-launch" 40

  xcrun simctl launch "$udid" com.apple.Preferences >/dev/null
  sleep 5
  xcrun simctl launch "$udid" "$bundle" >/dev/null
  check "$udid" "$family-2-back-from-background"

  xcrun simctl openurl "$udid" "libretracks://join?host=127.0.0.1:3030&name=Check" || true
  check "$udid" "$family-3-link-while-running"

  xcrun simctl terminate "$udid" "$bundle" || true
  sleep 2
  xcrun simctl openurl "$udid" "libretracks://join?host=127.0.0.1:3030&name=Check" || true
  check "$udid" "$family-4-link-launches-it" 25

  xcrun simctl spawn "$udid" log show --last 4m --style compact \
    --predicate "processImagePath CONTAINS \"$(basename "$app")\"" \
    > "$out/$family.log" 2>/dev/null || true
  xcrun simctl shutdown "$udid" || true
done

find "$HOME/Library/Logs/DiagnosticReports" -name '*.ips' -newer "$app/Info.plist" \
  -exec cp {} "$out/" \; 2>/dev/null || true
if grep -lq "$bundle" "$out"/*.ips 2>/dev/null; then
  echo "::error::The app left crash reports; see the launch-check artifact."
  failed=1
fi
exit "$failed"
