//! Typed catalogue field decoders.
use norte_types::SupportedParam;
use serde::{Deserialize, Deserializer};

/// The catalogue format has two historical spellings. The SDK, not the host,
/// decides what every other spelling means. Stream one entry at a time.
pub(super) fn persisted_params<'de, D: serde::Deserializer<'de>>(
    source: D,
) -> Result<Vec<SupportedParam>, D::Error> {
    struct Parameter(SupportedParam);
    impl<'de> Deserialize<'de> for Parameter {
        fn deserialize<D: serde::Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
            let text = std::borrow::Cow::<str>::deserialize(source)?;
            let value = match text.as_ref() {
                "max_tokens" => SupportedParam::MaxOutputTokens,
                "stop" => SupportedParam::StopSequences,
                name => SupportedParam::deserialize(
                    serde::de::value::StrDeserializer::<D::Error>::new(name),
                )?,
            };
            Ok(Self(value))
        }
    }
    Vec::<Parameter>::deserialize(source)
        .map(|params| params.into_iter().map(|param| param.0).collect())
}

/// Reads a list, dropping null elements and tolerating a null list.
///
/// It is generic over the element so the enums use it too: a modality list and
/// an environment-key list are the same shape, and the difference between them
/// is the type the elements deserialize into. An element the type does not know
/// is still an error — which is the whole reason these are enums, and a typo in
/// a file has to be caught where the file is read.
pub(super) fn list_or_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let values = Option::<Vec<Option<T>>>::deserialize(deserializer)?;
    Ok(values.unwrap_or_default().into_iter().flatten().collect())
}
