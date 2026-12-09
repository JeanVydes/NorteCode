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

use std::collections::BTreeMap;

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

    /// The messages from the root down to `head`, in one query.
    ///
    /// The port's default walks the chain and then reads each node, which is
    /// two round trips per message. A recursive CTE walks it in the database
    /// and joins the payload as it goes, so a 10 000-node history is one
    /// statement instead of 20 000.
    ///
    /// The cycle guard is the `UNION`, not a path string: it keeps only
    /// distinct `(id, parent)` rows, so a node reached twice is dropped and the
    /// walk ends. Carrying the visited ids as text and searching them per level
    /// is quadratic in the depth: measured on this host, 69 ms at 1 000 nodes,
    /// 5.6 s at 10 000 and 191 s at 50 000. The rows come back unordered, so
    /// the order is rebuilt here, from `head` up to the root.
    async fn history(&self, head: Option<NodeId>) -> StoreResult<Vec<norte::Message>> {
        use sea_orm::{ConnectionTrait, Statement};

        let Some(head) = head else {
            return Ok(Vec::new());
        };
        let statement = Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "WITH RECURSIVE chain(id, parent) AS (\
                 SELECT id, parent FROM nodes WHERE id = ?1 \
                 UNION \
                 SELECT n.id, n.parent FROM nodes n JOIN chain ON n.id = chain.parent\
             ) \
             SELECT chain.id, chain.parent, nodes.data FROM chain \
             JOIN nodes ON nodes.id = chain.id",
            [head.to_string().into()],
        );
        let rows = self
            .db
            .query_all_raw(statement)
            .await
            .map_err(Fault::from)?;
        let mut by_id: BTreeMap<String, (Option<String>, String)> = BTreeMap::new();
        for row in &rows {
            let id: String = row.try_get("", "id").map_err(Fault::from)?;
            let parent: Option<String> = row.try_get("", "parent").map_err(Fault::from)?;
            let data: String = row.try_get("", "data").map_err(Fault::from)?;
            by_id.insert(id, (parent, data));
        }
        // From `head` up to the root, then oldest first. A repeat is a cycle and
        // a parent with no row is a broken chain: both are errors, and they are
        // not the same one.
        let mut chain = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = Some(head.to_string());
        while let Some(current) = cursor.take() {
            if !seen.insert(current.clone()) {
                let at = current.parse().unwrap_or(head);
                return Err(StoreError::InvalidInput(format!(
                    "the stored graph has a cycle at node {at}"
                )));
            }
            let Some((parent, data)) = by_id.get(&current) else {
                let missing = current.parse().unwrap_or(head);
                return Err(StoreError::NodeNotFound(missing));
            };
            let length = i64::try_from(data.len()).unwrap_or(i64::MAX);
            if length > MAX_NODE_JSON_BYTES {
                return Err(StoreError::from(oversized_node(length)));
            }
            let node: Node = decode(data, "node").map_err(StoreError::from)?;
            chain.push(node.message);
            cursor.clone_from(parent);
        }
        chain.reverse();
        Ok(chain)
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
    }
    // A cycle among the new nodes: each parent is followed through the commit's
    // own nodes, and meeting a node twice is a loop. A parent outside the
    // commit is an older node, which is what a fork is.
    refuse_cycles(&commit.nodes)?;
    for node in &commit.nodes {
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

/// Refuses a commit whose new nodes form a cycle.
///
/// Each parent is followed through the commit's own nodes only: a parent
/// outside it is an older node, which is what a fork or a rewind is. Meeting a
/// node twice is a loop no reader could walk out of.
fn refuse_cycles(nodes: &[Node]) -> std::result::Result<(), Fault> {
    let parents: BTreeMap<NodeId, Option<NodeId>> =
        nodes.iter().map(|node| (node.id, node.parent)).collect();
    for node in nodes {
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = Some(node.id);
        while let Some(current) = cursor {
            if !seen.insert(current) {
                return Err(Fault::InvalidInput(format!(
                    "the commit has a cycle at node {current}"
                )));
            }
            cursor = parents.get(&current).copied().flatten();
        }
    }
    Ok(())
}
