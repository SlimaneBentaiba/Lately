#!/usr/bin/env bash
# Android-only helper. Patches the Android project that dx generates, then rebuilds the APK.
# dx 0.7.10 rewrites res/values/styles.xml and the manifest on every build,
# so this step runs after `dx build` and re-assembles with Gradle.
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
  echo "ERROR: Android project not found under target/dx for build type: $build_type" >&2
  exit 1
fi

app_main=$(dirname "$manifest")
res="$app_main/res"
src="assets/android-icon"
if [ ! -d "$res" ]; then
  echo "ERROR: Android res folder not found: $res" >&2
  exit 1
fi
if [ ! -d "$src" ]; then
  echo "ERROR: icon source folder not found: $src" >&2
  exit 1
fi
if [ ! -f tools/android-scale-icons.py ]; then
  echo "ERROR: tools/android-scale-icons.py not found" >&2
  exit 1
fi

if ! python3 -c 'import PIL' >/dev/null 2>&1; then
  sudo apt-get update -qq
  sudo apt-get install -y -qq python3-pil
fi

# Legacy icons and adaptive foregrounds.
rm -f "$res"/mipmap-*/ic_launcher.webp
for d in mdpi hdpi xhdpi xxhdpi xxxhdpi; do
  mkdir -p "$res/mipmap-$d"
  cp "$src/mipmap-$d/ic_launcher.png" "$res/mipmap-$d/ic_launcher.png"
  cp "$src/mipmap-$d/ic_launcher_foreground.png" "$res/mipmap-$d/ic_launcher_foreground.png"
done
python3 tools/android-scale-icons.py "$res"

# Adaptive icon with a black background.
mkdir -p "$res/mipmap-anydpi-v26" "$res/drawable" "$res/values" "$res/values-v31"
cp "$src/mipmap-anydpi-v26/ic_launcher.xml" "$res/mipmap-anydpi-v26/ic_launcher.xml"
cp "$src/ic_launcher_background.xml" "$res/drawable/ic_launcher_background.xml"

# Black launch window with the logo, for Android 7 to 11.
cat > "$res/drawable/lately_launch.xml" <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<layer-list xmlns:android="http://schemas.android.com/apk/res/android">
    <item android:drawable="@android:color/black" />
    <item>
        <bitmap android:gravity="center" android:src="@mipmap/ic_launcher_foreground" />
    </item>
</layer-list>
EOF

# Base theme: black window, black system bars, light icons, no forced dark mode.
cat > "$res/values/styles.xml" <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="AppTheme" parent="@style/Theme.AppCompat.Light.NoActionBar">
        <item name="android:windowBackground">@drawable/lately_launch</item>
        <item name="android:statusBarColor">#000000</item>
        <item name="android:navigationBarColor">#000000</item>
        <item name="android:windowLightStatusBar">false</item>
        <item name="android:windowLightNavigationBar">false</item>
        <item name="android:forceDarkAllowed">false</item>
        <item name="colorPrimaryDark">#000000</item>
    </style>
</resources>
EOF

# Android 12+ splash screen API: black background and the logo icon.
cat > "$res/values-v31/styles.xml" <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="AppTheme" parent="@style/Theme.AppCompat.Light.NoActionBar">
        <item name="android:windowSplashScreenBackground">#000000</item>
        <item name="android:windowSplashScreenAnimatedIcon">@mipmap/ic_launcher_foreground</item>
        <item name="android:windowBackground">@drawable/lately_launch</item>
        <item name="android:statusBarColor">#000000</item>
        <item name="android:navigationBarColor">#000000</item>
        <item name="android:windowLightStatusBar">false</item>
        <item name="android:windowLightNavigationBar">false</item>
        <item name="android:forceDarkAllowed">false</item>
        <item name="colorPrimaryDark">#000000</item>
    </style>
</resources>
EOF

# Let the WebView resize when the keyboard opens so focused inputs stay visible.
python3 - "$manifest" <<'PY'
import sys
from pathlib import Path
path = Path(sys.argv[1])
text = path.read_text()
if 'android:windowSoftInputMode="adjustResize"' not in text:
    needle = 'android:name="dev.dioxus.main.MainActivity"'
    if needle not in text:
        sys.exit(f"ERROR: activity entry not found in {path}")
    text = text.replace(needle, needle + ' android:windowSoftInputMode="adjustResize"', 1)
    path.write_text(text)
if 'android:windowSoftInputMode="adjustResize"' not in path.read_text():
    sys.exit(f"ERROR: failed to set windowSoftInputMode in {path}")
print("Manifest patched: windowSoftInputMode=adjustResize")
PY

# Rebuild the APK with the new resources.
android_root=$(dirname "$(dirname "$(dirname "$app_main")")")
cd "$android_root"
chmod +x gradlew
./gradlew "$gradle_task"
echo "APK: $android_root/$apk_rel"
