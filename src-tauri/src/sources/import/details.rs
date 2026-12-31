//! Details fetched when the user opens an item: series episodes, movie info.

use super::*;

/// Loads one Xtream series' episodes into the playlist's active generation.
pub async fn load_series_episodes(
    db: &Database,
    client: &Client,
    spec: &SourceSpec,
    playlist: &PlaylistId,
    series_source_id: &str,
    cancel: &CancellationToken,
) -> AppResult<u32> {
    let (episodes, details) = match spec {
        SourceSpec::Xtream { account, profile, secret_headers } => {
            let info = xtream::call(client, account, profile, secret_headers, cancel, "get_series_info", &[("series_id", series_source_id)]).await?;
            (xtream::episodes(series_source_id, &info), xtream::series_info(&info))
        }
        // Series listed among a portal's movies came with their episodes.
        SourceSpec::Stalker { .. } if series_source_id.starts_with("vod:") => (Vec::new(), xtream::SeriesInfo::default()),
        SourceSpec::Stalker { account, profile, secret_headers } => {
            let portal = stalker::Portal::open(client, account, profile, secret_headers, cancel).await?;
            let (tx, mut rx) = tokio::sync::mpsc::channel::<Value>(1024);
            let params = vec![("movie_id".to_owned(), series_source_id.to_owned()), ("season_id".to_owned(), "0".to_owned()), ("episode_id".to_owned(), "0".to_owned())];
            // The sender lives in the fetch, so the list ends when the last page is in.
            let pages = async move { stalker_pages(&portal, "series", params, cancel, &tx).await };
            let collect = async {
                let mut seasons = Vec::new();
                while let Some(v) = rx.recv().await {
                    seasons.push(v);
                }
                seasons
            };
            let (fetched, seasons) = tokio::join!(pages, collect);
            fetched?;
            (stalker::episodes(series_source_id, &seasons), xtream::SeriesInfo::default())
        }
        SourceSpec::M3u { .. } => return Ok(0), // M3U episodes are imported with the playlist
    };
    let (playlist, sid) = (playlist.clone(), series_source_id.to_owned());
    db.call(move |c| {
        let row: Option<(i64, i64)> = rusqlite::OptionalExtension::optional(c.query_row(
            "SELECT s.id, s.series_id FROM series_sources s JOIN playlists p ON p.id = s.playlist_id
             WHERE s.playlist_id = ?1 AND s.generation = p.active_generation AND s.source_id = ?2",
            params![playlist, sid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ))?;
        let Some((row_id, series_id)) = row else {
            return Err(AppError::InvalidInput("this series is no longer in the catalog".into()));
        };
        // What the source says about the series; provider data never replaces
        // what is already known, user overrides still win at read time.
        c.execute(
            "UPDATE series SET overview = coalesce(overview, ?2), rating = coalesce(rating, ?3), year = coalesce(year, ?4),
                poster = coalesce(poster, ?5), backdrop = coalesce(backdrop, ?6), genres = coalesce(genres, ?7),
                cast_names = coalesce(cast_names, ?8), director = coalesce(director, ?9)
             WHERE id = ?1",
            params![
                series_id,
                details.overview,
                details.rating,
                details.year,
                details.poster,
                details.backdrop,
                details.genre,
                details.cast,
                details.director
            ],
        )?;
        let mut session = write::active_session(c, &playlist)?;
        session.remember_series(&sid, series_id);
        session.write(c, &CatalogBatch { episodes, ..CatalogBatch::default() }, None)?;
        c.execute("UPDATE series_sources SET episodes_loaded = 1 WHERE id = ?1", [row_id])?;
        Ok(session.summary.episodes)
    })
    .await
}

/// Movie details from `get_vod_info`, stored on the normalized movie.
pub async fn load_movie_info(
    db: &Database,
    client: &Client,
    spec: &SourceSpec,
    movie_id: i64,
    vod_source_id: &str,
    cancel: &CancellationToken,
) -> AppResult<bool> {
    let SourceSpec::Xtream { account, profile, secret_headers } = spec else { return Ok(false) };
    let v = xtream::call(client, account, profile, secret_headers, cancel, "get_vod_info", &[("vod_id", vod_source_id)]).await?;
    let info = xtream::vod_info(&v);
    db.call(move |c| {
        c.execute(
            "UPDATE movies SET overview = coalesce(?2, overview), runtime_min = coalesce(?3, runtime_min), rating = coalesce(rating, ?4),
                poster = coalesce(poster, ?5), year = coalesce(year, ?6), backdrop = coalesce(?7, backdrop),
                genres = coalesce(?8, genres), cast_names = coalesce(?9, cast_names), director = coalesce(?10, director)
             WHERE id = ?1",
            params![movie_id, info.overview, info.runtime_min, info.rating, info.poster, info.year, info.backdrop, info.genre, info.cast, info.director],
        )?;
        Ok(true)
    })
    .await
}
