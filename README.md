# Lately

Lately is a personal news reader for Android, with a vintage newspaper look.
It is written in Rust with Dioxus. It has no server and no accounts.
All data stays on your device.

## Features

- **Newspaper design:** masthead, headlines, section rules, and a sidebar
  styled as an index. Two themes: Paper and Night.
- **News feed:** Lately fetches RSS feeds and stores the stories in a local
  SQLite database. Default sections are Algeria, World, and Technology.
- **Home:** the top 10 stories ranked by relevance, source count, and recency.
  Every section gets a story when it has one.
- **Sections:** each section shows all new stories of that section, newest
  first, with unread counts in the sidebar.
- **Reader:** Lately fetches the page and extracts the main text. It shows the
  title, source, date, and clean text. You can save an article to the device or
  open the original page in the browser. If the full text is not available,
  Lately shows the excerpt.
- **Images:** Lately downloads article images and caches them on the device.
- **Offline:** article text that was loaded once stays on the device and
  opens again without a network. Save marks an article on the device.
- **Top ranking without AI:** when no API key is set, Lately scores stories by
  keyword matching against your interests.
- **AI (optional):** with an API key, Lately can:
  - score stories by your interests;
  - write a short **Brief** of new stories on Home and on section screens;
  - **Summarize** an article in the Reader;
  - **Translate** the text on screen into Modern Standard Arabic, and back to
    English when you tap the button again or scroll.
  - You can mark an article as "Not interested".
- **Settings:** choose a provider, enter and test an API key, set interests
  and weights, and switch the theme.

### Not in this version

- Notifications and the background news check. Settings shows this message:
  "Notifications are not available in this version of Lately."
- Editing sections, sources, and keywords in the app.

## Screenshots

Screenshots will be added here. Only real screenshots of the app are used.

<!--
To add screenshots, put the image files in a folder in this repo (for example
docs/screenshots/) and add them here like this:

![Home screen](docs/screenshots/home.png)
-->

## Download the APK

1. Open the [Releases page](https://github.com/SlimaneBentaiba/lately/releases).
2. Open the latest release.
3. Download the file `lately-vX.Y.Z-android.apk`.
4. On your Android phone, open the file and allow installs from this source.

## Download the Windows app

1. Open the [Releases page](https://github.com/SlimaneBentaiba/lately/releases).
2. Open the latest release.
3. Download the file `lately-vX.Y.Z-windows-x64.zip`.
4. Unzip the file. Keep `lately.exe` and the `assets` folder together.
5. Open `lately.exe`.

## API key (optional)

Lately works without an API key. A key turns on scoring, Brief, Summarize,
and Arabic translation.

1. Open **Settings** in the app.
2. Choose a provider: **Groq**, **Cerebras**, **Gemini**, or **Custom**.
3. Tap **Get a key for ... in the browser** to open the provider's key page.
   For Custom, enter your own OpenAI-compatible base URL and model.
4. Copy the key. In Settings, tap **Paste** (or type the key).
5. Tap **Test connection**. Then tap **Save**.

Each provider keeps its own key, model and base URL. Keys are stored only on
your device in the app's local SQLite database. They are not encrypted at
rest. Keys are never logged and never sent to any server except the provider
you choose for that key.

## Build

You need Rust, the Dioxus CLI (`dx`) version 0.7.10, the Android SDK, and the
Android NDK 27.0.12077973.

### Build the Android APK with GitHub Actions (no local Android tools)

Open the **Actions** tab, pick the **Android debug APK** workflow, and run it
manually on `main`. The workflow builds two APKs and uploads them as artifacts:

- `lately-debug-apk` (debug build)
- `lately-release-apk` (release build, signed with a temporary test key)

### Build a signed Release APK from a tag

Push a tag like `v0.12` (see the versioning rule in [RELEASING.md](RELEASING.md)). The **Release Android APK and Windows app** workflow
builds a signed release APK and a Windows zip, then attaches both to one
GitHub Release. See [RELEASING.md](RELEASING.md) for
the secrets you must add and how to create the signing key.

### Build on your computer

Desktop:

```sh
dx build --platform desktop --release
```

Android:

```sh
dx build --platform android --target aarch64-linux-android --release
```

## License

Lately is licensed under the MIT License. See [LICENSE](LICENSE).

Fonts in `assets/fonts/` are under the SIL Open Font License 1.1. The license
texts are in the same folder.
