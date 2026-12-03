# Releasing Vega

Releases are built by `.github/workflows/release.yml` on every `v*` tag.

## Cut a release

```sh
# 1. bump the version
sed -i '' 's/^version = ".*"/version = "0.2.0"/' Cargo.toml
cargo build            # refreshes Cargo.lock
git commit -am "Release 0.2.0"

# 2. tag and push
git tag v0.2.0
git push && git push --tags
```

The workflow refuses to run if the tag and `Cargo.toml` disagree.

## What the workflow publishes

| File | Used by |
| --- | --- |
| `Vega-0.2.0.dmg` | people downloading from the website |
| `Vega-0.2.0-arm64.zip` | the in-app updater |
| `latest.txt` | the in-app updater's manifest (version, url, sha256) |

Before publishing, the workflow unpacks the zip and checks that it holds an
arm64 `Vega.app` with the icon, the right version, a valid signature, no links
to Homebrew libraries, and that `latest.txt` carries the zip's SHA-256.

The app fetches
`https://github.com/<owner>/<repo>/releases/latest/download/latest.txt` once a
day (after a failed check, again an hour later), or immediately from
**Check for Updates…**. It only accepts archives from this repository's
releases, downloads the zip, checks the SHA-256, the bundle version and the
code signature, and replaces `Vega.app` after the app quits: the new copy is
written next to the old one and swapped in with renames, so a failed copy
leaves the installed app alone. The next launch compares the running version
with the one it installed and says whether the update took.

Releases must not be marked as pre-releases: `releases/latest` skips them, so
installed copies would never see the update.

## Signing and notarization (optional)

Without secrets the app is signed ad-hoc. That works, but people have to
Control-click → Open the first time. To ship a Developer ID-signed and
notarized build, add these repository secrets:

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATE` | base64 of your Developer ID Application `.p12` |
| `MACOS_CERTIFICATE_PASSWORD` | the `.p12` password |
| `CODESIGN_IDENTITY` | e.g. `Developer ID Application: Your Name (TEAMID)` |
| `NOTARY_APPLE_ID` | your Apple ID email |
| `NOTARY_TEAM_ID` | your team ID |
| `NOTARY_PASSWORD` | an app-specific password |

## Website

`.github/workflows/pages.yml` deploys `site/` to GitHub Pages whenever it
changes on `main`. Turn Pages on once under Settings → Pages → Source:
GitHub Actions.
