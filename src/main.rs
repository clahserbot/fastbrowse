//! fastbrowse — ultra-fast self-hosted media & file explorer.

mod api;
mod assets;
mod cache;
mod cli;
mod crypto;
mod error;
mod index;
mod lanes;
mod media;
mod security;
mod server;
mod state;
mod types;
mod util;

use std::sync::Arc;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use crate::cache::Cache;
use crate::cli::Cli;
use crate::error::AppResult;
use crate::index::Index;
use crate::lanes::Lanes;
use crate::media::video;
use crate::security::Security;
use crate::state::AppState;

fn main() -> AppResult<()> {
    let cli = Cli::parse();
    init_tracing(&cli);

    let workers = cli.worker_budget();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(std::cmp::max(4, num_cpus::get()))
        .max_blocking_threads(std::cmp::max(16, workers * 8))
        .thread_name("fastbrowse")
        .enable_all()
        .build()
        .map_err(|e| crate::error::AppError::internal(format!("runtime: {e}")))?;

    runtime.block_on(async move {
        std::fs::create_dir_all(&cli.cache_dir)?;
        let security = Arc::new(Security::with_cache_dir(&cli.root, &cli.cache_dir)?);
        let cache = Cache::open(
            cli.cache_dir.join("thumbs"),
            cli.disk_cache_bytes(),
            cli.ram_cache_bytes(),
        )?;
        let index = Index::open(&cli.cache_dir)?;
        let lanes = Arc::new(Lanes::new(workers, num_cpus::get()));
        let hw = video::HwAccel::probe(cli.hwaccel).await;
        tracing::info!("hardware acceleration: {} ({})", hw.label, cli.hwaccel.as_str());

        let state = AppState::new(
            cli.clone(),
            security,
            cache,
            lanes,
            index,
            hw,
            server::event_channel(),
        );
        api::fs::spawn_background(state.clone());

        let listener = server::build_listener(&cli).await?;
        let addr = match &listener {
            server::Listener::Plain(a) => *a,
            server::Listener::Tls { addr, .. } => *addr,
        };
        tracing::info!(
            "fastbrowse serving {} on http{}://{} ({} thumb workers, read-only={})",
            cli.root.display(),
            if cli.tls_enabled() { "s" } else { "" },
            addr,
            workers,
            cli.read_only,
        );
        server::serve(listener, server::build_app(state)).await
    })
}

fn init_tracing(cli: &Cli) {
    let filter = EnvFilter::try_from_env("FASTBROWSE_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new("fastbrowse=info,warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_level(true)
        .try_init();
    let _ = cli;
}
