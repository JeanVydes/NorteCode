//! Bounded, local verification. Neither JSON keys nor numeric values leave the host.
use norte::domain::part::Part;
use norte_code_plugin_api::inference_policy::StructuredCheck;
use serde::de::{Deserializer, Error, MapAccess, Visitor};
use std::{collections::BTreeMap, fmt};

const MAX_PUBLIC_BYTES: usize = 8 * 1024;
pub(super) struct NumericRecord(BTreeMap<String, u64>);

impl NumericRecord {
    pub(super) fn read(message: &norte::Message) -> Option<Self> {
        let mut public = String::new();
        for part in &message.parts {
            if let Part::Text(t) = part {
                if t.text.len() > MAX_PUBLIC_BYTES.saturating_sub(public.len()) {
                    return None;
                }
                public.push_str(&t.text);
            }
        }
        let mut parser = serde_json::Deserializer::from_str(&public);
        let record = parser.deserialize_map(ThreeFields).ok()?;
        parser.end().ok()?;
        Some(record)
    }

    pub(super) fn matches(&self, rule: StructuredCheck) -> bool {
        let StructuredCheck::UnsignedSum { left, right, total } = rule;
        if [left, right, total].iter().any(|name| name.len() > 64) {
            return false;
        }
        if left == right || left == total || right == total {
            return false;
        }
        match (self.0.get(left), self.0.get(right), self.0.get(total)) {
            (Some(a), Some(b), Some(expected)) => a.checked_add(*b) == Some(*expected),
            _ => false,
        }
    }
}

struct ThreeFields;
impl<'de> Visitor<'de> for ThreeFields {
    type Value = NumericRecord;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("three distinct unsigned integer fields")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut values = BTreeMap::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.len() >= 3
                || key.is_empty()
                || key.len() > 64
                || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(M::Error::custom("invalid numeric record"));
            }
            if values.insert(key, map.next_value::<u64>()?).is_some() {
                return Err(M::Error::custom("duplicate numeric field"));
            }
        }
        if values.len() != 3 {
            return Err(M::Error::custom("incomplete numeric record"));
        }
        Ok(NumericRecord(values))
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_PUBLIC_BYTES, NumericRecord, StructuredCheck};

    #[test]
    fn structured_verification_is_exact_and_bounded() {
        let check = StructuredCheck::UnsignedSum {
            left: "a",
            right: "b",
            total: "sum",
        };
        let verifies = |s: &str| {
            NumericRecord::read(&norte::Message::assistant(s))
                .is_some_and(|record| record.matches(check))
        };
        assert!(verifies(r#"{"b":100,"sum":1350,"a":1250}"#));
        for rejected in [
            r#"{"b":100,"sum":1349,"a":1250}"#,
            r#"{"b":100,"sum":1350,"a":1250,"a":1250}"#,
            r#"{"b":100,"sum":1350,"a":1250,"extra":0}"#,
            r#"{"b":1,"sum":0,"a":18446744073709551615}"#,
            r#"{"a":1,"b":1,"sum":"2"}"#,
            r#"{"a":1,"b":1,"sum":2} trailing"#,
        ] {
            assert!(!verifies(rejected));
        }
        let minimum = r#"{"a":1,"b":1,"sum":2}"#;
        let boundary = format!(
            "{}{minimum}",
            " ".repeat(MAX_PUBLIC_BYTES.saturating_sub(minimum.len()))
        );
        assert!(verifies(&boundary));
        assert!(!verifies(&format!("{boundary} ")));
    }
}
