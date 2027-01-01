# Third-Party Notices

LibreTracks is licensed under the **GNU Affero General Public License, version 3
or later (AGPL-3.0-or-later)**. See [LICENSE](./LICENSE) for the full text.

The distributed applications include, link against, or bundle the third-party
components listed below. Each remains under its own license; this file collects
the required notices, attributions, and source-availability offers. Full license
texts for the non-MIT components live in [`licenses/`](./licenses/).

---

## Bundled / linked native components

These ship inside the desktop application (`.app` / `.exe` / `.deb` / `.rpm` /
`.AppImage`) or are linked into the native audio engine.

### JUCE 8.0.4
- **License:** GNU AGPLv3 (used under JUCE's open-source licensing option).
- **Copyright:** © Raw Material Software Limited.
- **Source:** https://github.com/juce-framework/JUCE (tag `8.0.4`)
- **Modules used:** `juce_core`, `juce_audio_basics`, `juce_audio_devices`.
- **Notes:** LibreTracks uses JUCE under the AGPLv3 grant, which is why the
  combined work is distributed under AGPL-3.0-or-later. The JUCE splash screen
  and usage reporting are disabled, as permitted under the AGPLv3 option.
- **Desktop builds only.** The mobile builds do not contain JUCE: iOS uses its
  own CoreAudio/RemoteIO device backend and Android uses Oboe, both built with
  `LT_ENGINE_USE_JUCE=OFF` (verified in CI). JUCE contributed only the audio
  device layer, so nothing else in the engine depends on it.

### Bungee 2.4.24
- **License:** Mozilla Public License 2.0 (MPL-2.0) — see
  [`licenses/MPL-2.0.txt`](./licenses/MPL-2.0.txt).
- **Copyright:** © Parabola Research Limited.
- **Source:** https://github.com/bungee-audio-stretch/bungee (release `v2.4.24`)
- **Notes:** Used as an unmodified prebuilt library. No changes were made to
  Bungee's own source files; per MPL-2.0, were any made, they would be published
  under MPL-2.0.

### FFmpeg 7.1.1 (libavformat, libavcodec, libavutil, libswresample)
- **License:** GNU LGPL-2.1-or-later — see
  [`licenses/LGPL-2.1.txt`](./licenses/LGPL-2.1.txt) (which references
  [`licenses/GPL-2.0.txt`](./licenses/GPL-2.0.txt)).
- **Copyright:** © the FFmpeg developers.
- **Source:** https://ffmpeg.org/releases/ffmpeg-7.1.1.tar.xz
- **Notes:** LibreTracks builds a **minimal, decoder-only, LGPL** FFmpeg — built
  WITHOUT `--enable-gpl` and without any GPL/nonfree external codec libraries
  (no x264/x265/libvpx/SVT-AV1/etc.). The exact, unmodified configuration is in
  [`scripts/build-ffmpeg-universal.sh`](./scripts/build-ffmpeg-universal.sh).
  FFmpeg is dynamically linked, so it can be replaced by the user (LGPL §6).

### libsndfile
- **License:** GNU LGPL-2.1-or-later — see
  [`licenses/LGPL-2.1.txt`](./licenses/LGPL-2.1.txt).
- **Copyright:** © Erik de Castro Lopo and contributors.
- **Source:** https://github.com/libsndfile/libsndfile
- **Notes:** Built without external libraries (`ENABLE_EXTERNAL_LIBS=OFF`).
  Because LibreTracks' own source is published under AGPLv3, the LGPL
  relinking requirement is satisfied: the complete corresponding source needed
  to rebuild and relink the engine is available (see the source offer below).

### r8brain-free-src
- **License:** MIT.
- **Copyright:** © Aleksey Vaneev.
- **Source:** https://github.com/avaneev/r8brain-free-src

### dr_libs (dr_mp3 / dr_wav / dr_flac)
- **License:** Public domain (Unlicense) or MIT-0, at your option.
- **Copyright:** David Reid.
- **Source:** https://github.com/mackron/dr_libs

### nlohmann/json 3.11.3
- **License:** MIT.
- **Copyright:** © Niels Lohmann.
- **Source:** https://github.com/nlohmann/json

### signalsmith-dsp 1.7.3 (filters only)
- **License:** MIT.
- **Copyright:** © 2021 Geraint Luff / Signalsmith Audio Ltd.
- **Source:** https://github.com/Signalsmith-Audio/dsp
- Vendored in `native/audio-engine-v2/vendor/signalsmith-dsp/` (`filters.h`,
  `fft.h`, `common.h`, `perf.h` and `LICENSE.txt`); biquads of the per-track EQ
  and the FFT of its spectrum analyzer.

### mpv / libmpv (video output, Windows desktop build)
- **License:** GNU GPL-2.0-or-later as built (the build enables mpv's GPL
  features), distributed here under **GPL-3.0-or-later**, which combines with
  LibreTracks' AGPL-3.0-or-later under section 13 of both licenses — see
  [`licenses/GPL-3.0.txt`](./licenses/GPL-3.0.txt) and
  [`licenses/GPL-2.0.txt`](./licenses/GPL-2.0.txt).
- **Copyright:** © the mpv developers and the authors of the libraries it is
  built with.
- **Binary:** `libmpv-2.dll` from the prebuilt
  [mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake)
  release `20261110` (`mpv-dev-x86_64-20261110-git-a61f6c3abd.7z`, mpv commit
  `a61f6c3abd`), pinned by SHA-256 in
  [`scripts/libmpv-fetch.mjs`](./scripts/libmpv-fetch.mjs).
- **What it contains:** mpv plus a static FFmpeg (`N-128718-gb2b543c07`) and the
  libraries listed in that release's build recipe (libplacebo, libass, FreeType,
  HarfBuzz, FriBidi, Rubber Band, libbluray, libdvdnav, LuaJIT, MuJS, uchardet,
  lcms2, zimg, libarchive, libcurl, shaderc, SPIRV-Cross, Vulkan headers, among
  others), each under its own license (GPL, LGPL, BSD, MIT, zlib, ISC or
  Apache-2.0). Its FFmpeg is linked statically and exports no symbols, so it is
  fully separate from the LGPL FFmpeg the audio engine uses.
