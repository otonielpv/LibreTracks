# LibreTracks User Manual

LibreTracks is designed for music directors, playback engineers, and performers who need a reliable desktop multitrack rig for live shows. The app keeps editing non-destructive and separates the audio engine from the React UI, so arranging, saving, and performing a song does not depend on modifying the original audio.

> Live tip: prepare the show in advance, save the session, and rehearse jumps with the same output device you will use on stage.

## 1. Introduction

LibreTracks lets you import audio, organize it on a timeline, and trigger musical jumps between sections during playback.

Why it is safe for live use:

- Editing is non-destructive. Original audio files are not rewritten when you move or split clips.
- The desktop runtime keeps the audio engine decoupled from the UI layer.
- Transport behavior such as `Immediate`, `At next marker`, and `After X bars` is resolved by Rust transport logic instead of improvised UI timing.

## 2. Audio Setup

### Open `Settings`

1. Open `Settings` from the side panel, or with `Ctrl+,` (`Cmd+,` on a Mac).
2. In the audio panel, choose the correct `Audio device`.
3. Check the output before rehearsal and before the show.

If `Audio device` is left on `System Default`, LibreTracks follows the operating system default output. For live work, using a dedicated audio interface is usually safer.

On Windows, if an installed ASIO driver closes the program while it is being checked, LibreTracks hides it from the list and shows it under `Blocked audio drivers`, with the reason. If you update or reinstall that driver, press `Try again`.

![Audio settings](../screenshots/Configuracion-Audio.gif)

### Configure hardware outputs

Enable the hardware channels you want to use in `Settings > Audio`. Each track can route to `Master`, to `Monitor` or directly to mono and stereo-pair `Ext. Out` hardware outputs from the track header.

In the same tab, `Master output` and `Monitor output` choose the physical pair of each one. On automatic, the Master uses the first two enabled channels and the Monitor the next two.

Typical stage use:

- Send stems and musical playback to `Master`.
- Route click, count-ins, spoken cues, or guide tracks directly to an external cue output.
- Keep cue outputs independent from the Master fader.

![Track audio routing](../screenshots/Track-Audio-Route.png)

### Use the built-in `Metronome`

Enable `Metronome` from the top bar when you need a reliable click without importing a separate audio file. Choose the metronome output in settings and adjust `Metronome volume` before rehearsal so it sits correctly in the cue mix.

![Metronome button](../screenshots/Activate-Click.png)

![Metronome settings](../screenshots/Click-Config.png)

### Connect MIDI hardware

In `Settings`, choose a `MIDI input device`, such as a pedalboard, pad controller, or keyboard. Use `Refresh MIDI devices` if you connected the controller after opening LibreTracks.

Open `MIDI Learn` to assign hardware notes or CC messages to live controls. Useful mappings include `Play`, `Stop`, `Vamp`, marker jump modes, song jump triggers, song transition mode, and bar-count controls.

![MIDI settings](../screenshots/Midi-Config.gif)

If a selected MIDI device is unplugged, the top bar shows `MIDI controller disconnected`. You don't need to do anything: LibreTracks reconnects it by itself as soon as you plug it back in, and the MIDI tab refreshes its lists on its own.

### MIDI on iPhone, iPad and Android

The `MIDI` and `MIDI Learn` tabs work the same on a phone or tablet: choose an input for your pedal or controller, an output for your MIDI tracks, and teach the controls with `Learn`.

What you can connect:

- **USB**: any class-compliant controller, pedalboard or MIDI interface. On iPhone and iPad, use the camera adapter (Lightning) or plug it straight into USB-C. On Android, use an OTG cable or adapter. No permission is needed.
- **Bluetooth LE**: wireless pedals and controllers (WIDI, CME, M-VAVE, AirTurn…). In the `MIDI` tab, tap `Search Bluetooth devices`. On iPhone and iPad this opens the system Bluetooth MIDI panel; on Android, LibreTracks searches for about 10 seconds and lists what it finds. The device then appears in the input and output lists like a USB one. Android asks for the Bluetooth permission the first time; if you refuse, USB MIDI keeps working.
- **Other apps on the same device**: turn on `Publish LibreTracks virtual MIDI port`. Synths, lyrics or lighting apps on the same phone or tablet see a `LibreTracks` MIDI device: they receive what your MIDI tracks send to `LibreTracks Out`, and what they send to `LibreTracks In` can trigger your MIDI Learn mappings.
- **Wi-Fi, iPhone and iPad only**: turn on `Network MIDI session` and, on the Mac, open `Audio MIDI Setup` → `Window` → `Show MIDI Studio` → `Network`, where your device appears. iOS asks for local network access the first time.

In the background:

- **Android**: a pedal can start the show even with the screen off or another app open. To save battery, turn off `Keep MIDI active in the background`: the MIDI input then closes while LibreTracks is in the background and stopped, and reopens when you come back.
- **iPhone and iPad**: iOS suspends apps that are paused in the background, so a pedal can start playback while LibreTracks is on screen or already playing, not from the lock screen while stopped.
- When LibreTracks goes to the background while stopped, it sends `All Notes Off` to its MIDI outputs so nothing keeps ringing on the receiving device.

## 3. Project Organization

### Navigation and Cover Images

The menu button next to the brand in the top bar hides or restores Library, Settings and Network navigation on desktop and mobile. The preference is remembered on the device.

When creating a song from a library folder, LibreTracks searches that folder and its subfolders for images, prioritizing names such as `cover`, `album`, `portada`, `front` and `folder`. You can also use `Choose cover image…` and `Remove cover image` in the song options or under `Setlist → Edit → Song`. JPG, PNG and WebP files up to 8 MB are supported; a thumbnail is stored to preserve waveform height on mobile. Covers are saved with the project and travel in song and session exports, even without audio.

### `Library`

Use `Library` as the preparation area for show assets.

1. Open `Library`.
2. Click `Import audio`.
3. Select one or more audio files.
4. Drag those assets to the timeline when you are ready to arrange.

![Library import](../screenshots/Library-Assets-Import.gif)

`Create virtual folder` lets you group assets by set, scene, section, or instrumentation without moving the original source files. A practical approach is to use one virtual folder per song or show block. You can create it from the `No Folder` section.

![Library folders](../screenshots/Assets-Folder.gif)

### `Audio track` vs `Folder track`

- `Audio track` is where clips live and play back.
- `Folder track` organizes and controls child tracks as a group.

Use `Folder track` when you want to group stems, such as drums, band tracks, choir, or auxiliary playback. Use `Audio track` when you need a lane that actually contains clips.

![Tracks and folders](../screenshots/Tracks-Folder.gif)

