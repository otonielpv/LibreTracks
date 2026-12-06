# Translating LibreTracks

LibreTracks is translated from the web with [Weblate](https://weblate.org). You
don't need to know Git or touch any file: you sign in, pick your language and
translate string by string. Weblate sends the result to the repository.

## For translators

1. Open the LibreTracks project on Weblate
   (<https://hosted.weblate.org/engage/libretracks/>) and create an account.
2. Pick your language, or use **Start new translation** if it's not there yet.
3. Translate. Anything you leave empty shows in English in the app, so a
   partial translation is fine and useful.

There are three components:

| Component | What it covers |
|---|---|
| **App** | The whole desktop, Android and iOS interface. The big one. |
| **Remote** | The web remote you open from a phone or tablet. |
| **EQ** | The track equalizer, shared by the app and the remote. |

### Things to keep as they are

- **Placeholders** such as `{{name}}`, `{{count}}` or `{{ms}}`: the app fills
  them in. Move them where your sentence needs them, but don't translate or
  remove them. Weblate warns you if one goes missing.
- **Plurals**: strings with `{{count}}` come in forms (`one`, `other`, and
  more in some languages). Weblate shows one box per form your language needs.
- **Shortcuts and units**: `Ctrl`, `BPM`, `dB`, `ms`, `MIDI`, `LTC`, file
  extensions such as `.ltpkg`.

### Music terms

LibreTracks is used live by musicians, so prefer the words a band in your
country actually says, even when they are English loanwords (many use "click",
"cue", "vamp" as is). The glossary in Weblate collects the agreed terms per
language; if you're unsure about one, leave a comment on the string.

### Seeing your translation in the app

New strings reach the app with the next release. Your language appears on its
own in **Settings › General › Language**, written in your language.

## For maintainers

### How the code finds languages

Each surface keeps one JSON per language, named with its BCP 47 code
(`en.json`, `es.json`, `pt-BR.json`):

| Component | Files |
|---|---|
| App | `apps/desktop/src/locales/*.json` |
| Remote | `apps/remote/src/locales/*.json` |
| EQ | `packages/shared/src/eq/locales/*.json` |

They're loaded with `import.meta.glob`, so **a new file is a new language**:
no list to edit. English is the source and the fallback (empty or missing
strings show in English). Code lives in
`packages/shared/src/i18n/locales.ts`, `apps/desktop/src/shared/i18n/` and
`apps/remote/src/i18n.ts`.

Adding a string: put it in `en.json` and `es.json` of its component. Spanish is
kept complete in the repo; the rest is Weblate's job. A plural string needs
`_one`/`_other` in English and `_one`/`_many`/`_other` in Spanish: CLDR gives
Spanish a `many` form (a million and up), Weblate asks for it, and an empty
one shows as a failing check.

Weblate's other warnings on Spanish are expected: *Unchanged translation* for
words the app keeps in English (Tempo, Solo, Pads, Vamp, MIDI Learn),
*Reused translation* when two English strings share one Spanish word
("Signature" and "Time signature" are both "Compás"), and *Mismatched full
stop* for abbreviations ("c.", "Diap.").

`apps/desktop/src/shared/i18n/localeFiles.test.ts` checks every file: Spanish
has exactly the English keys, and no language adds keys or `{{placeholders}}`
the code doesn't know. A translation with a typo'd key fails CI instead of
silently not showing. It also fails when the code calls `t("some.key")` with a
key missing from `en.json`.

**Native texts** (file dialog titles and filters, opened from Rust) use the
same app files: `build.rs` embeds `apps/desktop/src/locales/*.json` and
`infra/ui_text.rs` looks keys up under `nativeDialogs.*` in the language the
frontend reports. In Rust, write `ui_text("nativeDialogs.someKey")` and add the
key to `en.json`/`es.json`; a crate test fails if the key is missing. A new
language file reaches Rust on the next build.

### Not covered by these files

- **Release notes** and the download page only exist in English and Spanish;
  other languages see the English notes (`shared/updateCheck.ts`).
- **Auto-created song and session names** ("Song 1") come from Rust
  (`state/song_edit.rs`, `default_region_name`), Spanish or English only.
- **Voice guide** recordings exist in Spanish and English only.
- **Website** (`apps/website/src/content/i18n/`) is separate and not on Weblate.
- **Error messages from Rust** reach the UI as text, Spanish or English; the
  frontend translates the known ones by pattern (`formatTransportError.ts`).
- What is still pending is listed in `docs/PENDIENTE_i18n.md`.

### Setting up Weblate (once)

Use Hosted Weblate's free plan for libre projects
(<https://hosted.weblate.org/hosting/>). Create a project, then one component
per row of the table above, all with:

- **Source code repository**: `https://github.com/otonielpv/LibreTracks.git`,
  branch `dev`.
- **Repository push URL / pull requests**: let Weblate open pull requests
  through the GitHub integration (version control: *GitHub pull request*), so
  every batch of translations is reviewed like any other change.
- **File format**: *i18next JSON file v4* (the app uses `_one`/`_other`
  plural keys).
- **File mask**: `apps/desktop/src/locales/*.json` (or the remote / EQ path).
- **Monolingual base language file**: the `en.json` next to it.
- **Template for new translations**: leave empty, so a new language starts as
  an empty file and falls back to English.
- **Language code style**: *BCP style using hyphen as a separator* (`pt-BR`,
  not `pt_BR`): the file name is the code the app shows.
- **File format parameters**: JSON indentation 2, keys not sorted (keep the
  order of `en.json`).
- **Source language**: English.
- Turn on the **Glossary** and seed it with the music terms (click, cue, vamp,
  guide, pad, section, marker, setlist).

When strings change in `en.json`, Weblate picks it up on its next pull
from `dev` (or immediately with a GitHub webhook to Weblate).
