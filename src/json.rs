//! JSON number formatting shared by the /info responses.

use serde::Serializer;

/// Whole floats are written without a fraction ("8", not "8.0").
pub fn whole_f64<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

#[cfg(test)]
mod tests {
    #[derive(serde::Serialize)]
    struct T {
        #[serde(serialize_with = "super::whole_f64")]
        a: f64,
        #[serde(serialize_with = "super::whole_f64")]
        b: f64,
    }

    #[test]
    fn whole_numbers() {
        assert_eq!(
            serde_json::to_string(&T { a: 8.0, b: 0.25 }).unwrap(),
            r#"{"a":8,"b":0.25}"#
        );
    }
}
