//! A single local host must be able to serve more turns than live reader permits.
use super::super::consumer::window_exchange;
use super::*;

#[tokio::test]
async fn committed_terminals_release_windows_without_repeating_inference() -> Result<()> {
    isolated(sequential, Duration::from_secs(90)).await
}

async fn sequential(path: &Path) -> Result<()> {
    const TURNS: usize = 33;
    let model = Server::start((0..TURNS).map(|_| provider_answer(REPLY)).collect());
    let input = provision(path, &model.base).await?;
    let session = input.session.clone();
    let server = open(input).await?;
    let endpoint = Endpoint::new(&format!("http://{}", server.local_addr()?), TOKEN)?;
    let (stop, stopped) = oneshot::channel();
    let client = async {
        let result = Box::pin(window_exchange(&endpoint, &session, TURNS)).await;
        let _ = stop.send(());
        result
    };
    let (network, answer) = tokio::join!(
        server.serve_until(async {
            let _ = stopped.await;
        }),
        client
    );
    network?;
    answer?;
    let store = SqliteStore::reopen_for_host(path).await?;
    store.open_session_journal(JOURNAL).await?;
    assert!(!store.session_journal_requires_reconciliation().await?);
    assert_eq!(model.recorded().len(), TURNS);
    Ok(())
}
