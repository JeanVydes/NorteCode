use super::*;
use crate::service::detach::DetachRegistry;
use norte::SessionId;
use std::sync::Arc;

#[test]
fn a_child_is_found_only_under_its_parent() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let other = SessionKey::new("other".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );

    assert!(registry.get(&parent, &child).is_some());
    assert!(
        registry.get(&other, &child).is_none(),
        "a child is not visible to a session that did not spawn it"
    );
    assert_eq!(registry.of(&parent).len(), 1);
    assert!(registry.of(&other).is_empty());
}

#[test]
fn suspending_holds_and_releasing_flushes() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );

    let (suspended, held) = registry
        .set_suspended(&parent, &child, true)
        .expect("registered");
    assert!(suspended);
    assert!(held.is_empty(), "suspending holds nothing new");

    assert_eq!(
        registry.hold(&parent, &child, "focus on auth".to_owned()),
        1
    );
    assert_eq!(registry.hold(&parent, &child, "and tests".to_owned()), 2);

    let (suspended, held) = registry
        .set_suspended(&parent, &child, false)
        .expect("registered");
    assert!(!suspended);
    assert_eq!(held, vec!["focus on auth", "and tests"]);
    assert_eq!(
        registry
            .get(&parent, &child)
            .expect("registered")
            .held
            .len(),
        0,
        "a release leaves nothing held"
    );
}

#[tokio::test]
async fn finishing_a_child_wakes_waiters() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );
    let registration = registry.get(&parent, &child).expect("registered");
    let notified = registration.changed.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();

    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Idle, false),
        None
    );
    tokio::time::timeout(std::time::Duration::from_secs(1), notified)
        .await
        .expect("waiter notified");
    assert!(
        registry
            .get(&parent, &child)
            .expect("registered")
            .is_finished()
    );
}

#[test]
fn queued_messages_run_in_arrival_order_and_only_start_once() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );
    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Idle, false),
        None
    );

    assert_eq!(
        registry.queue_message(&parent, &child, "first".to_owned()),
        Ok(true)
    );
    assert_eq!(
        registry.queue_message(&parent, &child, "second".to_owned()),
        Ok(false)
    );
    assert_eq!(
        registry
            .take_queued_message(&parent, &child)
            .as_ref()
            .map(norte_code_core::supervised_work::QueuedMessage::text),
        Some("first")
    );
    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Idle, false),
        Some("second".to_owned().into())
    );
    assert!(
        !registry
            .get(&parent, &child)
            .expect("registered")
            .is_finished()
    );
    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Idle, false),
        None
    );
    assert!(
        registry
            .get(&parent, &child)
            .expect("registered")
            .is_finished()
    );
}

#[test]
fn queued_child_messages_have_count_and_byte_limits() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );

    for _ in 0..MAX_PENDING_CHILD_MESSAGES {
        registry
            .queue_message(&parent, &child, "x".to_owned())
            .expect("message within count limit");
    }
    assert_eq!(
        registry.queue_message(&parent, &child, "overflow".to_owned()),
        Err(QueueMessageError::MessageLimit)
    );

    let byte_limited = ChildRegistry::new();
    byte_limited.register(
        parent.clone(),
        Child::new(child.clone(), "call-2".to_owned()),
    );
    byte_limited
        .queue_message(&parent, &child, "x".repeat(MAX_PENDING_CHILD_MESSAGE_BYTES))
        .expect("message within byte limit");
    assert_eq!(
        byte_limited.queue_message(&parent, &child, "x".to_owned()),
        Err(QueueMessageError::ByteLimit)
    );
}

#[test]
fn turn_scoped_children_stop_after_their_first_turn() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    let mut entry = Child::new(child.clone(), "call-1".to_owned());
    entry.turn_scoped = true;
    registry.register(parent.clone(), entry);
    registry
        .queue_message(&parent, &child, "too late".to_owned())
        .expect("child is running");

    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Idle, false),
        None
    );
    let finished = registry.get(&parent, &child).expect("registered");
    assert!(finished.is_terminal());
    assert_eq!(
        finished.pending_messages.as_slice(),
        &[] as &[norte_code_core::supervised_work::QueuedMessage]
    );
}

