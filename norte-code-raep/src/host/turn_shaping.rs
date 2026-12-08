//! What a user input asks the turn to look like.

use super::{AcceptedUserInput, HostError, ResponseFormatKind, decode_override, validate_override};

/// The per-turn shaping an input asks for: reasoning, response format and
/// output modalities it has already checked.
pub(crate) struct TurnShaping {
    pub(crate) reasoning: Option<norte_code_wire::Reasoning>,
    pub(crate) response_format: Option<norte_code_wire::ResponseFormat>,
}

impl TurnShaping {
    /// Rejects shaping a steer cannot carry and translates the rest.
    ///
    /// A steer reaches a request in flight, so it carries none of the per-turn
    /// shaping the other policies honor (RFC 12.4). The known override fields
    /// become the turn's own reasoning; a model change is not a per-turn
    /// concept in the service, so it is refused here. `response_format`
    /// (RFC 12.6) is carried to the service as `SendMessage.response_format`,
    /// with its shape checked by `validate_response_format_shape`.
    ///
    /// # Errors
    ///
    /// Returns an error when the input carries shaping it cannot use, or an
    /// override this host cannot honour.
    pub(crate) fn of(
        input: &AcceptedUserInput,
        queue_policy: &raep_types::QueuePolicy,
        requested_output: &[raep_types::Modality],
    ) -> Result<TurnShaping, HostError> {
        // A steer reaches a request in flight, so it carries none of the
        // per-turn shaping the other policies honor.
        if *queue_policy == raep_types::QueuePolicy::Steer
            && (input.overrides.is_some()
                || input.response_format.is_some()
                || input.metadata.is_some()
                || requested_output
                    .iter()
                    .any(|modality| modality != &raep_types::Modality::Text))
        {
            return Err(HostError::InvalidFrame(
                "steer accepts text and media only; send overrides, response_format, output parts and metadata on a regular input".to_owned(),
            ));
        }
        // Per-turn `overrides` (RFC 12.4): translate the known fields onto
        // the turn's own reasoning/budget. Model changes are not a per-turn
        // concept in the service, so a model override here is rejected.
        let (override_reasoning, override_model) = match &input.overrides {
            Some(value) => {
                let decoded = decode_override(value)?;
                validate_override(decoded.0.as_ref(), decoded.1.as_ref())?;
                decoded
            }
            None => (None, None),
        };
        if override_model.is_some() {
            return Err(HostError::InvalidFrame(
                "model override is not supported on USER_INPUT; use SESSION_CONFIGURE".to_owned(),
            ));
        }
        // `response_format` (RFC 12.6): carried to the service as
        // `SendMessage.response_format`. See `validate_response_format_shape`
        // for the shape validation and the capability check below.
        let response_format = input
            .response_format
            .clone()
            .map(|format| {
                Ok::<_, HostError>(norte_code_wire::ResponseFormat {
                    kind: match format.kind {
                        ResponseFormatKind::Text => norte_code_wire::ResponseFormatType::Text,
                        ResponseFormatKind::JsonSchema => {
                            norte_code_wire::ResponseFormatType::JsonSchema
                        }
                    },
                    schema: format.schema.clone(),
                    strict: format.strict,
                })
            })
            .transpose()?;
        Ok(TurnShaping {
            reasoning: override_reasoning,
            response_format,
        })
    }
}
