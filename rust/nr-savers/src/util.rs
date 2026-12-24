//! JavaScript semantics the savers share.
use serde_json::Value;

/// `value?.key` as text.
pub fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

/// `value?.key`, when it is truthy.
pub fn given<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|found| nr_jsw::truthy(found))
}

/// `value?.key || []`, for a list.
pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub fn set(value: &mut Value, key: &str, new: Value) {
    if let Some(object) = value.as_object_mut() {
        object.insert(key.to_owned(), new);
    }
}

/// `text.length`: JavaScript counts UTF-16 units.
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `value.toFixed(digits)`. A value exactly between two results goes away from zero, where Rust's
/// formatting goes to the even one.
pub fn to_fixed(value: f64, digits: u32) -> String {
    if value == 0.0 {
        return format!("{:.*}", digits as usize, 0.0);
    }
    let halves = value.abs() * f64::from(1_u32 << (digits + 1));
    if halves.fract() == 0.0 && halves % 2.0 == 1.0 {
        let scale = 10_f64.powi(digits as i32);
        let up = (value.abs() * scale + 0.5).floor() / scale;
        return format!("{:.*}", digits as usize, up.copysign(value));
    }
    format!("{value:.*}", digits as usize)
}

/// `value[key] || 0`
pub fn number_or_zero(value: &Value, key: &str) -> f64 {
    let number = given(value, key).map_or(0.0, nr_jsw::to_number);
    if number.is_nan() { 0.0 } else { number }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_fixed_rounds_halves_as_javascript() {
        // Node: 0.25.toFixed(1), 12.75.toFixed(1), 0.35.toFixed(1), 0.125.toFixed(2), ...
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(12.75, 1), "12.8");
        assert_eq!(to_fixed(0.35, 1), "0.3");
        assert_eq!(to_fixed(0.125, 2), "0.13");
        assert_eq!(to_fixed(-0.25, 1), "-0.3");
        assert_eq!(to_fixed(0.0, 1), "0.0");
    }
}
