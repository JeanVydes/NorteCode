//! Sent-message history and composer paste, copy and cut behavior.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::{InputEvent, Tree, node};

use super::{Composer, History};
use crate::attachment::ComposerAction;
use crate::clipboard::{Clipboard, ClipboardContent, ClipboardFile, ClipboardImage, FakeClipboard};
use terminalui::Theme;

#[test]
fn older_is_none_when_history_is_empty() {
    let mut history = History::default();
    assert_eq!(history.older("draft"), None);
}

#[test]
fn older_recalls_newest_first_then_older() {
    let mut history = History::default();
    history.push("first");
    history.push("second");
    assert_eq!(history.older("draft").as_deref(), Some("second"));
    assert_eq!(history.older("second").as_deref(), Some("first"));
}

#[test]
fn older_at_the_oldest_entry_stops() {
    let mut history = History::default();
    history.push("only");
    assert_eq!(history.older("draft").as_deref(), Some("only"));
    assert_eq!(history.older("only"), None);
}

#[test]
fn newer_walks_back_to_the_stashed_draft() {
    let mut history = History::default();
    history.push("first");
    history.push("second");
    assert_eq!(history.older("unsent draft").as_deref(), Some("second"));
    assert_eq!(history.older("second").as_deref(), Some("first"));
    assert_eq!(history.newer().as_deref(), Some("second"));
    assert_eq!(history.newer().as_deref(), Some("unsent draft"));
    assert_eq!(history.newer(), None);
}

#[test]
fn browsing_resets_once_the_draft_is_restored() {
    let mut history = History::default();
    history.push("entry");
    assert_eq!(history.older("draft").as_deref(), Some("entry"));
    assert_eq!(history.newer().as_deref(), Some("draft"));
    assert_eq!(history.older("draft again").as_deref(), Some("entry"));
}

#[test]
fn consecutive_duplicates_are_collapsed() {
    let mut history = History::default();
    history.push("same");
    history.push("same");
    assert_eq!(history.older("draft").as_deref(), Some("same"));
    assert_eq!(history.older("same"), None);
}

#[test]
fn push_resets_an_active_browse() {
    let mut history = History::default();
    history.push("one");
    history.push("two");
    assert_eq!(history.older("draft").as_deref(), Some("two"));
    history.push("three");
    assert_eq!(history.newer(), None);
    assert_eq!(history.older("x").as_deref(), Some("three"));
}

#[test]
fn the_composer_repaints_with_the_current_theme() {
    let dark = Theme::default();
    let other = Theme::for_ansi16();
    let clipboard: Arc<dyn Clipboard> = Arc::new(FakeClipboard::default());
    let mut tree = Tree::new(node("composer", Composer::new(&dark, clipboard)));
    let area = Rect::new(0, 0, 40, 6);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &other);
}

fn composer_tree(clipboard: Arc<dyn Clipboard>) -> Tree {
    let mut tree = Tree::new(node(
        "composer",
        Composer::new(&Theme::default(), clipboard),
    ));
    assert!(tree.focus("composer"));
    tree
}

fn press(tree: &mut Tree, code: KeyCode, modifiers: KeyModifiers) {
    tree.handle_event(&InputEvent::Key(KeyEvent::new(code, modifiers)));
}

fn type_text(tree: &mut Tree, text: &str) {
    for ch in text.chars() {
        press(tree, KeyCode::Char(ch), KeyModifiers::NONE);
    }
}

#[test]
fn shift_enter_inserts_a_newline_in_the_composer() {
    let clipboard: Arc<dyn Clipboard> = Arc::new(FakeClipboard::default());
    let mut tree = composer_tree(clipboard);
    type_text(&mut tree, "first");
    press(&mut tree, KeyCode::Enter, KeyModifiers::SHIFT);
    type_text(&mut tree, "second");
    assert_eq!(
        tree.find_mut::<Composer>("composer")
            .expect("composer")
            .text(),
        "first\nsecond"
    );
}

