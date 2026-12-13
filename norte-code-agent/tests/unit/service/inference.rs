//! Output constraints applied before a route can receive a request.

use super::*;
use norte::GenerationSupport;

#[test]
fn an_implicit_ceiling_never_grants_an_output_control_or_expands_a_route() {
    for support in [
        GenerationSupport::default(),
        GenerationSupport::builder().complete(true).build(),
    ] {
        let selected = GenerationCapabilities::builder()
            .max_output(100)
            .generation(support.clone())
            .build()
            .expect("ceiling without an output control");
        assert_eq!(routed_output_limit(Some(100), &selected).unwrap(), None);
        assert_eq!(routed_output_limit(Some(200), &selected).unwrap(), None);
        assert_eq!(routed_output_limit(None, &selected).unwrap(), None);
        assert!(matches!(
            routed_output_limit(Some(50), &selected),
            Err(OutputLimitUnavailable)
        ));
        let unbounded = GenerationCapabilities::builder()
            .generation(support)
            .build()
            .expect("no declared ceiling");
        assert!(matches!(
            routed_output_limit(Some(100), &unbounded),
            Err(OutputLimitUnavailable)
        ));
    }
}

#[test]
fn an_explicit_output_control_uses_the_tighter_route_ceiling() {
    let selected = GenerationCapabilities::builder()
        .max_output(100)
        .generation(
            GenerationSupport::builder()
                .supported(SupportedParam::MaxOutputTokens)
                .build(),
        )
        .build()
        .expect("adjustable output");
    for (original, expected) in [(None, 100), (Some(200), 100), (Some(50), 50)] {
        assert_eq!(
            routed_output_limit(original, &selected).unwrap(),
            Some(expected)
        );
    }
}
