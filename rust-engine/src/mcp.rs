//! Model Context Protocol (MCP) server for the engine.
//!
//! The server speaks JSON-RPC 2.0 on stdin and stdout, with one message on each line. It
//! supports the protocol versions 2024-11-05, 2025-03-26 and 2025-06-18. The page
//! `docs/studio5/mcp.md` describes the tools, the resources and the limits.
//!
//! All file access goes through `StudioSession::io`. The server gives the session a confined
//! policy, so no command, default path, preset or replayed action can read outside the read
//! root or write outside the write root.
//!
//! The command-line program uses [`catalog`], [`document`], [`preview`], [`run`] and
//! [`tools`] too, so both programs give the same data.

use std::io;
use std::path::PathBuf;

use crate::io_policy::IoPolicy;
use crate::session::StudioSession;

mod base_params;
pub mod catalog;
pub mod control;
pub mod document;
pub mod formats;
pub mod lines;
pub mod paint;
pub mod preview;
pub mod prompts;
pub mod protocol;
pub mod resources;
pub mod run;
pub mod schema;
pub mod server;
pub mod tools;
pub mod window;

pub use server::{ServerOptions, serve, serve_window};

/// Runs the server on stdin and stdout until stdin closes.
///
/// Both roots must be absolute paths of directories that exist. The session starts with the
/// showcase document.
pub fn run_mcp_stdio(read_root: PathBuf, write_root: PathBuf) -> Result<(), String> {
    run_mcp_stdio_with(read_root, write_root, ServerOptions::default())
}

/// As [`run_mcp_stdio`], with options.
pub fn run_mcp_stdio_with(
    read_root: PathBuf,
    write_root: PathBuf,
    options: ServerOptions,
) -> Result<(), String> {
    let policy = IoPolicy::confined(&read_root, &write_root)?;
    let mut session = StudioSession::new_showcase_doc();
    session.io = policy;
    serve(&mut session, io::stdin(), io::stdout(), options)
}
