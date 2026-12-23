# Releasing Lately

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
| `KEYSTORE_BASE64` | Base64 text of `lately-release.jks` |
| `KEYSTORE_PASSWORD` | The store password you used |
| `KEY_ALIAS` | `lately` |
| `KEY_PASSWORD` | The key password you used |

To make the base64 text:

- Linux: `base64 -w0 lately-release.jks > keystore.b64`
- macOS: `base64 -i lately-release.jks -o keystore.b64`
- Windows PowerShell:
  `[Convert]::ToBase64String([IO.File]::ReadAllBytes("lately-release.jks")) | Set-Content keystore.b64`

Paste the full content of `keystore.b64` into `KEYSTORE_BASE64`.
Then delete `keystore.b64` from your computer.

You can also use the GitHub CLI:

```sh
gh secret set KEYSTORE_BASE64 < keystore.b64
gh secret set KEYSTORE_PASSWORD
gh secret set KEY_ALIAS
gh secret set KEY_PASSWORD
```

The keystore is stored only in GitHub Secrets. It is never in the repo.

## 3. Make a release

Read `version` in `Cargo.toml` (now `0.1.0`). Bump it if needed, commit,
then push a tag that matches it:

```sh
git tag v0.1.0
git push origin v0.1.0
```

The **Release Android APK and Windows app** workflow builds the signed APK
and the Windows app, then creates one GitHub Release with these files:

- `lately-v0.1.0-android.apk` and `lately-v0.1.0-android.apk.sha256`
- `lately-v0.1.0-windows-x64.zip` (contains `lately.exe` and `assets/`)

The release is marked as **Latest**.

Use the same signing key for all future versions. Change only the tag number.
