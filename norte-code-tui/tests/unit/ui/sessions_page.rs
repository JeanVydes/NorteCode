//! The sessions page: attach, rename and delete from the keyboard.

use crossterm::event::Event;
use ratatui::layout::Rect;
use terminalui::components::button::Button;
use terminalui::components::input::Input;
use terminalui::{InputEvent, Theme, Tree, node};

use super::{Mode, SessionsAction, SessionsPage};
use crate::ui::detail_panel::DetailPanel;

fn session(id: &str, title: Option<&str>) -> norte_code_wire::SessionSummary {
    norte_code_wire::SessionSummary {
        session_id: id.to_owned(),
        title: title.map(str::to_owned),
        provider: Some("openrouter".to_owned()),
        pinned: false,
        ..norte_code_wire::SessionSummary::default()
    }
}

fn page_with(sessions: Vec<norte_code_wire::SessionSummary>) -> SessionsPage {
    let mut page = SessionsPage::new();
    page.set_data(
        sessions,
        Some("active-one".to_string()),
        crate::session_stats::SharedUsage::default(),
    );
    page
}

#[test]
fn both_lines_of_a_session_open_the_same_session() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let mut tree = Tree::new(node(
        "sessions",
        page_with(vec![
            session("a", Some("First")),
            session("b", Some("Second")),
        ]),
    ));
    let area = Rect::new(0, 0, 100, 18);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    for row in [3, 4] {
        tree.handle_event(&InputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row,
            modifiers: KeyModifiers::NONE,
        }));
        let page = tree.find_mut::<SessionsPage>("sessions").unwrap();
        assert!(
            matches!(page.take_pending().as_slice(), [SessionsAction::Attach { session }] if session.session_id == "b")
        );
    }
}

fn key(character: char) -> crossterm::event::KeyEvent {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    crossterm::event::KeyEvent {
        code: KeyCode::Char(character),
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: crossterm::event::KeyEventState::empty(),
    }
}

fn enter() -> crossterm::event::KeyEvent {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    crossterm::event::KeyEvent {
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: crossterm::event::KeyEventState::empty(),
    }
}

fn horizontal(code: crossterm::event::KeyCode) -> crossterm::event::KeyEvent {
    use crossterm::event::{KeyEventKind, KeyModifiers};
    crossterm::event::KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: crossterm::event::KeyEventState::empty(),
    }
}

fn key_input(character: char) -> InputEvent {
    InputEvent::from(Event::Key(key(character)))
}

fn enter_input() -> InputEvent {
    InputEvent::from(Event::Key(enter()))
}

#[test]
fn the_detail_panel_tracks_the_selected_session() {
    let mut page = page_with(vec![session("a", None), session("b", Some("Second"))]);
    page.handle_listing_key(&key('j'));
    page.sync_detail();
    let panel = page
        .children
        .get(super::DETAIL_INDEX)
        .and_then(|node| node.view.as_any_ref().downcast_ref::<DetailPanel>())
        .expect("detail panel");
    assert_eq!(panel.title, "session · 2");
    assert!(
        panel
            .fields
            .iter()
            .any(|field| field.label == "title" && field.value == "Second")
    );
}

#[test]
fn new_key_asks_to_create_a_session() {
    let mut page = page_with(vec![session("a", None)]);
    page.handle_listing_key(&key('n'));
    let actions = page.take_pending();
    assert!(matches!(&actions[..], [SessionsAction::Create]));
}

#[test]
fn enter_asks_to_attach_the_selected_session() {
    let mut page = page_with(vec![session("a", None), session("b", None)]);
    page.handle_listing_key(&enter());
    let actions = page.take_pending();
    assert!(
        matches!(&actions[..], [SessionsAction::Attach { session } ] if session.session_id == "a")
    );
}

