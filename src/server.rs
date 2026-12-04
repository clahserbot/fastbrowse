//! Server bootstrap: HTTP/1.1 + HTTP/2 (via TLS) with graceful shutdown.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use tokio::sync::broadcast;

use crate::api;
use crate::cli::Cli;
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::types::ServerEvent;

/// How the listener should be built.
pub enum Listener {
    Plain(SocketAddr),
    Tls {
        addr: SocketAddr,
        config: RustlsConfig,
    },
}

/// Decide between plain HTTP and TLS (HTTP/2 capable), validating the CLI flags.
#[allow(deprecated)]
pub async fn build_listener(cli: &Cli) -> AppResult<Listener> {
    let addr = SocketAddr::new(cli.address, cli.port);
    let _ = rustls::crypto::ring::default_provider().install_default();

    if !cli.tls_enabled() {
        if cli.tls_cert.is_some() || cli.tls_key.is_some() {
            return Err(AppError::bad(
                "--tls-cert and --tls-key must be provided together",
            ));
        }
        return Ok(Listener::Plain(addr));
    }

    let config = match (&cli.tls_cert, &cli.tls_key) {
        (Some(cert), Some(key)) => RustlsConfig::from_pem_file(cert, key)
            .await
            .map_err(|e| AppError::internal(format!("invalid TLS certificate/key: {e}")))?,
        _ => {
            let (cert, key) = self_signed(cli).await?;
            RustlsConfig::from_pem(cert, key)
                .await
                .map_err(|e| AppError::internal(format!("self-signed TLS setup failed: {e}")))?
        }
    };
    Ok(Listener::Tls { addr, config })
}

/// Generate (once) a self-signed certificate covering localhost + the bind IP.
async fn self_signed(cli: &Cli) -> AppResult<(Vec<u8>, Vec<u8>)> {
    let dir = cli.cache_dir.join("tls");
    let cert_path: PathBuf = dir.join("self-signed.crt.pem");
    let key_path: PathBuf = dir.join("self-signed.key.pem");

    if let (Ok(cert), Ok(key)) = (
        tokio::fs::read(&cert_path).await,
        tokio::fs::read(&key_path).await,
    ) {
        return Ok((cert, key));
    }

    let mut names = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    let ip = cli.address.to_string();
    if !names.contains(&ip) {
        names.push(ip);
    }
    let certified = rcgen::generate_simple_self_signed(names)
        .map_err(|e| AppError::internal(format!("self-signed certificate: {e}")))?;
    let cert = certified.cert.pem().into_bytes();
    let key = certified.key_pair.serialize_pem().into_bytes();

    tokio::fs::create_dir_all(&dir).await?;
    let _ = tokio::fs::write(&cert_path, &cert).await;
    let _ = tokio::fs::write(&key_path, &key).await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
    }
    tracing::info!("generated self-signed certificate at {}", cert_path.display());
    Ok((cert, key))
}

/// Serve until Ctrl-C / SIGTERM, then drain in-flight requests.
pub async fn serve(listener: Listener, app: Router) -> AppResult<()> {
    let shutdown = async {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            if let Ok(mut term) = signal(SignalKind::terminate()) {
                tokio::select! {
                    _ = ctrl_c => {},
                    _ = term.recv() => {},
                }
                return;
            }
        }
        ctrl_c.await;
    };

    match listener {
        Listener::Plain(addr) => {
            let handle = axum_server::Handle::new();
            let h2 = handle.clone();
            tokio::spawn(async move {
                shutdown.await;
                h2.graceful_shutdown(Some(std::time::Duration::from_secs(10)));
            });
            axum_server::bind(addr)
                .handle(handle)
                .serve(app.into_make_service())
                .await
                .map_err(|e| AppError::internal(format!("server: {e}")))?;
        }
        Listener::Tls { addr, config } => {
            let handle = axum_server::Handle::new();
            let h2 = handle.clone();
            tokio::spawn(async move {
                shutdown.await;
                h2.graceful_shutdown(Some(std::time::Duration::from_secs(10)));
            });
            axum_server::bind_rustls(addr, config)
                .handle(handle)
                .serve(app.into_make_service())
                .await
                .map_err(|e| AppError::internal(format!("tls server: {e}")))?;
        }
    }
    Ok(())
}

pub fn build_app(state: Arc<AppState>) -> Router {
    api::router(state)
}

pub fn event_channel() -> broadcast::Sender<ServerEvent> {
    broadcast::channel(512).0
}
