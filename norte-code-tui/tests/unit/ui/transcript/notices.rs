use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::{Theme, Tree, node};

use super::{Item, Tone, Transcript};

fn render_notice(width: u16, text: &str, tone: Tone, retry: bool) -> Buffer {
    let area = Rect::new(0, 0, width, 6);
    let mut tree = Tree::new(node("stream", Transcript::new()));
    let transcript = tree.find_mut::<Transcript>("stream").unwrap();
    if retry {
        transcript.push_retry(text.to_owned(), tone);
    } else {
        transcript.push(Item::Notice {
            text: text.to_owned(),
            tone,
        });
    }
    transcript.push(Item::Notice {
        text: "next".to_owned(),
        tone: Tone::Neutral,
    });
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    buffer
}

fn row(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[test]
fn a_wrapped_warning_aligns_its_body_and_leaves_room_for_the_next_item() {
    let buffer = render_notice(27, "Could not load config file", Tone::Warn, false);
    let theme = Theme::default();
    assert_eq!(row(&buffer, 0), "  ! Warning: Could not");
    assert_eq!(row(&buffer, 1), "             load config");
    assert_eq!(row(&buffer, 2), "             file");
    assert_eq!(row(&buffer, 3), "");
    assert_eq!(row(&buffer, 4), "  · Notice: next");
    assert_eq!(buffer[(2, 0)].fg, theme.warning);
    assert_eq!(buffer[(13, 0)].fg, theme.foreground);
}

#[test]
fn a_narrow_error_keeps_the_message_visible() {
    let buffer = render_notice(10, "offline", Tone::Error, false);
    assert_eq!(row(&buffer, 0), "  × offli");
    assert_eq!(row(&buffer, 1), "    ne");
}

#[test]
fn a_retry_does_not_repeat_the_notice_label() {
    let buffer = render_notice(36, "retry 2 running", Tone::Neutral, true);
    assert_eq!(row(&buffer, 0), "  · retry 2 running");
}
