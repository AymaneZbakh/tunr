//! Environment report shown on the Diagnostics screen.

use serde::Serialize;
use ts_rs::TS;

use crate::db;
use crate::error::AppResult;
use crate::playback::ffi;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaybackDiagnostics {
    pub available: bool,
    pub library_path: Option<String>,
    pub client_api: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Diagnostics {
    pub app_version: String,
    pub data_dir: String,
    pub log_dir: String,
    pub database_path: String,
    pub schema_version: u32,
    pub sqlite_version: String,
    pub fts5: bool,
    pub playback: PlaybackDiagnostics,
}

pub async fn collect(state: &AppState) -> AppResult<Diagnostics> {
    let (schema_version, sqlite_version, fts5) = state
        .db
        .call(|c| Ok((db::schema_version(c)?, db::sqlite_version(c)?, db::fts5_available(c)?)))
        .await?;
    let playback = match tauri::async_runtime::spawn_blocking(ffi::load).await {
        Ok(Ok(api)) => {
            let (maj, min) = api.api_version();
            PlaybackDiagnostics {
                available: true,
                library_path: Some(api.path.display().to_string()),
                client_api: Some(format!("{maj}.{min}")),
                error: None,
            }
        }
        Ok(Err(e)) => PlaybackDiagnostics { available: false, library_path: None, client_api: None, error: Some(e.to_string()) },
        Err(e) => PlaybackDiagnostics { available: false, library_path: None, client_api: None, error: Some(e.to_string()) },
    };
    Ok(Diagnostics {
        app_version: env!("CARGO_PKG_VERSION").into(),
        data_dir: state.paths.data_dir.display().to_string(),
        log_dir: state.paths.log_dir.display().to_string(),
        database_path: state.paths.db_path.display().to_string(),
        schema_version,
        sqlite_version,
        fts5,
        playback,
    })
}
