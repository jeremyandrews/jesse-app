//! `jesse-search-mcp`: the bridge's `web_search` tool, spoken as MCP over stdio.
//!
//! A transport and nothing else, for the reason `jesse-places-mcp` is one: the child's MCP
//! config names it by BARE NAME, resolved from the child's `PATH`, so it reads the same on
//! every deployment. The logic, the provider order (Exa, then Parallel, then Brave), the
//! cooldown, the daily cap and the key handling live in `jesse_bridge::websearch`.
//!
//! Keys are read once, here, at startup: from `JESSE_SEARCH_*_API_KEY` when set, else from the
//! login Keychain. One stderr line says where each came from, never what it is. With no key at
//! all the server still starts and advertises `web_search`, which then answers that no search
//! provider is configured.

use jesse_bridge::{serve_search_mcp, SearchClient, SearchConfig};
use tokio::io::BufReader;

#[tokio::main]
async fn main() {
    let client = match SearchClient::new(SearchConfig::from_env()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("jesse-search-mcp: {e}");
            std::process::exit(1);
        }
    };
    client.log_key_sources();
    serve_search_mcp(
        &client,
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
    )
    .await;
}