#[test]
fn turn_scoped_child_stays_available_while_its_question_is_pending() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    let mut entry = Child::new(child.clone(), "call-1".to_owned());
    entry.turn_scoped = true;
    registry.register(parent.clone(), entry);

    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Idle, true),
        None
    );
    assert_eq!(
        registry.get(&parent, &child).expect("registered").state,
        ChildState::Idle,
        "the parent must be able to answer before this turn-scoped child closes"
    );
    assert_eq!(
        registry.queue_message(&parent, &child, "answer".to_owned()),
        Ok(true)
    );
    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Idle, false),
        None
    );
    assert!(
        registry
            .get(&parent, &child)
            .expect("registered")
            .is_terminal()
    );
}

#[test]
fn an_interrupt_runs_the_queued_message_after_cancelling_the_current_turn() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );
    registry
        .queue_message(&parent, &child, "continue with this".to_owned())
        .expect("child is running");

    assert_eq!(
        registry.finish_and_take_message(&parent, &child, RunEnd::Failed, false),
        Some("continue with this".to_owned().into())
    );
    let resumed = registry.get(&parent, &child).expect("registered");
    // The registry keeps running the queued turn, and the failure is kept for
    // the report instead of overwriting the live state.
    assert_eq!(resumed.state, ChildState::Running);
    assert_eq!(resumed.last_end, Some(RunEnd::Failed));
    assert_eq!(
        resumed.pending_messages.as_slice(),
        &[] as &[norte_code_core::supervised_work::QueuedMessage]
    );
}

#[test]
fn a_failed_child_reports_the_error_that_caused_it() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );
    registry.record_error(
        &parent,
        &child,
        "child turn failed:\nrate_limited: input tokens per minute limit exceeded".to_owned(),
    );
    registry.finish_and_take_message(&parent, &child, RunEnd::Failed, false);
    let failed = registry.get(&parent, &child).expect("registered");
    let reason = super::super::subagents::child_state_reason(&failed, None).expect("reason");
    assert!(reason.starts_with("failed: "), "{reason}");
    assert!(reason.contains("rate_limited"), "{reason}");
}

#[test]
fn a_new_turn_clears_the_last_error() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );
    registry.record_error(&parent, &child, "rate_limited".to_owned());
    assert_eq!(
        registry
            .get(&parent, &child)
            .expect("registered")
            .last_error
            .as_deref(),
        Some("rate_limited")
    );
    assert!(registry.set_running(&parent, &child));
    assert_eq!(
        registry
            .get(&parent, &child)
            .expect("registered")
            .last_error,
        None
    );
}

#[tokio::test]
async fn a_suspension_wakes_whoever_waits_on_the_child() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    let registered = registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );
    // A wait_agent is parked on this notification; a suspension it never
    // hears about would leave the wait until its timeout.
    let waiting = tokio::spawn({
        let changed = Arc::clone(&registered.changed);
        async move {
            changed.notified().await;
        }
    });
    tokio::task::yield_now().await;
    registry
        .set_suspended(&parent, &child, true)
        .expect("registered");
    tokio::time::timeout(std::time::Duration::from_secs(1), waiting)
        .await
        .expect("the wait is notified")
        .expect("the waiter task");
}

#[test]
fn a_detach_reaches_every_running_call_and_a_release_only_its_own() {
    let registry = DetachRegistry::default();
    let session = SessionId::new();
    let first = Arc::new(norte::Cancellation::new());
    let second = Arc::new(norte::Cancellation::new());
    registry.attach(session, Arc::clone(&first));
    registry.attach(session, Arc::clone(&second));

    // One call finishing does not take the other's token with it.
    registry.release(session, &first);
    assert!(!first.is_cancelled());
    assert!(
        registry.detach(session),
        "the second call is still reachable"
    );
    assert!(second.is_cancelled());
    assert!(!registry.detach(session), "and nothing is left to reach");
}

#[tokio::test]
async fn removing_a_child_wakes_a_wait_that_can_never_settle() {
    let registry = ChildRegistry::new();
    let parent = SessionKey::new("parent".to_owned());
    let child = SessionKey::new("child".to_owned());
    let registered = registry.register(
        parent.clone(),
        Child::new(child.clone(), "call-1".to_owned()),
    );
    let changed = Arc::clone(&registered.changed);
    let notified = changed.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();

    registry.remove(&parent, &child);

    assert!(registry.get(&parent, &child).is_none());
    tokio::time::timeout(std::time::Duration::from_secs(1), notified)
        .await
        .expect("a waiter on a deleted child is woken");
}