#[test]
fn control_j_and_control_shift_enter_insert_newlines() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    type_text(&mut tree, "one");
    press(&mut tree, KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_text(&mut tree, "two");
    press(
        &mut tree,
        KeyCode::Enter,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    type_text(&mut tree, "three");
    assert_eq!(
        tree.find::<Composer>("composer").unwrap().text(),
        "one\ntwo\nthree"
    );
}

#[test]
fn text_of_thirty_two_chars_stays_inline() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let text = "a".repeat(32);
    tree.handle_event(&InputEvent::Paste(text.clone()));
    let composer = tree.find::<Composer>("composer").expect("composer");
    assert_eq!(composer.text(), text);
    assert_eq!(composer.draft.spans(), []);
}

#[test]
fn text_of_thirty_three_chars_becomes_one_chip() {
    let mut tree = composer_tree(Arc::new(FakeClipboard::default()));
    let text = "Lorem ipsum dolor sit amet consectetur";
    tree.handle_event(&InputEvent::Paste(text.to_owned()));
    let composer = tree.find::<Composer>("composer").expect("composer");
    assert_eq!(composer.text(), "[Copied: Lorem i...]");
    assert_eq!(composer.expanded_text(), text);
    assert_eq!(composer.draft.spans().len(), 1);
}

#[test]
fn ctrl_v_reads_the_system_clipboard() {
    let clipboard = Arc::new(FakeClipboard::with(ClipboardContent::Text("a".repeat(40))));
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    press(&mut tree, KeyCode::Char('v'), KeyModifiers::CONTROL);
    let composer = tree.find::<Composer>("composer").expect("composer");
    assert_eq!(composer.draft.spans().len(), 1);
}

#[test]
fn copying_a_chip_writes_the_original_text() {
    let clipboard = Arc::new(FakeClipboard::default());
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    let text = "Lorem ipsum dolor sit amet consectetur";
    tree.handle_event(&InputEvent::Paste(text.to_owned()));
    let composer = tree.find_mut::<Composer>("composer").expect("composer");
    assert!(composer.copy_selection());
    assert_eq!(clipboard.written(), vec![text]);
}

#[test]
fn copying_a_selection_writes_the_selected_text() {
    let clipboard = Arc::new(FakeClipboard::default());
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    type_text(&mut tree, "hello world");
    for _ in 0..5 {
        press(&mut tree, KeyCode::Left, KeyModifiers::SHIFT);
    }
    let composer = tree.find_mut::<Composer>("composer").expect("composer");
    assert!(composer.copy_selection());
    assert_eq!(clipboard.written(), vec!["world"]);
}

#[test]
fn ctrl_x_cuts_the_whole_chip() {
    let clipboard = Arc::new(FakeClipboard::default());
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    let text = "Lorem ipsum dolor sit amet consectetur";
    tree.handle_event(&InputEvent::Paste(text.to_owned()));
    press(&mut tree, KeyCode::Char('x'), KeyModifiers::CONTROL);
    let composer = tree.find::<Composer>("composer").expect("composer");
    assert_eq!(composer.text(), "");
    assert_eq!(clipboard.written(), vec![text]);
}

#[test]
fn ctrl_x_without_a_segment_does_not_touch_the_input_buffer() {
    let clipboard = Arc::new(FakeClipboard::default());
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    type_text(&mut tree, "hello");
    press(&mut tree, KeyCode::Char('x'), KeyModifiers::CONTROL);
    let composer = tree.find::<Composer>("composer").expect("composer");
    assert_eq!(composer.text(), "hello");
    assert_eq!(clipboard.written(), Vec::<String>::new());
}

