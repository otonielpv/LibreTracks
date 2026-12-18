//! Forma de un crossfade (plan `crossfade-shape`, paso 01): la curva y el
//! punto de cruce. Se guarda en la región ENTRANTE junto a
//! `SongRegion::crossfade_seconds`; `None` es la forma por defecto (potencia
//! igual, cruce a la mitad) y nunca se escribe `Some(defecto)`.
//!
//! La lectura es tolerante: un fichero de una versión futura (curva
//! desconocida, cruce fuera de rango, tipo raro) cae a la forma por defecto
//! en vez de impedir abrir la sesión.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub const MIN_CROSSING: f64 = 0.25;
pub const MAX_CROSSING: f64 = 0.75;
pub const DEFAULT_CROSSING: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CrossfadeCurve {
    /// Potencia igual (suave). Por defecto.
    #[default]
    EqualPower,
    Linear,
    SCurve,
}

impl CrossfadeCurve {
    /// Número que entiende el motor (0 potencia igual, 1 lineal, 2 en S).
    pub fn engine_code(self) -> i32 {
        match self {
            Self::EqualPower => 0,
            Self::Linear => 1,
            Self::SCurve => 2,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "equalPower" => Some(Self::EqualPower),
            "linear" => Some(Self::Linear),
            "sCurve" => Some(Self::SCurve),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossfadeShape {
    pub curve: CrossfadeCurve,
    pub crossing: f64,
}

impl Default for CrossfadeShape {
    fn default() -> Self {
        Self { curve: CrossfadeCurve::EqualPower, crossing: DEFAULT_CROSSING }
    }
}

impl CrossfadeShape {
    pub fn is_default(&self) -> bool {
        self.curve == CrossfadeCurve::EqualPower && (self.crossing - DEFAULT_CROSSING).abs() < 1e-9
    }

    /// Acota el cruce a [0.25, 0.75] (no finito → 0.5), lo redondea a 0,01 y
    /// devuelve `None` si queda la forma por defecto. Todo setter pasa por aquí.
    pub fn normalized(curve: CrossfadeCurve, crossing: f64) -> Option<Self> {
        let shape = Self { curve, crossing: clamp_crossing(crossing) };
        (!shape.is_default()).then_some(shape)
    }
}

fn clamp_crossing(crossing: f64) -> f64 {
    if !crossing.is_finite() {
        return DEFAULT_CROSSING;
    }
    let rounded = (crossing.clamp(MIN_CROSSING, MAX_CROSSING) * 100.0).round() / 100.0;
    rounded.clamp(MIN_CROSSING, MAX_CROSSING)
}

fn curve_from_value(value: Option<&Value>) -> CrossfadeCurve {
    value.and_then(Value::as_str).and_then(CrossfadeCurve::from_name).unwrap_or_default()
}

fn crossing_from_value(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).map_or(DEFAULT_CROSSING, clamp_crossing)
}

/// Convierte un valor JSON cualquiera en una forma; lo que no sea un objeto
/// da `None` y lo que dentro no se entienda cae al valor por defecto.
pub fn shape_from_value(value: &Value) -> Option<CrossfadeShape> {
    let object = value.as_object()?;
    CrossfadeShape::normalized(
        curve_from_value(object.get("curve")),
        crossing_from_value(object.get("crossing")),
    )
}

pub fn tolerant_shape<'de, D>(deserializer: D) -> Result<Option<CrossfadeShape>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(shape_from_value(&value))
}

impl<'de> Deserialize<'de> for CrossfadeShape {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let object = value.as_object();
        Ok(Self {
            curve: curve_from_value(object.and_then(|o| o.get("curve"))),
            crossing: crossing_from_value(object.and_then(|o| o.get("crossing"))),
        })
    }
}

#[cfg(test)]
#[path = "crossfade_shape_tests.rs"]
mod tests;
