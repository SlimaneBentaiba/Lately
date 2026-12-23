# Platform layout

Lately keeps one shared code base. Android and Windows only differ in a small
platform layer, platform assets, and separate CI workflows.

## Shared code and assets

- `src/` (all files except `src/platform/`): UI, styling, feeds, database,
  image processing, AI, translation, summaries, and ranking.
- `assets/fonts/`, `assets/main.css`, `assets/fixes.css`, `assets/index.html`
- `assets/logo-source.png`, `assets/icon.png`
- `Cargo.toml`, `Cargo.lock`, `Dioxus.toml`
- `android/MainActivity.kt` is the small Android entry point shared by the
  Android build.

## Android-only

- `src/platform/android.rs`
- `assets/android-icon/` (launcher and adaptive icons)
- `tools/android-icon-patch.sh`, `tools/android-icons.ps1`,
  `tools/android-scale-icons.py`
- `.github/workflows/android.yml`

## Windows-only

- `src/platform/desktop.rs` (Windows and other desktop builds)
- `assets/windows-icon/` (Windows `.ico` icon files)
- `assets/desktop.css` (desktop layout styles)
- `tools/windows-package.ps1` (packages `lately.exe` and assets into a zip)
- `.github/workflows/windows.yml`

The tag-triggered `.github/workflows/release.yml` still makes one release with
both the Android APK and the Windows zip.

## Rule for future OS-specific code

Put OS-specific code only in `src/platform/`:

1. Add the function to `src/platform/android.rs` for Android.
2. Add the same function to `src/platform/desktop.rs` for Windows/desktop.
   Use a clean no-op stub for features that only exist on one platform.
3. Call it through `crate::platform::...` from shared code.

Do not add new `#[cfg(target_os = "android")]` or desktop-only blocks outside
`src/platform/`. Shared code must not depend on an OS directly.

## Run a build manually on GitHub Actions

Both build workflows run only on manual dispatch:

1. Open the repository on GitHub.
2. Open the **Actions** tab.
3. Pick **Android debug APK** or **Windows desktop build**.
4. Click **Run workflow**, choose `main`, and click **Run workflow** again.

Or with the GitHub CLI:

```sh
# Android only
gh workflow run android.yml --ref main

# Windows only
gh workflow run windows.yml --ref main
```

Run only the workflow for the platform you are fixing.
