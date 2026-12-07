//! The terminal interface, in this process, with the same screen and keyboard loop as the standalone binary.

use std::io;

use crate::service;

pub fn run(force: bool) -> io::Result<()> {
    norte_code_tui::lifecycle::run_with_lifecycle(
        |active| service::prepare_for_tui(active, force).map_err(io::Error::other),
        || {
            if force {
                service::stop_after_tui().map_err(io::Error::other)
            } else {
                Ok(())
            }
        },
    )
}
