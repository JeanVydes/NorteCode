//! Plans: the Markdown document the model proposes and the repository that keeps it.

pub mod document;
mod repository;

pub use repository::PlanError;
pub(crate) use repository::{PlanRepository, PlanTool, is_review_action};