#[test]
fn clipboard_image_needs_a_model_gate_before_a_chip() {
    let clipboard = Arc::new(FakeClipboard::with(ClipboardContent::Image(
        ClipboardImage {
            mime: crate::attachment::MimeType::png(),
            bytes: vec![1, 2, 3],
        },
    )));
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    press(&mut tree, KeyCode::Char('v'), KeyModifiers::CONTROL);
    let actions = tree
        .find_mut::<Composer>("composer")
        .expect("composer")
        .take_actions();
    assert!(matches!(actions.as_slice(), [ComposerAction::Attach(_)]));
}

#[test]
fn an_image_chip_uses_the_active_theme_accent() {
    use crate::attachment::{AttachmentSource, MimeType, PreparedAttachment};
    use norte_code_wire::Modality;
    use ratatui::style::Color;

    let accent = Color::Rgb(17, 201, 143);
    let theme = Theme {
        accent,
        ..Theme::default()
    };
    let mut composer = Composer::new(&theme, Arc::new(FakeClipboard::default()));
    composer.insert_pending(PreparedAttachment {
        cursor: 0,
        kind: Modality::Image,
        mime: MimeType::png(),
        source: AttachmentSource::Image(vec![1, 2, 3]),
    });
    let area = Rect::new(0, 0, 40, 6);
    let mut buf = Buffer::empty(area);
    composer.paint_chips(area, &mut buf, &theme);

    assert!(buf.content.iter().any(|cell| cell.bg == accent));
}

#[test]
fn unsupported_mime_produces_only_a_notice() {
    let clipboard = Arc::new(FakeClipboard::with(ClipboardContent::Image(
        ClipboardImage {
            mime: crate::attachment::MimeType::parse("application/json").expect("valid media type"),
            bytes: vec![1, 2, 3],
        },
    )));
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    press(&mut tree, KeyCode::Char('v'), KeyModifiers::CONTROL);
    let composer = tree.find_mut::<Composer>("composer").expect("composer");
    let actions = composer.take_actions();
    assert!(matches!(actions.as_slice(), [ComposerAction::Notice(_)]));
    assert_eq!(composer.text(), "");
}

#[test]
fn clipboard_file_is_prepared_as_a_file_attachment() {
    let clipboard = Arc::new(FakeClipboard::with(ClipboardContent::Files(vec![
        ClipboardFile {
            path: std::path::PathBuf::from("notes.pdf"),
        },
    ])));
    let shared: Arc<dyn Clipboard> = clipboard.clone();
    let mut tree = composer_tree(shared);
    press(&mut tree, KeyCode::Char('v'), KeyModifiers::CONTROL);
    let actions = tree
        .find_mut::<Composer>("composer")
        .expect("composer")
        .take_actions();
    assert!(matches!(actions.as_slice(), [ComposerAction::Attach(_)]));
}