#[test]
fn enter_opens_a_session_while_arrows_expand_and_collapse_children() {
    use crossterm::event::KeyCode;

    let mut parent = session("parent", Some("Parent"));
    parent.updated_at = Some(10);
    let mut child = session("child", Some("Child"));
    child.parent_session_id = Some("parent".to_owned());
    let mut other = session("other", Some("Other"));
    other.updated_at = Some(20);
    let mut page = page_with(vec![child, other, parent]);

    assert_eq!(page.visible_rows().len(), 2, "children start collapsed");
    page.handle_listing_key(&enter());
    assert!(matches!(
        page.take_pending().as_slice(),
        [SessionsAction::Attach { session }] if session.session_id == "other"
    ));

    page.selected = 1; // parent after sorting by updated time and stable id
    page.handle_listing_key(&horizontal(KeyCode::Right));
    assert_eq!(page.visible_rows().len(), 3);
    assert_eq!(page.selected_session().unwrap().session_id, "parent");
    page.handle_listing_key(&horizontal(KeyCode::Right));
    assert_eq!(page.selected_session().unwrap().session_id, "child");
    page.handle_listing_key(&enter());
    assert!(matches!(
        page.take_pending().as_slice(),
        [SessionsAction::Attach { session }] if session.session_id == "child"
    ));
    page.handle_listing_key(&horizontal(KeyCode::Left));
    assert_eq!(page.selected_session().unwrap().session_id, "parent");
    page.handle_listing_key(&horizontal(KeyCode::Left));
    assert_eq!(page.visible_rows().len(), 2);
}

#[test]
fn ordering_cycles_through_updated_created_and_turn_count() {
    let mut older = session("older", Some("Older"));
    older.updated_at = Some(10);
    older.created_at = Some(10);
    older.turn_count = Some(4);
    let mut newer = session("newer", Some("Newer"));
    newer.updated_at = Some(30);
    newer.created_at = Some(20);
    newer.turn_count = Some(1);
    let mut busiest = session("busiest", Some("Busiest"));
    busiest.updated_at = Some(20);
    busiest.created_at = Some(30);
    busiest.turn_count = Some(9);

    let mut page = page_with(vec![older, newer, busiest]);
    let ids = |page: &SessionsPage| {
        page.visible_rows()
            .iter()
            .map(|row| page.sessions[row.index].session_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&page), ["newer", "busiest", "older"]);
    page.handle_listing_key(&key('o'));
    assert_eq!(ids(&page), ["busiest", "newer", "older"]);
    page.handle_listing_key(&key('o'));
    assert_eq!(ids(&page), ["busiest", "older", "newer"]);
}

#[test]
fn rename_collects_the_typed_title() {
    let mut tree = Tree::new(node(
        "sessions",
        page_with(vec![session("a", Some("old title"))]),
    ));
    tree.focus("sessions");
    tree.handle_event(&key_input('r'));
    assert!(tree.focus("title:input"));
    assert_eq!(tree.focused_id(), Some("title:input"));
    for character in "fresh".chars() {
        tree.handle_event(&key_input(character));
    }
    tree.handle_event(&enter_input());
    let actions = tree
        .find_mut::<SessionsPage>("sessions")
        .expect("page")
        .take_pending();
    assert!(matches!(
        &actions[..],
        [SessionsAction::Rename { title, .. }] if title == "fresh"
    ));
}

#[test]
fn rename_shows_the_original_title_in_the_dialog() {
    let mut tree = Tree::new(node(
        "sessions",
        page_with(vec![session("a", Some("original name"))]),
    ));
    tree.focus("sessions");
    tree.handle_event(&key_input('r'));

    let area = Rect::new(0, 0, 60, 20);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buf, &Theme::default());
    let sheet = &buf;
    let painted: String = (0..area.height)
        .flat_map(|y| (0..area.width).map(move |x| sheet[(x, y)].symbol().to_string()))
        .collect();
    assert!(painted.contains("original name"), "{painted}");
}

#[test]
fn reopening_rename_does_not_type_the_opening_key() {
    let mut tree = Tree::new(node(
        "sessions",
        page_with(vec![session("a", Some("first"))]),
    ));
    tree.focus("sessions");
    tree.handle_event(&key_input('r'));
    tree.focus("title:input");
    tree.handle_event(&enter_input());
    tree.find_mut::<SessionsPage>("sessions")
        .expect("page")
        .take_pending();

    tree.focus("sessions");
    tree.handle_event(&key_input('r'));
    let actions = tree
        .find_mut::<SessionsPage>("sessions")
        .expect("page")
        .take_pending();
    assert!(actions.is_empty());
    let input = tree.find::<Input>("title:input").expect("input");
    assert_eq!(input.value(), "first");
}

