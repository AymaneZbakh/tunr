//! Process-wide state managed by Tauri and handed to commands.

use std::path::PathBuf;
use std::sync::Arc;

use tracing_appender::non_blocking::WorkerGuard;

use crate::connections::SecretVault;
use crate::db::Database;
use crate::jobs::JobService;
use crate::playback::PlaybackManager;

pub struct AppPaths {
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub db_path: PathBuf,
}

pub struct AppState {
    pub db: Database,
    /// Posters and logos kept on disk.
    pub images: Arc<crate::images::ImageCache>,
    /// Wrong parental PINs, for slowing down guessing.
    pub parental: crate::parental::Attempts,
    pub playback: PlaybackManager,
    pub jobs: Arc<JobService>,
    /// Source imports, connection tests and on-demand details.
    pub sources: Arc<crate::sources::service::SourceService>,
    /// Title identification against allowed online catalogues.
    pub metadata: Arc<crate::metadata::enrich::MetadataService>,
    /// Recordings, downloads, catch-up and connection limits.
    pub media: Arc<crate::media::MediaService>,
    /// Multi-view tiles.
    pub multiview: crate::media::multiview::MultiView,
    /// Playing on a TV.
    pub cast: crate::cast::CastService,
    /// OS credential vault (Windows Credential Manager).
    pub vault: Arc<dyn SecretVault>,
    pub paths: AppPaths,
    /// Flushes buffered log lines when the app exits.
    pub _log_guard: Option<WorkerGuard>,
}
