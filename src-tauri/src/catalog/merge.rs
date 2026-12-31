//! Joins copies of the same film, or the same series, that arrived as
//! separate ones.
//!
//! A film's identity key is made from its listing's words as they are, and
//! must stay so: favourites and progress hang on it. Listings often disagree on
//! those words ("The Toxic Avenger", "The Toxic Avenger Unrated",
//! "… [MULTI-SUB]", "… - 2025") while naming one film, which then shows up once
//! per spelling. [`merge_movies`] finds such rows and makes one film of them,
//! with every copy as one of its versions and the user's data carried over.
//!
//! It asks for more than the same title, as remakes share theirs: the same
//! year, the same poster, or a title no remake would have (a subtitle, a
//! sequel's number). Films whose known years differ are never joined.
//!
//! Series are joined by the same rules ([`merge_series`]); their seasons and
//! episodes are joined too, so every copy of an episode becomes one of its
//! versions.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use rusqlite::{params, Connection, TransactionBehavior};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::error::AppResult;
use crate::metadata::title;

/// A poster on films with this many different titles is a stand-in picture.
const SHARED_POSTER: usize = 12;
/// Films joined per transaction.
const CHUNK: usize = 500;

#[derive(Debug, Clone)]
struct Film {
    id: i64,
    title: String,
    year: Option<i32>,
    /// Cleaned title, folded.
    key: String,
    /// The same without what listings tack on ("2019 Encore", "3D").
    loose: String,
    /// No other film would be called this ("Avengers: Endgame", "Iron Man 3").
    distinctive: bool,
    poster: Option<String>,
    /// Of its first listing.
    playlist: String,
}

fn fold(s: &str) -> String {
    let folded: String = s
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Words listings add after a title without naming another film.
const EXTRAS: &[&str] = &[
    "3d", "encore", "extended", "uncut", "unrated", "remastered", "imax", "sub", "dub", "dubbed", "vo", "vf", "vost", "version", "longue",
    // Arabic "subtitled" and "dubbed".
    "مترجم", "مدبلج",
];

/// `key` without trailing extras, and the year among them when it can't be
/// part of the title ("Endgame 2019 Encore", unlike "Blade Runner 2049").
fn without_extras(key: &str) -> (String, Option<i32>) {
    let mut words: Vec<&str> = key.split(' ').collect();
    let mut stated = None;
    let mut popped = false;
    while words.len() > 1 {
        let w = words[words.len() - 1];
        let year = (w.len() == 4).then(|| w.parse::<i32>().ok()).flatten().filter(|y| (1900..=2100).contains(y));
        if year.is_none() && !EXTRAS.contains(&w) {
            break;
        }
        if popped {
            stated = stated.or(year);
        }
        popped = true;
        words.pop();
    }
    (words.join(" "), stated)
}

/// A title with a subtitle or a sequel's number: remakes take neither.
fn distinctive(title: &str) -> bool {
    let subtitle = [": ", " - ", " – "].iter().any(|s| title.contains(s));
    let sequel = title.split_whitespace().skip(1).last().is_some_and(|w| {
        w.parse().is_ok_and(|n: u32| (2..=20).contains(&n)) || ["II", "III", "IV", "VI", "VII", "VIII"].contains(&w)
    });
    subtitle || sequel
}

/// What identifies a poster: The Movie Database's file name, whatever size
/// was asked for, else the whole address.
fn poster_key(url: &str) -> Option<String> {
    static TMDB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"tmdb\.org/t/p/[^/]+/(\w{10,}\.\w+)$").expect("poster regex"));
    let url = url.trim();
    TMDB.captures(url).map(|c| c[1].to_owned()).or_else(|| (!url.is_empty()).then(|| url.to_owned()))
}

fn film(id: i64, title: String, year: Option<i32>, poster: Option<&str>, listing: &str, playlist: String) -> Option<Film> {
    let parsed = title::parse(listing);
    // An episode listed as a film: its title is the show's.
    if parsed.season.is_some() || parsed.episode.is_some() {
        return None;
    }
    let mut key = fold(&parsed.title);
    if key.is_empty() {
        return None;
    }
    // "Concert for George (Arpan)": what is in brackets tells films apart.
    for a in &parsed.alternates {
        key.push(' ');
        key.push_str(&fold(a));
    }
    let (loose, stated) = without_extras(&key);
    let distinctive = distinctive(&parsed.title);
    Some(Film { id, title, year: year.or(parsed.year).or(stated), loose, key, distinctive, poster: poster.and_then(poster_key), playlist })
}

fn films(conn: &Connection) -> AppResult<Vec<Film>> {
    listed(
        conn,
        "SELECT m.id, m.title, m.year, m.poster, v.title, v.playlist_id
         FROM movies m JOIN movie_variants v ON v.id = (SELECT min(x.id) FROM movie_variants x WHERE x.movie_id = m.id)
         ORDER BY m.id",
    )
}

/// Series, as films are: by their first listing.
fn shows(conn: &Connection) -> AppResult<Vec<Film>> {
    listed(
        conn,
        "SELECT s.id, s.title, s.year, s.poster, v.title, v.playlist_id
         FROM series s JOIN series_sources v ON v.id = (SELECT min(x.id) FROM series_sources x WHERE x.series_id = s.id)
         ORDER BY s.id",
    )
}

fn listed(conn: &Connection, sql: &str) -> AppResult<Vec<Film>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<i32>>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, title, year, poster, listing, playlist) = row?;
        out.extend(film(id, title, year, poster.as_deref(), &listing, playlist));
    }
    Ok(out)
}

/// Groups of films being joined, each with the years known in it.
struct Groups {
    parent: Vec<usize>,
    years: Vec<Option<(i32, i32)>>,
}

impl Groups {
    fn new(films: &[Film]) -> Self {
        Self { parent: (0..films.len()).collect(), years: films.iter().map(|f| f.year.map(|y| (y, y))).collect() }
    }

    fn root(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    /// Joins two films unless their groups are from different years (listings
    /// may be off by one: a festival year, a release elsewhere).
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        if a == b {
            return;
        }
        let years = match (self.years[a], self.years[b]) {
            (Some((lo, hi)), Some((lo2, hi2))) => Some((lo.min(lo2), hi.max(hi2))),
            (one, other) => one.or(other),
        };
        if years.is_some_and(|(lo, hi)| hi - lo > 1) {
            return;
        }
        // The lower index is the older row: it stays.
        let (keep, gone) = (a.min(b), a.max(b));
        self.parent[gone] = keep;
        self.years[keep] = years;
    }
}

/// The films to join: each kept film's index with the ones that go into it.
fn plan(films: &mut [Film]) -> Vec<(usize, Vec<usize>)> {
    // Stand-in pictures say nothing about the film.
    let mut titles: HashMap<&str, Vec<&str>> = HashMap::new();
    for f in films.iter() {
        if let Some(p) = &f.poster {
            let seen = titles.entry(p).or_default();
            if seen.len() < SHARED_POSTER && !seen.contains(&f.loose.as_str()) {
                seen.push(&f.loose);
            }
        }
    }
    let stand_ins: std::collections::HashSet<String> =
        titles.into_iter().filter(|(_, t)| t.len() >= SHARED_POSTER).map(|(p, _)| p.to_owned()).collect();
    for f in films.iter_mut() {
        if f.poster.as_ref().is_some_and(|p| stand_ins.contains(p)) {
            f.poster = None;
        }
    }

    let mut groups = Groups::new(films);
    // Same title and year.
    let mut first: HashMap<(&str, i32), usize> = HashMap::new();
    // Same poster, and the same title but for what listings tack on.
    let mut pictured: HashMap<(&str, &str), usize> = HashMap::new();
    for (i, f) in films.iter().enumerate() {
        if let Some(y) = f.year {
            let j = *first.entry((&f.loose, y)).or_insert(i);
            groups.join(j, i);
        }
    }
    for (i, f) in films.iter().enumerate() {
        if let Some(p) = &f.poster {
            let j = *pictured.entry((&f.loose, p)).or_insert(i);
            groups.join(j, i);
        }
    }
    // Same title from the same source: one film when there is only one it can
    // be, for a title only one film would have or with no picture to say otherwise.
    let mut named: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
    for (i, f) in films.iter().enumerate() {
        named.entry((if f.distinctive { &f.loose } else { &f.key }, &f.playlist)).or_default().push(i);
    }
    for list in named.into_values().filter(|l| l.len() > 1) {
        if list.iter().any(|&i| films[i].distinctive) {
            // The plain title first; a re-release ("… Encore", another year) follows only if it fits.
            let (plain, extra): (Vec<usize>, Vec<usize>) = list.iter().partition(|&&i| films[i].key == films[i].loose);
            let years = || plain.iter().filter_map(|&i| films[i].year);
            if years().max().unwrap_or(0) - years().min().unwrap_or(0) <= 1 {
                let target = plain.first().copied().unwrap_or(list[0]);
                for i in plain.into_iter().chain(extra) {
                    groups.join(target, i);
                }
                continue;
            }
        }
        let bare: Vec<usize> = list.iter().copied().filter(|&i| films[i].poster.is_none() && films[i].year.is_none()).collect();
        let mut others: Vec<usize> = list.iter().copied().filter(|i| !bare.contains(i)).map(|i| groups.root(i)).collect();
        others.sort_unstable();
        others.dedup();
        if others.len() <= 1 {
            let target = others.first().copied().or_else(|| bare.first().copied());
            for i in bare {
                groups.join(target.expect("a bare film or another"), i);
            }
        }
    }

    let mut out: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..films.len() {
        let r = groups.root(i);
        if r != i {
            out.entry(r).or_default().push(i);
        }
    }
    let mut out: Vec<_> = out.into_iter().collect();
    out.sort_unstable();
    out
}

