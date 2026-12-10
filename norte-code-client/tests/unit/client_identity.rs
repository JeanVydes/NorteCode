use super::RestClient;

#[tokio::test]
async fn paired_command_and_event_clients_share_identity_but_independent_clients_do_not() {
    let a = RestClient::new("http://127.0.0.1:1", "").expect("local client");
    let b = RestClient::new("http://127.0.0.1:1", "").expect("independent client");
    let stream = a
        .streaming_companion("session", "reviewer")
        .expect("paired stream");
    let mut headers = reqwest::header::HeaderMap::new();
    stream.add_client_id_header(&mut headers);
    let header = headers
        .get("x-norte-client-id")
        .expect("attachment header")
        .to_str()
        .expect("generated id");
    assert_eq!(header, a.client_id);
    assert_ne!(header, b.client_id);
}