#[test]
fn delete_requires_confirmation_and_carries_the_session() {
    let mut tree = Tree::new(node("sessions", page_with(vec![session("doomed", None)])));
    tree.focus("sessions");
    tree.handle_event(&key_input('d'));
    assert!(tree.focus("delete_confirm"));
    assert_eq!(tree.focused_id(), Some("delete_confirm"));
    assert!(
        tree.find_mut::<SessionsPage>("sessions")
            .expect("page")
            .take_pending()
            .is_empty()
    );
    tree.handle_event(&enter_input());
    let actions = tree
        .find_mut::<SessionsPage>("sessions")
        .expect("page")
        .take_pending();
    assert!(
        matches!(&actions[..], [SessionsAction::Delete { session } ] if session.as_str() == "doomed")
    );
}

#[test]
fn the_attached_session_cannot_be_deleted() {
    let mut page = page_with(vec![session("active-one", None)]);
    page.handle_listing_key(&key('d'));
    assert!(page.take_pending().is_empty());
    assert_eq!(page.mode, Mode::Listing);
}

#[test]
fn cancelling_delete_closes_the_overlay_without_deleting() {
    let mut tree = Tree::new(node("sessions", page_with(vec![session("doomed", None)])));
    tree.focus("sessions");
    tree.handle_event(&key_input('d'));
    assert_eq!(
        tree.find::<SessionsPage>("sessions").expect("page").mode,
        Mode::ConfirmDelete {
            session: norte_code_wire::SessionKey::new("doomed")
        }
    );

    if let Some(cancel) = tree.find_mut::<Button>("delete_cancel") {
        cancel.state.pressed = true;
    }
    let actions = tree
        .find_mut::<SessionsPage>("sessions")
        .expect("page")
        .take_pending();
    assert!(actions.is_empty(), "cancel must not delete the session");
    assert_eq!(
        tree.find::<SessionsPage>("sessions").expect("page").mode,
        Mode::Listing,
        "cancel must close the delete overlay"
    );
}

#[test]
fn clicking_the_disclosure_expands_without_opening_or_paging() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let mut parent = session("parent", Some("Parent"));
    parent.updated_at = Some(500);
    let mut child = session("child", Some("Child"));
    child.parent_session_id = Some("parent".to_owned());
    let mut sessions = vec![parent, child];
    sessions.extend((0..20).map(|i| session(&format!("row-{i}"), None)));
    let mut tree = Tree::new(node("sessions", page_with(sessions)));
    let area = Rect::new(3, 2, 90, 18);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    let disclosure = InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: area.x,
        row: area.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    for expanded in [true, false] {
        tree.handle_event(&disclosure);
        let page = tree.find_mut::<SessionsPage>("sessions").unwrap();
        assert_eq!(page.expanded.contains("parent"), expanded);
        assert_eq!(page.offset, 0);
        assert!(page.take_pending().is_empty());
    }
    assert!(!tree.focusable_ids().contains(&"sessions_pager"));
    tree.handle_event(&InputEvent::Key(horizontal(
        crossterm::event::KeyCode::Right,
    )));
    let page = tree.find::<SessionsPage>("sessions").unwrap();
    assert!(page.expanded.contains("parent"));
    assert_eq!(page.offset, 0);
}

#[test]
fn narrow_session_list_owns_its_columns_and_never_bleeds_into_neighbor() {
    let canvas = Rect::new(0, 0, 80, 12);
    let viewport = Rect::new(3, 1, 34, 9);
    let mut buffer = ratatui::buffer::Buffer::empty(canvas);
    let mut tree = Tree::new(node(
        "sessions",
        page_with(vec![session("one", Some("Quarterly planning"))]),
    ));
    tree.render(viewport, &mut buffer, &Theme::default());
    assert_eq!(
        tree.find_mut::<SessionsPage>("sessions").unwrap().list_area,
        viewport
    );
    let rendered: String = (viewport.x..viewport.right())
        .map(|x| buffer[(x, 2)].symbol())
        .collect();
    assert!(rendered.contains("Quarterly planning"));
    for y in viewport.y..viewport.bottom() {
        for x in viewport.right()..canvas.right() {
            assert_eq!(buffer[(x, y)].symbol(), " ");
        }
    }
}

#[test]
fn deeply_nested_sessions_remain_reachable_without_recursive_walk() {
    let mut page = SessionsPage::new();
    let mut previous = None;
    for i in 0..2048 {
        let id = format!("s{i}");
        let mut s = session(&id, None);
        s.parent_session_id = previous.replace(id.clone());
        page.expanded.insert(id);
        page.sessions.push(s);
    }
    let rows = page.visible_rows();
    assert_eq!(rows.len(), 2048);
    assert_eq!(rows.last().unwrap().depth, 2047);
}