/// Makes one film of each group: its versions, the user's data and what is
/// known about it move to the kept film, and the others go.
fn join_rows(conn: &mut Connection, films: &[Film], groups: &[(usize, Vec<usize>)]) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS film_joins (gone INTEGER PRIMARY KEY, keep INTEGER NOT NULL); DELETE FROM temp.film_joins;
         CREATE INDEX IF NOT EXISTS temp.film_joins_keep ON film_joins (keep);")?;
    {
        let mut add = tx.prepare_cached("INSERT INTO temp.film_joins (gone, keep) VALUES (?1, ?2)")?;
        let mut name = tx.prepare_cached("UPDATE movies SET title = ?2 WHERE id = ?1 AND title <> ?2")?;
        for (keep, gone) in groups {
            for g in gone {
                add.execute(params![films[*g].id, films[*keep].id])?;
            }
            // The shortest title is the clean one (as when listings share an identity).
            let title = gone.iter().chain([keep]).map(|i| films[*i].title.as_str()).min_by_key(|t| t.chars().count()).unwrap_or_default();
            name.execute(params![films[*keep].id, title])?;
        }
    }
    tx.execute_batch(
        "UPDATE movies SET
            year = coalesce(year, (SELECT x.year FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.year IS NOT NULL ORDER BY x.id LIMIT 1)),
            poster = coalesce(poster, (SELECT x.poster FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.poster IS NOT NULL ORDER BY x.id LIMIT 1)),
            backdrop = coalesce(backdrop, (SELECT x.backdrop FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.backdrop IS NOT NULL ORDER BY x.id LIMIT 1)),
            overview = coalesce(overview, (SELECT x.overview FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.overview IS NOT NULL ORDER BY x.id LIMIT 1)),
            rating = coalesce(rating, (SELECT x.rating FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.rating IS NOT NULL ORDER BY x.id LIMIT 1)),
            runtime_min = coalesce(runtime_min, (SELECT x.runtime_min FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.runtime_min IS NOT NULL ORDER BY x.id LIMIT 1)),
            genres = coalesce(genres, (SELECT x.genres FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.genres IS NOT NULL ORDER BY x.id LIMIT 1)),
            cast_names = coalesce(cast_names, (SELECT x.cast_names FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.cast_names IS NOT NULL ORDER BY x.id LIMIT 1)),
            director = coalesce(director, (SELECT x.director FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id AND x.director IS NOT NULL ORDER BY x.id LIMIT 1)),
            added_at = max(added_at, coalesce((SELECT max(x.added_at) FROM temp.film_joins j JOIN movies x ON x.id = j.gone WHERE j.keep = movies.id), 0))
         WHERE id IN (SELECT keep FROM temp.film_joins);

         UPDATE movie_variants SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);
         UPDATE playback_history SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);

         -- Where it was last watched is where it resumes.
         DELETE FROM watch_progress WHERE id IN (
            SELECT p.id FROM watch_progress p
            JOIN (SELECT gone AS id, keep FROM temp.film_joins UNION SELECT keep, keep FROM temp.film_joins) a ON a.id = p.movie_id
            JOIN (SELECT gone AS id, keep FROM temp.film_joins UNION SELECT keep, keep FROM temp.film_joins) b ON b.keep = a.keep
            JOIN watch_progress q ON q.movie_id = b.id AND (q.updated_at, q.id) > (p.updated_at, p.id));
         UPDATE watch_progress SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);

         -- A favourite twice over stays once, in every folder either was in.
         UPDATE OR IGNORE favorites SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);
         UPDATE OR IGNORE favorite_folder_items SET favorite_id = (
                SELECT k.id FROM favorites f JOIN temp.film_joins j ON j.gone = f.movie_id JOIN favorites k ON k.movie_id = j.keep WHERE f.id = favorite_id)
            WHERE favorite_id IN (SELECT f.id FROM favorites f JOIN temp.film_joins j ON j.gone = f.movie_id);

         UPDATE OR IGNORE metadata_overrides SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);
         UPDATE OR IGNORE metadata_matches SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);
         UPDATE OR IGNORE metadata_rejections SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);
         UPDATE OR IGNORE metadata_attempts SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);
         UPDATE OR IGNORE downloads SET movie_id = (SELECT keep FROM temp.film_joins WHERE gone = movie_id) WHERE movie_id IN (SELECT gone FROM temp.film_joins);

         DELETE FROM movies WHERE id IN (SELECT gone FROM temp.film_joins);
         DELETE FROM temp.film_joins;",
    )?;
    // What the parental lock hides goes by film: a joined one is hidden when any of its versions is.
    crate::parental::refresh(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Joins every film listed under several spellings. Returns how many rows went.
pub fn merge_movies(conn: &mut Connection) -> AppResult<usize> {
    let mut films = films(conn)?;
    let groups = plan(&mut films);
    let mut turns = super::write::Turns::new();
    for chunk in groups.chunks(CHUNK) {
        join_rows(conn, &films, chunk)?;
        turns.give_way();
    }
    Ok(groups.iter().map(|(_, g)| g.len()).sum())
}

/// Moves everything of each episode in `temp.episode_joins` (its versions,
/// where it was stopped, its plays and downloads) to the one it is joined to.
const EPISODE_DATA: &str = "
         UPDATE episode_variants SET episode_id = (SELECT keep FROM temp.episode_joins WHERE gone = episode_id) WHERE episode_id IN (SELECT gone FROM temp.episode_joins);
         UPDATE playback_history SET episode_id = (SELECT keep FROM temp.episode_joins WHERE gone = episode_id) WHERE episode_id IN (SELECT gone FROM temp.episode_joins);
         -- Where an episode was last watched is where it resumes.
         DELETE FROM watch_progress WHERE id IN (
            SELECT p.id FROM watch_progress p
            JOIN (SELECT gone AS id, keep FROM temp.episode_joins UNION SELECT keep, keep FROM temp.episode_joins) a ON a.id = p.episode_id
            JOIN (SELECT gone AS id, keep FROM temp.episode_joins UNION SELECT keep, keep FROM temp.episode_joins) b ON b.keep = a.keep
            JOIN watch_progress q ON q.episode_id = b.id AND (q.updated_at, q.id) > (p.updated_at, p.id));
         UPDATE watch_progress SET episode_id = (SELECT keep FROM temp.episode_joins WHERE gone = episode_id) WHERE episode_id IN (SELECT gone FROM temp.episode_joins);
         UPDATE OR IGNORE downloads SET episode_id = (SELECT keep FROM temp.episode_joins WHERE gone = episode_id) WHERE episode_id IN (SELECT gone FROM temp.episode_joins);
";

/// Makes one series of each group. Seasons of the same number become one,
/// and so do episodes: an episode's copies become its versions, and what the
/// user did with any of them (where they stopped, a download) stays.
fn join_shows(conn: &mut Connection, shows: &[Film], groups: &[(usize, Vec<usize>)]) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS show_joins (gone INTEGER PRIMARY KEY, keep INTEGER NOT NULL); DELETE FROM temp.show_joins;
         CREATE TEMP TABLE IF NOT EXISTS season_joins (gone INTEGER PRIMARY KEY, keep INTEGER NOT NULL); DELETE FROM temp.season_joins;
         CREATE TEMP TABLE IF NOT EXISTS episode_joins (gone INTEGER PRIMARY KEY, keep INTEGER NOT NULL); DELETE FROM temp.episode_joins;
         -- Looked up by the kept one for every season and episode: without
         -- these the work grows with the square of the library.
         CREATE INDEX IF NOT EXISTS temp.show_joins_keep ON show_joins (keep);
         CREATE INDEX IF NOT EXISTS temp.season_joins_keep ON season_joins (keep);
         CREATE INDEX IF NOT EXISTS temp.episode_joins_keep ON episode_joins (keep);",
    )?;
    {
        let mut add = tx.prepare_cached("INSERT INTO temp.show_joins (gone, keep) VALUES (?1, ?2)")?;
        let mut name = tx.prepare_cached("UPDATE series SET title = ?2 WHERE id = ?1 AND title <> ?2")?;
        for (keep, gone) in groups {
            for g in gone {
                add.execute(params![shows[*g].id, shows[*keep].id])?;
            }
            let title = gone.iter().chain([keep]).map(|i| shows[*i].title.as_str()).min_by_key(|t| t.chars().count()).unwrap_or_default();
            name.execute(params![shows[*keep].id, title])?;
        }
    }
    tx.execute_batch(
        "UPDATE series SET
            year = coalesce(year, (SELECT x.year FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.year IS NOT NULL ORDER BY x.id LIMIT 1)),
            poster = coalesce(poster, (SELECT x.poster FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.poster IS NOT NULL ORDER BY x.id LIMIT 1)),
            backdrop = coalesce(backdrop, (SELECT x.backdrop FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.backdrop IS NOT NULL ORDER BY x.id LIMIT 1)),
            overview = coalesce(overview, (SELECT x.overview FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.overview IS NOT NULL ORDER BY x.id LIMIT 1)),
            rating = coalesce(rating, (SELECT x.rating FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.rating IS NOT NULL ORDER BY x.id LIMIT 1)),
            genres = coalesce(genres, (SELECT x.genres FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.genres IS NOT NULL ORDER BY x.id LIMIT 1)),
            cast_names = coalesce(cast_names, (SELECT x.cast_names FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.cast_names IS NOT NULL ORDER BY x.id LIMIT 1)),
            director = coalesce(director, (SELECT x.director FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id AND x.director IS NOT NULL ORDER BY x.id LIMIT 1)),
            added_at = max(added_at, coalesce((SELECT max(x.added_at) FROM temp.show_joins j JOIN series x ON x.id = j.gone WHERE j.keep = series.id), 0))
         WHERE id IN (SELECT keep FROM temp.show_joins);

         UPDATE series_sources SET series_id = (SELECT keep FROM temp.show_joins WHERE gone = series_id) WHERE series_id IN (SELECT gone FROM temp.show_joins);

         -- Seasons by number: the kept series' own one stays, else the oldest.
         CREATE TEMP TABLE IF NOT EXISTS season_owner (id INTEGER PRIMARY KEY, show INTEGER NOT NULL, own INTEGER NOT NULL, number INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS temp.season_owner_number ON season_owner (show, number, own DESC, id);
         DELETE FROM temp.season_owner;
         INSERT INTO temp.season_owner (id, show, own, number)
            SELECT s.id, coalesce(j.keep, s.series_id), j.keep IS NULL, s.number FROM seasons s LEFT JOIN temp.show_joins j ON j.gone = s.series_id
            WHERE s.series_id IN (SELECT keep FROM temp.show_joins UNION ALL SELECT gone FROM temp.show_joins);
         INSERT INTO temp.season_joins (gone, keep)
            SELECT o.id, (SELECT t.id FROM temp.season_owner t WHERE t.show = o.show AND t.number = o.number ORDER BY t.own DESC, t.id LIMIT 1) AS k
            FROM temp.season_owner o WHERE true
            ON CONFLICT DO NOTHING;
         DELETE FROM temp.season_joins WHERE gone = keep;
         UPDATE seasons SET
            name = coalesce(name, (SELECT x.name FROM temp.season_joins j JOIN seasons x ON x.id = j.gone WHERE j.keep = seasons.id AND x.name IS NOT NULL LIMIT 1)),
            overview = coalesce(overview, (SELECT x.overview FROM temp.season_joins j JOIN seasons x ON x.id = j.gone WHERE j.keep = seasons.id AND x.overview IS NOT NULL LIMIT 1)),
            poster = coalesce(poster, (SELECT x.poster FROM temp.season_joins j JOIN seasons x ON x.id = j.gone WHERE j.keep = seasons.id AND x.poster IS NOT NULL LIMIT 1))
         WHERE id IN (SELECT keep FROM temp.season_joins);
         -- A season only one copy has moves over whole.
         UPDATE seasons SET series_id = (SELECT keep FROM temp.show_joins WHERE gone = series_id)
            WHERE series_id IN (SELECT gone FROM temp.show_joins) AND id NOT IN (SELECT gone FROM temp.season_joins);

         -- Episodes of joined seasons, the same way.
         CREATE TEMP TABLE IF NOT EXISTS episode_owner (id INTEGER PRIMARY KEY, season INTEGER NOT NULL, own INTEGER NOT NULL, number INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS temp.episode_owner_number ON episode_owner (season, number, own DESC, id);
         DELETE FROM temp.episode_owner;
         INSERT INTO temp.episode_owner (id, season, own, number)
            SELECT e.id, coalesce(j.keep, e.season_id), j.keep IS NULL, e.number FROM episodes e LEFT JOIN temp.season_joins j ON j.gone = e.season_id
            WHERE e.season_id IN (SELECT keep FROM temp.season_joins UNION ALL SELECT gone FROM temp.season_joins);
         INSERT INTO temp.episode_joins (gone, keep)
            SELECT o.id, (SELECT t.id FROM temp.episode_owner t WHERE t.season = o.season AND t.number = o.number ORDER BY t.own DESC, t.id LIMIT 1) AS k
            FROM temp.episode_owner o WHERE true
            ON CONFLICT DO NOTHING;
         DELETE FROM temp.episode_joins WHERE gone = keep;
         UPDATE episodes SET
            overview = coalesce(overview, (SELECT x.overview FROM temp.episode_joins j JOIN episodes x ON x.id = j.gone WHERE j.keep = episodes.id AND x.overview IS NOT NULL LIMIT 1)),
            air_date = coalesce(air_date, (SELECT x.air_date FROM temp.episode_joins j JOIN episodes x ON x.id = j.gone WHERE j.keep = episodes.id AND x.air_date IS NOT NULL LIMIT 1)),
            runtime_min = coalesce(runtime_min, (SELECT x.runtime_min FROM temp.episode_joins j JOIN episodes x ON x.id = j.gone WHERE j.keep = episodes.id AND x.runtime_min IS NOT NULL LIMIT 1)),
            still = coalesce(still, (SELECT x.still FROM temp.episode_joins j JOIN episodes x ON x.id = j.gone WHERE j.keep = episodes.id AND x.still IS NOT NULL LIMIT 1))
         WHERE id IN (SELECT keep FROM temp.episode_joins);
         UPDATE episodes SET season_id = (SELECT keep FROM temp.season_joins WHERE gone = season_id)
            WHERE season_id IN (SELECT gone FROM temp.season_joins) AND id NOT IN (SELECT gone FROM temp.episode_joins);

",
    )?;
    tx.execute_batch(EPISODE_DATA)?;
    tx.execute_batch(
        "
         UPDATE OR IGNORE favorites SET series_id = (SELECT keep FROM temp.show_joins WHERE gone = series_id) WHERE series_id IN (SELECT gone FROM temp.show_joins);
         UPDATE OR IGNORE favorite_folder_items SET favorite_id = (
                SELECT k.id FROM favorites f JOIN temp.show_joins j ON j.gone = f.series_id JOIN favorites k ON k.series_id = j.keep WHERE f.id = favorite_id)
            WHERE favorite_id IN (SELECT f.id FROM favorites f JOIN temp.show_joins j ON j.gone = f.series_id);
         UPDATE OR IGNORE metadata_overrides SET series_id = (SELECT keep FROM temp.show_joins WHERE gone = series_id) WHERE series_id IN (SELECT gone FROM temp.show_joins);
         UPDATE OR IGNORE metadata_matches SET series_id = (SELECT keep FROM temp.show_joins WHERE gone = series_id) WHERE series_id IN (SELECT gone FROM temp.show_joins);
         UPDATE OR IGNORE metadata_rejections SET series_id = (SELECT keep FROM temp.show_joins WHERE gone = series_id) WHERE series_id IN (SELECT gone FROM temp.show_joins);
         UPDATE OR IGNORE metadata_attempts SET series_id = (SELECT keep FROM temp.show_joins WHERE gone = series_id) WHERE series_id IN (SELECT gone FROM temp.show_joins);

         DELETE FROM episodes WHERE id IN (SELECT gone FROM temp.episode_joins);
         DELETE FROM seasons WHERE id IN (SELECT gone FROM temp.season_joins);
         DELETE FROM series WHERE id IN (SELECT gone FROM temp.show_joins);
         DELETE FROM temp.show_joins; DELETE FROM temp.season_joins; DELETE FROM temp.episode_joins;
         DELETE FROM temp.season_owner; DELETE FROM temp.episode_owner;",
    )?;
    crate::parental::refresh(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Joins every series listed under several spellings. Returns how many rows went.
pub fn merge_series(conn: &mut Connection) -> AppResult<usize> {
    let mut list = shows(conn)?;
    let groups = plan(&mut list);
    let mut turns = super::write::Turns::new();
    for chunk in groups.chunks(CHUNK) {
        join_shows(conn, &list, chunk)?;
        turns.give_way();
    }
    Ok(groups.iter().map(|(_, g)| g.len()).sum())
}

/// Where an episode version says it belongs: the source's own numbers, else
/// its title's ("… S01E02 …").
fn stated(raw: &str, title: &str) -> Option<(i64, i64)> {
    let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let int = |k: &str| v.get(k).and_then(|x| x.as_i64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())));
    if let (Some(n), season) = (int("episode_num").filter(|n| *n > 0), int("season")) {
        if let Some(s) = season.filter(|s| *s >= 0) {
            return Some((s, n));
        }
    }
    let parsed = title::parse(title);
    Some((i64::from(parsed.season?), i64::from(parsed.episode?)))
}

/// Puts back in place the episodes of a series a source lists more than once
/// (once per language), which were stored one after another ("S01E11" for
/// the French "S01E01") before each listing's episodes were told apart. Each
/// goes to the episode it says it is, with what the user did with it. Returns
/// how many versions moved.
pub fn regroup_listings(conn: &mut Connection) -> AppResult<usize> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(i64, i64, i64, i64, i64, String, String)> = tx
        .prepare(
            "SELECT v.id, e.id, s.series_id, s.number, e.number, v.raw, v.title
             FROM episode_variants v JOIN episodes e ON e.id = v.episode_id JOIN seasons s ON s.id = e.season_id
             WHERE s.series_id IN (SELECT series_id FROM series_sources GROUP BY series_id, playlist_id, generation HAVING count(*) > 1)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
        .collect::<Result<_, _>>()?;
    let mut moved = 0;
    // Where each emptied episode's versions went.
    let mut went: HashMap<i64, Vec<i64>> = HashMap::new();
    {
        let mut season = tx.prepare_cached(
            "INSERT INTO seasons (series_id, number) VALUES (?1, ?2) ON CONFLICT (series_id, number) DO UPDATE SET number = excluded.number RETURNING id",
        )?;
        let mut episode = tx.prepare_cached(
            "INSERT INTO episodes (season_id, number, title, overview, air_date, runtime_min, still)
                SELECT ?2, ?3, title, overview, air_date, runtime_min, still FROM episodes WHERE id = ?1
             ON CONFLICT (season_id, number) DO UPDATE SET number = excluded.number RETURNING id",
        )?;
        let mut moving = tx.prepare_cached("UPDATE episode_variants SET episode_id = ?2 WHERE id = ?1")?;
        for (variant, from, series, season_no, number, raw, title) in rows {
            let Some((s, n)) = stated(&raw, &title) else { continue };
            if (s, n) == (season_no, number) {
                continue;
            }
            let season_id: i64 = season.query_row(params![series, s], |r| r.get(0))?;
            let to: i64 = episode.query_row(params![from, season_id, n], |r| r.get(0))?;
            moving.execute(params![variant, to])?;
            went.entry(from).or_default().push(to);
            moved += 1;
        }
    }
    tx.execute_batch("CREATE TEMP TABLE IF NOT EXISTS episode_joins (gone INTEGER PRIMARY KEY, keep INTEGER NOT NULL); DELETE FROM temp.episode_joins;")?;
    {
        let mut empty = tx.prepare_cached("SELECT NOT EXISTS (SELECT 1 FROM episode_variants WHERE episode_id = ?1)")?;
        let mut join = tx.prepare_cached("INSERT OR IGNORE INTO temp.episode_joins (gone, keep) VALUES (?1, ?2)")?;
        for (from, mut to) in went {
            to.sort_unstable();
            to.dedup();
            // An episode whose versions all went to one other: it was that one.
            if to.len() == 1 && to[0] != from && empty.query_row([from], |r| r.get::<_, bool>(0))? {
                join.execute(params![from, to[0]])?;
            }
        }
    }
    tx.execute_batch(EPISODE_DATA)?;
    tx.execute_batch(
        "DELETE FROM episodes WHERE id IN (SELECT gone FROM temp.episode_joins);
         DELETE FROM seasons WHERE NOT EXISTS (SELECT 1 FROM episodes e WHERE e.season_id = seasons.id)
            AND series_id IN (SELECT series_id FROM series_sources GROUP BY series_id, playlist_id, generation HAVING count(*) > 1);
         DELETE FROM temp.episode_joins;",
    )?;
    tx.commit()?;
    Ok(moved)
}

/// Has the episodes of a series a source lists more than once (once per
/// language) fetched again where some of them don't say which listing they
/// came from (stored before listings were recorded): fetched again, each
/// learns it, and with it its language. Returns how many listings will load
/// again.
pub fn relist_episodes(conn: &mut Connection) -> AppResult<usize> {
    Ok(conn.execute(
        "UPDATE series_sources SET episodes_loaded = 0
         WHERE episodes_loaded = 1
           AND (series_id, playlist_id, generation) IN
               (SELECT series_id, playlist_id, generation FROM series_sources GROUP BY series_id, playlist_id, generation HAVING count(*) > 1)
           AND EXISTS (SELECT 1 FROM episode_variants v JOIN episodes e ON e.id = v.episode_id JOIN seasons s ON s.id = e.season_id
                       WHERE s.series_id = series_sources.series_id AND v.playlist_id = series_sources.playlist_id
                         AND v.generation = series_sources.generation AND v.listing IS NULL)",
        [],
    )?)
}

/// Reads again the language of what has none, by the tags known now ("GE|"
/// for German came later): stored before, it would wait for the next refresh.
/// Returns how many items learned theirs.
pub fn detect_languages(conn: &mut Connection) -> AppResult<usize> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut found = 0;
    for (table, text) in [("channel_variants", "name"), ("movie_variants", "title"), ("series_sources", "title"), ("episode_variants", "title")] {
        let rows: Vec<(i64, String)> = tx
            .prepare(&format!("SELECT id, {text} FROM {table} WHERE language IS NULL"))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut set = tx.prepare(&format!("UPDATE {table} SET language = ?2 WHERE id = ?1"))?;
        for (id, name) in rows {
            if let Some(language) = crate::ids::detect_language(&name) {
                set.execute(params![id, language])?;
                found += 1;
            }
        }
    }
    tx.commit()?;
    Ok(found)
}

