# Releasing ButterCap

ButterCap signs its Windows update ZIP with an ECDSA P-256 project key. The app contains the public key and verifies a detached 64-byte signature over the entire ZIP before installation. GitHub's SHA-256 digest is checked separately. This project signature does not give Windows Authenticode trust and does not remove SmartScreen warnings.

The private key is the non-exportable Windows CNG key `ButterCap.Release.v1` in the maintainer's Windows account. It is not part of the repository or the GitHub Actions runner. Losing this key requires users to install a new trusted build manually before they can receive updates signed by a replacement key.

## Prepare a release

1. Review the changes and version, then push a tag matching the workspace version, such as `v0.6.1`. The release workflow builds the Windows, Godot and source archives and creates a **draft** release with SHA-256 checksums and the [release notes](ReleaseNotes.md) from that tag.
2. Review the draft, its source commit and Windows ZIP. Check that the draft’s version and upgrade instructions match the tag. Download the ZIP from the draft to a trusted Windows machine that holds the ButterCap key. The commands below use a project-local release directory.

```powershell
New-Item -ItemType Directory -Force artifacts/release-review | Out-Null
gh release download v0.6.1 --repo soyjxck/buttercap --pattern 'ButterCap-0.6.1-win-x64.zip' --dir artifacts/release-review
Get-FileHash -Algorithm SHA256 artifacts/release-review/ButterCap-0.6.1-win-x64.zip
```

3. Compare the hash with the reviewed GitHub build and `SHA256SUMS.txt`. Pass the reviewed hash to the signing script. It refuses an unexpected file, changed hash or mismatched key and writes a detached `.zip.sig` file.

```powershell
$reviewedSha256 = 'paste-the-reviewed-64-character-hash'
.\tools\sign-update.ps1 -Package artifacts/release-review/ButterCap-0.6.1-win-x64.zip -ExpectedSha256 $reviewedSha256
gh release upload v0.6.1 artifacts/release-review/ButterCap-0.6.1-win-x64.zip.sig --repo soyjxck/buttercap
```

4. Confirm the ZIP and its signature are both present on the same draft release, then publish the draft. The updater only accepts stable published releases. Never publish a release as an update before uploading the signature.

Include [manual upgrade instructions](Usage.md#updates) for users of v0.5.0 and v0.6.0. The former predates the updater. The latter checks download URLs against the old mixed-case repository name. A change to the Windows package layout also requires a manual upgrade until the updater understands the new layout.
