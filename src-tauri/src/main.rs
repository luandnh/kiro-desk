#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // Allow kiro-cli to spawn the bundled desktop binary directly as its stdio MCP server
    // without initializing any GUI or writing non-protocol output to stdout.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        return match kiro_desk_mcp::server::run_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("kiro-desk mcp: {err}");
                ExitCode::FAILURE
            }
        };
    }

    kiro_desk_tauri_lib::run();
    ExitCode::SUCCESS
}