### Song templates: every stem in its place

A template keeps tracks, folders, colours and routing. Besides creating
sessions, it creates **songs** and **organises the audio you drop**: drop
`Way Maker - EG 1.wav`, `Way Maker - Keys.wav`… into a song and each one lands
in its folder (Guitars, Keys…) by its name.

1. In `Settings` › `General`, pick `Template for new songs`. `Band (built in)`
   has Click, Guide, Drums, Percussion & loops, Bass, Electric guitars,
   Acoustic guitars, FX, Pads, Strings, Keys and Vocals, each group with its
   own colour and the names commercial multitracks use in English and Spanish
   (EG, AG, Keys, BGV, FX…).
2. Click `+ New song`: it comes with that layout. The arrow next to it
   (`New song from template`) lets you pick another template, or
   `No template`, for that song only.
3. Drop the stems into the song. A notice counts how many were organised and
   how many had no rule; `Undo` (or `Ctrl+Z`) takes the whole drop back.

Audio that matches nothing is placed as usual. With no template picked,
everything works exactly as before.

**Matching rules.** Right-click a track or folder › `Matching rules…`: the
words, separated by commas, that send an audio file there. Whole words are
compared, ignoring accents and case (`ag` does not match `stage`), and the
name the batch shares and the song name do not count. When two rules match,
the longer one wins (`electric guitar` over `guitar`) and, on a tie, the track
that comes first. On a **track**, the first stem goes to it and the next one
makes a sibling track; on a **folder**, each stem makes a track inside it. To
keep your changes, `File` › `Save as template…`.

> The built-in template sends Click and Guide to the master. If your in-ears
> use another output, change their routing and save your own template.

**Each song's tracks** (`Settings` › `General`) decides what the second song
does:

- `Shared between songs`: every song uses the same tracks; song 2 fills the
  lanes of song 1.
- `One folder per song`: each song has a folder with its name and its tracks
  inside.
- `Separate per song`: each song has its own copy of the tracks at the root.

## 4. Basic Editing (Timeline)

LibreTracks keeps the timeline direct and performance-oriented.

### Add and move clips

- Drag assets from `Library` to the timeline.
- On an empty session, dropping from `Library` automatically creates the first `Audio track`.
- Move a clip by dragging it to a new timeline position.

### Duplicate clips

- Right-click the clip.
- Choose `Duplicate`.

This is useful for loops, repeated hits, and support parts that return later in the song.

![Duplicate clips](../screenshots/DuplicateTrack.png)

### Clip volume

Right-click the clip (long-press on mobile) and choose `Clip volume`. It raises or lowers just that clip, up to +20 dB, without touching the track's fader. The fader opens without blocking the app: with the music playing you move it and hear it at once, and letting go saves it. The waveform is drawn at that volume. With several selected it changes them all in a single undo step. When it is not at 0 dB, the clip shows its volume in the corner.

To change the volume of the whole song at a point, use the `Song volume` action of an automation cue.

### Split clips

1. Move the cursor or playhead to the split point.
2. Right-click the clip.
3. Choose `Split At Cursor`.

This is the fastest way to adjust the arrangement without touching the original WAV.

### Use `Snap to Grid`

Keep `Snap to Grid` enabled when you want clips, cursor moves, and edits to land on musical divisions. Disable it only when you need to place something freely outside the grid. To skip snapping for a single drag without turning the magnet off, hold **`Shift`** while dragging: it works for clips, markers, the playhead, trims and the tempo and key lane points. Phones and tablets have no `Shift`: tap the magnet to turn snapping off while you place something freely, and type the tempo when you want it exact.

Next to the magnet is the **Grid** button (the grid icon), which decides where clips snap when you move, trim or split them:

- **Adaptive** (`Widest`, `Wide`, `Medium`, `Narrow`, `Narrowest`): the step follows the zoom; zoomed in it reaches eighths or sixteenths. `Medium` is the classic one.
- **Fixed** (`8 Bars` … `1/32`): always the same step, whatever the zoom.
- **Triplets**: the step becomes triplets.

Clips are **tied to the tempo**: they land on the song's real grid even when the tempo or time signature changes midway. The choice is remembered and applies in every view (DAW, Setlist…). Grid lines are more visible than before; to make them softer or stronger, use `Grid line intensity` in Settings.

![Snap to Grid button](../screenshots/Snap-To-Grid-Button.png)

## 5. Live Control: Navigation and Jumps

### `Sections/Songs`

Sections define a song on the timeline.

Create sections from the timeline header:

1. Select the region that will become the song.
2. Right-click the region.
3. Choose `Create song from selection`.

Once created, you can rename or delete the song region.

![Create a section/song](../screenshots/Create-Region.png)

### `Markers`

Create markers from the ruler:

1. Right-click the ruler.
2. Choose `Create Marker`.
3. Rename the marker if needed.

LibreTracks can display markers with a numeric prefix such as `1. Intro`. In the current desktop build, the `0-9` shortcuts follow the order of the sections in the current song: `1` targets the first section, `2` the second, and so on; `0` is the tenth. Cues are not counted.

![Create a marker](../screenshots/Create-Marker.gif)

### Custom voice guide announcements

Besides the built-in instructions (“Build”, “All In”…), you can add your own, in your own voice:

