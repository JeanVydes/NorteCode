//! The model-facing `plan` tool over a session's plan repository.

use std::sync::Arc;

use async_trait::async_trait;
use norte::{FnExecutor, Result, SessionId, ToolContext, ToolOutput};
use norte_code_wire::PlanStatus;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::PlanRepository;
use super::document::Plan;
use super::repository::{plan_front_matter, plan_markdown};

const PLAN_SAVED: &str = "Plan saved as pending. Share it in chat if the user needs to review it.";

/// The model tool for plans.
pub(crate) struct PlanTool {
    plans: Arc<PlanRepository>,
}

impl PlanTool {
    pub(crate) fn new(plans: Arc<PlanRepository>) -> Self {
        Self { plans }
    }

    pub(crate) fn into_declaration(self) -> norte::ToolDeclaration<PlanArgs> {
        norte::ToolDeclaration::new("plan", norte_code_prompts::TOOL_PLAN, Arc::new(self))
    }
}

#[async_trait]
impl FnExecutor<PlanArgs, ToolOutput> for PlanTool {
    async fn call(&self, args: PlanArgs) -> Result<ToolOutput> {
        Ok(ToolOutput::error(format!(
            "`plan` needs a session context for action {:?}",
            args.action
        )))
    }

    #[allow(clippy::too_many_lines)]
    async fn call_with_context(&self, context: &ToolContext, args: PlanArgs) -> Result<ToolOutput> {
        let Some(session) = context.session else {
            return Ok(ToolOutput::error("`plan` needs a session context"));
        };
        Ok(match args.action {
            PlanAction::Propose => {
                if let Some(content) = args.content.filter(|content| !content.trim().is_empty()) {
                    let plan =
                        Plan::pending(uuid::Uuid::new_v4().to_string(), content.trim().to_owned());
                    if let Err(error) = self.plans.add(session, &plan).await {
                        ToolOutput::error(format!("could not save the plan: {error}"))
                    } else {
                        plan_output(&self.plans, session, &plan.id, PLAN_SAVED).await
                    }
                } else {
                    ToolOutput::error("`propose` needs non-empty `content`")
                }
            }
            PlanAction::Revise => match (args.id.as_deref(), args.content) {
                (Some(id), Some(revised_content)) if !revised_content.trim().is_empty() => {
                    match self
                        .plans
                        .revise(session, id, revised_content.trim().to_owned())
                        .await
                    {
                        Ok(plan) => plan_output(&self.plans, session, &plan.id, PLAN_SAVED).await,
                        Err(error) => {
                            ToolOutput::error(format!("could not revise the plan: {error}"))
                        }
                    }
                }
                (None, _) => ToolOutput::error("`revise` needs an `id`"),
                (_, None | Some(_)) => ToolOutput::error("`revise` needs non-empty `content`"),
            },
            PlanAction::List => match self.plans.list(session).await {
                Ok(plans) if plans.is_empty() => ToolOutput::text("No plans in this session."),
                Ok(plans) => ToolOutput::text(
                    plans
                        .iter()
                        .map(|(plan, path)| {
                            format!(
                                "{}\n{}\npath: {}",
                                plan.id,
                                plan_front_matter(plan),
                                path.display()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                ),
                Err(error) => ToolOutput::error(format!("could not list plans: {error}")),
            },
            PlanAction::Get => match args.id.as_deref() {
                Some(id) => match self.plans.get(session, id).await {
                    Ok(Some(plan)) => {
                        ToolOutput::text(format!("Plan `{}`:\n{}", plan.id, plan_markdown(&plan)))
                    }
                    Ok(None) => ToolOutput::error(format!("no plan `{id}` in this session")),
                    Err(error) => ToolOutput::error(format!("could not read plan: {error}")),
                },
                None => ToolOutput::error("`get` needs an `id`"),
            },
            PlanAction::SetStatus => match (args.id.as_deref(), args.status) {
                (Some(_), Some(PlanStatus::Active)) => {
                    ToolOutput::error("the plan tool can set status to pending or canceled")
                }
                (Some(id), Some(status)) => {
                    match self.plans.set_status(session, id, status).await {
                        Ok(()) => {
                            plan_output(&self.plans, session, id, "Plan status updated.").await
                        }
                        Err(error) => ToolOutput::error(error.to_string()),
                    }
                }
                (None, _) => ToolOutput::error("`set_status` needs an `id`"),
                (_, None) => ToolOutput::error("`set_status` needs a `status`"),
            },
            PlanAction::Delete => match args.id.as_deref() {
                Some(id) => match self.plans.delete(session, id).await {
                    Ok(true) => ToolOutput::text(format!("Plan `{id}` deleted.")),
                    Ok(false) => ToolOutput::error(format!("no plan `{id}` in this session")),
                    Err(error) => ToolOutput::error(format!("could not delete the plan: {error}")),
                },
                None => ToolOutput::error("`delete` needs an `id`"),
            },
        })
    }
}
async fn plan_output(
    plans: &PlanRepository,
    session: SessionId,
    id: &str,
    message: &str,
) -> ToolOutput {
    match plans.get(session, id).await {
        Ok(Some(plan)) => {
            ToolOutput::text(format!("{message}\nPlan `{id}`:\n{}", plan_markdown(&plan)))
        }
        Ok(None) => ToolOutput::error(format!(
            "{message} However, plan `{id}` could not be found afterward."
        )),
        Err(error) => ToolOutput::error(format!(
            "{message} However, the saved plan could not be read: {error}"
        )),
    }
}

/// Operations exposed by the model's `plan` tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename_all = "snake_case")]
enum PlanAction {
    /// Save a plan as pending.
    Propose,
    /// Replace an existing plan and return it to pending.
    Revise,
    /// List this session's plans without their full contents.
    List,
    /// Read one plan.
    Get,
    /// Change a plan to pending or canceled.
    SetStatus,
    /// Remove one plan.
    Delete,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlanArgs {
    /// Operation to perform.
    action: PlanAction,
    /// Plan identifier for get, status changes, and delete.
    #[serde(default)]
    id: Option<String>,
    /// Proposed plan text.
    #[serde(default)]
    content: Option<String>,
    /// New status, pending or canceled.
    #[serde(default)]
    status: Option<PlanStatus>,
}

pub(crate) fn is_review_action(arguments: &serde_json::Value) -> bool {
    serde_json::from_value::<PlanArgs>(arguments.clone())
        .is_ok_and(|args| matches!(args.action, PlanAction::Propose | PlanAction::Revise))
}
