#!/usr/bin/env bash
# Replaces the default Dioxus Android launcher icons with the Lately icon.
# dx 0.7.10 always writes its own default launcher icons and ignores
# [bundle] icon for Android (see DioxusLabs/dioxus issue #3685).
# Run this AFTER `dx build --platform android`, from the project root.
# Usage: bash tools/android-icon-patch.sh [debug|release]
set -euo pipefail

build_type="${1:-debug}"
case "$build_type" in
  debug)
    gradle_task="assembleDebug"
    apk_rel="app/build/outputs/apk/debug/app-debug.apk"
    ;;
  release)
    gradle_task="assembleRelease"
    apk_rel="app/build/outputs/apk/release/app-release.apk"
    ;;
  *)
    echo "Unknown build type: $build_type (use debug or release)" >&2
    exit 1
    ;;
esac

manifest=$(find target/dx -type f -path '*/app/src/main/AndroidManifest.xml' | grep "/${build_type}/android/" | head -n 1 || true)
if [ -z "$manifest" ]; then
  echo "Android project not found under target/dx for build type: $build_type" >&2
  exit 1
fi

app_main=$(dirname "$manifest")        # <android root>/app/src/main
res="$app_main/res"
src="assets/android-icon"

# Legacy icons: replace dx's default ic_launcher.webp files.
rm -f "$res"/mipmap-*/ic_launcher.webp
for d in mdpi hdpi xhdpi xxhdpi xxxhdpi; do
  mkdir -p "$res/mipmap-$d"
  cp "$src/mipmap-$d/ic_launcher.png" "$res/mipmap-$d/ic_launcher.png"
  cp "$src/mipmap-$d/ic_launcher_foreground.png" "$res/mipmap-$d/ic_launcher_foreground.png"
done

# Adaptive icon (Android 8+): black background, logo foreground.
mkdir -p "$res/mipmap-anydpi-v26" "$res/drawable"
cp "$src/mipmap-anydpi-v26/ic_launcher.xml" "$res/mipmap-anydpi-v26/ic_launcher.xml"
cp "$src/ic_launcher_background.xml" "$res/drawable/ic_launcher_background.xml"

# Rebuild the APK with the new resources.
android_root=$(dirname "$(dirname "$(dirname "$app_main")")")
cd "$android_root"
chmod +x gradlew
./gradlew "$gradle_task"
echo "APK: $android_root/$apk_rel"
