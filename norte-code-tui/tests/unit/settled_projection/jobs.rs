use super::*;
use norte_code_wire::SessionJobStatus;

#[test]
fn incomplete_snapshot_is_not_an_exact_active_job_count() {
    let count = |state, has_more| {
        JobSnapshot::from(SessionJobs {
            jobs: vec![SessionJobStatus {
                id: "test".into(),
                state,
            }],
            has_more,
        })
        .label()
    };
    assert_eq!(count(JobState::Completed, true).as_deref(), Some("J ?"));
    assert_eq!(count(JobState::Running, true).as_deref(), Some("J≥1"));
    assert_eq!(count(JobState::Running, false).as_deref(), Some("J 1"));
    assert_eq!(count(JobState::Completed, false).as_deref(), Some("J 0"));
    assert_eq!(JobSnapshot::Unavailable.label().as_deref(), Some("J ?"));
    assert!(JobSnapshot::NotRequested.label().is_none());
}
