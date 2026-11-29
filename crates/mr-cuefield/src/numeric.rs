//! Shared numeric helpers matching JS semantics exactly.

/// JS Math.round: half away from zero (Rust f64::round matches).
pub fn round(value: f64) -> f64 {
    round_digits(value, 3)
}

pub fn round_digits(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    let v = if value.is_finite() { value } else { 0.0 };
    (v * factor).round() / factor
}

pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.min(max).max(min)
}

pub fn clamp01(value: f64) -> f64 {
    let v = if value.is_finite() { value } else { 0.0 };
    clamp(v, 0.0, 1.0)
}

/// JS round(value + Number.EPSILON) used in planner-contracts.
pub fn round_epsilon(value: f64) -> f64 {
    ((value + f64::EPSILON) * 1000.0).round() / 1000.0
}

pub fn average(values: &[f64]) -> f64 {
    let valid: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if valid.is_empty() {
        return 0.0;
    }
    valid.iter().sum::<f64>() / valid.len() as f64
}

pub fn median(values: &[f64]) -> Option<f64> {
    let mut list: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    list.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if list.is_empty() {
        return None;
    }
    let middle = list.len() / 2;
    Some(if list.len() % 2 == 1 {
        list[middle]
    } else {
        (list[middle - 1] + list[middle]) / 2.0
    })
}

pub fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

pub fn finite_or_null(value: f64) -> Option<f64> {
    if value.is_finite() {
        Some(value)
    } else {
        None
    }
}

/// ceil(value*1000 - 1e-6)/1000
pub fn ceil_millisecond(value: f64) -> f64 {
    (value * 1000.0 - 0.000_001).ceil() / 1000.0
}

/// floor(value*1000 + 1e-6)/1000
pub fn floor_millisecond(value: f64) -> f64 {
    (value * 1000.0 + 0.000_001).floor() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_half_away_from_zero() {
        assert_eq!(round_digits(0.5, 0), 1.0);
        assert_eq!(round_digits(-0.5, 0), -1.0);
        assert_eq!(round_digits(1.2345, 3), 1.235);
        assert_eq!(round_digits(1.2344, 3), 1.234);
    }

    #[test]
    fn ms_floors() {
        assert_eq!(ceil_millisecond(1.2345), 1.235);
        assert_eq!(floor_millisecond(1.2345), 1.234);
    }
}