- **Loaded at run time.** LibreTracks does not link libmpv: it loads it with
  `LoadLibrary` when video output is used, and works without it.
- **Other platforms:** Linux uses the system's libmpv (a recommended package,
  not bundled); macOS bundles its own build (next entry). Mobile builds do not
  include mpv.

### mpv / libmpv (video output, macOS build)
- **License:** GNU LGPL-2.1-or-later as built: mpv configured with
  `-Dgpl=false` and FFmpeg without `--enable-gpl` — see
  [`licenses/`](./licenses/).
- **Binary:** `libmpv.2.dylib` (universal x86_64 + arm64, macOS 12.0) in
  `LibreTracks.app/Contents/Frameworks`, built from source by
  [`scripts/libmpv-macos.sh`](./scripts/libmpv-macos.sh), which pins every
  component by version and SHA-256: mpv 0.40.0 (with a small patch that leaves
  out its Swift-only macOS integration, documented in the script), FFmpeg
  7.1.1 (LGPL), libplacebo 7.349.0 (LGPL-2.1), libass 0.17.3 (ISC), FreeType
  2.13.3 (FreeType License), HarfBuzz 10.4.0 (MIT) and FriBidi 1.0.16
  (LGPL-2.1).
- **What it contains:** those libraries linked statically into the one dylib,
  which exports only the `mpv_*` API — separate from the LGPL FFmpeg dylibs the
  audio engine uses.
- **Loaded at run time,** like on Windows: without it the app works and video
  output reports itself unavailable.

### AndroidX Media3 1.5.1 (video output, Android build)
- **License:** Apache License 2.0.
- **Source:** https://github.com/androidx/media
- **Modules:** `media3-exoplayer` and `media3-ui`, from Google's Maven
  repository, compiled into the Android app. They play the video clips on an
  external display through the system's hardware decoders; their audio
  renderer is disabled. The iOS build uses AVFoundation, part of the system.

---

## Application shell & frontend

### Tauri (and tao / wry)
- **License:** MIT or Apache-2.0, at your option.
- **Copyright:** © Tauri Programme within The Commons Conservancy.
- **Source:** https://github.com/tauri-apps/tauri

