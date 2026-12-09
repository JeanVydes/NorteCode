//! Structured request metadata at the telemetry JSON boundary.

use serde_json::Value;

/// Appends known fields without indexing untrusted or older persisted metadata.
/// Null represents absent metadata; malformed nonobjects are preserved for diagnosis.
pub(crate) fn extend_metadata<const N: usize>(target: &mut Value, fields: [(&str, Value); N]) {
    if target.is_null() {
        *target = Value::Object(serde_json::Map::new());
    }
    if let Some(map) = target.as_object_mut() {
        map.extend(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value)),
        );
    } else {
        tracing::warn!("refusing to replace non-object request metadata");
    }
}

/// The generation parameters a request carried, with null meaning "not sent".
#[derive(serde::Serialize)]
struct RequestParamsRow {
    temperature: Option<f32>,
    top_p: Option<f32>,
    top_k: Option<u32>,
    min_p: Option<f32>,
    top_a: Option<f32>,
    frequency_penalty: Option<f32>,
    presence_penalty: Option<f32>,
    repetition_penalty: Option<f32>,
    logit_bias: Option<std::collections::BTreeMap<String, f32>>,
    max_output_tokens: Option<u64>,
    stop_sequences: Vec<String>,
    seed: Option<u64>,
    output_schema: bool,
    logprobs: Option<u8>,
}

pub(super) fn params_value(params: &norte::GenerationParams) -> Value {
    // Explicit keys, not the serializer: every field is skip_serializing_if
    // none/empty, so the default request serialized to `{}` and the row could
    // not be audited. Nulls here mean "sent nothing", which is the answer.
    serde_json::to_value(RequestParamsRow {
        temperature: params.temperature,
        top_p: params.top_p,
        top_k: params.top_k,
        min_p: params.min_p,
        top_a: params.top_a,
        frequency_penalty: params.frequency_penalty,
        presence_penalty: params.presence_penalty,
        repetition_penalty: params.repetition_penalty,
        logit_bias: params.logit_bias.clone(),
        max_output_tokens: params.max_output_tokens,
        stop_sequences: params.stop_sequences.clone(),
        seed: params.seed,
        output_schema: params.output_schema.is_some(),
        logprobs: params.logprobs,
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extends_absent_metadata_but_does_not_destroy_malformed_metadata() {
        let mut absent = Value::Null;
        extend_metadata(&mut absent, [("chunks", Value::from(3))]);
        extend_metadata(&mut absent, [("tokens", Value::from(5))]);
        assert_eq!(absent, serde_json::json!({"chunks": 3, "tokens": 5}));
        let mut wrong_shape = serde_json::json!(["original"]);
        extend_metadata(&mut wrong_shape, [("chunks", Value::from(3))]);
        assert_eq!(wrong_shape, serde_json::json!(["original"]));
    }
}
