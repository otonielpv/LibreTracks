# LibreTracks workflows

General rules: look before you change (get_session_overview, get_song), use names, report what you did in the user's language, stop and ask when a name is ambiguous or a report says something did not match, and verify at the end by reading back.

## Build the set for Sunday
1. get_session_overview to see what is open (open_session or create_session if nothing).
2. create_song or import_song_package for each song; reorder_songs for the order.
3. For each song: set_tempo, set_song_key, create_section_marker for each section.
4. Check with get_session_overview and tell the user what was created.

## Prepare a song from its stems
1. create_song, then import_stems_to_song with the folder of stems; read the report of which file became which track.
2. update_track / set_track_aliases to fix names and groups; color_tracks_by_group.
3. analyze_song to propose tempo, key and sections; apply_song_analysis only with the user's approval.
4. set_track_mix for a first balance.

## Update songs in the cloud
1. list_cloud_files to see what is there.
2. For each song: open_session or download_from_cloud, wait until get_app_state says audio.ready, edit, then upload_to_cloud.
3. When it answers alreadyThere, repeat with the replaceFileId of the file you started from.

## Send material to the band
1. get_app_state until audio.ready is true.
2. render_audio for each musician with withoutTracks (their instrument) and includeClick if they want it.
3. export_reference if they use LibreTracks and only need to follow; export_session_package or upload_to_cloud with wholeSession to move the set to another device.

## Lyrics and chords
1. get_song_chart to see what exists.
2. set_song_chart for a whole text, or set_section_lyrics for one section at a time.
3. fit_chart_to_markers (first without apply, read the report, then with apply).
4. transpose_chart if the key changed.
Planning Center: search_planning_center, then import_chart_from_planning_center (the user must be signed in in the app).

## ProPresenter cues
1. list_cues and get_song to see sections.
2. place_midi_cue with dryRun true, then without it; the destination is the MIDI track that talks to ProPresenter.
3. If the answer says needsAssignment, fix the missing track or name and try again.
4. save_cue_pack_from_song to keep it for other songs; apply_cue_pack with dryRun first.

## Review and mix
1. get_song and get_energy_profile.
2. set_track_mix, set_track_eq, apply_eq_preset; upsert_mix_scene for the moments that change.
3. Listen with the user: play, jump_to_section (needs Controller and the Transport set).

## Rehearsal setlist
1. reorder_songs; set_song_loop for the parts to practise; set_voice_guide and set_metronome.
2. get_session_overview to confirm the order and durations.
