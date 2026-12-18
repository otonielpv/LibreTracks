use super::*;
use serde_json::json;

fn parse(value: Value) -> Option<CrossfadeShape> {
    shape_from_value(&value)
}

#[test]
fn round_trip_keeps_a_non_default_shape() {
    let shape = CrossfadeShape::normalized(CrossfadeCurve::Linear, 0.35).unwrap();
    let text = serde_json::to_string(&shape).unwrap();
    let back: CrossfadeShape = serde_json::from_str(&text).unwrap();
    assert_eq!(back, shape);
    assert_eq!(text, r#"{"curve":"linear","crossing":0.35}"#);
}

#[test]
fn default_shape_normalizes_to_none() {
    assert_eq!(CrossfadeShape::normalized(CrossfadeCurve::EqualPower, 0.5), None);
    assert_eq!(CrossfadeShape::normalized(CrossfadeCurve::EqualPower, f64::NAN), None);
    assert!(CrossfadeShape::normalized(CrossfadeCurve::SCurve, 0.5).is_some());
}

#[test]
fn tolerant_reading_never_fails() {
    assert_eq!(parse(json!(null)), None);
    assert_eq!(parse(json!(3)), None);
    assert_eq!(
        parse(json!({"curve": "bezier", "crossing": 0.3})),
        Some(CrossfadeShape { curve: CrossfadeCurve::EqualPower, crossing: 0.3 })
    );
    assert_eq!(
        parse(json!({"curve": "linear", "crossing": "x"})),
        Some(CrossfadeShape { curve: CrossfadeCurve::Linear, crossing: 0.5 })
    );
    assert_eq!(parse(json!({"crossing": 9})).unwrap().crossing, 0.75);
    assert_eq!(parse(json!({"crossing": -1})).unwrap().crossing, 0.25);
}

#[test]
fn engine_codes_match_the_contract() {
    assert_eq!(CrossfadeCurve::EqualPower.engine_code(), 0);
    assert_eq!(CrossfadeCurve::Linear.engine_code(), 1);
    assert_eq!(CrossfadeCurve::SCurve.engine_code(), 2);
}
