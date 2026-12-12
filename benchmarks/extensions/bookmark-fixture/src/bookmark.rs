//! Independent bookmark strategy. No store, service, RAEP or native loading APIs.
use norte_code_plugin_api::{
    ExtensionError, HistoryWindowCursor, HistoryWindowOutcome, SessionAction, SessionOperations,
    StateSnapshot, StateValue,
};

pub(crate) struct Bookmark;
const SCHEMA: u32 = 1;

async fn page(
    ops: &dyn SessionOperations,
    cursor: Option<HistoryWindowCursor>,
) -> Result<(String, Option<HistoryWindowCursor>), ExtensionError> {
    match ops.history(cursor, 1).await?.outcome {
        HistoryWindowOutcome::Page { items, next } => match items.as_slice() {
            [item] => Ok((item.id.clone().ok_or(ExtensionError::Invalid)?, next)),
            _ => Err(ExtensionError::Invalid),
        },
        _ => Err(ExtensionError::Unavailable),
    }
}

fn describe(snapshot: StateSnapshot) -> Result<String, ExtensionError> {
    let rev = snapshot.revision;
    let Some(value) = snapshot.value else {
        return Ok(format!("bookmark revision={rev} absent"));
    };
    if value.schema() != SCHEMA {
        return Err(ExtensionError::Invalid);
    }
    let Some((bytes, id)) = value.bytes().split_first_chunk::<8>() else {
        return Err(ExtensionError::Invalid);
    };
    let sequence = u64::from_be_bytes(*bytes);
    let id = std::str::from_utf8(id).map_err(|_| ExtensionError::Invalid)?;
    Ok(format!(
        "bookmark revision={rev} sequence={sequence} item={id}"
    ))
}

#[async_trait::async_trait]
impl SessionAction for Bookmark {
    async fn run(
        &self,
        arguments: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        match arguments {
            [action] if action == "get" => describe(ops.state().await?),
            [action, expected] if action == "save" => {
                let revision = expected.parse().map_err(|_| ExtensionError::Invalid)?;
                let (latest, next) = page(ops, None).await?;
                let cursor = next.ok_or(ExtensionError::Invalid)?;
                let (older, _) = page(ops, Some(cursor)).await?;
                if latest == older {
                    return Err(ExtensionError::Invalid);
                }
                let observation = ops.observe(None).await?;
                let mut bytes = observation.sequence.to_be_bytes().to_vec();
                bytes.extend_from_slice(latest.as_bytes());
                // Only a public item id and observation sequence are persisted, not its content.
                match ops
                    .compare_exchange(revision, StateValue::new(SCHEMA, bytes)?)
                    .await
                {
                    Ok(updated) => describe(updated),
                    Err(ExtensionError::Conflict { current }) => {
                        Ok(format!("bookmark conflict revision={current}"))
                    }
                    Err(other) => Err(other),
                }
            }
            _ => Err(ExtensionError::Invalid),
        }
    }

    async fn present(
        &self,
        arguments: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<norte_code_plugin_api::ActionOutput, ExtensionError> {
        use norte_code_plugin_api::{ActionOffer, ActionOutput, CommandName};
        use norte_code_wire::plugin_widgets::{Widget, WidgetView};
        let message = self.run(arguments, ops).await?;
        Ok(ActionOutput {
            view: Some(WidgetView {
                title: Some("Session bookmark".into()),
                content: vec![Widget::List {
                    items: vec![message.clone()],
                }],
            }),
            actions: vec![ActionOffer {
                label: "Refresh bookmark".into(),
                command: CommandName::new(super::ID).map_err(|_| ExtensionError::Invalid)?,
                arguments: vec!["get".into()],
            }],
            message,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadBookmark {
    expected_revision: u64,
}

#[async_trait::async_trait]
impl norte_code_plugin_api::TypedSessionTool<ReadBookmark> for Bookmark {
    async fn run(
        &self,
        args: ReadBookmark,
        ops: &dyn SessionOperations,
    ) -> Result<norte_code_plugin_api::SessionToolText, ExtensionError> {
        let snapshot = ops.state().await?;
        if snapshot.revision != args.expected_revision {
            return Err(ExtensionError::Conflict {
                current: snapshot.revision,
            });
        }
        norte_code_plugin_api::SessionToolText::new(describe(snapshot)?)
    }
}
