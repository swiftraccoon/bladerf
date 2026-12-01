//! A browser console for launching one passive RX1 session and inspecting its evidence.

#![forbid(unsafe_code)]

mod access;
mod archive;
mod engine;
mod evidence;
mod progress;
mod recovery;
mod scan;
mod sweep;
mod view;
mod web;

use std::future::IntoFuture;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

use access::Access;
use archive::{Archive, WhenFull};
use engine::Engine;

#[derive(Parser)]
#[command(about = "Serve the live RF observatory console")]
struct Arguments {
    /// Address and port for the browser console. LAN listeners require pairing.
    #[arg(long, default_value = "127.0.0.1:8787")]
    listen: SocketAddr,
    /// Repository root containing the release receiver and decoder binaries.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    /// Maximum decoded archive size in MiB, including staging space.
    #[arg(long, default_value_t = 256, value_parser = clap::value_parser!(u64).range(2..=1_048_576))]
    archive_mib: u64,
    /// Stop when the archive fills, or explicitly rotate the oldest chunks.
    #[arg(long, value_enum, default_value_t = WhenFull::Stop)]
    when_full: WhenFull,
    /// Recover completed observations from a stopped session and exit.
    #[arg(long, value_name = "SESSION_DIRECTORY_NAME")]
    recover_session: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Arguments::parse();
    if let Some(name) = args.recover_session {
        let workspace = args.workspace.canonicalize().context("locate workspace")?;
        let archive = Archive::with_limits(&workspace, args.archive_mib, args.when_full)?;
        return recovery::recover(&workspace, &name, &archive);
    }
    let engine = Arc::new(
        Engine::with_storage(args.workspace, args.archive_mib, args.when_full)
            .context("locate workspace")?,
    );
    let listener = TcpListener::bind(args.listen)
        .await
        .context("bind dashboard listener")?;
    let address = listener.local_addr()?;
    let access = Access::new(address)?;
    eprintln!("RF dashboard listening on http://{address}");
    if let Some(code) = access.pairing_code() {
        eprintln!("Browser pairing code: {code}");
    }
    let app = web::router(engine.clone(), access);
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let (close, closing) = tokio::sync::oneshot::channel();
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = closing.await;
        })
        .into_future();
    tokio::pin!(server);
    let finished = tokio::select! {
        result = &mut server => Some(result),
        _ = interrupt.recv() => None,
        _ = terminate.recv() => None,
    };
    // Stop receiver admission even if a browser leaves an HTTP request open.
    let _ = close.send(());
    let cleanup = tokio::task::spawn_blocking(move || engine.shutdown());
    let result = match finished {
        Some(result) => result,
        None => tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap_or(Ok(())),
    };
    cleanup.await??;
    result.context("serve RF dashboard")
}
