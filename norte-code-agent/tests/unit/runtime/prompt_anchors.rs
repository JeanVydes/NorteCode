use super::{Message, PromptAnchor, Role, anchors};

#[test]
fn ignores_nonpublic_user_shapes_and_unproven_tool_results() {
    let mut mixed_or_empty = Message::user("protected");
    mixed_or_empty.parts.clear();
    let mut non_result = Message::user("not a correlated tool result");
    non_result.role = Role::Tool;
    let history = [
        Message::system("host"),
        mixed_or_empty,
        Message::user("first"),
        non_result,
        Message::user("second"),
        Message::user("third"),
    ];
    let positions = anchors(&history);
    assert_eq!(positions.get(&PromptAnchor::InitialTask), Some(&2));
    assert_eq!(positions.get(&PromptAnchor::FirstFollowUp), Some(&4));
    assert!(!positions.contains_key(&PromptAnchor::FirstToolFollowUp));
}

#[test]
fn skipped_inputs_neither_claim_nor_consume_a_milestone() {
    use norte::{CallId, ToolResultPart};
    let history = [
        Message::user("  "),
        Message::user("initial"),
        Message::tool(vec![ToolResultPart::text(CallId::new(), "done")]),
        Message::new(Role::User, vec![]),
        Message::user("\t"),
        Message::user("follow-up"),
    ];
    let positions = anchors(&history);
    assert_eq!(positions.get(&PromptAnchor::InitialTask), Some(&1));
    assert_eq!(positions.get(&PromptAnchor::FirstFollowUp), Some(&5));
    assert_eq!(positions.get(&PromptAnchor::FirstToolFollowUp), Some(&5));
}
