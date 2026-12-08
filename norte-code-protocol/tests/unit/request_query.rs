//! The SQL a request query turns into.

use norte_code_wire::request_query::{Match, Order, RequestQuery};

use super::RequestQuerySql;

fn query(
    filters: &[(&str, &str)],
    order: &[&str],
    limit: Option<u64>,
    offset: Option<u64>,
) -> RequestQuery {
    RequestQuery {
        filters: filters
            .iter()
            .map(|(column, value)| norte_code_wire::request_query::Filter {
                column: column.parse().expect("column"),
                match_: Match::parse(value),
            })
            .collect(),
        order: order
            .iter()
            .map(|word| Order::parse(word).expect("column"))
            .collect(),
        limit,
        offset,
    }
}

#[test]
fn every_filter_is_anded_with_a_bound_value() {
    let (clause, values) = query(
        &[("provider", "subq"), ("model", "~savant")],
        &[],
        None,
        None,
    )
    .where_clause();
    assert_eq!(clause, " WHERE provider = ?1 AND model LIKE ?2");
    assert_eq!(values, ["subq", "%savant%"]);
}

#[test]
fn an_in_filter_lists_every_value() {
    let (clause, values) = query(&[("status", "ok|error")], &[], None, None).where_clause();
    assert_eq!(clause, " WHERE status IN (?1, ?2)");
    assert_eq!(values, ["ok", "error"]);
}

#[test]
fn a_null_filter_has_no_value() {
    let (clause, values) = query(&[("error", "null")], &[], None, None).where_clause();
    assert_eq!(clause, " WHERE error IS NULL");
    assert_eq!(values, Vec::<String>::new());
}

#[test]
fn no_filters_is_no_where() {
    let (clause, values) = query(&[], &[], None, None).where_clause();
    assert_eq!(clause, String::new());
    assert_eq!(values, Vec::<String>::new());
}

#[test]
fn the_order_breaks_ties_by_id() {
    assert_eq!(
        query(&[], &["-duration_ms", "provider"], None, None).order_clause(),
        " ORDER BY duration_ms DESC, provider ASC, id"
    );
    assert_eq!(
        query(&[], &[], None, None).order_clause(),
        " ORDER BY started_at, id"
    );
}

#[test]
fn paging_is_optional_and_open_ended() {
    assert_eq!(
        query(&[], &[], None, None).page_clause(),
        (String::new(), Vec::new())
    );
    assert_eq!(
        query(&[], &[], Some(10), None).page_clause(),
        (" LIMIT ?".to_owned(), vec![10])
    );
    assert_eq!(
        query(&[], &[], None, Some(20)).page_clause(),
        (" LIMIT -1 OFFSET ?".to_owned(), vec![20])
    );
    assert_eq!(
        query(&[], &[], Some(10), Some(20)).page_clause(),
        (" LIMIT ? OFFSET ?".to_owned(), vec![10, 20])
    );
}

#[test]
fn a_limit_has_no_ceiling() {
    let (_, values) = query(&[], &[], Some(u64::MAX), None).page_clause();
    assert_eq!(values, [u64::MAX]);
}

#[test]
fn a_name_that_is_not_a_column_is_refused_with_the_list() {
    let error = "nope"
        .parse::<norte_code_wire::request_query::Column>()
        .expect_err("refused");
    assert!(error.to_string().contains("nope"));
    assert!(error.to_string().contains("duration_ms"));
}

#[test]
fn every_column_can_be_filtered_and_ordered() {
    for column in norte_code_wire::request_query::Column::ALL {
        let name = column.as_str();
        assert!(
            name.parse::<norte_code_wire::request_query::Column>()
                .is_ok()
        );
        query(&[(name, "1")], &[name], None, None);
    }
}
