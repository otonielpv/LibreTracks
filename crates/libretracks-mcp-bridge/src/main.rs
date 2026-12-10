//! `libretracks-mcp-bridge`: see the library. Nothing but JSON-RPC on stdout.

use std::io::{self, BufReader};

use libretracks_mcp_bridge::{run, FileEndpoint};

fn main() {
    let source = FileEndpoint::new(FileEndpoint::default_dir());
    let stdin = io::stdin();
    let stdout = io::stdout();
    if let Err(error) = run(BufReader::new(stdin.lock()), stdout.lock(), &source) {
        eprintln!("libretracks-mcp-bridge: {error}");
        std::process::exit(1);
    }
}
