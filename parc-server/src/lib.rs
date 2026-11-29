pub mod background;
pub mod extract_filler;
pub mod jsonrpc;
pub mod mcp;
pub mod meaning;
pub mod methods;
pub mod router;
pub mod transport;

use std::path::PathBuf;
use std::sync::Arc;

use router::Router;

#[derive(Debug, Clone)]
pub enum TransportMode {
    Stdio,
    Socket { path: PathBuf },
}

/// How long requests still running at shutdown get to finish.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Run the parc JSON-RPC server for `vault_path` until its input ends (stdio)
/// or it is told to stop (SIGINT, SIGTERM). With `background`, the vault's
/// meaning vectors and attachment text are also kept up to date. At the end,
/// running requests get [`SHUTDOWN_GRACE`], and the background workers finish
/// what they are doing and give up their leases.
pub fn serve(
    vault_path: PathBuf,
    transport: TransportMode,
    background: bool,
) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let router = Arc::new(if background {
        Router::with_meaning(vault_path)
    } else {
        Router::new(vault_path)
    });
    let result = runtime.block_on(async move {
        match transport {
            TransportMode::Stdio => transport::run_stdio(router).await,
            TransportMode::Socket { path } => transport::run_socket(router, path).await,
        }
    });
    runtime.shutdown_timeout(SHUTDOWN_GRACE);
    result
}
