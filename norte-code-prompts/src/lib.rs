//! Static instructions Norte Code supplies to models.
//!
//! This catalog owns built-in system prompts, model task prompts, and
//! descriptions for tools declared by Norte Code. Provider, plugin, MCP, and
//! installed-skill text remains owned by the source that supplies it.
//!
//! Conventions:
//! - Policy (when and why) lives in the system prompts.
//! - Mechanics (ids, correlation, argument shapes) live in the tool descriptions.
//! - Numeric limits are enforced by the tool schemas and validators, so
//!   descriptions do not repeat them.
//! - Templates use `{name}` placeholders and must be rendered with [`fill`],
//!   which substitutes in a single pass so inserted values are never re-expanded.

#![forbid(unsafe_code)]

/// A named value accepted by a built-in prompt template.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptVariable {
    /// Workspace instruction file path.
    Path,
    /// Number of omitted installed skills.
    Count,
    /// Home directory available to commands.
    Home,
    /// Serialized background job result.
    Data,
    /// Requested JSON Schema.
    Schema,
    /// Schema validation failure.
    ValidationError,
    /// Previous model output encoded as JSON text.
    ResponseJson,
}

impl PromptVariable {
    const fn name(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Count => "count",
            Self::Home => "home",
            Self::Data => "data",
            Self::Schema => "schema",
            Self::ValidationError => "validation_error",
            Self::ResponseJson => "response_json",
        }
    }
}

/// Renders a template by replacing each `{key}` with its value in a single pass.
///
/// Values are inserted verbatim and never scanned again, so a value that
/// contains text such as `{schema}` is left untouched. Unknown placeholders
/// are kept as written.
#[must_use]
pub fn fill(template: &str, vars: &[(PromptVariable, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    // `{` and `}` are one byte, so every split below is on a character
    // boundary, and each step removes at least one byte of `rest`: the loop
    // ends.
    while let Some(start) = rest.find('{') {
        out.push_str(rest.get(..start).unwrap_or_default());
        let after = rest.get(start..).unwrap_or_default();
        if let Some(end) = after.find('}')
            && let Some(key) = after.get(1..end)
            && let Some((_, value)) = vars.iter().find(|(name, _)| name.name() == key)
        {
            out.push_str(value);
            rest = after.get(end.saturating_add(1)..).unwrap_or_default();
            continue;
        }
        out.push('{');
        rest = after.get(1..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// The default system prompt for the built-in host.
pub const DEFAULT_SYSTEM: &str = include_str!("../prompts/default_system.md");

/// The default system prompt for delegated child sessions.
pub const DEFAULT_SUBAGENT_SYSTEM: &str = include_str!("../prompts/default_subagent_system.md");

/// The instruction used to summarize a conversation during compaction.
pub const COMPACTION_SUMMARY: &str = include_str!("../prompts/compaction_summary.md");

/// The instruction used to generate a title for a session.
pub const SESSION_TITLE: &str = include_str!("../prompts/session_title.md");

/// Project instruction heading appended to the system prompt. `{path}` is the AGENTS.md path.
pub const PROJECT_INSTRUCTIONS_HEADER: &str =
    include_str!("../prompts/project_instructions_header.md");

/// The preamble for the installed-skill names appended to a system prompt.
pub const SKILLS_PREAMBLE: &str = include_str!("../prompts/skills_preamble.md");

/// Installed-skill overflow notice. `{count}` is the number omitted from the prompt.
pub const SKILLS_OVERFLOW: &str = include_str!("../prompts/skills_overflow.md");

/// The prompt asking for a corrected response matching a requested JSON Schema.
///
/// Placeholders:
/// - `{schema}`: the JSON Schema.
/// - `{validation_error}`: the validator's error message (use `unknown` if unavailable).
/// - `{response_json}`: the previous output encoded as a JSON string, so it can never
///   break out of its data boundary.
pub const OUTPUT_SCHEMA_CORRECTION: &str = include_str!("../prompts/output_schema_correction.md");

/// The shell tool's note about the environment visible to commands. `{home}` is the home directory.
pub const SHELL_ENVIRONMENT_NOTE: &str = include_str!("../prompts/shell_environment_note.md");

/// The message prefix for an untrusted background-job report. `{data}` is serialized job data.
pub const BACKGROUND_JOB_REPORT: &str = include_str!("../prompts/background_job_report.md");

/// Description for the built-in `grep` tool.
pub const TOOL_GREP: &str = include_str!("../prompts/tool_grep.md");
/// Description for the built-in `todo` tool.
pub const TOOL_TODO: &str = include_str!("../prompts/tool_todo.md");

/// Description for the built-in `skill` tool.
pub const TOOL_SKILL: &str = include_str!("../prompts/tool_skill.md");
/// Description for the built-in `skill_resource` tool.
pub const TOOL_SKILL_RESOURCE: &str = include_str!("../prompts/tool_skill_resource.md");
/// Description for the built-in `skill_script` tool.
pub const TOOL_SKILL_SCRIPT: &str = include_str!("../prompts/tool_skill_script.md");

/// Description for the built-in `manage_jobs` tool.
pub const TOOL_MANAGE_JOBS: &str = include_str!("../prompts/tool_manage_jobs.md");
/// Description for the built-in `plan` tool.
pub const TOOL_PLAN: &str = include_str!("../prompts/tool_plan.md");

/// Description for the built-in `spawn_agent` tool.
pub const TOOL_SPAWN_AGENT: &str = include_str!("../prompts/tool_spawn_agent.md");
/// Description for the built-in `message_agent` tool.
pub const TOOL_MESSAGE_AGENT: &str = include_str!("../prompts/tool_message_agent.md");
/// Description for the built-in `inspect_agent` tool.
pub const TOOL_INSPECT_AGENT: &str = include_str!("../prompts/tool_inspect_agent.md");
/// Description for the built-in `list_agents` tool.
pub const TOOL_LIST_AGENTS: &str = include_str!("../prompts/tool_list_agents.md");
/// Description for the built-in `ask_delegator` tool.
pub const TOOL_ASK_DELEGATOR: &str = include_str!("../prompts/tool_ask_delegator.md");
/// Description for the built-in `stop_agent` tool.
pub const TOOL_STOP_AGENT: &str = include_str!("../prompts/tool_stop_agent.md");
/// Description for the built-in `delete_agent` tool.
pub const TOOL_DELETE_AGENT: &str = include_str!("../prompts/tool_delete_agent.md");
/// Description for the built-in `wait_agent` tool.
pub const TOOL_WAIT_AGENT: &str = include_str!("../prompts/tool_wait_agent.md");
