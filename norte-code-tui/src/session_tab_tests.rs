//! The tab glyph says what a session is doing without opening it.

use super::TabStatus;
use crate::ui_model::TurnState;

#[test]
fn an_idle_session_is_a_plain_dot() {
    assert_eq!(TabStatus::of(TurnState::Idle, false), TabStatus::Idle);
}

#[test]
fn a_running_session_spins() {
    for turn in [
        TurnState::Connecting,
        TurnState::Thinking,
        TurnState::Streaming,
    ] {
        assert_eq!(TabStatus::of(turn, false), TabStatus::Working);
    }
}

#[test]
fn a_parked_question_needs_the_reader() {
    assert_eq!(
        TabStatus::of(TurnState::AwaitingAnswer, false),
        TabStatus::Waiting
    );
}

#[test]
fn waiting_beats_working_because_the_session_cannot_progress() {
    assert_eq!(
        TabStatus::of(TurnState::Streaming, true),
        TabStatus::Waiting
    );
}
