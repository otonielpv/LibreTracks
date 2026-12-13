//! `libretracks-mcp-bridge`: see the library. Nothing but JSON-RPC on stdout.

use std::io::{self, BufReader};

use libretracks_mcp_bridge::{run_with_grace, FileEndpoint, RESTART_GRACE};

fn main() {
    let source = FileEndpoint::new(FileEndpoint::default_dir());
    let stdin = io::stdin();
    let stdout = io::stdout();
    if let Err(error) = run_with_grace(BufReader::new(stdin.lock()), stdout.lock(), &source, RESTART_GRACE) {
        eprintln!("libretracks-mcp-bridge: {error}");
        std::process::exit(1);
    }
}
