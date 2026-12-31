//! Discover: collections built only from the user's library and their own
//! viewing, each saying what it is based on. A collection whose data does
//! not exist is left out rather than filled:
//!
//! * no "Recently added" when sources give no dates;
//! * genres only as the sources or a verified match state them;
//! * the Top 10 only from licensed ratings on verified matches;
//! * no "Trending": there is no legitimate trend data to base it on.

use std::collections::{HashMap, HashSet};

use rusqlite::{params_from_iter, Connection};
use serde::Serialize;
use serde_json::Value;
use ts_rs::TS;

use super::library::{self, ItemKind, ItemRef, LibraryQuery, Scope};
use super::media;
use super::SortOrder;
use crate::error::AppResult;
use crate::ids::{MovieId, SeriesId};
use crate::metadata::matcher::MediaKind;
use crate::metadata::{self, MetaTarget, SourcedRating};

const ROW: usize = 20;
/// A genre row needs at least this many titles to be worth a row.
const MIN_ROW: usize = 5;

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DiscoverItem {
    pub kind: MediaKind,
    #[ts(type = "number")]
    pub id: i64,
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    /// Only from a verified match with a licensed source.
    pub rating: Option<SourcedRating>,
    pub progress: Option<f64>,
    pub subtitle: Option<String>,
    pub favorite: bool,
    /// For "continue" cards: what to resume.
    pub play: Option<ItemRef>,
    /// Featured titles only (empty elsewhere): plot, genres, runtime, cast
    /// and the source that offers it, all as stored.
    pub overview: Option<String>,
    pub genres: Vec<String>,
    pub runtime_min: Option<i32>,
    pub cast: Vec<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum RowLayout {
    Poster,
    Wide,
    /// Large rotating banner.
    Hero,
    /// Numbered top ten.
    Ranked,
    /// A themed set shown as a card that opens its titles.
    Set,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Collection {
    pub id: String,
    pub title: String,
    /// What the collection is based on, in plain words.
    pub subtitle: String,
    pub layout: RowLayout,
    pub items: Vec<DiscoverItem>,
    /// Credit line when the collection relies on an external source.
    pub attribution: Option<String>,
}

fn table(kind: MediaKind) -> (&'static str, &'static str, &'static str, &'static str) {
    match kind {
        MediaKind::Movie => ("movies", "movie_variants", "movie_id", "movie"),
        MediaKind::Series => ("series", "series_sources", "series_id", "series"),
    }
}

fn target(kind: MediaKind, id: i64) -> MetaTarget {
    match kind {
        MediaKind::Movie => MetaTarget::Movie(MovieId(id)),
        MediaKind::Series => MetaTarget::Series(SeriesId(id)),
    }
}

/// Ids of `kind` offered by an enabled source.
fn offered(conn: &Connection, scope: &Scope, kind: MediaKind) -> AppResult<HashSet<i64>> {
    let (_, variants, col, _) = table(kind);
    let mut params = Vec::new();
    let f = scope.filter("v", &mut params);
    // The index holds all it needs. Left to choose, SQLite reads every row in
    // title order: half a second on 160,000 films, twice whenever Home opens.
    let mut stmt = conn.prepare(&format!("SELECT DISTINCT v.{col} FROM {variants} v INDEXED BY {variants}_item WHERE {f}"))?;
    let rows = stmt.query_map(params_from_iter(params), |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Title, year, poster, backdrop, favourite.
type CardRow = (String, Option<i32>, Option<String>, Option<String>, bool);
/// Genre → (items, sources the genre came from).
type GenreRow<'a> = (&'a str, (Vec<i64>, HashSet<&'a str>));

/// Cards for `ids`, in order, with the poster and rating rules applied.
pub fn cards(conn: &Connection, kind: MediaKind, ids: &[i64]) -> AppResult<Vec<DiscoverItem>> {
    let (tbl, _, col, fav) = table(kind);
    let unlocked = crate::parental::visible(conn, if kind == MediaKind::Movie { "movie" } else { "series" }, "t.id")?;
    let mut out = Vec::with_capacity(ids.len());
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.{col} = t.id AND o.field = 'title'), t.title),
                coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.{col} = t.id AND o.field = 'year'), t.year),
                coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.{col} = t.id AND o.field = 'poster'), t.poster),
                t.backdrop, EXISTS (SELECT 1 FROM favorites f WHERE f.{fav}_id = t.id)
         FROM {tbl} t WHERE t.id = ?1{unlocked}"
    ))?;
    for &id in ids {
        let row: Option<CardRow> =
            rusqlite::OptionalExtension::optional(stmt.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))))?;
        let Some((title, year, poster, backdrop, favorite)) = row else { continue };
        let meta = metadata::item_view(conn, target(kind, id))?;
        out.push(DiscoverItem {
            kind,
            id,
            title,
            year: year.or(meta.year),
            poster: poster.or(meta.poster),
            backdrop,
            rating: meta.rating,
            progress: None,
            subtitle: None,
            favorite,
            play: None,
            overview: None,
            genres: Vec::new(),
            runtime_min: None,
            cast: Vec::new(),
            source: None,
        });
    }
    Ok(out)
}

