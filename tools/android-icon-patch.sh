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
# Legacy icons and adaptive foregrounds. The PNGs in assets/android-icon are
# already scaled so the logo is 90% of its background and centered.
rm -f "$res"/mipmap-*/ic_launcher.webp
for d in mdpi hdpi xhdpi xxhdpi xxxhdpi; do
  mkdir -p "$res/mipmap-$d"
  for f in ic_launcher.png ic_launcher_foreground.png; do
    if [ ! -f "$src/mipmap-$d/$f" ]; then
      echo "ERROR: icon not found: $src/mipmap-$d/$f" >&2
      exit 1
    fi
    cp "$src/mipmap-$d/$f" "$res/mipmap-$d/$f"
  done
done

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
        <item name="android:windowSplashScreenIconBackgroundColor">#000000</item>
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

# Set a unique APK version so the installed build is easy to identify.
# CI sets GITHUB_RUN_NUMBER and GITHUB_SHA.
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# app_main is <android-root>/app/src/main, so the app Gradle file is two levels up.
gradle_file="$app_main/../../build.gradle.kts"
if [ ! -f "$gradle_file" ]; then
  echo "ERROR: Gradle build file not found: $gradle_file" >&2
  exit 1
fi
base_version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo_root/Cargo.toml" | head -n 1)
base_version="${LATELY_BASE_VERSION:-${base_version:-0.1.0}}"
version_code="${LATELY_VERSION_CODE:-${GITHUB_RUN_NUMBER:-1}}"
commit_sha="${LATELY_COMMIT_SHA:-${GITHUB_SHA:-$(git -C "$repo_root" rev-parse HEAD 2>/dev/null || true)}}"
short_sha="${commit_sha:0:7}"
if [ -z "$short_sha" ]; then
  short_sha="local"
fi
if [ -n "${LATELY_VERSION_NAME:-}" ]; then
  # Release builds: match the release tag/version exactly.
  version_name="${LATELY_VERSION_NAME}"
elif [ -n "${GITHUB_RUN_NUMBER:-}" ]; then
  version_name="${base_version}-${short_sha}-b${GITHUB_RUN_NUMBER}"
else
  version_name="${base_version}-${short_sha}"
fi
python3 - "$gradle_file" "$version_code" "$version_name" <<'PY'
import re
import sys
from pathlib import Path

path = Path(sys.argv[1])
code, name = sys.argv[2], sys.argv[3]
if not code.isdigit() or int(code) < 1:
    sys.exit(f"ERROR: versionCode must be a positive integer, got {code!r}")
text = path.read_text()
new, n1 = re.subn(r'versionCode\s*=\s*\d+', f'versionCode = {int(code)}', text, count=1)
new, n2 = re.subn(r'versionName\s*=\s*"[^"]*"', f'versionName = "{name}"', new, count=1)
if n1 != 1 or n2 != 1:
    sys.exit(f"ERROR: failed to set version fields in {path}")
path.write_text(new)
print(f"Version patched: versionCode={int(code)} versionName={name}")
PY

# Rebuild the APK with the new resources.
android_root=$(dirname "$(dirname "$(dirname "$app_main")")")
cd "$android_root"
chmod +x gradlew
./gradlew "$gradle_task"
echo "APK: $android_root/$apk_rel"
