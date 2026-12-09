//! Listener admission and orderly shutdown of the domain and transport.
use crate::{NorteCodeRaepHost, Service, router};
use std::{sync::Arc, time::Duration};

const TRANSPORT_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) async fn serve(
    listener: tokio::net::TcpListener,
    host: Arc<NorteCodeRaepHost>,
    service: Arc<Service>,
) -> Result<(), Box<dyn std::error::Error>> {
    let delegation = host.spawn_delegation_drain()?;
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = axum::serve(listener, router(Arc::clone(&host))).with_graceful_shutdown(async {
        let _ = stopped.await;
    });
    let server = std::future::IntoFuture::into_future(server);
    tokio::pin!(server);

    // Signal axum before draining domain work, so it stops accepting new connections.
    let outcome = tokio::select! {
        result = &mut server => Some(result),
        () = shutdown_signal() => None,
    };
    let _ = stop.send(());
    host.close_turn_admission();
    let drained = service.shutdown().await;
    delegation.abort();
    if let Err(error) = delegation.await
        && !error.is_cancelled()
    {
        tracing::warn!(%error, "delegation event drain failed");
    }
    // A stalled store or service must never be reported as a successful drain.
    // Timing out this wait does not abandon the host-owned shutdown task.
    let forwarded =
        tokio::time::timeout(TRANSPORT_DRAIN_TIMEOUT, host.shutdown_turn_streams()).await;
    drained?;
    forwarded?;
    if let Some(result) = outcome {
        result?;
    } else {
        // A client holding a connection open must not indefinitely postpone process exit.
        tokio::time::timeout(TRANSPORT_DRAIN_TIMEOUT, server).await??;
    }
    Ok(())
}

/// Stops the server when the process is asked to stop.
///
/// The terminal asks with `Ctrl+C` and `kill` asks with `SIGTERM`, and both
/// are handled here. Handling them matters for a server that was started in
/// the background: the shell leaves `SIGINT` ignored in a background job, so
/// without a handler of its own the server would ignore the signal that
/// usually stops it.
async fn shutdown_signal() {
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