/// Genres per item: the source's own, else a verified match's, with where they came from.
fn genres(conn: &Connection, kind: MediaKind, offered: &HashSet<i64>) -> AppResult<HashMap<i64, (Vec<String>, String)>> {
    let (tbl, _, col, _) = table(kind);
    let mut map: HashMap<i64, (Vec<String>, String)> = HashMap::new();
    let mut stmt = conn.prepare(&format!("SELECT id, genres FROM {tbl} WHERE genres IS NOT NULL"))?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, g) = row?;
        let list = media::split_list(Some(&g), 6);
        if offered.contains(&id) && !list.is_empty() {
            map.insert(id, (list, "your sources".into()));
        }
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT {col}, service, data FROM metadata_matches WHERE {col} IS NOT NULL AND status IN ('matched', 'confirmed')"
    ))?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
        let (id, service, data) = row?;
        if !offered.contains(&id) || map.contains_key(&id) {
            continue;
        }
        let v: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
        let list: Vec<String> =
            v.get("genres").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).filter(|g| !g.starts_with('Q')).map(str::to_owned).collect();
        if !list.is_empty() {
            map.insert(id, (list, metadata::service_label(&service).0.to_owned()));
        }
    }
    Ok(map)
}

/// Movies and series the user has started, finished or favourited.
pub(super) struct Signals {
    watched: HashSet<(MediaKind, i64)>,
    /// Most recent first.
    pub(super) seeds: Vec<(MediaKind, i64)>,
}

pub(super) fn signals(conn: &Connection) -> AppResult<Signals> {
    let mut watched = HashSet::new();
    let mut stmt = conn.prepare(
        "SELECT p.movie_id, s.series_id FROM watch_progress p
         LEFT JOIN episodes e ON e.id = p.episode_id LEFT JOIN seasons s ON s.id = e.season_id
         WHERE p.position_ms > 0 OR p.completed",
    )?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)))? {
        match row? {
            (Some(m), _) => watched.insert((MediaKind::Movie, m)),
            (None, Some(s)) => watched.insert((MediaKind::Series, s)),
            _ => false,
        };
    }
    let mut seeds = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT h.movie_id, s.series_id FROM playback_history h
         LEFT JOIN episodes e ON e.id = h.episode_id LEFT JOIN seasons s ON s.id = e.season_id
         WHERE h.movie_id IS NOT NULL OR h.episode_id IS NOT NULL ORDER BY h.started_at DESC, h.id DESC LIMIT 200",
    )?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)))? {
        let seed = match row? {
            (Some(m), _) => (MediaKind::Movie, m),
            (None, Some(s)) => (MediaKind::Series, s),
            _ => continue,
        };
        if !seeds.contains(&seed) {
            seeds.push(seed);
        }
    }
    let mut stmt = conn.prepare("SELECT movie_id, series_id FROM favorites WHERE movie_id IS NOT NULL OR series_id IS NOT NULL ORDER BY created_at DESC")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)))? {
        let seed = match row? {
            (Some(m), _) => (MediaKind::Movie, m),
            (None, Some(s)) => (MediaKind::Series, s),
            _ => continue,
        };
        if !seeds.contains(&seed) {
            seeds.push(seed);
        }
    }
    Ok(Signals { watched, seeds })
}

