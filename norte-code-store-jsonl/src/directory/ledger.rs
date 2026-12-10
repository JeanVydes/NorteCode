//! JSON Lines request and cost ledgers.
use super::{COSTS, JsonlDirectory, REQUESTS};
use async_trait::async_trait;
use norte::Result;
use norte_code_core::costs::CostRecord;
use norte_code_core::directory::RequestLedger;
use norte_code_core::request_query_memory::{compare, keeps};
use norte_code_core::request_record::RequestRecord;

#[async_trait]
impl RequestLedger for JsonlDirectory {
    async fn record_cost(&self, record: &CostRecord) -> Result<()> {
        let record = record.clone();
        self.blocking(move |files| files.append_ledger(COSTS, std::slice::from_ref(&record)))
            .await
    }

    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>> {
        let mut rows = self
            .blocking(|files| {
                files.read_ledger::<CostRecord>(COSTS, |row| {
                    format!("{}#{}", row.session, row.index)
                })
            })
            .await?;
        rows.retain(|record| session.is_none_or(|key| record.session == key));
        rows.sort_by(|left, right| {
            (left.recorded_at, left.session.as_str(), left.index).cmp(&(
                right.recorded_at,
                right.session.as_str(),
                right.index,
            ))
        });
        Ok(rows)
    }

    async fn record_request(&self, record: &RequestRecord) -> Result<()> {
        let record = record.clone();
        self.blocking(move |files| files.append_ledger(REQUESTS, std::slice::from_ref(&record)))
            .await
    }

    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>> {
        let mut rows = self
            .blocking(|files| files.read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone()))
            .await?;
        rows.retain(|record| session.is_none_or(|key| record.session == key));
        rows.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(rows)
    }

    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>> {
        let mut rows = self
            .blocking(|files| files.read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone()))
            .await?;
        rows.retain(|record| {
            since.is_none_or(|since| record.started_at.to_rfc3339().as_str() >= since)
        });
        rows.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(rows)
    }

    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>> {
        let mut rows = self
            .blocking(|files| files.read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone()))
            .await?;
        rows.retain(|record| query.filters.iter().all(|filter| keeps(record, filter)));
        rows.sort_by(|left, right| {
            let mut order = std::cmp::Ordering::Equal;
            for rule in &query.order {
                order = order.then_with(|| compare(left, right, rule));
            }
            order.then_with(|| {
                (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
            })
        });
        let start = usize::try_from(query.offset.unwrap_or(0)).unwrap_or(usize::MAX);
        let rows = rows.into_iter().skip(start);
        Ok(match query.limit {
            Some(limit) => rows
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .collect(),
            None => rows.collect(),
        })
    }
}
