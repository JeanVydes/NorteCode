//! Stop transport admission before asking the host to drain.
use norte_code_agent::Service;
use std::{sync::Arc, time::Duration};

pub(super) async fn serve(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    service: Arc<Service>,
    stop: impl Future<Output = ()>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (send, stopped) = tokio::sync::oneshot::channel();
    let server = axum::serve(listener, router).with_graceful_shutdown(async {
        let _ = stopped.await;
    });
    let server = std::future::IntoFuture::into_future(server);
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => Some(result),
        () = stop => None,
    };
    let _ = send.send(());
    let drained = service.shutdown().await;
    if let Some(result) = result {
        result?;
    } else {
        tokio::time::timeout(Duration::from_secs(10), server).await??;
    }
    drained?;
    Ok(())
}

/// Stops the server when the process is asked to stop.
///
/// The terminal asks with `Ctrl+C` and `kill` asks with `SIGTERM`, and both
/// are handled here. Handling them matters for a server that was started in
/// the background: the shell leaves `SIGINT` ignored in a background job, so
/// without a handler of its own the server would ignore the signal that
/// usually stops it.
pub(super) async fn shutdown_signal() {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            eprintln!("norte-code: could not listen for Ctrl+C: {error}");
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                eprintln!("norte-code: could not listen for SIGTERM: {error}");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
    eprintln!("norte-code: shutting down");
}
