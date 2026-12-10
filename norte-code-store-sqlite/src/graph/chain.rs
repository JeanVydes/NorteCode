//! Single-statement, cycle-safe reads of an entire ancestor chain. The
//! identity-only projection never selects or allocates stored message JSON.
use super::{Fault, NodeId, SqliteStore, StoreError, StoreResult};
use sea_orm::{ConnectionTrait, DatabaseBackend, QueryResult, Statement};
use std::collections::{HashMap, HashSet};

pub(super) async fn read<T>(
    store: &SqliteStore,
    head: NodeId,
    projection: &'static str,
    mut value: impl FnMut(NodeId, &QueryResult) -> StoreResult<T>,
) -> StoreResult<Vec<T>> {
    // UNION rather than UNION ALL guarantees termination even with a corrupt cycle.
    // Both projection strings are repository constants. The node id is a bound parameter.
    let sql = format!(
        "WITH RECURSIVE chain(id, parent) AS (\
        SELECT id, parent FROM nodes WHERE id = ?1 UNION \
        SELECT n.id, n.parent FROM nodes n JOIN chain ON n.id = chain.parent) {projection}"
    );
    let query =
        Statement::from_sql_and_values(DatabaseBackend::Sqlite, sql, [head.to_string().into()]);
    let rows = store.db.query_all_raw(query).await.map_err(Fault::from)?;
    let mut edges = HashMap::with_capacity(rows.len());
    for row in &rows {
        let id: String = row.try_get("", "id").map_err(Fault::from)?;
        let parent: Option<String> = row.try_get("", "parent").map_err(Fault::from)?;
        let id: NodeId = id.parse().map_err(StoreError::from)?;
        let parent = parent
            .map(|v| v.parse())
            .transpose()
            .map_err(StoreError::from)?;
        edges.insert(id, (parent, value(id, row)?));
    }
    let mut chain = Vec::with_capacity(edges.len());
    let mut visited = HashSet::new();
    let mut cursor = Some(head);
    while let Some(id) = cursor.take() {
        if !visited.insert(id) {
            return Err(StoreError::InvalidInput(format!(
                "the stored graph has a cycle at node {id}"
            )));
        }
        let (parent, item) = edges.remove(&id).ok_or(StoreError::NodeNotFound(id))?;
        cursor = parent;
        chain.push(item);
    }
    chain.reverse();
    Ok(chain)
}
