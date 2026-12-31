//! Home: the user's own library at a glance. Every row comes from their
//! sources and their viewing; a row with nothing real to show is empty and
//! the interface leaves it out.
//!
//! Live channels (recently watched, favourites) are not built here: the
//! interface already loads them with their now-playing guide data.

use rusqlite::Connection;
use serde::Serialize;
use ts_rs::TS;

use super::discover::{self, Collection, DiscoverItem};
use super::library::{ItemKind, Scope};
use crate::error::AppResult;
use crate::metadata::matcher::MediaKind;

const ROW: u32 = 20;

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HomeView {
    /// The rotating banner: resume points first, then the best-rated and
    /// newest titles with artwork.
    pub featured: Vec<DiscoverItem>,
    pub continue_movies: Vec<DiscoverItem>,
    /// Episodes in progress, on their series' cards.
    pub continue_series: Vec<DiscoverItem>,
    /// Titles sharing a genre with something recently watched or saved.
    pub recommended: Option<Collection>,
    /// Numbered top ten by licensed rating.
    pub top: Option<Collection>,
    /// Newest first, by the dates the sources give (empty when they give none).
    pub recent_movies: Vec<DiscoverItem>,
    pub recent_series: Vec<DiscoverItem>,
}

pub fn home(conn: &Connection) -> AppResult<HomeView> {
    let all_continue = discover::continue_cards(conn, None, 2)?;
    let continue_movies = discover::continue_cards(conn, Some(ItemKind::Movie), ROW)?;
    let continue_series = discover::continue_cards(conn, Some(ItemKind::Episode), ROW)?;

    let scope = Scope::load(conn, None)?;
    let offered = discover::offered_by(conn, &scope)?;
    let signals = discover::signals(conn)?;
    let rated = discover::top_rated(conn, &offered)?;
    let featured = discover::featured(conn, &scope, &all_continue, &rated, 5)?;
    let top = discover::top_ten(conn, &rated)?;
    let recommended = if signals.seeds.is_empty() {
        None
    } else {
        let genres = discover::genre_maps(conn, &offered)?;
        discover::because_rows(conn, &signals, &genres, 1)?.into_iter().next()
    };

    let recent_movies = discover::cards(conn, MediaKind::Movie, &discover::recent(conn, MediaKind::Movie)?)?;
    let recent_series = discover::cards(conn, MediaKind::Series, &discover::recent(conn, MediaKind::Series)?)?;
    Ok(HomeView { featured, continue_movies, continue_series, recommended, top, recent_movies, recent_series })
}
