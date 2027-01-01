# ButterCap website

The [live site](https://soyjxck.github.io/buttercap/) combines the white [Orbit layout](01-orbit.png) with the [yellow racing header](04-race-header.png) adapted from [Apex](03-apex.png). The car carries the number 60 to match the Orbit recording. [Vernier](02-vernier.png) explored a physical dial. The [ImageGen prompts](prompts.md) describe the art direction.

## What informed the design

- [LocalSend](https://localsend.org/) introduces a concrete task in a short headline. ButterCap pairs the headline with a sentence explaining what happens when you set a limit.
- [Audacity](https://www.audacityteam.org/) places its interface near the primary download. Orbit shows the actual Windows dashboard and lets visitors compare its three themes.
- [OBS Studio](https://obsproject.com/) puts platform information next to the current release. ButterCap shows Windows x64 and the version beside the download.
- [Godot](https://godotengine.org/) pairs its download with release notes. That gives users of older versions a short path to the manual upgrade instructions.

## Maintaining the site

The [static page](../../website/index.html) uses [Inter and IBM Plex Mono](../../website/assets/fonts/README.md) served locally. The three product screenshots and icon match the files in `docs/`. Refresh both sets when the interface changes. The chart uses [a real Orbit export](../../website/assets/Orbit.csv) captured at a 60 FPS cap on Windows with Direct3D 11. Its timing values illustrate that session only.

The [Website workflow](../../.github/workflows/pages.yml) publishes only `website/` from `main` to GitHub Pages. After a website change, run **Actions → Website → Run workflow** from `main`. Publishing a new release also runs the workflow. It looks up the latest stable Windows ZIP and signature, then updates the version and download links in the staged page. Keep the version label and release links in the format the workflow expects.