### Rust crates
The Rust workspace depends on many crates, predominantly under MIT and/or
Apache-2.0 (some BSD). The authoritative, version-exact list is generated from
the build; regenerate it with a license scanner, e.g.:

```
cargo install cargo-about
cargo about generate about.hbs > licenses/RUST-DEPENDENCIES.html
```

### npm packages
The JavaScript/TypeScript dependencies are predominantly MIT/Apache-2.0/ISC/BSD.
Regenerate the exact list with:

```
npx license-checker --production --summary
```

---

## Fonts

### Inter
- **License:** SIL Open Font License 1.1 (OFL-1.1) — see
  [`licenses/OFL-1.1.txt`](./licenses/OFL-1.1.txt).
- **Copyright:** © The Inter Project Authors (https://github.com/rsms/inter).

### Space Grotesk
- **License:** SIL Open Font License 1.1 (OFL-1.1) — see
  [`licenses/OFL-1.1.txt`](./licenses/OFL-1.1.txt).
- **Copyright:** © Florian Karsten (https://github.com/floriankarsten/space-grotesk).

---

## Written offer for source (LGPL and GPL components)

The complete corresponding source code for the LGPL-licensed libraries
distributed with LibreTracks — **FFmpeg** and **libsndfile** — is available from
their upstream projects at the exact versions linked above. LibreTracks ships
these libraries unmodified; the scripts used to fetch and build them are part of
this repository ([`scripts/build-ffmpeg-universal.sh`](./scripts/build-ffmpeg-universal.sh)
and the engine's CMake configuration). Because the FFmpeg libraries are linked
dynamically, an end user may rebuild them from that source and substitute their
own copy.

On **mobile** these libraries are linked statically, because those builds ship a
single binary rather than loadable libraries. iOS links both FFmpeg and
libsndfile; Android links libsndfile only and is built without FFmpeg
(`LT_ENGINE_USE_FFMPEG=OFF`), decoding through libsndfile and the bundled
`dr_libs`. The relinking right in LGPL section 6 is satisfied by the same
publication: the complete corresponding source of LibreTracks is public, so
anyone can rebuild the application against their own copy of either library. The
build script for the iOS FFmpeg is in this repository
([`scripts/build-ffmpeg-ios.sh`](./scripts/build-ffmpeg-ios.sh)), alongside the
engine's CMake configuration.

### mpv on macOS (LGPL)

The macOS `libmpv.2.dylib` is built from the sources pinned in
[`scripts/libmpv-macos.sh`](./scripts/libmpv-macos.sh); that script is the
complete recipe, and running it rebuilds the library. Because it is loaded at
run time, a user may replace it with their own build of the same API.

### mpv (GPL)

The Windows build distributes `libmpv-2.dll` in object-code form. Its
Corresponding Source is the mpv source at commit `a61f6c3abd` together with the
sources of every library it statically contains, at the exact revisions pinned
by the build recipe of the mpv-winbuild-cmake release `20261110`
(https://github.com/shinchiro/mpv-winbuild-cmake, tag `20261110`). For at least
three years from the last release of LibreTracks that ships this binary, the
LibreTracks maintainers will provide that complete Corresponding Source to
anyone who requests it through the project's public repository, at no charge
beyond the cost of physically performing the distribution.

The complete corresponding source for LibreTracks itself (an AGPL-3.0 work) is
published at the project's public repository.

## ProPresenter file format

`packages/shared/src/charts/proPresenterFile.ts` writes ProPresenter
presentations with the field numbers of
[ProPresenter7-Proto](https://github.com/greyshirtguy/ProPresenter7-Proto)
(© 2023 greyshirtguy) and a slide template adapted from
[pco-song-checker](https://github.com/De-Fontein/pco-song-checker)
(© 2026 Baptistengemeente de Fontein), both under the MIT License:

> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

## Distribution through application stores

An application store's terms impose restrictions on downloaders that the AGPL
would otherwise forbid downstream. The copyright holder grants an additional
permission under AGPL section 7 to cover exactly that case; the text and its
scope are in [LICENSE-EXCEPTIONS.md](./LICENSE-EXCEPTIONS.md). It applies to the
binary distributed through the store and changes nothing about the source.
