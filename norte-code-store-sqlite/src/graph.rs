//! Norte's conversation graph: sessions and their node tree.
//!
//! The rows go through the entities in [`crate::entity`], so a column is named
//! once: a node is inserted as a [`nodes::ActiveModel`], the compare-and-swap
//! reads and writes a [`sessions::ActiveModel`], and the tree is walked with
//! the query builder. The JSON payloads keep the same encoding the store has
//! always written.

use super::{
    Commit, Fault, MAX_NODE_JSON_BYTES, Node, NodeId, Session, SessionId, SqliteStore, Store,
    StoreError, StoreResult, async_trait, decode, decode_session, encode, encode_session,
};
use crate::entity::{nodes, session_node_owners, sessions};
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set, TransactionTrait,
};

/// A node payload longer than this is refused before it is parsed.
fn oversized_node(length: i64) -> Fault {
    Fault::Corrupt {
        what: "node".to_owned(),
        reason: format!("its JSON of {length} bytes exceeds {MAX_NODE_JSON_BYTES}"),
    }
}

#[async_trait]
impl Store for SqliteStore {
    async fn commit(&self, commit: Commit) -> StoreResult<Session> {
        commit.validate().map_err(StoreError::from)?;
        let session_id = commit.session_id;
        let transaction = self.db.begin().await.map_err(Fault::from)?;
        let session = commit_session(&transaction, commit, session_id)
            .await
            .map_err(StoreError::from)?;
        transaction.commit().await.map_err(Fault::from)?;
        Ok(session)
    }

    async fn load(&self, session: SessionId) -> StoreResult<Session> {
        let row = sessions::Entity::find_by_id(session.to_string())
            .one(&self.db)
            .await
            .map_err(Fault::from)?;
        row.map_or_else(
            || Err(StoreError::SessionNotFound(session)),
            |row| decode_session(&row.data).map_err(StoreError::from),
        )
    }

    async fn node(&self, id: NodeId) -> StoreResult<Node> {
        let row = nodes::Entity::find()
            .filter(nodes::Column::Id.eq(id.to_string()))
            .one(&self.db)
            .await
            .map_err(Fault::from)?;
        row.map_or_else(
            || Err(StoreError::NodeNotFound(id)),
            |row| {
                let length = i64::try_from(row.data.len()).unwrap_or(i64::MAX);
                if length > MAX_NODE_JSON_BYTES {
                    return Err(StoreError::from(oversized_node(length)));
                }
                decode(&row.data, "node").map_err(StoreError::from)
            },
        )
    }

    async fn ancestors(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        let mut chain = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = Some(id.to_string());
        while let Some(current) = cursor {
            // The rows are data: a cycle written by an older build or by hand
            // would otherwise query forever.
            if !seen.insert(current.clone()) {
                return Err(StoreError::InvalidInput(format!(
                    "the stored graph has a cycle at node {current}"
                )));
            }
            let row = nodes::Entity::find()
                .filter(nodes::Column::Id.eq(current.clone()))
                .select_only()
                .column(nodes::Column::Parent)
                .into_tuple::<Option<String>>()
                .one(&self.db)
                .await
                .map_err(Fault::from)?;
            match row {
                None => return Err(StoreError::NodeNotFound(id)),
                Some(parent) => {
                    chain.push(current);
                    cursor = parent;
                }
            }
        }
        chain.reverse();
        chain
            .into_iter()
            .map(|value| value.parse().map_err(StoreError::from))
            .collect()
    }

    async fn children(&self, id: NodeId) -> StoreResult<Vec<NodeId>> {
        let ids = nodes::Entity::find()
            .filter(nodes::Column::Parent.eq(id.to_string()))
            .order_by_asc(nodes::Column::Seq)
            .select_only()
            .column(nodes::Column::Id)
            .into_tuple::<String>()
            .all(&self.db)
            .await
            .map_err(Fault::from)?;
        ids.into_iter()
            .map(|value| value.parse().map_err(StoreError::from))
            .collect()
    }
}

/// One commit: the compare-and-swap, the new nodes and the session row, in one
/// transaction.
async fn commit_session(
    transaction: &DatabaseTransaction,
    commit: Commit,
    session_id: SessionId,
) -> std::result::Result<Session, Fault> {
    let existing = sessions::Entity::find_by_id(session_id.to_string())
        .one(transaction)
        .await
        .map_err(Fault::from)?;
    let mut session = match (commit.expected_version, existing) {
        (None, Some(row)) => {
            return Err(Fault::Conflict {
                session: session_id,
                expected: None,
                actual: u64::try_from(row.version).unwrap_or(0),
            });
        }
        (None, None) => {
            let mut session = Session::new();
            session.id = session_id;
            session
        }
        (Some(_), None) => return Err(Fault::SessionNotFound(session_id)),
        (Some(expected), Some(row)) => {
            let actual = u64::try_from(row.version).unwrap_or(0);
            if actual != expected {
                return Err(Fault::Conflict {
                    session: session_id,
                    expected: Some(expected),
                    actual,
                });
            }
            decode_session(&row.data)?
        }
    };
    for node in &commit.nodes {
        let exists = nodes::Entity::find()
            .filter(nodes::Column::Id.eq(node.id.to_string()))
            .select_only()
            .column(nodes::Column::Seq)
            .into_tuple::<i64>()
            .one(transaction)
            .await
            .map_err(Fault::from)?;
        if exists.is_some() {
            return Err(Fault::InvalidInput(format!(
                "node {} already exists",
                node.id
            )));
        }
        let data = encode(node, "node")?;
        let length = i64::try_from(data.len()).unwrap_or(i64::MAX);
        if length > MAX_NODE_JSON_BYTES {
            // A node this size could never be read back: refusing it here is
            // the same error a later read would give, before it is stored.
            return Err(oversized_node(length));
        }
        nodes::ActiveModel {
            id: Set(node.id.to_string()),
            parent: Set(node.parent.map(|parent| parent.to_string())),
            data: Set(data),
            ..Default::default()
        }
        .insert(transaction)
        .await
        .map_err(Fault::from)?;
        session_node_owners::ActiveModel {
            session_id: Set(session_id.to_string()),
            node_id: Set(node.id.to_string()),
        }
        .insert(transaction)
        .await
        .map_err(Fault::from)?;
    }
    commit.apply(&mut session);
    let data = encode_session(&session)?;
    let version = i64::try_from(session.version).unwrap_or(i64::MAX);
    sessions::Entity::insert(sessions::ActiveModel {
        id: Set(session.id.to_string()),
        version: Set(version),
        data: Set(data),
    })
    .on_conflict(
        OnConflict::column(sessions::Column::Id)
            .update_columns([sessions::Column::Version, sessions::Column::Data])
            .to_owned(),
    )
    .exec(transaction)
    .await
    .map_err(Fault::from)?;
    Ok(session)
}
