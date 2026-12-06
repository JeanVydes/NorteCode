//! The SQL a request query turns into.
//!
//! The query itself is a wire type, because it travels; the SQL is the
//! server's business, so it lives here.

use std::fmt::Write as _;

use norte_code_wire::request_query::{Match, RequestQuery, column};

/// What a query becomes in SQL.
pub trait RequestQuerySql {
    /// The `WHERE` clause and the values it binds, in order.
    fn where_clause(&self) -> (String, Vec<String>);
    /// The `ORDER BY` clause, with a stable tie-break.
    fn order_clause(&self) -> String;
    /// The `LIMIT`/`OFFSET` clause and its values.
    fn page_clause(&self) -> (String, Vec<u64>);
}

impl RequestQuerySql for RequestQuery {
    /// The `WHERE` clause and the values it binds, in order.
    fn where_clause(&self) -> (String, Vec<String>) {
        let mut clauses = Vec::new();
        let mut values = Vec::new();
        for filter in &self.filters {
            let Some(column) = column(&filter.column) else {
                continue;
            };
            let sql = column.sql;
            let clause = match &filter.match_ {
                Match::Eq(value) => {
                    values.push(value.clone());
                    format!("{sql} = ?{}", values.len())
                }
                Match::Prefix(value) => {
                    values.push(format!("{value}%"));
                    format!("{sql} LIKE ?{}", values.len())
                }
                Match::Contains(value) => {
                    values.push(format!("%{value}%"));
                    format!("{sql} LIKE ?{}", values.len())
                }
                Match::Min(value) => {
                    values.push(value.clone());
                    format!("{sql} >= ?{}", values.len())
                }
                Match::Max(value) => {
                    values.push(value.clone());
                    format!("{sql} <= ?{}", values.len())
                }
                Match::In(items) => {
                    if items.is_empty() {
                        "0".to_owned()
                    } else {
                        let mut marks = Vec::new();
                        for item in items {
                            values.push(item.clone());
                            marks.push(format!("?{}", values.len()));
                        }
                        format!("{sql} IN ({})", marks.join(", "))
                    }
                }
                Match::Null => format!("{sql} IS NULL"),
                Match::NotNull => format!("{sql} IS NOT NULL"),
            };
            clauses.push(clause);
        }
        let where_ = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        (where_, values)
    }

    /// The `ORDER BY` clause; `started_at, id` when the query names none, so a
    /// page is stable.
    fn order_clause(&self) -> String {
        if self.order.is_empty() {
            return " ORDER BY started_at, id".to_owned();
        }
        let mut clause = String::new();
        for (index, order) in self.order.iter().enumerate() {
            let Some(column) = column(&order.column) else {
                continue;
            };
            if index > 0 {
                clause.push_str(", ");
            }
            let direction = if order.descending { "DESC" } else { "ASC" };
            let _ = write!(clause, "{} {direction}", column.sql);
        }
        // The id breaks ties, so two rows of the same second never swap pages.
        if clause.is_empty() {
            " ORDER BY started_at, id".to_owned()
        } else {
            format!(" ORDER BY {clause}, id")
        }
    }

    /// The `LIMIT`/`OFFSET` clause and its values.
    fn page_clause(&self) -> (String, Vec<u64>) {
        match (self.limit, self.offset) {
            (None, None) => (String::new(), Vec::new()),
            (Some(limit), None) => (" LIMIT ?".to_owned(), vec![limit]),
            (None, Some(offset)) => (" LIMIT -1 OFFSET ?".to_owned(), vec![offset]),
            (Some(limit), Some(offset)) => (" LIMIT ? OFFSET ?".to_owned(), vec![limit, offset]),
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/request_query.rs"]
mod tests;
