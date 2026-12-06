use super::*;

fn p(beat: f64, bpm: f64) -> TempoPoint {
    TempoPoint { beat, bpm }
}

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() < 1e-6, "{what}: esperado {b}, obtenido {a}");
}

#[test]
fn a_constant_tempo_is_linear() {
    let map = AbletonTempoMap::new(&[p(-63_072_000.0, 120.0)], 100.0);
    assert!(map.is_constant());
    close(map.seconds_at(8.0), 4.0, "8 beats a 120");
    assert_eq!(map.describing_markers().len(), 1);
}

#[test]
fn a_step_changes_the_tempo_at_its_beat() {
    // 120 hasta el beat 16; desde ahí 60 (escalón: dos puntos en el 16).
    let map = AbletonTempoMap::new(
        &[p(-63_072_000.0, 120.0), p(16.0, 120.0), p(16.0, 60.0)],
        120.0,
    );
    close(map.seconds_at(16.0), 8.0, "16 beats a 120");
    close(map.seconds_at(20.0), 12.0, "y 4 a 60");
    let markers = map.describing_markers();
    assert_eq!(markers.len(), 2);
    close(markers[1].start_seconds, 8.0, "el cambio en el segundo 8");
    close(markers[1].bpm, 60.0, "a 60");
    assert!(!markers[1].ramp);
}

#[test]
fn a_ramp_integrates_like_ableton_and_is_split_to_keep_the_click_in_time() {
    // De 120 a 140 entre los beats 0 y 16 (lineal en beats).
    let map = AbletonTempoMap::new(&[p(0.0, 120.0), p(16.0, 140.0)], 120.0);
    let expected = 60.0 * 16.0 / 20.0 * (140.0_f64 / 120.0).ln();
    close(map.seconds_at(16.0), expected, "duración de la rampa");
    close(map.bpm_at(8.0), 130.0, "a mitad");
    let markers = map.describing_markers();
    let ramps = markers.iter().filter(|m| m.ramp).count();
    assert!(ramps >= 2, "la rampa se parte: {markers:?}");
    // Y los trozos, como rampas lineales en tiempo, suman los 16 beats.
    let mut beats = 0.0;
    for pair in markers.windows(2) {
        let duration = pair[1].start_seconds - pair[0].start_seconds;
        beats += duration * (pair[0].bpm + pair[1].bpm) / 120.0;
    }
    assert!((beats - 16.0).abs() < 0.005, "beats de la rampa: {beats}");
    close(markers.last().unwrap().bpm, 140.0, "termina a 140");
}

#[test]
fn speed_markers_live_in_the_recorded_time_and_carry_the_recorded_tempo() {
    let map = AbletonTempoMap::new(
        &[p(-63_072_000.0, 120.0), p(32.0, 120.0), p(32.0, 140.0)],
        120.0,
    );
    let markers = map.speed_markers(120.0);
    assert_eq!(markers.len(), 2);
    assert_eq!(
        markers[0].source_bpm, None,
        "el arranque lo pone el warp de la región"
    );
    close(markers[1].start_seconds, 16.0, "beat 32 grabado a 120");
    close(markers[1].bpm, 140.0, "suena a 140");
    assert_eq!(markers[1].source_bpm, Some(120.0));
}

#[test]
fn time_signatures_decode_like_ableton() {
    assert_eq!(decode_ableton_time_signature(201).as_deref(), Some("4/4"));
    assert_eq!(decode_ableton_time_signature(200).as_deref(), Some("3/4"));
    assert_eq!(decode_ableton_time_signature(302).as_deref(), Some("6/8"));
    assert_eq!(decode_ableton_time_signature(-1), None);
}