pub(super) fn recent(conn: &Connection, kind: MediaKind) -> AppResult<Vec<i64>> {
    let q = LibraryQuery { sort: Some(SortOrder::Recent), limit: Some(ROW as u32), ..LibraryQuery::default() };
    Ok(match kind {
        MediaKind::Movie => library::movies(conn, &q)?.items.into_iter().filter(|m| m.added_at.unwrap_or(0) > 0).map(|m| m.movie_id.0).collect(),
        MediaKind::Series => library::series(conn, &q)?.items.into_iter().filter(|s| s.added_at.unwrap_or(0) > 0).map(|s| s.series_id.0).collect(),
    })
}

fn added_order(conn: &Connection, kind: MediaKind, ids: &mut [i64]) -> AppResult<()> {
    let (tbl, ..) = table(kind);
    let mut stmt = conn.prepare_cached(&format!("SELECT added_at FROM {tbl} WHERE id = ?1"))?;
    let mut keyed: Vec<(i64, i64)> = Vec::with_capacity(ids.len());
    for &id in ids.iter() {
        keyed.push((stmt.query_row([id], |r| r.get::<_, Option<i64>>(0))?.unwrap_or(0), id));
    }
    keyed.sort_by(|a, b| b.cmp(a));
    for (slot, (_, id)) in ids.iter_mut().zip(keyed) {
        *slot = id;
    }
    Ok(())
}

/// A page of a genre set's titles.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GenrePage {
    pub items: Vec<DiscoverItem>,
    /// Titles after these.
    pub more: bool,
}

/// Titles of a genre set (`genre-<movies|series>-<genre>`, as in its
/// collection's id), newest first like the set itself, from `offset`.
pub fn genre_page(conn: &Connection, id: &str, offset: u32, limit: u32) -> AppResult<GenrePage> {
    let (kind, genre) = match id.strip_prefix("genre-") {
        Some(rest) => match rest.split_once('-') {
            Some(("movies", g)) => (MediaKind::Movie, g),
            Some(("series", g)) => (MediaKind::Series, g),
            _ => return Err(crate::error::AppError::InvalidInput("not a genre set".into())),
        },
        None => return Err(crate::error::AppError::InvalidInput("not a genre set".into())),
    };
    let scope = Scope::load(conn, None)?;
    let offered = offered(conn, &scope, kind)?;
    let mut ids: Vec<i64> =
        genres(conn, kind, &offered)?.into_iter().filter(|(_, (list, _))| list.iter().any(|g| g.to_lowercase() == genre)).map(|(id, _)| id).collect();
    added_order(conn, kind, &mut ids)?;
    let (from, limit) = (offset as usize, limit.clamp(1, 200) as usize);
    let page: Vec<i64> = ids.iter().skip(from).take(limit).copied().collect();
    Ok(GenrePage { items: cards(conn, kind, &page)?, more: ids.len() > from + limit })
}

fn noun(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Movie => "movies",
        MediaKind::Series => "series",
    }
}

/// Overview, genres, runtime, cast.
type FeatureRow = (Option<String>, Option<String>, Option<i32>, Option<String>);

