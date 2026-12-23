# Task: fix 5 UI issues in "Lately"

## Context
Lately is my personal news app: Rust + Dioxus 0.7, Android, vintage-newspaper design, APK built by GitHub Actions. I am on Windows and will not install Visual Studio or Android Studio, so never ask me to build the APK locally.

## Rules
- Before editing, read SPEC.md, Cargo.toml, Dioxus.toml, the GitHub workflow, the stylesheet and the UI components. Tell me your plan in a few lines, then proceed.
- Change only what these 5 issues need. Keep all features, fonts, colors, the Translate button behavior and saved user data (database, API key, settings).
- All app code stays in Rust + CSS. If Android resources or a few lines of native code are required (splash, window background), keep them minimal and tell me.
- Android changes must survive dx regenerating the project: use Dioxus config, custom templates or a workflow patch step, never manual edits under target/. Check what our dx version really supports; don't guess. A patch step must fail the build if its target is not found.

## 1. Black splash screen
Problem: the launch screen with the logo has a white background.
Required: pure black #000 from the first frame on every Android version, including the Android 12+ splash API (windowSplashScreenBackground), in both system light and dark mode. Status and navigation bars black during launch, with light icons.
Done when: a cold start never shows white.

## 2. White unstyled flash
Problem: before the news appears, the same text shows for a moment with no design on a white background.
Likely cause (verify it): the CSS is loaded as an external asset after the first render.
Required:
- Inline the stylesheet into the first document (include_str! into a style tag in the head, or Dioxus custom index/head config). Keep bundled font paths working.
- Set the native window and WebView background to black.
- Keep the splash or a plain black screen until styles and the saved theme are applied, then show the content once.
- Preload the masthead and headline fonts so text does not jump.
Done when: black splash goes straight to the styled page, with no white frame and no unstyled text, in both themes.

## 3. Center the masthead
Problem: "Lately" sits on the left.
Required: centered relative to the full screen width. It is in .masthead-row (flex, space-between, next to .theme-toggle). Use grid-template-columns: 48px 1fr 48px, title in the middle column, toggle in the right one. Center the date line under it too, if it does not collide with the back button on other screens.
Done when: it is exactly centered on Home, section, Reader and Settings, and never wraps on a 360px wide screen.

## 4. Redesign Settings
Problem: the screen is confusing, especially entering the API key.
Required:
- Sections with clear headings and rules between them: AI, Interests, Sources, Notifications, Appearance.
- AI section as numbered steps: (1) Choose a provider: full-width rows with a visible selected mark. (2) API key: labeled input, show/hide, paste, and a "Get a key" link for the chosen provider that opens in the browser. (3) Model: prefilled with the provider default. Base URL appears only for Custom.
- Buttons "Test connection" and "Save" must look like buttons (1px border; Save filled). Show testing, success and failure states in plain English, next to the buttons.
- Show whether a key is already saved (masked, last 4 characters). Never log the key.
- Every input: visible label above, 1px border, at least 48px tall, not hidden behind the keyboard when focused.
- The floating Translate button must not cover any control.
- Same newspaper style: thin rules, square corners, no new colors.
Done when: a first-time user can add a key and test it without guessing, in both themes.

## 5. Smaller logo
Required: scale the logo artwork to 90% of its current size relative to its background, on the launcher icon (adaptive icon foreground, all densities, plus legacy icons) and the splash icon. Background size unchanged, logo stays centered.

## Finish
1. Run cargo fmt, cargo check and existing tests if the local toolchain works; if it does not, say so and rely on GitHub Actions.
2. Commit with a clear message and ask me before pushing.
3. After the push, check the Actions build if you can; otherwise ask me to paste the log if it fails.
4. Give me a short phone test checklist for the 5 points, and say anything you could not verify.
