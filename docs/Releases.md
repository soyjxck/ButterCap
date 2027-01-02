# Releasing ButterCap

ButterCap signs its Windows update ZIP with an ECDSA P-256 project key. The app contains the public key and verifies a detached 64-byte signature over the entire ZIP before installation. GitHub's SHA-256 digest is checked separately. This project signature does not give Windows Authenticode trust and does not remove SmartScreen warnings.

The signature covers the ZIP but not the release it is attached to. After unpacking, the updater therefore also requires the version resource of the packaged `ButterCap.exe` to equal the version in the release tag. Otherwise a genuine old ZIP could be attached to a newer release and offered as an update. The version comes from the workspace `Cargo.toml`, and the release workflow refuses a tag that doesn't match it.

The private key is the non-exportable Windows CNG key `ButterCap.Release.v1` in the maintainer's Windows account. It is not part of the repository or the GitHub Actions runner. Losing this key requires users to install a new trusted build manually before they can receive updates signed by a replacement key.

## Prepare a release

1. Review the changes and version, then push a tag matching the workspace version, such as `v0.6.2`. The release workflow builds the Windows, Godot and source archives and creates a **draft** release with SHA-256 checksums and the [release notes](ReleaseNotes.md) from that tag.
2. Review the draft, its source commit and Windows ZIP. Check that the draft’s version and upgrade instructions match the tag. Download the ZIP from the draft to a trusted Windows machine that holds the ButterCap key. The commands below use a project-local release directory.

```powershell
New-Item -ItemType Directory -Force artifacts/release-review | Out-Null
gh release download v0.6.2 --repo soyjxck/buttercap --pattern 'ButterCap-0.6.2-win-x64.zip' --dir artifacts/release-review
Get-FileHash -Algorithm SHA256 artifacts/release-review/ButterCap-0.6.2-win-x64.zip
```

3. Compare the hash with the reviewed GitHub build and `SHA256SUMS.txt`. Pass the reviewed hash to the signing script. It refuses an unexpected file, changed hash or mismatched key and writes a detached `.zip.sig` file.

```powershell
$reviewedSha256 = 'paste-the-reviewed-64-character-hash'
.\tools\sign-update.ps1 -Package artifacts/release-review/ButterCap-0.6.2-win-x64.zip -ExpectedSha256 $reviewedSha256
gh release upload v0.6.2 artifacts/release-review/ButterCap-0.6.2-win-x64.zip.sig --repo soyjxck/buttercap
```

4. Confirm the ZIP and its signature are both present on the same draft release, then publish the draft. The updater only accepts stable published releases. Never publish a release as an update before uploading the signature.

Include [manual upgrade instructions](Usage.md#updates) for users of v0.5.0 and v0.6.0. The former predates the updater. The latter checks download URLs against the old mixed-case repository name. A change to the Windows package layout also requires a manual upgrade until the updater understands the new layout.

## Third-party licenses

`cargo xtask package` writes `ThirdPartyNotices.txt` from the license files in each crate. It stops if a crate has no license text. Get the text from the source commit of that exact version, add it to [third_party/licenses](../third_party/licenses/README.md), then list the crate and version in `xtask/src/notices.rs` and the file in `xtask/src/package.rs`. Updating a crate that is already listed needs the same check.

## Test an update locally

A build with the `update-verification` feature reads `http://127.0.0.1:45931/latest` instead of GitHub when the `BUTTERCAP_UPDATE_VERIFICATION` environment variable is set. It expects the ZIP and its signature under `/download/v<version>/`. It also uses its own pipe, so an installed ButterCap can stay open. Never distribute such a build.

The package that the fixture offers needs:

- A `ButterCap.exe` whose version resource equals the offered version. Change the workspace version in a disposable checkout and build the package there. Renaming an existing ZIP isn't enough, because the updater refuses the mismatch.
- A version newer than the running build and a complete file list for that build's layout.
- Release metadata with the real size and SHA-256 digest, and a signature from `tools/sign-update.ps1`.

Sign a test package only if it is fit to be installed anywhere, because every copy of ButterCap trusts this key. Keep test packages and their signatures private.
