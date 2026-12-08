use super::ToolKind;

#[test]
fn a_tool_name_names_its_kind() {
    assert_eq!(ToolKind::of("edit"), ToolKind::Edit);
    assert_eq!(ToolKind::of("shell"), ToolKind::Shell);
    assert_eq!(ToolKind::of("bash"), ToolKind::Shell);
    assert_eq!(ToolKind::of("grep"), ToolKind::Other);
}

#[test]
fn the_kind_answers_what_the_display_asks() {
    assert!(ToolKind::Edit.is_edit());
    assert!(!ToolKind::Shell.is_edit());
    assert!(ToolKind::Shell.is_shell());
    assert!(!ToolKind::Other.is_shell());
}
