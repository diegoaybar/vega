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

The app fetches
`https://github.com/<owner>/<repo>/releases/latest/download/latest.txt` at
most once a day (from `repository` in `Cargo.toml`). It then downloads the zip,
checks the SHA-256, unpacks it with `ditto`, verifies the code signature, and
replaces `Vega.app` after the app quits.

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