#[test]
fn hovering_a_pasted_image_draws_pixels_and_releases_the_kitty_placement_on_leave() {
    use crate::attachment::{AttachmentSource, MimeType, PreparedAttachment};
    use norte_code_wire::Modality;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(12, 8, image::Rgb([11, 22, 33]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    let mut composer = Composer::new(&Theme::default(), Arc::new(FakeClipboard::default()));
    composer.insert_pending(PreparedAttachment {
        cursor: 0,
        kind: Modality::Image,
        mime: MimeType::png(),
        source: AttachmentSource::Image(bytes.into_inner()),
    });
    let screen = Rect::new(0, 0, 80, 30);
    let area = Rect::new(0, 22, 80, 6);
    let mut buf = Buffer::empty(screen);
    composer.hover(4, 23);
    composer.paint_chips(area, &mut buf, &Theme::default());
    let placement = composer.take_native_preview().expect("native preview");
    assert!(buf.content.iter().any(|cell| cell.symbol() == "▀"));
    let mut kitty = crate::ui::chip_preview::KittyPlacement::default();
    let mut output = Vec::new();
    kitty.sync(Some(placement), &mut output).expect("display");
    assert!(String::from_utf8_lossy(&output).contains("a=T,f=100"));
    composer.hover(0, 0);
    composer.paint_chips(area, &mut buf, &Theme::default());
    output.clear();
    kitty
        .sync(composer.take_native_preview(), &mut output)
        .expect("dismiss");
    assert!(String::from_utf8_lossy(&output).contains("a=d,d=I"));
}

#[test]
fn a_shifted_letter_is_typed_in_its_own_case() {
    // Terminals report `A` as `Char('A')` with SHIFT in the modifiers, and
    // Ctrl+Shift+letter keeps SHIFT in the code too. The input reads the
    // character it was given, not the modifiers.
    let clipboard: Arc<dyn Clipboard> = Arc::new(FakeClipboard::default());
    let mut tree = Tree::new(node(
        "composer",
        Composer::new(&Theme::default(), clipboard),
    ));
    assert!(tree.focus("composer"));
    for (code, modifiers) in [
        (KeyCode::Char('H'), KeyModifiers::SHIFT),
        (KeyCode::Char('i'), KeyModifiers::NONE),
        (KeyCode::Char('A'), KeyModifiers::SHIFT),
    ] {
        tree.handle_event(&InputEvent::Key(KeyEvent::new(code, modifiers)));
    }
    let composer = tree.find_mut::<Composer>("composer").expect("composer");
    assert_eq!(composer.input.state.value, "HiA");
}

#[test]
fn a_base_letter_with_shift_is_typed_uppercase() {
    // CSI-u terminals without alternate keys report `A` as `Char('a')` plus
    // SHIFT. Reading only the character typed a lowercase `a`.
    let clipboard: Arc<dyn Clipboard> = Arc::new(FakeClipboard::default());
    let mut tree = Tree::new(node(
        "composer",
        Composer::new(&Theme::default(), clipboard),
    ));
    assert!(tree.focus("composer"));
    for (code, modifiers) in [
        (KeyCode::Char('a'), KeyModifiers::SHIFT),
        (KeyCode::Char('b'), KeyModifiers::NONE),
    ] {
        tree.handle_event(&InputEvent::Key(KeyEvent::new(code, modifiers)));
    }
    let composer = tree.find_mut::<Composer>("composer").expect("composer");
    assert_eq!(composer.input.state.value, "Ab");
}

#[test]
fn an_altgr_character_is_typed() {
    // AltGr arrives as ALT (often ALT|CTRL); the shared input rejects ALT, so
    // `~` and `@` could never be typed.
    let clipboard: Arc<dyn Clipboard> = Arc::new(FakeClipboard::default());
    let mut tree = Tree::new(node(
        "composer",
        Composer::new(&Theme::default(), clipboard),
    ));
    assert!(tree.focus("composer"));
    for (code, modifiers) in [
        (KeyCode::Char('~'), KeyModifiers::ALT),
        (
            KeyCode::Char('@'),
            KeyModifiers::ALT | KeyModifiers::CONTROL,
        ),
        (KeyCode::Char('a'), KeyModifiers::CONTROL),
    ] {
        tree.handle_event(&InputEvent::Key(KeyEvent::new(code, modifiers)));
    }
    let composer = tree.find_mut::<Composer>("composer").expect("composer");
    // Ctrl+a is a shortcut, not text.
    assert_eq!(composer.input.state.value, "~@");
}

#[test]
fn the_composer_box_is_drawn_in_the_chat_frame() {
    let model = crate::ui_model::UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = super::super::build_tree(&model);
    let area = Rect::new(0, 0, 80, 30);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let painted: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    // The composer is the bottom band, above the status strip; the rail's box
    // is on the left and must not be mistaken for it.
    let composer_rows: Vec<&str> = painted
        .lines()
        .skip(area.height.saturating_sub(7) as usize)
        .take(6)
        .collect();
    let composer: String = composer_rows.join("\n");
    assert!(
        composer.contains('╭') && composer.contains('╮'),
        "the composer box was not drawn:\n{composer}"
    );
}
