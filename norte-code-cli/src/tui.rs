//! Keep lifecycle coordination outside the runtime shared by session and terminal.
use crate::{connection, service};
use norte_code_client::prompt::{Binding, open_session};
use std::io;

pub fn run(force: bool, session: Option<&str>) -> Result<(), String> {
    let (endpoint, agent) = connection::configured()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|_| "could not start terminal runtime")?;
    norte_code_tui::lifecycle::run_with_lifecycle(
        |active| {
            if active && force {
                return Err(io::Error::other("another terminal is using this service"));
            }
            service::prepare_for_tui(active, force).map_err(io::Error::other)
        },
        || {
            runtime.block_on(async {
                let selected = session.is_none().then_some(agent.as_str());
                let id = open_session(&endpoint, Binding::HttpSse, selected, session)
                    .await
                    .map_err(|_| {
                        io::Error::other(
                            "could not open terminal session; reconcile before retrying",
                        )
                    })?;
                norte_code_tui::run_prompt(endpoint, id).await.map_err(|_| {
                    io::Error::other("terminal session failed; reconcile before retrying")
                })
            })
        },
        || {
            if force {
                service::stop_after_tui().map_err(io::Error::other)
            } else {
                Ok(())
            }
        },
    )
    .map_err(|e| e.to_string())
}
