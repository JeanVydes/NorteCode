//! The model may name a permitted profile and local work key, never a session or raw job.
use norte_code_plugin_api::{
    ExtensionError, SessionOperations, SessionToolContribution, SessionToolText, TypedSessionTool,
    supervision::{ChildWork, CompletionDelivery, WorkKey, WorkMessage, WorkReceipt},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    /// Start this specification once. Reusing the key for a different task is an error.
    Submit(Specification),
    /// Submit one task only if all 1–16 distinct prerequisites have already succeeded. Never waits or retries.
    SubmitAfter {
        prerequisites: Vec<String>,
        work: Specification,
    },
    /// Start exactly one candidate in a bounded list; priorities compare only inside this call.
    SubmitNext { candidates: Vec<Candidate> },
    /// List this session's own work keys in lexical order, continuing after an optional key.
    List { after: Option<String> },
    /// Inspect 1–16 distinct owned keys once, in order. Unknown keys are not terminal.
    GroupStatus {
        keys: Vec<String>,
        condition: super::group::Condition,
    },
    /// Send a durable follow-up to this work item; retry with the identical message ID and text.
    Message {
        key: String,
        message_id: String,
        text: String,
    },
    /// Inspect the current status without starting new work.
    Status { key: String },
    /// Collect the bounded answer of a completed child, only with a separate read grant.
    Result { key: String },
    /// Signal cancellation; a request is not proof the worker has terminated.
    Cancel { key: String },
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Specification {
    key: String,
    profile: String,
    task: String,
    notify_parent: bool,
}
impl Specification {
    fn into_work(self) -> Result<ChildWork, ExtensionError> {
        let delivery = if self.notify_parent {
            CompletionDelivery::NotifyParent
        } else {
            CompletionDelivery::Collect
        };
        ChildWork::new(WorkKey::new(self.key)?, self.profile, self.task, delivery)
    }
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Candidate {
    priority: u8,
    work: Specification,
}
fn select(mut candidates: Vec<Candidate>) -> Result<Specification, ExtensionError> {
    if candidates.len() > 32 {
        return Err(ExtensionError::TooLarge);
    }
    let mut keys = std::collections::BTreeSet::new();
    if candidates
        .iter()
        .any(|candidate| !keys.insert(candidate.work.key.as_str()))
    {
        return Err(ExtensionError::Invalid);
    }
    let index = super::order::choose(candidates.iter().map(|c| (c.priority, 0, 0)))
        .ok_or(ExtensionError::Invalid)?;
    Ok(candidates.swap_remove(index).work)
}
struct ChildTool;
fn summary(receipt: &WorkReceipt) -> String {
    let child = receipt
        .child
        .as_ref()
        .map_or("not assigned", |id| id.as_str());
    format!(
        "work={} state={:?} child={child}",
        receipt.key.as_str(),
        receipt.state
    )
}
#[async_trait::async_trait]
impl TypedSessionTool<Request> for ChildTool {
    async fn run(
        &self,
        request: Request,
        session: &dyn SessionOperations,
    ) -> Result<SessionToolText, ExtensionError> {
        let jobs = session.supervised_jobs()?;
        let text = match request {
            Request::Submit(spec) => summary(&jobs.submit(spec.into_work()?).await?),
            Request::SubmitAfter {
                prerequisites,
                work,
            } => {
                let work = work.into_work()?;
                match super::group::first_blocker(jobs, prerequisites, work.key()).await? {
                    Some(blocked) => blocked,
                    None => summary(&jobs.submit(work).await?),
                }
            }
            Request::SubmitNext { candidates } => {
                summary(&jobs.submit(select(candidates)?.into_work()?).await?)
            }
            Request::List { after } => {
                let cursor = after.map(WorkKey::new).transpose()?;
                let keys = jobs.keys(cursor.as_ref()).await?;
                if keys.is_empty() {
                    "No further work keys.".to_owned()
                } else {
                    keys.iter()
                        .map(WorkKey::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }
            Request::GroupStatus { keys, condition } => {
                super::group::inspect(jobs, keys, condition).await?
            }
            Request::Message {
                key,
                message_id,
                text,
            } => {
                jobs.message(
                    &WorkKey::new(key)?,
                    WorkMessage::new(WorkKey::new(message_id)?, text)?,
                )
                .await?;
                "Follow-up accepted.".to_owned()
            }
            Request::Status { key } => jobs
                .status(&WorkKey::new(key)?)
                .await?
                .as_ref()
                .map_or_else(|| "No work registered for this key.".to_owned(), summary),
            Request::Result { key } => match jobs.result(&WorkKey::new(key)?).await? {
                Some(answer) if answer.truncated() => {
                    format!("{}\n[retained prefix only]", answer.text())
                }
                Some(answer) => answer.text().to_owned(),
                None => "No retained successful output for this key.".to_owned(),
            },
            Request::Cancel { key } => summary(&jobs.cancel(&WorkKey::new(key)?).await?),
        };
        SessionToolText::new(text)
    }
}
pub(super) fn contribution() -> Result<SessionToolContribution, ExtensionError> {
    SessionToolContribution::typed::<Request, _>(
        "child_work",
        "Submit one child task to an allowed profile or use submit_next to choose one candidate by priority. Inspect or cancel it by its stable work key. Set notify_parent to request a continuation; otherwise poll status.",
        ChildTool,
    )
}
