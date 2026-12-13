//! The chat body: the stream with the rail on any of its four sides.

use std::any::Any;

use norte_code_config::cli_runtime::RetentionConfig;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde::Serialize;

use terminalui::{Context, InputEvent, Node, Outcome, Theme, View, node};

use super::Transcript;
use super::rail::{Rail, RailPosition};

const SIDE: u16 = 28;
const STRIP: u16 = 9;

/// The stream and its rail, arranged by the configured position.
#[derive(Serialize)]
pub(crate) struct ChatLayout {
    position: RailPosition,
    children: Vec<Node>,
}

impl ChatLayout {
    /// A fresh stream and detached rail in the given position.
    #[cfg(test)]
    pub(crate) fn new(position: RailPosition) -> Self {
        Self::with_retention(position, RetentionConfig::default())
    }

    /// A fresh stream with the host's retention limits and a detached rail.
    pub(crate) fn with_retention(position: RailPosition, retention: RetentionConfig) -> Self {
        Self {
            position,
            children: vec![
                node("rail", Rail::detached()),
                node("stream", Transcript::with_retention(retention)),
            ],
        }
    }

    /// Move the rail to another side.
    pub(crate) fn set_position(&mut self, position: RailPosition) {
        if self.position != position {
            self.position = position;
        }
    }

    /// Split the area into the rail rect and the stream rect.
    fn split(&self, area: Rect) -> (Option<Rect>, Rect) {
        // A user-selected side panel should not eat their entire conversation
        // on a narrow split or a short terminal. Keep the logical rail mounted
        // so expanding the terminal restores it, including its current state.
        let hidden = Rect::new(area.x, area.bottom(), 0, 0);
        let rail = match self.position {
            RailPosition::Hide => return (Some(hidden), area),
            RailPosition::Left | RailPosition::Right if area.width < 60 => {
                return (Some(hidden), area);
            }
            RailPosition::Top | RailPosition::Bottom if area.height < 12 => {
                return (Some(hidden), area);
            }
            RailPosition::Left | RailPosition::Right => {
                let width = SIDE.min(area.width.saturating_sub(40));
                let rest = area.width.saturating_sub(width);
                let left = self.position == RailPosition::Left;
                let rail = Rect::new(
                    if left {
                        area.x
                    } else {
                        area.x.saturating_add(rest)
                    },
                    area.y,
                    width,
                    area.height,
                );
                let stream = Rect::new(
                    if left { rail.right() } else { area.x },
                    area.y,
                    rest,
                    area.height,
                );
                (rail, stream)
            }
            RailPosition::Top | RailPosition::Bottom => {
                let height = STRIP.min(area.height.saturating_sub(8));
                let rest = area.height.saturating_sub(height);
                let top = self.position == RailPosition::Top;
                let rail = Rect::new(
                    area.x,
                    if top {
                        area.y
                    } else {
                        area.y.saturating_add(rest)
                    },
                    area.width,
                    height,
                );
                let stream = Rect::new(
                    area.x,
                    if top { rail.bottom() } else { area.y },
                    area.width,
                    rest,
                );
                (rail, stream)
            }
        };
        (Some(rail.0), rail.1)
    }
}

impl View for ChatLayout {
    fn as_any(&mut self) -> &mut dyn Any {
        self
    }

    fn as_any_ref(&self) -> &dyn Any {
        self
    }

    fn children(&self) -> &[Node] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, cx: &mut Context, theme: &Theme) {
        let (rail, stream) = self.split(area);
        if let Some(rail) = rail
            && let Some(node) = self.children.first_mut()
        {
            node.render(rail, buf, cx, theme);
        }
        if let Some(node) = self.children.get_mut(1) {
            node.render(stream, buf, cx, theme);
        }
    }

    fn handle_event(&mut self, _event: &InputEvent, _cx: &mut Context) -> Outcome {
        Outcome::Ignored
    }
}

#[cfg(test)]
#[path = "../../tests/unit/ui/chat_layout.rs"]
mod tests;