/// Adds what a featured banner shows: plot, genres, runtime, cast (from the
/// source, else a verified match) and the name of a source offering it.
pub(super) fn feature(conn: &Connection, scope: &Scope, item: &mut DiscoverItem) -> AppResult<()> {
    let (tbl, variants, col, _) = table(item.kind);
    let runtime = if item.kind == MediaKind::Movie { "t.runtime_min" } else { "NULL" };
    let row: Option<FeatureRow> = rusqlite::OptionalExtension::optional(conn.query_row(
        &format!("SELECT t.overview, t.genres, {runtime}, t.cast_names FROM {tbl} t WHERE t.id = ?1"),
        [item.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ))?;
    let Some((overview, genres, runtime_min, cast)) = row else { return Ok(()) };
    let meta = metadata::item_view(conn, target(item.kind, item.id))?;
    item.overview = overview.filter(|o| !o.trim().is_empty()).or(meta.overview);
    item.genres = media::split_list(genres.as_deref(), 3);
    if item.genres.is_empty() {
        item.genres = meta.genres.into_iter().take(3).collect();
    }
    item.runtime_min = runtime_min.filter(|m| *m > 0);
    item.cast = media::split_list(cast.as_deref(), 3);
    let mut params: Vec<rusqlite::types::Value> = vec![item.id.into()];
    let f = scope.filter("v", &mut params);
    item.source = rusqlite::OptionalExtension::optional(conn.query_row(
        &format!("SELECT pr.name FROM {variants} v JOIN playlists pl ON pl.id = v.playlist_id JOIN providers pr ON pr.id = pl.provider_id WHERE v.{col} = ?1 AND {f} LIMIT 1"),
        params_from_iter(params),
        |r| r.get(0),
    ))?;
    Ok(())
}

/// Offered titles with a licensed rating on a verified match, best first.
pub(super) fn top_rated(conn: &Connection, offered: &Offered) -> AppResult<Vec<(MediaKind, i64)>> {
    let mut rated: Vec<(f64, MediaKind, i64)> = Vec::new();
    for kind in [MediaKind::Movie, MediaKind::Series] {
        let (_, _, col, _) = table(kind);
        // Each title's rating from the service that counts first (TMDB, then
        // TVmaze), the same one its page shows; not the highest of them.
        let mut stmt = conn.prepare(&format!(
            "SELECT {col}, value FROM (
                SELECT {col}, json_extract(data, '$.rating.value') * 10.0 / coalesce(json_extract(data, '$.rating.scale'), 10) AS value,
                       row_number() OVER (PARTITION BY {col} ORDER BY {rank}, json_extract(data, '$.rating.value') DESC) AS pick
                FROM metadata_matches
                WHERE {col} IS NOT NULL AND status IN ('matched', 'confirmed') AND json_extract(data, '$.rating.value') IS NOT NULL)
             WHERE pick = 1",
            rank = metadata::RATING_RANK_SQL
        ))?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))? {
            let (id, value) = row?;
            if offered[&kind].contains(&id) {
                rated.push((value, kind, id));
            }
        }
    }
    rated.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.2.cmp(&b.2)));
    Ok(rated.into_iter().map(|(_, k, id)| (k, id)).collect())
}

/// The banner: what the user is in the middle of, then their best-rated and
/// newest titles that have artwork, without repeats.
pub(super) fn featured(conn: &Connection, scope: &Scope, cont: &[DiscoverItem], rated: &[(MediaKind, i64)], max: usize) -> AppResult<Vec<DiscoverItem>> {
    let mut out: Vec<DiscoverItem> = cont.iter().take(2).cloned().collect();
    let mut pool: Vec<(MediaKind, i64)> = rated.iter().take(12).copied().collect();
    for kind in [MediaKind::Movie, MediaKind::Series] {
        pool.extend(recent(conn, kind)?.into_iter().take(6).map(|id| (kind, id)));
    }
    for (kind, id) in pool {
        if out.len() >= max {
            break;
        }
        if out.iter().any(|c| c.kind == kind && c.id == id) {
            continue;
        }
        if let Some(card) = cards(conn, kind, &[id])?.pop() {
            if card.backdrop.is_some() || card.poster.is_some() {
                out.push(card);
            }
        }
    }
    for item in &mut out {
        feature(conn, scope, item)?;
    }
    Ok(out)
}

/// Resume points as cards, most recent first: a movie, or an episode shown
/// on its series' card. `kind` limits them to movies or episodes.
pub fn continue_cards(conn: &Connection, kind: Option<ItemKind>, limit: u32) -> AppResult<Vec<DiscoverItem>> {
    let mut out = Vec::new();
    for c in media::continue_watching(conn, kind, limit)? {
        let (kind, id) = match (c.kind, c.series_id) {
            (ItemKind::Episode, Some(s)) => (MediaKind::Series, s.0),
            _ => (MediaKind::Movie, c.id),
        };
        if let Some(mut card) = cards(conn, kind, &[id])?.pop() {
            card.progress = c.progress;
            card.subtitle = c.subtitle.clone();
            card.backdrop = c.still.clone().or(c.backdrop.clone()).or(card.backdrop);
            card.play = Some(ItemRef { kind: c.kind, id: c.id });
            out.push(card);
        }
    }
    Ok(out)
}