/// Gathers into one "Other" per section the categories an API source (Xtream,
/// Stalker) filed items under without ever naming them: stored before, they
/// showed as bare numbers ("1763"). A category the user locked stays as it is.
/// Returns how many categories were folded.
pub fn fold_unnamed_categories(conn: &mut Connection) -> AppResult<usize> {
    use crate::catalog::write::{unnamed, OTHER_CATEGORY, OTHER_POSITION};
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(i64, String, i64, String, String)> = tx
        .prepare(
            "SELECT c.id, c.playlist_id, c.generation, c.kind, c.source_id FROM categories c JOIN playlists p ON p.id = c.playlist_id
             WHERE p.strategy IN ('xtream', 'stalker') AND c.name = c.source_id
               AND NOT EXISTS (SELECT 1 FROM category_locks l WHERE l.playlist_id = c.playlist_id AND l.kind = c.kind AND l.source_id = c.source_id)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<Result<_, _>>()?;
    let mut folded = 0;
    {
        let mut other = tx.prepare(
            "INSERT INTO categories (playlist_id, generation, kind, source_id, name, position) VALUES (?1, ?2, ?3, ?4, 'Other', ?5)
             ON CONFLICT (playlist_id, generation, kind, source_id) DO UPDATE SET name = name RETURNING id",
        )?;
        let moves = ["channel_variants", "movie_variants", "series_sources"]
            .map(|table| format!("UPDATE {table} SET category_id = ?2 WHERE category_id = ?1"));
        for (id, playlist, generation, kind, _) in rows.into_iter().filter(|r| unnamed(&r.4)) {
            let keep: i64 = other.query_row(params![playlist, generation, kind, OTHER_CATEGORY, OTHER_POSITION], |r| r.get(0))?;
            for sql in &moves {
                tx.execute(sql, params![id, keep])?;
            }
            tx.execute("DELETE FROM categories WHERE id = ?1", [id])?;
            folded += 1;
        }
    }
    tx.commit()?;
    if folded > 0 {
        crate::parental::refresh(conn)?;
    }
    Ok(folded)
}

/// What a library imported before each join existed gets, once each.
const DONE_KEYS: [&str; 6] = ["films_merged", "shows_merged", "episodes_by_listing", "episode_listings_reloaded", "languages_detected_ge", "unnamed_categories_folded"];

/// [`merge_movies`] and [`merge_series`] for a library imported before they
/// existed, once each. True when that changed anything.
pub fn merge_existing(conn: &mut Connection) -> AppResult<bool> {
    let mut changed = false;
    for (key, merge, what) in [(DONE_KEYS[0], merge_movies as fn(&mut Connection) -> AppResult<usize>, "film"), (DONE_KEYS[1], merge_series, "series"), (DONE_KEYS[2], regroup_listings, "episode"), (DONE_KEYS[3], relist_episodes, "listing"), (DONE_KEYS[4], detect_languages, "language"), (DONE_KEYS[5], fold_unnamed_categories, "category")] {
        let done: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM settings WHERE key = ?1)", [key], |r| r.get(0))?;
        if done {
            continue;
        }
        let gone = merge(conn)?;
        conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES (?1, '1')", [key])?;
        if gone > 0 {
            tracing::info!(gone, "joined copies of the same {what}");
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        c.pragma_update(None, "foreign_keys", true).unwrap();
        crate::db::migrate(&mut c, crate::db::MIGRATIONS).unwrap();
        c.execute_batch(
            "INSERT INTO providers (id, kind, name) VALUES ('p', 'm3u', 'P');
             INSERT INTO playlists (id, provider_id, name) VALUES ('a', 'p', 'A'), ('b', 'p', 'B');",
        )
        .unwrap();
        c
    }

    /// A film with one listing; its id.
    fn add(c: &Connection, playlist: &str, listing: &str, year: Option<i32>, poster: Option<&str>) -> i64 {
        let poster = poster.map(|p| format!("https://image.tmdb.org/t/p/w600/{p}AAAAAAAAAA.jpg"));
        let n: i64 = c.query_row("SELECT count(*) FROM movie_variants", [], |r| r.get(0)).unwrap();
        let title = title::parse(listing).title;
        c.execute("INSERT INTO movies (identity_key, title, year, poster) VALUES (?1, ?2, ?3, ?4)", params![format!("k{n}"), title, year, poster]).unwrap();
        let id = c.last_insert_rowid();
        c.execute(
            "INSERT INTO movie_variants (movie_id, playlist_id, source_id, title, locator) VALUES (?1, ?2, ?3, ?4, '{}')",
            params![id, playlist, n.to_string(), listing],
        )
        .unwrap();
        id
    }

    fn ids(c: &Connection) -> Vec<i64> {
        c.prepare("SELECT id FROM movies ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn spellings_of_one_film_become_its_versions() {
        let mut c = db();
        let first = add(&c, "a", "DE| The Toxic Avenger", None, Some("x"));
        add(&c, "a", "EN| The Toxic Avenger Unrated [4K]", None, Some("x"));
        add(&c, "a", "The Toxic Avenger Unrated [MULTI-SUB]", None, Some("x"));
        let endgame = add(&c, "a", "FR| Avengers : Endgame - 2019", Some(2019), Some("y"));
        add(&c, "a", "EN| Avengers: Endgame", None, Some("y"));
        add(&c, "a", "AR| Avengers: Endgame - 2019 Encore", None, Some("y"));
        assert_eq!(merge_movies(&mut c).unwrap(), 4);
        assert_eq!(ids(&c), [first, endgame]);
        let n = |id: i64| c.query_row("SELECT count(*) FROM movie_variants WHERE movie_id = ?1", [id], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((n(first), n(endgame)), (3, 3), "no listing is lost");
        let (title, year): (String, Option<i32>) =
            c.query_row("SELECT title, year FROM movies WHERE id = ?1", [endgame], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((title.as_str(), year), ("Avengers: Endgame", Some(2019)));
        assert_eq!(merge_movies(&mut c).unwrap(), 0, "nothing left to join");

        // Posters differ from one language to the next.
        let mut c = db();
        add(&c, "a", "FR| Avengers : Endgame - 2019", Some(2019), Some("fr"));
        add(&c, "a", "EN| Avengers: Endgame", None, Some("en"));
        add(&c, "a", "AR| Avengers: Endgame - 2019 Encore", None, Some("ar"));
        add(&c, "a", "FR| Avengers Endgame: Encore - 2026", Some(2026), Some("re"));
        add(&c, "a", "FR| Iron Man 3 - 2013", Some(2013), Some("i"));
        add(&c, "a", "EN| Iron Man 3", None, Some("j"));
        assert_eq!(merge_movies(&mut c).unwrap(), 3);
    }

    #[test]
    fn remakes_and_parts_stay_apart() {
        let mut c = db();
        add(&c, "a", "The Lion King - 1994", Some(1994), Some("x"));
        add(&c, "a", "The Lion King - 2019", Some(2019), Some("y"));
        add(&c, "a", "Black Widow - 1987", Some(1987), Some("b"));
        add(&c, "a", "Black Widow", None, Some("w"));
        add(&c, "a", "Blade Runner", Some(1982), Some("o"));
        add(&c, "a", "Blade Runner 2049", None, Some("p"));
        // Could be either.
        add(&c, "a", "The Lion King", None, Some("z"));
        add(&c, "a", "FR| The Lion King MULTI", None, None);
        // Years too far apart, whatever the picture says.
        add(&c, "a", "Robin Hood (1973)", Some(1973), Some("r"));
        add(&c, "a", "Robin Hood (2010)", Some(2010), Some("r"));
        // Episodes and songs listed as films, under one picture.
        add(&c, "a", "Masrah Masr S01E01", None, Some("m"));
        add(&c, "a", "Masrah Masr S01E02", None, Some("m"));
        add(&c, "a", "Concert for George (Arpan)", None, Some("g"));
        add(&c, "a", "Concert for George (Something)", None, Some("g"));
        add(&c, "a", "Kill Bill Vol 1", None, Some("k"));
        add(&c, "a", "Kill Bill Vol 2", None, Some("k"));
        // A title alone does not join two sources' films.
        add(&c, "a", "Dune", None, None);
        add(&c, "b", "Dune MULTI", None, None);
        assert_eq!(merge_movies(&mut c).unwrap(), 0);
    }

    #[test]
    fn a_stand_in_poster_proves_nothing() {
        let mut c = db();
        for i in 0..SHARED_POSTER {
            add(&c, "a", &format!("Film number {i}"), None, Some("s"));
        }
        add(&c, "a", "Dune - 1984", Some(1984), Some("s"));
        add(&c, "a", "Dune - 2021", Some(2021), Some("s"));
        add(&c, "a", "Dune", None, Some("s"));
        assert_eq!(merge_movies(&mut c).unwrap(), 0);
    }

    #[test]
    fn what_the_user_did_with_a_copy_is_kept() {
        let mut c = db();
        let keep = add(&c, "a", "EN| Heat", None, Some("h"));
        let gone = add(&c, "a", "FR| Heat - 1995", Some(1995), Some("h"));
        let third = add(&c, "a", "Heat Unrated", None, Some("h"));
        c.execute_batch(&format!(
            "INSERT INTO favorites (id, movie_id) VALUES (1, {gone}), (2, {third});
             INSERT INTO favorite_folders (id, name, position) VALUES (1, 'A', 0), (2, 'B', 1);
             INSERT INTO favorite_folder_items (folder_id, favorite_id, position) VALUES (1, 1, 0), (1, 2, 1), (2, 2, 0);
             INSERT INTO watch_progress (movie_id, position_ms, updated_at) VALUES ({keep}, 1000, 10), ({gone}, 9000, 30), ({third}, 5000, 20);
             INSERT INTO playback_history (movie_id, started_at) VALUES ({gone}, 1), ({keep}, 2);
             INSERT INTO downloads (movie_id, title, state) VALUES ({third}, 'Heat', 'completed');"
        ))
        .unwrap();
        assert_eq!(merge_movies(&mut c).unwrap(), 2);
        let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(ids(&c), [keep]);
        assert_eq!(one("SELECT count(*) FROM favorites"), 1);
        assert_eq!(one("SELECT movie_id FROM favorites"), keep);
        assert_eq!(one("SELECT count(DISTINCT folder_id) FROM favorite_folder_items"), 2, "in both folders");
        assert_eq!(one("SELECT count(*) FROM watch_progress"), 1);
        assert_eq!(one(&format!("SELECT position_ms FROM watch_progress WHERE movie_id = {keep}")), 9000, "where it was last watched");
        assert_eq!(one(&format!("SELECT count(*) FROM playback_history WHERE movie_id = {keep}")), 2);
        assert_eq!(one(&format!("SELECT count(*) FROM downloads WHERE movie_id = {keep}")), 1);
        assert_eq!(one("SELECT count(*) FROM search_index WHERE kind = 'movie'"), 1, "found once");
    }

    /// Refreshing the source lists every spelling again.
    #[test]
    fn a_refresh_keeps_the_same_film_with_its_favourite() {
        use crate::catalog::{write, CatalogBatch, ClassSource, MovieIn};
        use crate::ids::PlaylistId;
        let mut c = db();
        let playlist = PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        let movie = |id: &str, title: &str| MovieIn {
            source_id: id.into(),
            title: title.into(),
            year: None,
            category: None,
            poster: Some("https://image.tmdb.org/t/p/w600/xAAAAAAAAAA.jpg".into()),
            overview: None,
            rating: None,
            runtime_min: None,
            added_at: None,
            container: None,
            locator: serde_json::json!({}),
            raw: serde_json::json!({}),
            class_source: ClassSource::Default,
        };
        let batch = |first: &str| CatalogBatch {
            movies: vec![movie("1", first), movie("2", "EN| Heat Unrated"), movie("3", "FR| Heat - 1995")],
            ..CatalogBatch::default()
        };
        write::replace_playlist(&mut c, &playlist, &batch("Heat [MULTI-SUB]"), None).unwrap();
        let before = ids(&c);
        assert_eq!(before.len(), 1);
        c.execute("INSERT INTO favorites (movie_id) VALUES (?1)", [before[0]]).unwrap();
        for _ in 0..2 {
            write::replace_playlist(&mut c, &playlist, &batch("AR| Heat"), None).unwrap();
            assert_eq!(ids(&c), before);
            assert_eq!(c.query_row("SELECT count(*) FROM movie_variants", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
            assert_eq!(c.query_row("SELECT movie_id FROM favorites", [], |r| r.get::<_, i64>(0)).unwrap(), before[0]);
            assert_eq!(c.query_row("SELECT count(*) FROM search_index WHERE kind = 'movie'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        }
    }

    /// A library imported before leading qualities were understood: the film
    /// learns its title, joins its other versions and keeps the favourite.
    #[test]
    fn a_leading_quality_joins_the_films_other_versions() {
        use crate::catalog::{write, CatalogBatch, MovieIn};
        use crate::ids::PlaylistId;
        let mut c = db();
        let playlist = PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        c.execute("INSERT INTO movies (identity_key, title, year) VALUES (?1, '4K-EN - Heat', 1995)", [crate::ids::movie_identity("4K-EN - Heat", Some(1995), "x")]).unwrap();
        let old = c.last_insert_rowid();
        c.execute("INSERT INTO favorites (movie_id) VALUES (?1)", [old]).unwrap();
        let movie = |id: &str, title: &str| MovieIn { source_id: id.into(), title: title.into(), year: Some(1995), ..MovieIn::default() };
        let batch = CatalogBatch { movies: vec![movie("1", "4K-EN - Heat (1995)"), movie("2", "FR - Heat (1995) 1080p")], ..CatalogBatch::default() };
        write::replace_playlist(&mut c, &playlist, &batch, None).unwrap();
        assert_eq!(ids(&c), [old]);
        assert_eq!(c.query_row("SELECT title FROM movies", [], |r| r.get::<_, String>(0)).unwrap(), "Heat");
        assert_eq!(c.query_row("SELECT movie_id FROM favorites", [], |r| r.get::<_, i64>(0)).unwrap(), old);
        let versions: Vec<(String, String)> = c
            .prepare("SELECT quality, language FROM movie_variants ORDER BY source_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(versions, [("4K".into(), "en".into()), ("FHD".into(), "fr".into())]);
    }

    /// A series with one listing and the given episodes (season, episode); its id.
    fn show(c: &Connection, playlist: &str, listing: &str, year: Option<i32>, episodes: &[(i64, i64)]) -> i64 {
        let n: i64 = c.query_row("SELECT count(*) FROM series_sources", [], |r| r.get(0)).unwrap();
        c.execute("INSERT INTO series (identity_key, title, year) VALUES (?1, ?2, ?3)", params![format!("s{n}"), title::parse(listing).title, year]).unwrap();
        let id = c.last_insert_rowid();
        c.execute("INSERT INTO series_sources (series_id, playlist_id, source_id, title) VALUES (?1, ?2, ?3, ?4)", params![id, playlist, n.to_string(), listing]).unwrap();
        for (s, e) in episodes {
            c.execute("INSERT OR IGNORE INTO seasons (series_id, number) VALUES (?1, ?2)", params![id, s]).unwrap();
            let season: i64 = c.query_row("SELECT id FROM seasons WHERE series_id = ?1 AND number = ?2", params![id, s], |r| r.get(0)).unwrap();
            c.execute("INSERT INTO episodes (season_id, number, title) VALUES (?1, ?2, 'E')", params![season, e]).unwrap();
            let ep = c.last_insert_rowid();
            c.execute("INSERT INTO episode_variants (episode_id, playlist_id, source_id, title, locator) VALUES (?1, ?2, ?3, 'E', '{}')", params![ep, playlist, format!("{n}-{s}-{e}")])
                .unwrap();
        }
        id
    }

    fn episode_of(c: &Connection, series: i64, season: i64, number: i64) -> i64 {
        c.query_row(
            "SELECT e.id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.series_id = ?1 AND s.number = ?2 AND e.number = ?3",
            params![series, season, number],
            |r| r.get(0),
        )
        .unwrap()
    }

    fn count(c: &Connection, sql: &str) -> i64 {
        c.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn copies_of_a_series_become_one_with_every_episode() {
        let mut c = db();
        let a = show(&c, "a", "My Favorite Murder", Some(2026), &[(1, 1), (1, 2)]);
        let b = show(&c, "b", "My Favorite Murder (Dubbed)", Some(2026), &[(1, 2), (2, 1)]);
        let other = show(&c, "a", "Murder, She Wrote", Some(1984), &[(1, 1)]);
        // Watched on both copies of 1×2, last on the second; the second is a favourite.
        c.execute("INSERT INTO watch_progress (episode_id, position_ms, updated_at) VALUES (?1, 1000, 1)", [episode_of(&c, a, 1, 2)]).unwrap();
        c.execute("INSERT INTO watch_progress (episode_id, position_ms, updated_at) VALUES (?1, 5000, 2)", [episode_of(&c, b, 1, 2)]).unwrap();
        c.execute("INSERT INTO favorites (series_id) VALUES (?1)", [b]).unwrap();

        assert_eq!(merge_series(&mut c).unwrap(), 1);
        let ids: Vec<i64> = c.prepare("SELECT id FROM series ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(ids, vec![a, other]);
        assert_eq!(count(&c, &format!("SELECT count(*) FROM series_sources WHERE series_id = {a}")), 2, "both listings");
        assert_eq!(count(&c, &format!("SELECT count(*) FROM seasons WHERE series_id = {a}")), 2, "seasons 1 and 2");
        assert_eq!(count(&c, &format!("SELECT count(*) FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE s.series_id = {a}")), 3);
        let both = episode_of(&c, a, 1, 2);
        assert_eq!(count(&c, &format!("SELECT count(*) FROM episode_variants WHERE episode_id = {both}")), 2, "one episode, two versions");
        assert_eq!(count(&c, "SELECT position_ms FROM watch_progress"), 5000, "where it was last watched");
        assert_eq!(count(&c, &format!("SELECT count(*) FROM favorites WHERE series_id = {a}")), 1);
        assert_eq!(count(&c, &format!("SELECT count(*) FROM series WHERE id = {a} AND title = 'My Favorite Murder'")), 1, "the plain title");
        assert_eq!(merge_series(&mut c).unwrap(), 0, "nothing left to join");
    }

    #[test]
    fn subtitled_and_dubbed_copies_are_one_series_but_remakes_are_not() {
        let mut c = db();
        show(&c, "a", "هذا البحر سوف يفيض مترجم", Some(2025), &[]);
        show(&c, "a", "هذا البحر سوف يفيض مدبلج", Some(2025), &[]);
        show(&c, "a", "Shetland", Some(2013), &[]);
        show(&c, "b", "Shetland", Some(1995), &[]);
        assert_eq!(merge_series(&mut c).unwrap(), 1);
        assert_eq!(count(&c, "SELECT count(*) FROM series"), 3);
    }

    #[test]
    fn a_refresh_keeps_one_series_with_its_favourite_and_progress() {
        use crate::catalog::{write, CatalogBatch, ClassSource, EpisodeIn, SeriesIn};
        use crate::ids::PlaylistId;
        let mut c = db();
        let playlist = PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        let series = |id: &str, title: &str| SeriesIn {
            source_id: id.into(),
            title: title.into(),
            year: Some(2023),
            category: None,
            poster: None,
            overview: None,
            rating: None,
            added_at: None,
            raw: serde_json::json!({}),
            class_source: ClassSource::Default,
        };
        let episode = |show: &str, n: i32| EpisodeIn {
            series_source_id: show.into(),
            source_id: format!("{show}-{n}"),
            season: 1,
            number: n,
            title: format!("Episode {n}"),
            locator: serde_json::json!({}),
            raw: serde_json::json!({}),
            ..EpisodeIn::default()
        };
        // Two listings the import keeps apart; only joining makes them one.
        const SUBBED: &str = "هذا البحر سوف يفيض مترجم";
        const DUBBED: &str = "هذا البحر سوف يفيض مدبلج";
        assert_ne!(crate::ids::series_identity(SUBBED, Some(2023), "x"), crate::ids::series_identity(DUBBED, Some(2023), "x"));
        let batch = CatalogBatch {
            series: vec![series("1", SUBBED), series("2", DUBBED)],
            episodes: vec![episode("1", 1), episode("1", 2), episode("2", 1)],
            ..CatalogBatch::default()
        };
        write::replace_playlist(&mut c, &playlist, &batch, None).unwrap();
        let shows = |c: &Connection| c.prepare("SELECT id FROM series").unwrap().query_map([], |r| r.get::<_, i64>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
        let before = shows(&c);
        assert_eq!(before.len(), 1, "one series");
        c.execute("INSERT INTO favorites (series_id) VALUES (?1)", [before[0]]).unwrap();
        let first = episode_of(&c, before[0], 1, 1);
        c.execute("INSERT INTO watch_progress (episode_id, position_ms) VALUES (?1, 7000)", [first]).unwrap();
        for _ in 0..2 {
            write::replace_playlist(&mut c, &playlist, &batch, None).unwrap();
            assert_eq!(shows(&c), before);
            assert_eq!(count(&c, "SELECT count(*) FROM episodes"), 2);
            assert_eq!(count(&c, &format!("SELECT count(*) FROM episode_variants WHERE episode_id = {first}")), 2, "1×1 from both listings");
            assert_eq!(count(&c, "SELECT series_id FROM favorites"), before[0]);
            assert_eq!(count(&c, "SELECT episode_id FROM watch_progress"), first);
            assert_eq!(count(&c, "SELECT count(*) FROM search_index WHERE kind = 'series'"), 1);
        }
    }

    /// Writes films filed under `categories` (source id, film count), after
    /// the source's own category list (`listed`), as a refresh would.
    fn films_in(c: &mut Connection, playlist: &crate::ids::PlaylistId, listed: &[(&str, &str)], categories: &[(&str, usize)]) {
        use crate::catalog::{write, CatalogBatch, CategoryIn, ContentKind, MovieIn};
        let batch = CatalogBatch {
            categories: listed.iter().map(|(id, name)| CategoryIn { kind: ContentKind::Movie, source_id: (*id).into(), name: (*name).into() }).collect(),
            movies: categories
                .iter()
                .flat_map(|(cat, n)| (0..*n).map(move |i| (cat, i)))
                .enumerate()
                .map(|(k, (cat, i))| MovieIn {
                    source_id: format!("m{k}"),
                    title: format!("Film {cat} {i}"),
                    year: Some(2000 + k as i32),
                    category: Some((*cat).into()),
                    locator: serde_json::json!({}),
                    raw: serde_json::json!({}),
                    ..MovieIn::default()
                })
                .collect(),
            ..CatalogBatch::default()
        };
        write::replace_playlist(c, playlist, &batch, None).unwrap();
    }

    fn category_list(c: &Connection) -> Vec<(String, i64)> {
        c.prepare(
            "SELECT c.name, (SELECT count(*) FROM movie_variants v WHERE v.category_id = c.id) FROM categories c
             JOIN playlists p ON p.id = c.playlist_id AND p.active_generation = c.generation WHERE c.kind = 'movie' ORDER BY c.position, c.id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    #[test]
    fn categories_a_source_never_named_are_one_other_at_the_end() {
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        // The user locked one of them: it stays apart, so the lock holds.
        c.execute("INSERT INTO category_locks (playlist_id, kind, source_id) VALUES (?1, 'movie', '1616')", [&playlist]).unwrap();
        films_in(&mut c, &playlist, &[("1", "Action"), ("2", "2024")], &[("1763", 2), ("1", 1), ("837", 3), ("2", 1), ("1616", 1)]);
        assert_eq!(
            category_list(&c),
            vec![("Action".into(), 1), ("2024".into(), 1), ("1616".into(), 1), ("Other".into(), 5)],
            "named ones as the source names them (even \"2024\"), the unnamed ones together, last"
        );
        // A refresh keeps it so.
        films_in(&mut c, &playlist, &[("1", "Action"), ("2", "2024")], &[("1763", 2), ("1", 1), ("837", 3), ("2", 1), ("1616", 1)]);
        assert_eq!(category_list(&c).last(), Some(&("Other".into(), 5)));
    }

    #[test]
    fn with_several_sources_other_is_still_last() {
        let mut c = db();
        let (first, second) = (crate::ids::PlaylistId::new(), crate::ids::PlaylistId::new());
        for (p, name) in [(&first, "A"), (&second, "B")] {
            c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', ?2)", params![p, name]).unwrap();
        }
        films_in(&mut c, &first, &[("1", "Action")], &[("1", 1), ("1763", 1)]);
        films_in(&mut c, &second, &[("5", "Kids")], &[("5", 1), ("837", 1)]);
        let names: Vec<String> =
            crate::catalog::library::categories(&c, None, crate::catalog::ContentKind::Movie).unwrap().into_iter().map(|x| x.name).collect();
        assert_eq!(names.last().map(String::as_str), Some("Other"), "{names:?}");
        assert_eq!(names.iter().filter(|n| *n == "Other").count(), 1, "one Other for all sources: {names:?}");
    }

    /// TUNR closed with titles still to index, some of them indexed already
    /// (a rebuild of the index meanwhile): every start failed on it, with
    /// "constraint failed".
    #[test]
    fn titles_already_indexed_do_not_stop_the_start() {
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        films_in(&mut c, &playlist, &[], &[("Action", 3)]);
        c.execute_batch(
            "INSERT INTO search_deferred (id, channels_after, movies_after, series_after, episodes_after) VALUES (1, 0, 0, 0, 0);
             INSERT INTO series (id, identity_key, title) VALUES (1, 'series:x', 'New Show');
             INSERT INTO seasons (id, series_id, number) VALUES (1, 1, 1);
             INSERT INTO episodes (id, season_id, number, title) VALUES (1, 1, 1, 'Pilot');",
        )
        .unwrap();
        crate::db::rebuild_search_index(&mut c).unwrap();
        assert_eq!(count(&c, "SELECT count(*) FROM search_deferred"), 0, "a rebuild leaves nothing to index");
        // As databases already in that state have it.
        c.execute("INSERT INTO search_deferred (id, channels_after, movies_after, series_after, episodes_after) VALUES (1, 0, 0, 0, 0)", []).unwrap();
        crate::catalog::write::flush_search(&mut c).expect("indexing again is harmless");
        c.execute("INSERT INTO search_deferred (id, channels_after, movies_after, series_after, episodes_after) VALUES (1, 0, 0, 0, 0)", []).unwrap();
        crate::catalog::write::recover(&mut c).expect("the app starts");
        assert_eq!(count(&c, "SELECT count(*) FROM search_deferred"), 0, "nothing left to index");
        assert_eq!(count(&c, "SELECT count(*) FROM search_index"), 4, "each title once");
        assert_eq!(count(&c, "SELECT count(*) FROM episode_search"), 1);
        assert_eq!(count(&c, "SELECT count(*) FROM search_index WHERE search_index MATCH 'Show'"), 1);
        crate::catalog::write::recover(&mut c).expect("and the next time");
    }

    /// The index rebuilt while an import is still writing: the import's own
    /// indexing at the end failed on the titles already in it, so the import
    /// was reported as failed and the next start stopped on it too.
    #[test]
    fn rebuilding_the_index_during_an_import_does_not_fail_the_import() {
        use crate::catalog::{write, CatalogBatch, MovieIn};
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        let film = |n: i32| CatalogBatch {
            movies: vec![MovieIn {
                source_id: format!("m{n}"),
                title: format!("Film {n}"),
                year: Some(1990 + n),
                locator: serde_json::json!({}),
                raw: serde_json::json!({}),
                ..MovieIn::default()
            }],
            ..CatalogBatch::default()
        };
        let mut session = write::begin(&mut c, &playlist).unwrap();
        session.write(&mut c, &film(1), None).unwrap();
        crate::db::rebuild_search_index(&mut c).unwrap();
        assert_eq!(count(&c, "SELECT count(*) FROM search_deferred"), 1, "the import still has titles to index");
        session.write(&mut c, &film(2), None).unwrap();
        session.publish(&mut c, "m3u").expect("the import succeeds");
        assert_eq!(count(&c, "SELECT count(*) FROM search_index"), 2);
        assert_eq!(count(&c, "SELECT count(*) FROM search_deferred"), 0);
    }

    #[test]
    fn a_source_without_a_category_list_keeps_its_groups() {
        // M3U: groups are names, numbers included.
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        films_in(&mut c, &playlist, &[], &[("2024", 1), ("Kids", 1)]);
        assert_eq!(category_list(&c), vec![("2024".into(), 1), ("Kids".into(), 1)]);
    }

    #[test]
    fn unnamed_categories_stored_before_are_folded_once() {
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        films_in(&mut c, &playlist, &[], &[("Action", 1), ("1763", 2), ("837", 1), ("1616", 1)]);
        c.execute("UPDATE playlists SET strategy = 'xtream' WHERE id = ?1", [&playlist]).unwrap();
        c.execute("INSERT INTO category_locks (playlist_id, kind, source_id) VALUES (?1, 'movie', '1616')", [&playlist]).unwrap();
        assert_eq!(fold_unnamed_categories(&mut c).unwrap(), 2);
        assert_eq!(category_list(&c), vec![("Action".into(), 1), ("1616".into(), 1), ("Other".into(), 3)]);
        assert_eq!(fold_unnamed_categories(&mut c).unwrap(), 0);
    }

    /// A source listing a series once per language, with each listing's episodes.
    fn per_language(c: &mut Connection, playlist: &crate::ids::PlaylistId, listings: &[(&str, &str)], episodes: &[(&str, i32)]) {
        use crate::catalog::{write, CatalogBatch, ClassSource, EpisodeIn, SeriesIn};
        let batch = CatalogBatch {
            series: listings
                .iter()
                .map(|(id, title)| SeriesIn {
                    source_id: (*id).into(),
                    title: (*title).into(),
                    year: Some(2015),
                    category: None,
                    poster: None,
                    overview: None,
                    rating: None,
                    added_at: None,
                    raw: serde_json::json!({}),
                    class_source: ClassSource::Default,
                })
                .collect(),
            episodes: episodes
                .iter()
                .enumerate()
                .map(|(i, (listing, n))| EpisodeIn {
                    series_source_id: (*listing).into(),
                    source_id: format!("{listing}-{n}-{i}"),
                    season: 1,
                    number: *n,
                    title: format!("{}| Mr. Robot - S01E{n:02} - name_{listing}_{n}.mov", listing.to_uppercase()),
                    locator: serde_json::json!({}),
                    raw: serde_json::json!({}),
                    ..EpisodeIn::default()
                })
                .collect(),
            ..CatalogBatch::default()
        };
        write::replace_playlist(c, playlist, &batch, None).unwrap();
    }

    #[test]
    fn each_language_listing_of_a_series_adds_versions_not_episodes() {
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        per_language(&mut c, &playlist, &[("es", "ES - Mr Robot"), ("fr", "FR - Mr Robot")], &[("es", 1), ("es", 2), ("fr", 1), ("fr", 2), ("fr", 2)]);
        assert_eq!(count(&c, "SELECT count(*) FROM series"), 1);
        let numbers: Vec<i64> = c.prepare("SELECT number FROM episodes ORDER BY number").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        // The French listing's second "episode 2" clashes within its own listing: it goes after.
        assert_eq!(numbers, vec![1, 2, 3]);
        assert_eq!(count(&c, "SELECT count(*) FROM episode_variants v JOIN episodes e ON e.id = v.episode_id WHERE e.number = 1"), 2);
        let series: i64 = c.query_row("SELECT id FROM series", [], |r| r.get(0)).unwrap();
        let detail = crate::catalog::query::series_detail(&c, crate::ids::SeriesId(series)).unwrap();
        let first: Vec<Option<String>> = detail.seasons[0].episodes[0].versions.iter().map(|v| v.language.clone()).collect();
        assert_eq!(first, vec![Some("es".into()), Some("fr".into())], "each copy's language, from its listing");
        let names: Vec<Option<String>> = detail.seasons[0].episodes[0].versions.iter().map(|v| v.title.clone()).collect();
        assert_eq!(names, vec![Some("name_es_1.mov".into()), Some("name_fr_1.mov".into())], "each copy's own name for it");
        assert_eq!(detail.seasons[0].episodes[0].title, "name_es_1.mov", "without the series name and number around it");
    }

    /// Regression: the next episode played in the first language listed, not
    /// the one the series was being watched in.
    #[test]
    fn a_series_goes_on_in_the_language_it_is_watched_in() {
        use crate::catalog::library::{self, ItemKind, ItemRef};
        use crate::catalog::query::PlayableRef;
        use crate::ids::{EpisodeId, EpisodeVariantId};
        use crate::userdata::{self, PlayTarget};
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        per_language(&mut c, &playlist, &[("es", "ES - Mr Robot"), ("fr", "FR - Mr Robot")], &[("es", 1), ("es", 2), ("fr", 1), ("fr", 2)]);
        // Most sources name the language on the series' listing only.
        c.execute("UPDATE episode_variants SET language = NULL", []).unwrap();
        let episode = |n: i64| c.query_row("SELECT id FROM episodes WHERE number = ?1", [n], |r| r.get::<_, i64>(0)).unwrap();
        let of = |n: i64| ItemRef { kind: ItemKind::Episode, id: episode(n) };
        let language = |n: i64| {
            let PlayableRef::Episode(v) = library::resolve(&c, of(n), None).unwrap() else { panic!() };
            library::variants(&c, of(n)).unwrap().into_iter().find(|x| x.id == v.0).unwrap().language.unwrap()
        };
        assert_eq!(language(2), "es");
        let french = library::variants(&c, of(1)).unwrap().into_iter().find(|v| v.language.as_deref() == Some("fr")).unwrap().id;
        userdata::record_play(&c, PlayTarget::Episode(EpisodeId(episode(1))), PlayableRef::Episode(EpisodeVariantId(french)), 10).unwrap();
        assert_eq!(language(2), "fr");
    }

    #[test]
    fn episodes_stored_one_listing_after_another_go_back_in_place() {
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        per_language(&mut c, &playlist, &[("es", "ES - Mr Robot"), ("fr", "FR - Mr Robot")], &[("es", 1), ("es", 2), ("fr", 1), ("fr", 2)]);
        // As before listings were told apart: the French copies as episodes 3 and 4.
        c.execute_batch(
            "UPDATE episode_variants SET listing = NULL;
             UPDATE episode_variants SET raw = json_object('episode_num', CAST(substr(source_id, 4) AS INTEGER), 'season', 1);
             INSERT INTO episodes (season_id, number, title) SELECT season_id, number + 2, title FROM episodes;
             UPDATE episode_variants SET episode_id = (SELECT x.id FROM episodes e JOIN episodes x ON x.season_id = e.season_id AND x.number = e.number + 2 WHERE e.id = episode_id)
                WHERE source_id LIKE 'fr-%';",
        )
        .unwrap();
        let french_first: i64 = c.query_row("SELECT id FROM episodes WHERE number = 3", [], |r| r.get(0)).unwrap();
        c.execute("INSERT INTO watch_progress (episode_id, position_ms) VALUES (?1, 9000)", [french_first]).unwrap();

        assert_eq!(regroup_listings(&mut c).unwrap(), 2);
        let numbers: Vec<i64> = c.prepare("SELECT number FROM episodes ORDER BY number").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(numbers, vec![1, 2]);
        let first: i64 = c.query_row("SELECT id FROM episodes WHERE number = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(count(&c, &format!("SELECT count(*) FROM episode_variants WHERE episode_id = {first}")), 2);
        assert_eq!(count(&c, "SELECT episode_id FROM watch_progress"), first, "where the French copy was stopped");
        assert_eq!(regroup_listings(&mut c).unwrap(), 0);

        // Fetched again, each copy learns its listing, and so its language.
        c.execute("UPDATE series_sources SET episodes_loaded = 1", []).unwrap();
        assert_eq!(relist_episodes(&mut c).unwrap(), 2, "both listings load again");
        per_language(&mut c, &playlist, &[("es", "ES - Mr Robot"), ("fr", "FR - Mr Robot")], &[("es", 1), ("es", 2), ("fr", 1), ("fr", 2)]);
        let series: i64 = c.query_row("SELECT id FROM series", [], |r| r.get(0)).unwrap();
        let detail = crate::catalog::query::series_detail(&c, crate::ids::SeriesId(series)).unwrap();
        let languages: Vec<Option<String>> = detail.seasons[0].episodes[0].versions.iter().map(|v| v.language.clone()).collect();
        assert_eq!(languages, vec![Some("es".into()), Some("fr".into())]);
        assert_eq!(detail.seasons[0].episodes.len(), 2);
        c.execute("UPDATE series_sources SET episodes_loaded = 1", []).unwrap();
        assert_eq!(relist_episodes(&mut c).unwrap(), 0, "once each listing is known, nothing loads again");
    }

    #[test]
    fn german_listings_stored_without_a_language_learn_it() {
        let mut c = db();
        let playlist = crate::ids::PlaylistId::new();
        c.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, 'p', 'C')", [&playlist]).unwrap();
        per_language(&mut c, &playlist, &[("es", "ES| Mr. Robot"), ("ge", "GE| Mr. Robot")], &[("es", 1), ("ge", 1)]);
        // As stored before "GE|" was known.
        c.execute("UPDATE series_sources SET language = NULL WHERE source_id = 'ge'", []).unwrap();
        c.execute("UPDATE episode_variants SET language = NULL WHERE listing = 'ge'", []).unwrap();
        assert!(detect_languages(&mut c).unwrap() >= 2);
        let series: i64 = c.query_row("SELECT id FROM series", [], |r| r.get(0)).unwrap();
        let detail = crate::catalog::query::series_detail(&c, crate::ids::SeriesId(series)).unwrap();
        let languages: Vec<Option<String>> = detail.seasons[0].episodes[0].versions.iter().map(|v| v.language.clone()).collect();
        assert_eq!(languages, vec![Some("es".into()), Some("de".into())]);
        assert_eq!(detect_languages(&mut c).unwrap(), 0);
    }

    /// On a copy of a real catalogue: `TUNR_MERGE_DB=copy.db cargo test merge_real -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a copy of a database"]
    fn merge_real() {
        let path = std::env::var("TUNR_MERGE_DB").unwrap();
        let mut conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let t = std::time::Instant::now();
        let mut fs = films(&conn).unwrap();
        let groups = plan(&mut fs);
        println!("planned in {:?}: {} films, {} groups, {} rows go", t.elapsed(), fs.len(), groups.len(), groups.iter().map(|g| g.1.len()).sum::<usize>());
        let n = (groups.len() / 40).max(1);
        for (k, g) in groups.iter().step_by(n) {
            println!("  {}", g.iter().chain([k]).map(|i| format!("{} ({:?})", fs[*i].title, fs[*i].year)).collect::<Vec<_>>().join(" / "));
        }
        println!("-- joined under different titles");
        for (k, g) in groups.iter().filter(|(k, g)| g.iter().any(|i| fs[*i].key != fs[*k].key)).take(60) {
            println!("  {}", g.iter().chain([k]).map(|i| fs[*i].key.clone()).collect::<Vec<_>>().join(" / "));
        }
        let gone: std::collections::HashSet<usize> = groups.iter().flat_map(|g| g.1.clone()).collect();
        let mut left: HashMap<&str, Vec<usize>> = HashMap::new();
        for i in (0..fs.len()).filter(|i| !gone.contains(i)) {
            left.entry(&fs[i].key).or_default().push(i);
        }
        let mut left: Vec<_> = left.into_values().filter(|v| v.len() > 1).collect();
        left.sort();
        println!("-- still several under one title: {} titles", left.len());
        let n = (left.len() / 50).max(1);
        for l in left.iter().step_by(n) {
            println!("  {}", l.iter().map(|i| format!("{} ({:?}) {}", fs[*i].title, fs[*i].year, fs[*i].poster.as_deref().unwrap_or("-").chars().take(6).collect::<String>())).collect::<Vec<_>>().join(" / "));
        }
        println!("-- by a title only one film would have");
        for (k, g) in groups.iter().filter(|(k, g)| fs[*k].distinctive && g.iter().all(|i| fs[*i].poster != fs[*k].poster)).take(60) {
            println!("  {}", g.iter().chain([k]).map(|i| format!("{} ({:?})", fs[*i].title, fs[*i].year)).collect::<Vec<_>>().join(" / "));
        }
        let t = std::time::Instant::now();
        println!("merged {} in {:?}; again: {}", merge_movies(&mut conn).unwrap(), t.elapsed(), merge_movies(&mut conn).unwrap());
        let bad: i64 = conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        let (m, v): (i64, i64) = conn.query_row("SELECT (SELECT count(*) FROM movies), (SELECT count(*) FROM movie_variants)", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        println!("movies {m} variants {v} fk violations {bad}");
    }
}
