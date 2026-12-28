# Releasing Lately

## Versioning rule

Every Lately release follows this rule, starting at **`v0.11`**:

| Change size | Tag step | Example | `Cargo.toml` version |
| --- | --- | --- | --- |
| Small fix / patch | +0.01 | `v0.11` -> `v0.12` | `0.12.0` |
| Important / big update | +0.10 | `v0.12` -> `v0.22` | `0.22.0` |
| Huge update | +1.00 | `v1.0` / `v1.00` | `1.0.0` |

Rules:

- The starting version is `v0.11`. `Cargo.toml` has `0.11.0`.
- Release tags have two parts (`vX.YY`). `Cargo.toml` and `Cargo.lock` always
  use three parts (`X.YY.0`), which is valid SemVer.
- `v0.11` and `0.11.0` are the same version. The in-app update check reads a
  missing patch number as `.0`, so `v0.11` == `0.11.0`, and `v0.12` is newer
  than `v0.11`.
- Every completed update must do all of these steps:
  1. Bump `version` in `Cargo.toml` and the `lately` entry in `Cargo.lock`
     to `X.YY.0`.
  2. Commit and push to `main`.
  3. Create a tag that matches the version with two parts, for example `v0.12`.
  4. Push the tag. The **Release Android APK and Windows app** workflow then
     publishes both the Android APK and the Windows ZIP to GitHub Releases.

Example: a small fix after `v0.11`:

```sh
# 1. Set version = "0.12.0" in Cargo.toml and Cargo.lock.
git add Cargo.toml Cargo.lock
git commit -m "Bump version to 0.12.0"
git push origin main
git tag v0.12
git push origin v0.12
```

## 1. Create the signing key (once, keep it forever)

Run this on your computer. Keep the `.jks` file and the passwords safe.
If you lose the key, you cannot update the app on phones that installed it.

```sh
keytool -genkeypair \
  -keystore lately-release.jks \
  -storepass "YOUR_STORE_PASSWORD" \
  -keypass "YOUR_KEY_PASSWORD" \
  -alias lately \
  -keyalg RSA -keysize 2048 -validity 10000 \
  -dname "CN=Slimane Bentaiba, O=Lately, C=DZ"
```

Make a backup of `lately-release.jks` in a safe place (not in this repo).

## 2. Add the secrets to GitHub

In the repo: **Settings > Secrets and variables > Actions > New repository secret**.
Add these four secrets:

| Secret name | Value |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | Base64 text of `lately-release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | The store password you used |
| `ANDROID_KEY_ALIAS` | `lately` |
| `ANDROID_KEY_PASSWORD` | The key password you used |

To make the base64 text:

- Linux: `base64 -w0 lately-release.jks > keystore.b64`
- macOS: `base64 -i lately-release.jks -o keystore.b64`
- Windows PowerShell:
  `[Convert]::ToBase64String([IO.File]::ReadAllBytes("lately-release.jks")) | Set-Content keystore.b64`

Paste the full content of `keystore.b64` into `ANDROID_KEYSTORE_BASE64`.
Then delete `keystore.b64` from your computer.

You can also use the GitHub CLI:

```sh
gh secret set ANDROID_KEYSTORE_BASE64 < keystore.b64
gh secret set ANDROID_KEYSTORE_PASSWORD
gh secret set ANDROID_KEY_ALIAS
gh secret set ANDROID_KEY_PASSWORD
```

The keystore is stored only in GitHub Secrets. It is never in the repo.

If these four secrets are not set, the Android workflows fall back to a
temporary debug signing key so the build still succeeds. That fallback key
changes on every run, so the APK will not install over a previous build.
Set the four secrets to get updates that install cleanly and keep your data.

## 3. Make a release

Bump the version (see the versioning rule above), commit to `main`, then
create and push the matching `vX.YY` tag. The
**Release Android APK and Windows app** workflow runs on every `v*` tag. It
does these steps:

- Runs `cargo test --locked` on Ubuntu and Windows.
- Builds the signed Android release APK, checks 16 KB ELF page alignment,
  and applies the Lately icon and version stamp.
- Builds the Windows desktop app and packs `lately.exe` with `assets/` in a ZIP.
- Creates one GitHub Release titled `Lately v0.12` with these files:

  - `Lately-v0.12-android.apk` and `Lately-v0.12-android.apk.sha256`
  - `Lately-v0.12-windows.zip`

The release notes have three sections: **Downloads** (Android APK and Windows
ZIP), **What's New**, and **SHA-256** checksums.
To write your own notes, add a short `RELEASE_NOTES.md` file at the repo root
before you push the tag. If its first line starts with `# `, that line becomes
the release title. Without this file, the notes list the commits since the
last tag and the title is `Lately <tag>`.

The release is marked as **Latest**. The app reads this release from
`https://api.github.com/repos/SlimaneBentaiba/lately/releases/latest`, so the
newest release must always be marked as **Latest** and its assets must keep
the `.apk` and `.zip` names.

On each release, Android `versionName` is the release tag (for example `v0.12`)
and `versionCode` comes from `GITHUB_RUN_NUMBER`, so it always increases. Keep
the `version` in `Cargo.toml` equal to the tag with `.0` as the patch part,
because the in-app update check compares the tag with that version.

Use the same signing key for all future versions. Change only the version number.