pub(super) type Offered = HashMap<MediaKind, HashSet<i64>>;
pub(super) type GenreMaps = HashMap<MediaKind, HashMap<i64, (Vec<String>, String)>>;

/// Movie and series ids offered by an enabled source.
pub(super) fn offered_by(conn: &Connection, scope: &Scope) -> AppResult<Offered> {
    [MediaKind::Movie, MediaKind::Series].into_iter().map(|k| Ok((k, offered(conn, scope, k)?))).collect()
}

pub(super) fn genre_maps(conn: &Connection, offered: &Offered) -> AppResult<GenreMaps> {
    [MediaKind::Movie, MediaKind::Series].into_iter().map(|k| Ok((k, genres(conn, k, &offered[&k])?))).collect()
}

/// Up to `max` "Because you watched …" rows: titles sharing a genre with a
/// recent watch or favourite, not yet watched themselves.
pub(super) fn because_rows(conn: &Connection, signals: &Signals, genre_maps: &GenreMaps, max: usize) -> AppResult<Vec<Collection>> {
    let mut out = Vec::new();
    for &(kind, seed) in &signals.seeds {
        if out.len() == max {
            break;
        }
        let Some((seed_genres, source)) = genre_maps[&kind].get(&seed) else { continue };
        let mut scored: Vec<(usize, i64)> = genre_maps[&kind]
            .iter()
            .filter(|(id, _)| **id != seed && !signals.watched.contains(&(kind, **id)))
            .map(|(id, (g, _))| (g.iter().filter(|x| seed_genres.contains(x)).count(), *id))
            .filter(|(n, _)| *n > 0)
            .collect();
        if scored.len() < MIN_ROW {
            continue;
        }
        scored.sort_by(|a, b| b.cmp(a));
        let ids: Vec<i64> = scored.into_iter().take(ROW).map(|(_, id)| id).collect();
        let seed_card = cards(conn, kind, &[seed])?;
        let Some(seed_title) = seed_card.first().map(|c| c.title.clone()) else { continue };
        out.push(Collection {
            id: format!("because-{}-{seed}", noun(kind)),
            title: format!("Because you watched {seed_title}"),
            subtitle: format!("Shares {} · genres from {source}", seed_genres.iter().take(3).cloned().collect::<Vec<_>>().join(", ")),
            layout: RowLayout::Poster,
            items: cards(conn, kind, &ids)?,
            attribution: None,
        });
    }
    Ok(out)
}

/// Credit line for the rating sources behind a row, if any.
fn rating_credit(items: &[DiscoverItem]) -> Option<String> {
    let mut names: Vec<&str> = items.iter().filter_map(|i| i.rating.as_ref().map(|r| r.source.as_str())).collect();
    names.sort_unstable();
    names.dedup();
    (!names.is_empty()).then(|| {
        let licensed: Vec<String> = names.iter().map(|n| if *n == "TVmaze" { "TVmaze (CC BY-SA)".to_owned() } else { (*n).to_owned() }).collect();
        format!("Ratings from {}", licensed.join(", "))
    })
}

/// The top ten by licensed rating, as a numbered row (needs five or more).
pub(super) fn top_ten(conn: &Connection, rated: &[(MediaKind, i64)]) -> AppResult<Option<Collection>> {
    if rated.len() < MIN_ROW {
        return Ok(None);
    }
    let mut items = Vec::new();
    for &(kind, id) in rated.iter().take(10) {
        items.extend(cards(conn, kind, &[id])?);
    }
    let attribution = rating_credit(&items);
    Ok(Some(Collection {
        id: "top-rated".into(),
        title: "Top 10 in your library".into(),
        subtitle: "Best rated of what your sources offer".into(),
        layout: RowLayout::Ranked,
        items,
        attribution,
    }))
}

