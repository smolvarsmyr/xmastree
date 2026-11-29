//! Headless command line tool: MCP server, playback, previews and conversions without the GUI.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(xmastree_mcp::cli::run(&args));
}
