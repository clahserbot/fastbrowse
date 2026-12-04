//! Command line interface.

use std::net::IpAddr;
use std::path::PathBuf;

use clap::{ArgAction, Parser, ValueEnum};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HwAccelArg {
    /// Probe VAAPI, then NVDEC/NVENC, then QSV, falling back to CPU.
    Auto,
    Vaapi,
    Nvdec,
    Qsv,
    None,
}

impl HwAccelArg {
    pub fn as_str(self) -> &'static str {
        match self {
            HwAccelArg::Auto => "auto",
            HwAccelArg::Vaapi => "vaapi",
            HwAccelArg::Nvdec => "nvdec",
            HwAccelArg::Qsv => "qsv",
            HwAccelArg::None => "none",
        }
    }
}

fn default_workers() -> usize {
    std::cmp::max(2, num_cpus::get() / 2)
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "fastbrowse",
    version,
    about = "Ultra-fast self-hosted media & file explorer",
    long_about = "fastbrowse serves a directory tree over HTTP(S) with sub-50ms navigation, \
                  instant photo previews and universal video playback. Thumbnails are generated \
                  in isolated priority lanes so they never delay interactive requests."
)]
pub struct Cli {
    /// Root directory to serve.
    #[arg(short = 'r', long = "root", value_name = "PATH")]
    pub root: PathBuf,

    /// Bind IP address.
    #[arg(short = 'a', long = "address", default_value = "0.0.0.0", value_name = "IP")]
    pub address: IpAddr,

    /// Bind port.
    #[arg(short = 'p', long = "port", default_value_t = 8080, value_name = "PORT")]
    pub port: u16,

    /// Persistent L2 disk cache and SQLite index directory.
    #[arg(
        long = "cache-dir",
        default_value = "/var/cache/fastbrowse",
        value_name = "PATH"
    )]
    pub cache_dir: PathBuf,

    /// L1 in-memory LRU budget (MiB) for hot thumbnails, listings and metadata.
    #[arg(long = "ram-cache-mb", default_value_t = 256, value_name = "N")]
    pub ram_cache_mb: u64,

    /// L2 disk cache quota (GiB) with background LRU eviction.
    #[arg(long = "disk-cache-gb", default_value_t = 10, value_name = "N")]
    pub disk_cache_gb: u64,

    /// Max concurrent CPU / FFmpeg thumbnail workers.
    #[arg(long = "thumb-workers", default_value_t = default_workers(), value_name = "N")]
    pub thumb_workers: usize,

    /// Run a low-priority background indexer / thumbnail pre-warmer over --root.
    #[arg(long = "prewarm")]
    pub prewarm: bool,

    /// Serve HTTPS + HTTP/2 with an auto-generated self-signed certificate.
    #[arg(long = "tls-self-signed")]
    pub tls_self_signed: bool,

    /// PEM encoded TLS certificate chain.
    #[arg(long = "tls-cert", value_name = "PATH")]
    pub tls_cert: Option<PathBuf>,

    /// PEM encoded TLS private key.
    #[arg(long = "tls-key", value_name = "PATH")]
    pub tls_key: Option<PathBuf>,

    /// Strictly prohibit mutating requests (safe for Nextcloud / media volumes).
    #[arg(
        long = "read-only",
        default_value_t = true,
        num_args = 0..=1,
        default_missing_value = "true",
        action = ArgAction::Set,
        value_name = "BOOL"
    )]
    pub read_only: bool,

    /// Hardware video decoding / transcoding probe performed at startup.
    #[arg(long = "hwaccel", value_enum, default_value_t = HwAccelArg::Auto)]
    pub hwaccel: HwAccelArg,
}

impl Cli {
    pub fn tls_enabled(&self) -> bool {
        self.tls_self_signed || (self.tls_cert.is_some() && self.tls_key.is_some())
    }

    pub fn ram_cache_bytes(&self) -> u64 {
        self.ram_cache_mb.saturating_mul(1024 * 1024)
    }

    pub fn disk_cache_bytes(&self) -> u64 {
        self.disk_cache_gb.saturating_mul(1024 * 1024 * 1024)
    }

    pub fn worker_budget(&self) -> usize {
        std::cmp::max(1, self.thumb_workers)
    }
}