/// Every Discover collection that has real content, in editorial order.
pub fn discover(conn: &Connection) -> AppResult<Vec<Collection>> {
    let scope = Scope::load(conn, None)?;
    let mut out = Vec::new();

    let cont = continue_cards(conn, None, ROW as u32)?;
    let signals = signals(conn)?;
    let offered_by = offered_by(conn, &scope)?;
    let rated = top_rated(conn, &offered_by)?;

    // The banner.
    let hero = featured(conn, &scope, &cont, &rated, 5)?;
    if !hero.is_empty() {
        out.push(Collection { id: "featured".into(), title: "Featured".into(), subtitle: "From your library".into(), layout: RowLayout::Hero, items: hero, attribution: None });
    }

    // Continue watching: resume points.
    if !cont.is_empty() {
        out.push(Collection { id: "continue".into(), title: "Continue watching".into(), subtitle: "Pick up where you stopped".into(), layout: RowLayout::Wide, items: cont, attribution: None });
    }

    // Top 10: licensed ratings on verified matches only.
    out.extend(top_ten(conn, &rated)?);

    // Recently added, by the dates the sources give.
    for kind in [MediaKind::Movie, MediaKind::Series] {
        let ids = recent(conn, kind)?;
        if ids.len() >= MIN_ROW {
            out.push(Collection {
                id: format!("recent-{}", noun(kind)),
                title: format!("New {}", noun(kind)),
                subtitle: "Newest in your sources".into(),
                layout: RowLayout::Poster,
                items: cards(conn, kind, &ids)?,
                attribution: None,
            });
        }
    }

    // Because you watched …: one row per recent watch or favourite (the
    // interface lets the user switch between them).
    let genre_maps = genre_maps(conn, &offered_by)?;
    out.extend(because_rows(conn, &signals, &genre_maps, 6)?);

    // Favourites.
    let mut favs = Vec::new();
    let mut stmt = conn.prepare("SELECT movie_id, series_id FROM favorites WHERE movie_id IS NOT NULL OR series_id IS NOT NULL ORDER BY created_at DESC LIMIT 40")?;
    let rows: Vec<(Option<i64>, Option<i64>)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    for (m, s) in rows {
        let (kind, id) = match (m, s) {
            (Some(m), _) => (MediaKind::Movie, m),
            (None, Some(s)) => (MediaKind::Series, s),
            _ => continue,
        };
        if offered_by[&kind].contains(&id) {
            favs.extend(cards(conn, kind, &[id])?);
        }
    }
    if !favs.is_empty() {
        favs.truncate(ROW);
        out.push(Collection { id: "favorites".into(), title: "Your favorites".into(), subtitle: "Movies and series you saved".into(), layout: RowLayout::Poster, items: favs, attribution: None });
    }

    // Genres, biggest first, as sets the user opens.
    for kind in [MediaKind::Movie, MediaKind::Series] {
        let mut by_genre: HashMap<&str, (Vec<i64>, HashSet<&str>)> = HashMap::new();
        for (id, (list, source)) in &genre_maps[&kind] {
            for g in list {
                let e = by_genre.entry(g.as_str()).or_default();
                e.0.push(*id);
                e.1.insert(source.as_str());
            }
        }
        let mut rows: Vec<GenreRow> = by_genre.into_iter().filter(|(_, (ids, _))| ids.len() >= MIN_ROW).collect();
        rows.sort_by(|a, b| b.1 .0.len().cmp(&a.1 .0.len()).then(a.0.cmp(b.0)));
        for (genre, (mut ids, sources)) in rows.into_iter().take(4) {
            let total = ids.len();
            added_order(conn, kind, &mut ids)?;
            ids.truncate(40);
            let mut sources: Vec<&str> = sources.into_iter().collect();
            sources.sort_unstable();
            out.push(Collection {
                id: format!("genre-{}-{}", noun(kind), genre.to_lowercase()),
                title: format!("{genre} {}", noun(kind)),
                subtitle: format!("{total} titles · genre from {}", sources.join(" and ")),
                layout: RowLayout::Set,
                items: cards(conn, kind, &ids)?,
                attribution: None,
            });
        }
    }
    Ok(out)
}