1. Record the instruction as a WAV named after what it says, with underscores: `build_up_strong.wav`.
2. In the `Voice guide` panel, press `Open announcements folder` and copy the file there. The voice pack's `cues` folder works too: any WAV whose name is not a built-in one counts.
3. Press `Refresh list`.
4. Create a marker (or change a marker's type) and pick `Custom announcements ▸` > `Build up strong`.

The announcement plays once at the marker, like any cue, and is also rendered in exports that include the voice guide. The user folder lives in the app data and survives LibreTracks updates. If you remove the file, the marker keeps its name but stays silent.

### `Time Signature Change`

You can change the time signature on the timeline:

1. Right-click the timeline header.
2. Choose `Create Meter Marker`.
3. Select the new meter using a format such as `4/4`, `3/6`, or `4/8`.

![Create a meter change marker](../screenshots/Change-Time-Signature.png)

### Pitch and tempo

Changing a song's pitch or tempo automatically enables warp to keep pitch and speed independent. An unchanged song does not enable warp; restoring both the original pitch and tempo turns it off again. Turn off `Automatic warp` in Settings to show the manual warp control and use varispeed when changing pitch. Changing this preference does not modify existing songs.

### Tempo lane (tempo automation)

Like Ableton's tempo envelope: raise or lower the tempo anywhere in a song and the audio changes speed from there, without changing its pitch.

1. Right-click the track column (on a track or in the empty space below) and choose `Add tempo track`. A `Tempo` track appears at the top. To remove it, press its `×` or right-click it > `Hide tempo lane`. In the Setlist view (Edit → Lanes) the tempo track is always there, at the top.
2. **Add a point:** double-click the curve, or right-click > `Add tempo point here`. With `Snap` on the point lands on the grid; with `Shift`, where you click.
3. **Change the tempo:** drag the point up or down (it moves in whole BPM; hold `Shift` for fine control). To type an exact tempo: right-click the point > `Change BPM…` (with a finger, tap the point), or right-click the lane > `Add point with tempo…`. While dragging you see the BPM and the percentage of the recorded speed. On release, the audio, the click, the voice guide and the timeline follow the new tempo.
4. **Move it:** drag it sideways, within its song (it snaps to the grid unless you hold `Shift`).
5. **Ramp:** right-click the point > `Ramp to the next point`. The tempo glides up or down to the next point.
6. **Time signature change:** right-click the lane > `Time signature change here…`. Time signature changes show at the bottom of the lane.

The square at the start of each song is its starting tempo. Filled points change the audio speed. Hollow ones are markers that only describe the recorded tempo (for example, the song analysis ones) and do not change it; dragging one turns it into a speed point. `Go back to the previous speed` turns the point back into a describing marker and the audio returns to its previous pace. There is no curve outside songs: audio is only stretched inside them. Every change undoes in one step.

In the Setlist view, `Edit` → `Song` has a **Tempo and key changes** section: the song's tempo points (type the BPM and press Enter) and its key changes (`−` / `+`), with `…` for the other options, plus the `Add tempo change` and `Add transposition` buttons, which ask where to put it: where one of the song's sections starts, or at a bar you type (no need to move the cursor). It is the handy way to do it on a phone, which has no lanes. The `Key` section's `Add key change` button works the same way: pick the section or bar, then the key.

### Import an Ableton (`.als`) or Reaper (`.rpp`) project

Drag the `.als` onto the timeline (or use `Import Reaper/Ableton`). It comes in as one song with its tracks and clips, plus:

- **Markers (Locators)** → sections, with their names.
- The master's **tempo automation** → points on the **tempo lane**, with its steps and ramps. Clips and markers land on the same second as in Ableton.
  - If the Ableton tracks are **warped** (they follow the tempo), the song comes in with warp and **speed points**: the audio speeds up and slows down just like in Ableton.
  - If they are **unwarped** (they play as recorded), the points only move the grid, click and voice guide to the recording's tempo; the audio is not stretched.
- **Time signature changes** from the master's automation → time signature changes (for example, a bridge in 3/4).

It works with projects from Live 8 to Live 12. Afterwards you can edit everything on the tempo lane as usual.

### Two tempo functions, kept apart

- **The ruler's BPM markers** are the click and grid tempo. Right-click the ruler, `Tempo & meter` section → **`Click and grid tempo from here…`**: the grid, click and voice guide move; **the audio never changes**, even if the song has warp. Use it to make the click follow a recording with tempo changes.
- **The tempo track** changes the audio speed: it speeds up or slows down from each point without changing pitch. Each point also leaves its BPM marker on the ruler, so the click and grid follow the audio's new tempo.

### Song details (tempo, time signature and key)

When a new song without a key is loaded, LibreTracks asks for its **tempo**, **time signature** and **key** (12 major and 12 minor). The key tells where transposing starts from. You can `Save`, `Analyze automatically` (the “Analyze song” tool) or choose `Not now`, and tick “Don't ask again”. To open it any time: right-click the song → `Song details…`.

### Cutting tracks in the DAW view

To remove an extra bit or align a track: select the clip (or several), put the playhead where you want to cut and press **`S`** (or right-click → `Split At Cursor`). Select the leftover piece, delete it, and drag the rest into place. With `Snap` on, the playhead and clips align to the grid; turn it off to cut anywhere.

You can also **trim by dragging**: move the mouse to a clip's left or right edge (the cursor turns into ↔) and drag it to shorten or lengthen the clip, without cutting.

### Key lane (transpose by semitones)

Like the tempo lane, but for pitch: raise or lower the key from any point (for example, the last chorus a whole step up) without changing the speed.

1. Right-click the track column → `Add key track` (in Setlist, the `Add key track` button in the lanes bar). A lilac `Key` track appears at the top, above the tempo one.
2. **Add a change:** double-click the lane at the height you want, or right-click → `Key change here` and pick the semitones (−2 to +2 directly, or `Other…` up to ±12).
3. **From a section:** right-click the section marker (the chorus, say) → `Key from this section`.
4. **Change it:** drag the point up or down one semitone at a time (you see the semitones and the key that will sound). Drag it sideways to move it.
5. **Remove it:** right-click the point → `Remove this key change`.

A change holds until the next point or the end of the song, and sounds the same in every view. Changing the whole song's transpose shifts its pitch changes with it. Arrangements keep each section's pitch: move the chorus and its pitch goes with it.

### `Jump` modes

Configure global jump behavior from `Jump`:

- `Immediate`: jump instantly.
- `At next marker`: wait for the next section boundary and jump there.
- `After X bars`: quantize the jump so it happens after the configured number of bars.

This lets you react in real time if the band extends a chorus, skips a bridge, or needs to repeat a section.

![Marker jump settings](../screenshots/Marker-Jump-Modes.png)

### `Vamp`

Use `Vamp` to keep playback in a musical loop when the band or stage action needs more time. `Vamp Mode` can repeat the current `Section` (sections are delimited by markers) or a fixed number of `Bars`. Press `Vamp` again to leave the loop.

To make a section vamp by itself, right-click its marker and choose `Vamp this section automatically` (or add the `Vamp` action to an automation cue). The loop starts when the song gets there; press `Vamp` when it is time to move on.

Leaving Vamp does not change transposition or warp settings. With warp enabled, keep `T` enabled on instruments that should follow the song's key changes and disabled on click/guide tracks that should keep their original pitch. Disabling `T` does not disable warp: those tracks still follow the shared tempo.

![Vamp settings](../screenshots/Vamp-Config.png)

### Song jumps and transitions

Use `Song Jump` controls when the session contains multiple song regions and you need to move to another area during playback. The trigger can be immediate, after a configured number of bars, or at the end of the current song/region.

`Song Transition` controls how the current song moves to the next one:

- `Clean cut`: switches directly.
- `Fade out`: fades current playback before the jump.

![Song jump settings](../screenshots/Song-Jump-Config.png)

### Song arrangements

An arrangement changes a song's form without building jumps: two more choruses at the end, drop the bridge, repeat the verse. The arrangement is written on the timeline as it is (repeat the verse and you see the verse twice), and the songs after it move along on their own.

1. **Mark the song's sections** (Intro, Verse, Chorus…) in the ruler's section row, as usual. At least two are needed. Cue markers (Build, Drums In…) do not split sections: they travel with the section they sit in.
2. Right-click the song and choose `Arrangement` (in the compact view, from the song menu).
3. Press `Save as original`. LibreTracks keeps the song as it is, so you can build any arrangement and go back to the original whenever you want. If a marker does not fall on the first beat of a bar, it warns you and offers `Snap to bar`.
4. **Build the arrangement**: the song's sections are at the top. Click one to add it at the end, or drag it onto the strip below to insert it where you drop it. On the strip, drag blocks to reorder them, `Delete` removes the selected block and `Ctrl+D` duplicates it.
5. Press `Apply`. The timeline shows the result and the following songs line up behind it, on their bar.

In Setlist view, when editing sections or arrangements, the ruler above the waveform uses the song's global bar numbering and shows beats and subdivisions as you zoom in. You can drag the playhead across the whole waveform, including across section boundaries. With `Snap to Grid` enabled, it snaps to the nearest visible division (bar, beat, or subdivision); turn it off to move freely. Automatic playhead following moves the view only while Playback is running. The arrangement editor also supports zoom: use `Ctrl` + mouse wheel or a trackpad zoom gesture on desktop, and the `+`/`−` buttons in the mobile editor.

You can keep several arrangements of the same song (`New`, `Rename`, `Delete`) and switch between them from the picker. The first choice in the picker is always `Original`: pick it and press `Apply` to put the song back the way it was (the arrangements are kept). The original cannot be deleted or renamed; changing its blocks creates a new arrangement from it. If you saved it wrong (a marker was missing, a section was in the wrong place), fix the song on the timeline and use `Save the original again`.

With an arrangement applied, the song shows `⇄ Sunday` (the arrangement's name) on the ruler, in the compact view, the live view and the remote, and the ruler lightly shades the sections that are repeats.

**Editing a song with an arrangement.** Track volume, mute, pan and outputs change as always. To move, trim or add clips or markers, LibreTracks asks first: `This song has an arrangement. Edit the original?`. `Edit original` goes back to the original (the arrangement is kept), you edit what you need and, when you press `Apply` again, the arrangement is built on the edited song. If you removed a section an arrangement used, it tells you which arrangements it was removed from.

**On phones and tablets** the editor takes the whole screen: the blocks are a vertical list. Drag by the handle on the right to reorder, swipe left to remove (with `Undo` for a few seconds), long-press for `Duplicate` or `Remove`, and use the `+` button to add sections.

Arrangements travel in song packages (`.ltpkg`) and session packages (`.ltset`). If you open the session with an older version of LibreTracks, you will see the arrangement written on the timeline and it will sound the same, but saving from that version loses the arrangement's original.

### Live scenes

A scene is a mix state you engage and release by hand: for example, bringing the instruments down while someone talks to the audience and bringing them back afterwards. Releasing it puts the mix back exactly as it was before.

**Create a scene.** Open `File > Mix scenes…` (on a phone, the `File` sheet of the side rail; in the Setlist view, the mixer's `Scenes` button). No automation track is needed. `+ Bring the band down (except vocals)` creates the typical scene: every track of the song except those named voz, voc, vox, click, guía or guide, −12 dB, with a 2 second ramp.

Each scene is a list of **rules** that read as a sentence: which tracks, except which, and what changes.

- **Which tracks:** `Every track of the song` (the one under the playhead), `Folder` (the tracks inside a folder with that name), `Name contains` (comma-separated words; case and accents are ignored, so "vox" finds "BGVox") or one specific `Track`.
- **Except:** zero or more selectors taken away.
- **What changes:** volume (`± dB` over each track's level, or `Set %`), pan, mute and solo.

Song, folder and name rules work in **any song** of the session. Below the rules you see which tracks the scene touches in the current song. Each scene's number (1, 2, 3…) is its order; change it with the arrows.

**Engage and release.** The live view, the Setlist mixer and the compact view have one button per scene: tap it to engage (it lights up) and again to release. On a phone the scenes fold into a single `Scenes` button (in Setlist, next to `Waveform`/`Mixer`, `Lyrics` and `Edit`; in Live, in the markers header; in the compact view, in its bar), which opens the list and lights up while a scene is engaged. With a MIDI controller there are two ways. `Settings > MIDI Learn > Scenes` has three rows per scene: `toggle` (one button engages and releases), `engage` and `release` (if you prefer one button to bring the music down and another to bring it back); press `Learn` on the row, then the controller's button. It works from any view, the DAW included. The same view has `Scene 1` to `Scene 8`, which follow the editor's order and work in any session. The other way is Map mode: turn it on, tap the scene's button in Live, Setlist or the compact view and press the controller's button. The controller LED follows the scene even when it is engaged from the screen or by automation. An automation cue can also `Engage`, `Toggle` or `Release` a scene.

**While it is engaged:**

- If you move a track's fader, mute or solo by hand (on screen or on the controller), that track leaves the scene: when you release it, the track stays where you left it.
- When playback moves on to the next song, the scene stays engaged and moves with it: the tracks of the song that ended go back to their level and the new song's tracks come down with the ramp. Rules naming a specific track do not move.
- Stopping, playing again or jumping within the song does not release it.
- Saving (also on close and on export) writes the mix from **before** the scene: you will not reopen the session with the music down.

Scenes travel with the session (`.ltset`) and with session templates. In a template, folder rules are especially handy: "Folder Instruments, −12 dB" works in every session created from it. Rules naming a specific track do not travel with a template, because the template does not keep those tracks.

### Cue library

The cue library keeps MIDI clips and automation cues on your computer so you can reuse them in any song. Open it with the `Cues` button in the side bar. A cue carries no session ids: it refers to tracks by name and to sections by type ("the second Chorus"), so it works across different songs.

**Coming from Ableton.** Drag the `.als` session or loose `.alc` clips onto the `Cues` panel. LibreTracks reads the MIDI tracks of the Arrangement and infers rules from the locators: a clip next to a "Chorus" locator will be placed at every Chorus. Review the summary, press `Add to library`, then use `Apply to the whole setlist` on the pack. Standard `.mid` files work too. Live Packs (`.alp`) are a closed Ableton format and cannot be read: open them in Ableton and drag their clips or the session.

**My own cues.** Right-click a MIDI clip or a cue on the timeline and choose `Save to cue library`. With several selected they are saved as one pack. From the song menu, `Save this song's cues as a pack...` infers the rules per section and opens them in the editor for review: anchor (section, start or end), occurrence (every one, the nth or the last) and offset in beats or bars. `Export as .ltcues` creates a file you can move to another computer or a tablet and drag or import there with `Import...`.

**Placing and applying.** Drag an item from the panel onto a MIDI lane (it goes to that track) or the automation lane; anywhere else it lands at the instant you drop it. `Apply cues...` (song menu, File menu, or the pack button) shows a preview per song: how many cues will be placed, which are replaced and which are kept because you edited them by hand. A song with no section markers is flagged separately: analyze it or add markers by hand. Everything a pack places undoes in one step, and applying again does not overwrite what you changed by hand.

**Automations.** A pack can carry mutes, mix scenes and jumps. If a track in the pack is named differently in your song, the `Assign` step lets you pick one (its name is remembered) or skip that action. Sections and songs that do not exist can only be skipped; nothing is touched until you decide.

Lyrics in ProPresenter, FreeShow, Holyrics and OpenLP also travel over the network without MIDI; the MIDI cues in the library are for those who prefer those programs' MIDI module, lighting or any other equipment.

## Setlist View

The Setlist view is the view for playing live if you come from Playback or Prime: your songs in a row on top, the chosen song with its sections over the waveform in the middle and the mixer below. It is the same session you see in the DAW, looked at differently: what you change here shows in the other views and the other way round.

Open it from the view switcher or with `Tab`, which cycles DAW, Setlist, Compact and Live (`Shift+Tab` goes backwards). In `Settings > Shortcuts` you can give `Open Setlist view` a key of its own; it ships unbound.

### If you come from Playback or Prime

| In Playback / Prime | In LibreTracks |
| --- | --- |
| Song list on top | A row of song cards. Tap one to show it; with everything stopped, it is also cued. |
| Tap a song to play it | Double tap or `▶` on the card. If another one is playing, the jump follows the song transition (the button between two cards). |
| Section map over the waveform | The song map: one block per section, at its real width. |
| Tap a section to jump | Stopped, one tap. Playing, double tap: the jump waits for the moment your jump mode sets and the block blinks yellow; tap it again to cancel. |
| Live ReOrder from the keyboard | `←` `→` move a cursor over the sections and `Enter` jumps to the marked one. `↑` `↓` change song and `Esc` clears the cursor. Number keys `1`-`9` still jump straight there. |
| Looping a section | `Vamp`. The repeating stretch is framed over the waveform with a «Looping» badge. |
| The song's mixer | The mixer below, with the tracks of the song you are looking at and its master. The `Scenes` button opens the mix scenes. |
| Editing the song | `Edit`: settings, sections, arrangement, tracks, lanes, automation, MIDI and video. `Done` goes back to playing. |

### Songs

- **Choose**: tap a card. The map, the waveform and the mixer switch to that song. With the transport stopped, it is also cued to start from its beginning.
- **Play**: double tap or `▶`. With a card focused, `Enter` does the same.
- **Transition**: the button between two cards chooses how one song moves to the next (cut or fade) and whether the vamp holds between songs.
- **Reorder**: drag the card. The whole song moves, with its audio, markers and tempo.
- **Menu** (right-click, or long-press on mobile): the same song menu as in the DAW, with `Open in the DAW` first to go to the song framed on the timeline.

### Medleys

A medley is several songs that play **straight through**: inside the medley, "Pause at song end" and the vamp between songs do not stop; after the last one everything works as usual.

1. Right-click a song → **Create medley…** (in the DAW, the Setlist view or the compact view). It opens with that song and the next one.
2. **Songs**: add more with "Add song" and order them with ↑ ↓. When the medley is created they are placed back to back in that order, where the first one was.
3. **Sections**: each song's "Whole song" button shows its sections; switch off the ones you do not want (for example, keep only chorus and bridge). They are saved as a "Medley: name" arrangement: the original is never lost and you can go back to it from the arrangement editor.
4. **Keys**:
   - *Each song in its own key*: nothing is transposed.
   - *All in the first song's key*: each song is transposed the least it takes (or stays in its relative minor/major).
   - *Smooth link*: each song comes in on the same key, a fifth or a fourth above where the previous one ended (the Camelot-wheel neighbours DJs use), moving it as little as possible.
   - *Staircase*: each song comes in a half or whole step above the previous one, so the medley keeps lifting.
   Next to each song you see the result, e.g. `A → G (-2)`. The song needs its key set (menu → "Song details…").
5. **Tempo**: each song at its own, all at the first song's or all at a tempo you type. Each song **starts** at that tempo (the audio changes speed, not pitch).
6. **Join the songs** removes the silence between them.

It is all one undo step. Medley songs show a "Medley: name" tag in the Setlist and compact views. On a phone the assistant turns to portrait while it is open. From the menu of any of them: **Edit medley** (reopens the assistant with its songs) or **Undo medley** (they stop playing straight through; their sections, keys and tempos stay).

### Crossfade between medley songs

Inside a medley, the next song can start **while the previous one is still ending**, so both play at once and fade across (equal-power curve, no dip in level).

1. Right-click a medley song → **Overlap with next: N s** (0.5 to 30 s, never more than half of either song). Use **Apply to the whole medley** to set every join at once.
2. The window shows on the ruler as a shaded band. The songs after it move earlier by N seconds; it is one undo step. **Remove the overlap** puts them back.
3. Everything follows the incoming song inside the window: click, voice guide, markers, MIDI, cues and lyrics. The outgoing song only contributes its audio and its master fade. A jump or "next song" inside the window lands on the incoming song and silences the outgoing one.
4. You get a heads-up (never a block) if the tempos differ by more than 8%, if outgoing markers fall in the window, or if the window is longer than the outgoing song's last section.
5. **Render audio** sounds the same as live.
6. **Shape of the crossfade.** By default both songs fade with an equal-power curve and cross halfway. In a join with a crossfade, open its menu in the Setlist (the link between two cards) or right-click the song in the DAW → *Crossfade* and pick a **Curve** (*Smooth*, *Linear* or *S-curve*) and a **Crossing** (*Fades out first*, *Halfway*, *Fades in first*), so that for example the outgoing song drops before the other comes in. The ruler shows the real curves. *Linear* dips the volume slightly at the centre. Changing the shape is one undo step; removing the crossfade removes its shape.
7. On phones and tablets the overlap is reduced automatically to save CPU; change it in Settings → Playback → *Crossfade on low-end devices*.

**Older versions:** a session with crossfades opens in a previous version without error and plays gapless (no overlap). If it is saved there, LibreTracks restores the crossfades the next time it opens it, from the `.ltcrossfade.json` file next to the session, and tells you how many; if songs were moved in between, it lists the joins that could not be restored. Keep that file with the session when copying it.

### The song map

Each block is a section, with its colour and bar count. The playing block fills as it goes and the next one is marked. Cues show as labels at the bottom of the waveform and key changes as a lilac mark. Right-clicking a block opens the DAW's section menu, and the arrangement picker sits over the waveform.

### MIDI controller

Turn on Map mode (`Ctrl+M`), tap the control on screen and press the controller button. In the Setlist view you can map each card's `▶` (jump to song N), each block of the map (jump to section N, the same as in Live) and the mixer faders.

### On phones and tablets

On a phone, like Playback on an iPhone, the waveform and the mixer take turns under the songs: switch with the `Waveform` and `Mixer` buttons. On tablets and computers all three show at once; on medium screens the mixer can fold away to give the waveform the height.

## 6. Export Songs And Packages

You can export a song after creating it as a region. The export includes the song configuration so it can be reused in future sessions.

1. Create a song from the selected region.
2. Right-click the created region.
3. Click `Export Song`.

![Export song](../screenshots/Export-Song.png)

### Render song or session audio

To send each musician their rehearsal track (the drummer gets everything but the drums, the guitarist everything but the guitars):

1. Right-click the song (on a phone, long-press the song and open the selection bar's menu; in the compact view, the column menu).
2. Choose `Render audio…`.
3. Tick the tracks that go in. Folders have their own checkbox to tick or clear all their tracks at once.
4. Choose the output:
   - `Mix (one file)`: every ticked track in a single WAV.
   - `Separate tracks (.zip)`: one WAV per track, all aligned from the start of the song, inside a `.zip`.
5. Set the format (16/24/32-bit WAV), sample rate, stereo or mono, and optionally:
   - `Apply the mix`: each track and folder's volume and pan and the song volume, as heard in playback. Unchecked, every track comes out at 0 dB, centred.
   - `Apply the automations`: the render sounds like the song played with its automations: it follows the jumps, applies volume, pan, mute, solo and scene changes, and switches the click, voice guide and pad when the cues say so. Only the song's own cues count: a jump to another song is ignored and a jump back with no run limit plays once. The pad goes into the mix, or into its own file with separate tracks. Not available when rendering the whole session.
   - `Normalize`: puts each file's peak at -0.3 dB.
   - `Include the metronome` / `Include the voice guide`: with your current settings. With separate tracks they come out as their own files.
6. Press `Render` and choose where to save it.

The render follows the song's transposition and warp, and ignores mute and solo: what you tick is what you get. Playback can keep running while it renders.

To render the session, choose `File` > `Render session audio…` (on mobile, open the file menu). Choose the whole timeline in one file or each song separately in a ZIP. You can also change the range from a song's render dialog. Separate tracks work in both cases; when rendering each song separately, the ZIP contains each song's tracks.

Tracks are grouped by song, with separate groups for shared tracks and tracks outside songs. `Remove click / guide` clears tracks identified by their name or folder name; use `Include click / guide` to select them again. The app metronome and voice guide checkboxes are independent of these tracks.

For stereo exports, adjust the tracks, metronome and voice guide pans independently. The tracks pan is applied after the mixer pan without changing it. Pan controls do not apply to mono exports.

Each rendered range is limited to three hours. For longer sessions, export each song separately as long as each song is within that limit.

### Working as a team: reference version

It lets two people work at the same time: one builds the multitracks, the other programs MIDI, lights or automation. The reference version is a light copy: a single WAV with the mix of each song, plus markers, tempos, lyrics, MIDI and video. With no original tracks it is small and easy to send.

**Whoever builds the multitracks:**

1. Right-click the song (or open the session menu) and choose `Export reference version…`.
2. Choose whether to include the click in the audio and press `Export`. You can cancel while it exports.
3. Send the file (`.ltpkg` for a song, `.ltset` for the whole session).

**Whoever programs the MIDI:**

1. Import the file like any package. A song (`.ltpkg`) becomes read-only inside your session, tagged `REF`, and the rest of the session edits as usual. A whole session (`.ltset`) opens fully read-only. Either way a reference strip appears at the top.
2. You can add cues, MIDI clips and automation. The reference song's audio, markers and tempos are locked; if you try to change them, the app tells you.
3. When you are done, press `Export cues…` in the strip (with several songs, pick which one). A `.ltcues` file is saved.

**How the work comes back:** whoever built the multitracks opens their original session, chooses `Apply cues…` and picks the `.ltcues`. If the pack comes from a different song than the target, the app warns you before applying.

### Import songs and packages

Use `Import song` from the top `File` section when you want to bring another LibreTracks song or session package into the current session. This is useful for building a show from prepared songs without recreating tracks and markers by hand.

### Shortcuts

- `Space`: toggle `Play` / `Pause`
- `Esc`: cancel a pending jump
- `0-9`: arm a jump to the corresponding section of the current song
- `Shift + 0-9`: arm a jump to the selected song. `1` is the first song, `2` the second, and so on; `0` is the tenth.

If you arm the wrong section, press `Esc` immediately. If there is no marker for that slot, LibreTracks reports that no marker is available for that digit.

### Compress the setlist, upload it to the cloud and import it again

`Export session` saves the whole setlist (songs, arrangements, medleys, tempos, keys and EQ) in **one compressed `.ltset` file** (a zip inside). When exporting you can **upload it to your** Dropbox, OneDrive or Google Drive account. To get it back on another computer: `Import` → **choose from what you have uploaded** (or open the `.ltset` from disk).

If you ask for several uploads or downloads in a row, they run one after another and the notice says how many are waiting. `Cancel` stops only the one in progress.

Google Drive only lets LibreTracks see what the app itself uploads. If you uploaded songs yourself from the Drive website, open the cloud panel on a computer and press **Add files from my Drive**: choose them once in Google's window and they show in the list. They must be in the `LibreTracks/Songs` folder of your Drive (`Sessions` for sessions, `Templates` for templates).

### Clean up session data

`Settings` → `Storage` → **Clean up session data** shows the library audio no song uses (nor anything undo could bring back) and how much space it takes. `Delete unused audio…` shows the list and asks before deleting. That makes the session lighter to export or upload. Right above, `Clear cache` empties the decoded-audio cache.

## Video

LibreTracks can project videos (lyrics, backgrounds, clips) in sync with the audio on a second display: a projector or a TV. Audio is the master: the video follows the transport, jumps, vamps and warp, never the other way round.

> On Windows and macOS (12 or later) it works out of the box: the app brings what it needs. On Linux you need `libmpv` installed (package `libmpv2` or `mpv-libs` depending on the distribution). On iPhone, iPad and Android too: see [Video on iPhone, iPad and Android](#video-on-iphone-ipad-and-android).

### Adding video

1. Drag a video (`.mp4`, `.mov`, `.mkv`, `.webm`…) from your file browser onto the timeline or the library. Dropped on an audio track, a video track is created next to it.
2. A video clip moves, trims, splits, duplicates and deletes like an audio clip, and has fade in/out and its own fit (right click).
   In Setlist view, open `Edit → Video` to edit clips on the song waveform: drag the body to move it, the edges to trim, and the top handles to adjust fades. Use the duplicate button beside a clip; its menu keeps the other actions.
3. If the video has sound, LibreTracks asks whether to **extract it as an audio track**: it goes on a new track right below, lined up with the video. You can tick "Remember my choice", and do it later with right click → `Extract audio`.

### Setting up the display

The first time you add a video the **wizard** opens: pick the display (each one shows its number so you can tell them apart), check the test pattern shows on the projector, choose fit and idle screen and, optionally, calibrate. Nothing is saved until you press `Done`.

Everything can be changed later in `Settings → Video`: display, fullscreen or window, fit (contain, cover, stretch), idle screen (black or an image), what to show when stopped, and hardware decoding. With a single monitor you can use window mode meanwhile.

**Double-click the video** to switch from fullscreen to a window you can move and resize, and double-click again to go back. In fullscreen the video stays in front of everything, notifications included; to let other windows come in front, turn off `Fullscreen always in front` in `Settings → Video`.

The video window only opens when the session has some video. While it does, a camera icon shows in the top bar: click it to hide the window or show it again. Closing the video window switches the output off, and the same icon switches it back on.

The badge in the top bar tells which display the video is on and warns when it is disconnected. Plug it back and the picture returns by itself.

### Calibrating the delay

Projectors and TVs show the picture a little late. In `Settings → Video → Calibrate…`, with the metronome on and playing, the output flashes on every beat: move the compensation until flash and click line up. You can also tap 10 times when you see the flash and 10 when you hear the click, and apply the suggested compensation.

### Live control

| Action | Shortcut | Also via |
| --- | --- | --- |
| Video: black (and back) | `B` | MIDI learn, remote `Black` button |
| Video: fade to black | unassigned | MIDI learn |
| Video: show idle screen | unassigned | MIDI learn |
| Video: output on/off | unassigned | MIDI learn |

Black stops nothing: the video keeps in sync underneath and comes back already in place. While it is on, the badge shows **VIDEO BLACKED OUT**. It is not saved: restarting the app starts with the picture. Shortcuts are changed in `Settings → Shortcuts`.

### Recommended formats

- **H.264 in `.mp4`** with one keyframe per second (1 s GOP). Jumps and vamps are instant.
- With keyframes far apart (more than 2 s) LibreTracks flags the video in the library: jumps into the middle of such a video can take a moment. To re-export it with ffmpeg: `ffmpeg -i input.mp4 -c:v libx264 -g 30 -keyint_min 30 -c:a copy output.mp4` (for 30 fps).
- HEVC, ProRes and VP9 work; 4K needs a machine with hardware decoding.

### Packages with video

When exporting a song (`.ltpkg`) or the session (`.ltset`) with videos, the dialog says how many there are and their size, with the `Include the videos in the package` box:

- Ticked: the videos travel inside the package (including library videos not on the timeline) and open on another machine without relinking.
- Unticked, or in Light mode: the videos do not travel; on another machine they show as missing files to relink.
- When uploading the session to the cloud and the videos exceed 500 MB, the box starts unticked.

Importing a package with videos on Android or iOS first asks whether to bring them, with their size and the free space left (see the next section).

### Video on iPhone, iPad and Android

The phone or tablet drives the audio **and** the video: the projector shows only the video, full screen, and the phone keeps LibreTracks on its screen, like the video window on a computer.

**Connecting the projector**

| Device | What you need |
| --- | --- |
| iPhone 15 or later, iPad with USB-C | USB-C to HDMI cable |
| iPhone with Lightning (up to the 14) | Apple Lightning Digital AV adapter + HDMI cable |
| iPhone or iPad without a cable | AirPlay to an Apple TV or a compatible TV, with `Screen Mirroring` (experimental: see below) |
| Android | A phone with video output over USB-C (DisplayPort) and a USB-C to HDMI cable |

- **Android: not every phone outputs video.** Mid- and high-end Samsung phones, Pixel 8 or later, most recent tablets and some Motorola and Xiaomi usually do. If no display shows up when you plug the cable in, your phone does not have that output and no app can add it.
- **Samsung:** DeX may open when you plug in. Turn it off (or choose "Mirror") so LibreTracks sees the display.
- **AirPlay is experimental:** its delay depends on the Wi-Fi and can drift during a show. Calibrate on site (`Settings → Video → Calibrate…`) and prefer the cable for a live show.

**What happens by itself:** placing the first video on the timeline opens a two-step wizard: connect the projector (after 20 seconds without a display it tells you what to check) and check that you see the test pattern. By default the video goes to **the first external display** that shows up; in `Settings → Video` you can pin one if you have a cable and AirPlay at once.

**No video, the idle screen.** With the output on and a projector connected, LibreTracks takes it even when the session has no video and shows the idle screen (black or the image chosen in `Settings → Video`): otherwise the phone would mirror its own screen and the audience would see the app. To use the projector for something else, switch the video output off.

**Locking the phone switches the projector off.** While the video output is on, LibreTracks keeps the phone from locking by itself. If you lock it with the button (or switch apps), the system stops sending the picture: the audio keeps playing, the indicator at the top says **Projector off**, and on unlocking the picture comes back already in sync.

**Indicator and black:** the top bar has two icons: the output's state (tap it to see the display, the players and any warning) and **one-tap black**, usable only while the output shows something.

**Getting the videos onto the phone**

- **`.ltset` / `.ltpkg` packages and the cloud:** if they carry videos, LibreTracks asks "Import the videos too", with their size and the free space. It starts ticked if they fit leaving 1 GB free; if they do not fit, it cannot be ticked. Without them the session sounds the same, the clips are kept and do not show as missing files. Downloading a big session from the cloud on mobile data asks first: Wi-Fi is better.
- **From the device itself:** `Add video from the device` in a video track's menu, in the tracks `+` menu or in the library. The video is **copied** into the session folder (so it travels with it), after telling you its size.
- A video the phone cannot decode (ProRes on Android, or 10-bit HEVC on a basic phone) shows as **Not playable on this device**: it is not removed.

**Editing on the timeline and in Setlist view:** like audio clips on a phone: tap a clip to select it, then drag it (or its edges, or the fade handles). In `Edit → Video`, use the duplicate button beside a clip and its menu for the other actions. Extracting a video's audio can only be done on a computer.

**Low-end phones:** some phones have a single video decoder. The indicator then says "One player": section jumps may freeze the picture for an instant, but the audio is not affected.

## 7. Mobile Remote Control

LibreTracks desktop can publish a web remote surface for transport and mixer control.

### Connect a phone or tablet

1. Open `Remote` from the side navigation in the desktop app.
2. In `Connect mobile remote`, scan the QR code or open one of the displayed URLs:
   - `URL by IP`
   - `URL by hostname (.local)`, under `More options`
3. Confirm the desktop and mobile device are on the same local network. Internet is not needed: a router without a connection or the mixer's Wi-Fi works.
   If the `.local` URL does not open (some Android devices do not understand it), use the IP URL.
   If the computer is on several networks (cable and Wi-Fi, for example), the panel lists them all: choose the one the phone is on and the QR code changes.
4. The first time, tap on the phone what you want to see (singer, drummer, everything...). It remembers it for next time.

![Remote connection panel](../screenshots/Remote.png)

### Use the remote during rehearsal/show

- Use transport controls (`Play`, `Pause`, `Stop`) from the phone.
- Use the `Layouts` button to choose what each device shows (singer, drummer, director, mixer...), save your own in LibreTracks and hand them out with the QR code in the `Remote` panel.
- Arm and cancel jumps from the remote when you need to adapt sections live.
- Enable `Vamp`, adjust marker/song jumps, and select song transition mode from the remote.
- Switch to `Mixer` to adjust volume, pan, mute, and solo per track without touching the desktop.

![Remote mixer view](../screenshots/Remote_Mixer.png)

> Live workflow suggestion: keep the desktop operator focused on timeline/arrangement and assign cue or mix adjustments to a second person using the remote.

### Network sessions between LibreTracks devices

`Network session` connects another LibreTracks installation to a host; it is
separate from the `Remote` web controller. Guests can choose DAW, Setlist,
Compact or Live without changing the host's view.

| Role | Actions on the host |
| --- | --- |
| Viewer | Read songs, sections, lyrics, mix and video status. Selecting a song to inspect it does not cue it. |
| Controller | Viewer access plus transport, jumps (including next section and next cue), vamp, song order, transitions, pause at song end, vamp between songs, fade-stop duration and live video output controls. |
| Editor | Controller access plus mix, metronome, voice guide, installed pads, meter measurement mode, and editing songs, sections, arrangements, clips, MIDI and automation. Includes delete, undo and redo. |

Unavailable controls are disabled and update when the host changes the role or
the connection drops. The host also validates every command. Black, fade to
black and video output toggles operate on the host; guests follow its status.

Language and timeline navigation/playhead-follow preferences are saved only on
the guest device. Authorized playback settings are saved on the host and applied
to its engine. Click sound, voice-guide and pad changes do not overwrite unrelated
settings or audio routes.

Importing, exporting, analysis/rendering, saving the project, managing files or
installing pads must be done on the host. Its audio devices, MIDI ports, folders,
auxiliary routes and display setup cannot be reconfigured from the guest.

## AI Assistant

LibreTracks can let an AI (Claude Code, Claude Desktop, Cursor) prepare your sets for you: create songs, mark sections, set tempo and key, write lyrics and chords, and place MIDI cues. It uses the same actions you have in the app, so everything it does shows up on screen and every change is one step you can undo.

### Turn it on

1. Open **Settings > AI assistant** and turn it on. It is off by default and only listens on your own computer.
2. Choose what the AI may do: **Read only**, **Control** (play, jump) or **Edit**. Tool sets such as Cues or Transport can be switched off one by one. Transport is off until you turn it on.
3. Copy the connection for your client from the same panel:
   - **Claude Code**: paste the command in a terminal.
   - **Cursor and others**: paste the JSON in the client settings.
   - **Claude Desktop**: use the stdio bridge. Put the path of `libretracks-mcp-bridge` (installed next to LibreTracks) in the `command` field of the JSON shown. LibreTracks must be open.

### What it can and cannot do

- It can: read the session, create and order songs, import stems from the library folders, mark sections, set tempo and key, edit track volume, pan and EQ, write lyrics and chords, and place MIDI and automation cues.
- It can also use the cloud accounts you already connected (Google Drive, OneDrive, Dropbox): see your songs, sessions and templates, download them, upload them updating the file that was there instead of duplicating it, and delete one, which goes to that service's trash. If what it uploads has videos and would update a file, it asks first whether to include them.
- And export to the allowed folders: a song (`.ltpkg`), the whole session (`.ltset`), a reference version, a template, a cue pack (`.ltcues`) or rendered audio (WAV, FLAC or MP3, with the tracks you say). It does not replace an existing file unless you ask, and it never replaces one with rendered audio.
- It cannot: delete the files on your computer, read folders you did not allow, see your passwords or sign in to other services for you. While the music is playing it cannot edit (unless you allow it), so a live set is safe.
- The access token is like a password to your session. LibreTracks never shows it on screen and only copies it when you ask. **Regenerate** disconnects everyone.

### If something goes wrong

- **Pause AI** (the pill at the bottom of the screen) stops every call at once.
- **Undo** reverts the AI's last change. The activity log in the same panel lists everything it did.

### Examples

- "Open the Sunday session and list the songs."
- "Create a session with these five songs from my stems folder and order them like this."
- "Mark sections, tempo and key of each song."
- "Put the lyrics and chords of this text on the second song."
- "Get the song 'Santo' from my Drive, fix the chorus lyrics and upload it again."
- "Upload the whole session to my Drive."
- "Make me an MP3 of each song without the drums and with the click."
- "Place a ProPresenter next-slide cue at the start of every section."

## 8. Troubleshooting

### Linux: blank white screen on launch

On some Linux setups (NVIDIA drivers, immutable distros such as Bazzite, Fedora Silverblue or SteamOS, and certain Wayland compositors) the window may open blank without painting the interface. This is a known issue in the WebKitGTK web engine the app uses, not a LibreTracks bug.

LibreTracks already applies the recommended mitigation automatically at startup, so in most cases you don't need to do anything: just update to the latest version.

- If you'd rather keep accelerated rendering (because your machine paints fine without the mitigation), set the environment variable `LIBRETRACKS_KEEP_DMABUF=1` before opening the app.
- On immutable distros, install the **AppImage** or use a `distrobox` container instead of layering the `.rpm` onto the base system.
