//! Prompt size accounting and the optional `AGENTS.md` project instructions.

use std::io::Read;
use std::path::{Path, PathBuf};

/// The static text a request carries before any conversation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptSize {
    /// Characters in the system prompt, including project instructions.
    pub system_chars: usize,
    /// Characters in the serialized tool declarations.
    pub tool_chars: usize,
    /// Characters in the `AGENTS.md` instructions, when one was loaded.
    pub project_chars: usize,
    /// The `AGENTS.md` that was appended, when one was loaded.
    pub project_path: Option<PathBuf>,
}

impl PromptSize {
    /// Characters in the system prompt plus the tool declarations.
    #[must_use]
    pub fn total_chars(self) -> usize {
        self.system_chars.saturating_add(self.tool_chars)
    }
}

/// The project instruction file read from the workspace root.
pub(super) const PROJECT_INSTRUCTIONS_FILE: &str = "AGENTS.md";
/// A project file is untrusted input; keep the prompt bounded.
pub(super) const MAX_PROJECT_INSTRUCTIONS_BYTES: usize = 64 * 1024;

/// The largest the skills block may grow, in characters.
///
/// A host can have fifty skills installed and never use one of them, and their
/// descriptions are written for a model to read, so they are long: the AWS set
/// alone is nineteen thousand characters. Paying that on every request: every
/// turn, every retry, every tool call: is a cost a session should choose, not
/// one it inherits from its directory layout.
pub(super) const MAX_SKILLS_BLOCK_CHARS: usize = 4096;

/// Instructions loaded from `AGENTS.md`.
#[derive(Clone, Debug)]
pub(super) struct ProjectInstructions {
    pub(super) path: PathBuf,
    pub(super) text: String,
}

/// Reads `<root>/AGENTS.md`, when it exists and has text. Invalid UTF-8 is
/// replaced rather than aborting startup, and the file is truncated at a
/// character boundary so a hostile repository cannot make the prompt unbounded.
pub(super) fn load_project_instructions(root: &Path) -> Option<ProjectInstructions> {
    let path = root.join(PROJECT_INSTRUCTIONS_FILE);
    // A repository is untrusted input: only a regular file is read, so a FIFO
    // or a device cannot block startup, and the read is bounded.
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let file = std::fs::File::open(&path).ok()?;
    let mut bytes = Vec::new();
    let limit = u64::try_from(MAX_PROJECT_INSTRUCTIONS_BYTES.saturating_add(1)).unwrap_or(u64::MAX);
    std::io::Read::take(file, limit)
        .read_to_end(&mut bytes)
        .ok()?;
    let truncated = bytes.len() > MAX_PROJECT_INSTRUCTIONS_BYTES;
    let mut end = bytes.len().min(MAX_PROJECT_INSTRUCTIONS_BYTES);
    if end < bytes.len() {
        // Back off to a character boundary: a continuation byte is 0b10xx_xxxx.
        while end > 0 && bytes.get(end).is_some_and(|byte| byte & 0xC0 == 0x80) {
            end = end.saturating_sub(1);
        }
    }
    let mut text = String::from_utf8_lossy(bytes.get(..end).unwrap_or_default()).into_owned();
    if truncated {
        text.push_str("\n\n[project instructions truncated at 64 KiB]");
    }
    if text.trim().is_empty() {
        return None;
    }
    Some(ProjectInstructions { path, text })
}

/// The skills block: the names that are installed, so a model can ask for one.
///
/// Only the names go in. A description says what a skill is for and when to
/// reach for it, and being written for a model to read they are long: the AWS
/// set alone is nineteen thousand characters: while `skill(action: list)` hands
/// the same descriptions back on demand. Paying for them on every request, to
/// pick one out of a list the model most often does not need, is the cost this
/// keeps off the prompt; what the prompt needs is that a model can tell a skill
/// exists and name it.
///
/// The block is bounded, and a skill that does not fit is named in a count
/// rather than dropped in silence: a model that cannot see a skill it needs has
/// no way to ask for it, so the prompt has to say that there are more.
pub(super) fn skills_block(skills: &[String]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut block = String::from(norte_code_prompts::SKILLS_PREAMBLE);
    block.push('\n');
    let mut listed = 0usize;
    // The count line is written after the loop and its length varies, so
    // reserve enough room for the largest count it could report.
    let total_skills = skills.len().to_string();
    let overflow = norte_code_prompts::fill(
        norte_code_prompts::SKILLS_OVERFLOW,
        &[(norte_code_prompts::PromptVariable::Count, &total_skills)],
    );
    let budget = MAX_SKILLS_BLOCK_CHARS.saturating_sub(overflow.chars().count());
    let mut block_chars = block.chars().count();
    for name in skills {
        let line = format!("- `{name}`\n");
        if block_chars.saturating_add(line.chars().count()) > budget {
            break;
        }
        block_chars = block_chars.saturating_add(line.chars().count());
        block.push_str(&line);
        listed = listed.saturating_add(1);
    }
    let skipped = skills.len().saturating_sub(listed);
    if skipped > 0 {
        let skipped = skipped.to_string();
        block.push_str(&norte_code_prompts::fill(
            norte_code_prompts::SKILLS_OVERFLOW,
            &[(norte_code_prompts::PromptVariable::Count, &skipped)],
        ));
    }
    block.trim_end().to_owned()
}

/// Appends project instructions to the base prompt. They are repository
/// guidance, not a replacement for the user's request or the safety rules.
pub(super) fn compose_system_prompt(
    base: &str,
    project: Option<&ProjectInstructions>,
    skills: &[String],
) -> String {
    let base = base.trim_end();
    let skills = skills_block(skills);
    let mut prompt = String::new();
    for part in [base, skills.as_str()] {
        if part.is_empty() {
            continue;
        }
        if !prompt.is_empty() {
            prompt.push_str("\n\n");
        }
        prompt.push_str(part);
    }
    let Some(project) = project else {
        return prompt;
    };
    let project_path = project.path.display().to_string();
    let mut header = norte_code_prompts::fill(
        norte_code_prompts::PROJECT_INSTRUCTIONS_HEADER,
        &[(norte_code_prompts::PromptVariable::Path, &project_path)],
    );
    header.push('\n');
    if prompt.is_empty() {
        format!("{header}{}", project.text)
    } else {
        format!("{prompt}\n\n{header}{}", project.text)
    }
}
