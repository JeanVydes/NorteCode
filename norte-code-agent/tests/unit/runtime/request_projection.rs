use super::*;
use norte::{ToolCallPart, ToolName, ToolResultPart};
use norte_code_wire::context_projection::ContextEdit;

fn source() -> ([NodeId; 3], Vec<Message>) {
    let id = CallId::new();
    let rows = vec![
        Message::new(
            Role::Assistant,
            vec![Part::ToolCall(ToolCallPart {
                call_id: id,
                name: ToolName::new("fixture").expect("name"),
                arguments: serde_json::Value::Null,
                continuity: None,
            })],
        ),
        Message::new(
            Role::Tool,
            vec![Part::ToolResult(ToolResultPart::text(
                id,
                "sensitive source",
            ))],
        ),
        Message::user("fresh turn"),
    ];
    ([NodeId::new(), NodeId::new(), NodeId::new()], rows)
}

fn edits(ids: &[NodeId]) -> ProjectionEdits {
    ids.iter()
        .map(|node| ContextEdit {
            target: ContextPartId {
                node: *node,
                part: 0,
            },
            replacement: "bounded".into(),
        })
        .collect::<Vec<_>>()
        .try_into()
        .expect("valid bounded input")
}

#[test]
fn masks_one_correlated_result_without_changing_history_or_ids() {
    let (ids, history) = source();
    let mut request = history.clone();
    assert!(materialize(&ids, &mut request, ids[1], &edits(&ids[1..2])));
    assert_eq!(request[0], history[0]);
    assert_eq!(request[2], history[2]);
    let (before, text) = editable(&history[1].parts[0]).expect("source");
    let (after, mask) = editable(&request[1].parts[0]).expect("result");
    assert_eq!((before, text), (after, "sensitive source"));
    assert_eq!(mask, "bounded");
}

#[test]
fn missing_slot_rewind_after_head_or_duplicate_call_denies_the_whole_projection() {
    let (ids, rows) = source();
    for (head, targets) in [
        (NodeId::new(), vec![ids[1]]),
        (ids[0], vec![ids[1]]),
        (ids[2], vec![ids[1], NodeId::new()]),
    ] {
        let mut request = rows.clone();
        assert!(!materialize(&ids, &mut request, head, &edits(&targets)));
        assert_eq!(request, rows);
    }
    let mut duplicate = rows.clone();
    duplicate[2] = rows[0].clone();
    let mut request = duplicate.clone();
    assert!(!materialize(&ids, &mut request, ids[1], &edits(&ids[1..2])));
    assert_eq!(request, duplicate);
}

#[test]
fn structured_failed_and_multipart_results_are_not_editable() {
    let (ids, mut rows) = source();
    for mode in 0..3 {
        let mut protected = rows.clone();
        let Part::ToolResult(result) = &mut protected[1].parts[0] else {
            panic!("tool fixture")
        };
        match mode {
            0 => result.structured = Some(serde_json::Value::Bool(true)),
            1 => result.is_error = true,
            _ => result.parts.push(Part::text("second")),
        }
        assert!(!materialize(
            &ids,
            &mut protected,
            ids[2],
            &edits(&ids[1..2])
        ));
    }
    rows[1].role = Role::Developer;
    assert!(!materialize(&ids, &mut rows, ids[2], &edits(&ids[1..2])));
}

#[test]
fn mixed_result_row_rejects_the_whole_batch_even_when_the_part_matches() {
    let (ids, mut rows) = source();
    let (other_ids, other_rows) = source();
    rows.extend(other_rows);
    let mut nodes = ids.to_vec();
    nodes.extend(other_ids);
    let targets = [ids[1], other_ids[1]];
    let mut eligible = rows.clone();
    assert!(materialize(
        &nodes,
        &mut eligible,
        other_ids[2],
        &edits(&targets)
    ));
    for part in [0, 1] {
        let mut request = rows.clone();
        let extra = Part::ToolResult(ToolResultPart::text(CallId::new(), "another result"));
        if part == 0 {
            request[4].parts.push(extra);
        } else {
            request[4].parts.insert(0, extra);
        }
        let original = request.clone();
        let mut batch = Vec::<ContextEdit>::from(edits(&targets));
        batch[1].target.part = part;
        let plan = batch.try_into().expect("two distinct coordinates");
        assert!(!materialize(&nodes, &mut request, other_ids[2], &plan));
        assert_eq!(request, original);
    }
}
