//! Catch-up: replaying past programmes the provider keeps.
//!
//! Only methods TUNR knows how to address are offered:
//! - Xtream accounts (`tv_archive`), and M3U entries marked `catchup="xc"`
//!   whose address has the Xtream shape: the `/timeshift/` path, with the
//!   start in the server's local time;
//! - M3U `catchup="shift"` (`utc`/`lutc` query), `append` and `default`
//!   (a `catchup-source` template), and `flussonic` paths.
//!
//! A channel whose entry names no supported method has no catch-up, even if
//! it declares catch-up days, so nothing is shown that cannot play.

use reqwest::Url;
use serde_json::Value;

/// How a channel's past programmes are addressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    /// `/timeshift/{user}/{pass}/{minutes}/{YYYY-MM-DD:HH-MM}/{id}.ts`.
    Xtream,
    /// The live address plus `utc={start}&lutc={now}`.
    Shift,
    /// The live address plus the filled template.
    Append(String),
    /// The filled template replaces the address.
    Default(String),
    /// Flussonic archive paths.
    Flussonic,
}

const TYPE_ATTRS: &[&str] = &["catchup", "catchup-type"];

/// The method an M3U entry declares, if TUNR supports it.
pub fn m3u_method(catchup: Option<&str>, source: Option<&str>, url: &str) -> Option<Method> {
    let source = source.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    match catchup?.trim().to_ascii_lowercase().as_str() {
        "default" => source.map(Method::Default),
        "append" => source.map(Method::Append),
        "shift" | "timeshift" => Some(Method::Shift),
        "flussonic" | "flussonic-hls" | "flussonic-ts" | "fs" => Some(Method::Flussonic),
        "xc" => xtream_parts(url).map(|_| Method::Xtream),
        _ => None,
    }
}

/// The method of a stored channel version (its locator and raw record).
pub fn variant_method(locator: &Value, raw: &Value) -> Option<Method> {
    match locator.get("type").and_then(Value::as_str)? {
        "xtream" => Some(Method::Xtream),
        "url" => {
            let attrs = raw.get("attrs").and_then(Value::as_array)?;
            let find = |names: &[&str]| {
                attrs.iter().find_map(|a| {
                    let k = a.get(0).and_then(Value::as_str)?;
                    names.iter().any(|n| n.eq_ignore_ascii_case(k)).then(|| a.get(1).and_then(Value::as_str)).flatten()
                })
            };
            let url = locator.get("url").and_then(Value::as_str).unwrap_or("");
            m3u_method(find(TYPE_ATTRS), find(&["catchup-source"]), url)
        }
        _ => None,
    }
}

/// (prefix up to the user segment, user, password, stream id) of an Xtream-shaped address:
/// `…/live/u/p/id.ext` or `…/u/p/id.ext`.
fn xtream_parts(url: &str) -> Option<(Url, String, String, String)> {
    let u = Url::parse(url).ok()?;
    let segs: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
    let n = segs.len();
    if n < 3 {
        return None;
    }
    let id = segs[n - 1].split('.').next().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))?;
    let (user, pass) = (segs[n - 3], segs[n - 2]);
    let keep = if n >= 4 && segs[n - 4].eq_ignore_ascii_case("live") { n - 4 } else { n - 3 };
    // Segments stay as they are in the address (already percent-encoded).
    let mut base = u.clone();
    base.set_query(None);
    base.set_fragment(None);
    base.set_path(&segs[..keep].join("/"));
    Some((base, user.to_owned(), pass.to_owned(), id.to_owned()))
}

/// The replay address for [start, end) (UTC seconds) from the live address.
/// `server_offset_s` is the Xtream server's clock offset from UTC.
pub fn replay_url(method: &Method, live_url: &str, start: i64, end: i64, now: i64, server_offset_s: i64) -> Option<String> {
    let duration = (end - start).max(60);
    match method {
        Method::Xtream => {
            let (mut base, user, pass, id) = xtream_parts(live_url)?;
            let (y, mo, d, h, mi, _) = super::civil(start + server_offset_s);
            let minutes = (duration + 59) / 60;
            let prefix = base.path().trim_end_matches('/').to_owned();
            base.set_path(&format!("{prefix}/timeshift/{user}/{pass}/{minutes}/{y:04}-{mo:02}-{d:02}:{h:02}-{mi:02}/{id}.ts"));
            Some(base.into())
        }
        Method::Shift => {
            let sep = if live_url.contains('?') { '&' } else { '?' };
            Some(format!("{live_url}{sep}utc={start}&lutc={now}"))
        }
        Method::Append(t) => Some(format!("{live_url}{}", fill(t, start, end, now))),
        Method::Default(t) => {
            let filled = fill(t, start, end, now);
            Url::parse(live_url).ok()?.join(&filled).ok().map(Into::into)
        }
        Method::Flussonic => {
            let mut u = Url::parse(live_url).ok()?;
            let segs: Vec<String> = u.path_segments()?.filter(|s| !s.is_empty()).map(str::to_owned).collect();
            let last = segs.last()?.clone();
            let (dir, file) = if last.contains('.') || last == "mpegts" { (segs[..segs.len() - 1].to_vec(), last) } else { (segs, String::new()) };
            let file = if let Some(stem) = file.strip_suffix(".m3u8") {
                format!("{stem}-{start}-{duration}.m3u8")
            } else {
                format!("timeshift_abs-{start}.ts")
            };
            let mut path = dir.join("/");
            path.push('/');
            path.push_str(&file);
            u.set_path(&path);
            Some(u.into())
        }
    }
}

/// Fills a `catchup-source` template: `{utc}` `{start}` `${start}`,
/// `{utcend}` `{end}` `${end}`, `{lutc}` `{now}` `{timestamp}` `${now}`,
/// `{duration}` `{duration:N}`, `{offset:N}`, `{Y}` `{m}` `{d}` `{H}` `{M}`
/// `{S}` (UTC start), and `{utc:Y-m-d H:M:S}`-style formats.
pub fn fill(template: &str, start: i64, end: i64, now: i64) -> String {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\$?\{([A-Za-z]+)(?::([^}]*))?\}").expect("valid pattern"));
    let duration = (end - start).max(0);
    let date = |t: i64, fmt: &str| {
        let (y, mo, d, h, mi, s) = super::civil(t);
        let mut out = String::new();
        for c in fmt.chars() {
            match c {
                'Y' => out.push_str(&format!("{y:04}")),
                'y' => out.push_str(&format!("{:02}", y % 100)),
                'm' => out.push_str(&format!("{mo:02}")),
                'd' => out.push_str(&format!("{d:02}")),
                'H' => out.push_str(&format!("{h:02}")),
                'M' => out.push_str(&format!("{mi:02}")),
                'S' => out.push_str(&format!("{s:02}")),
                other => out.push(other),
            }
        }
        out
    };
    let div = |v: i64, n: Option<&str>| v / n.and_then(|n| n.trim().parse::<i64>().ok()).filter(|n| *n > 0).unwrap_or(1);
    RE.replace_all(template, |c: &regex::Captures<'_>| {
        let arg = c.get(2).map(|m| m.as_str());
        match (&c[1], arg) {
            ("utc" | "start", Some(f)) => date(start, f),
            ("utcend" | "end", Some(f)) => date(end, f),
            ("utc" | "start", None) => start.to_string(),
            ("utcend" | "end", None) => end.to_string(),
            ("lutc" | "now" | "timestamp", _) => now.to_string(),
            ("duration", n) => div(duration, n).to_string(),
            ("offset", n) => div(now - start, n).to_string(),
            (k @ ("Y" | "m" | "d" | "H" | "M" | "S"), None) => date(start, k),
            _ => c[0].to_owned(),
        }
    })
    .into_owned()
}

/// The Xtream server's clock offset from UTC in seconds, from the account
/// details (`server_info.timestamp_now` and `time_now`), rounded to 15 min.
pub fn server_offset(account_info: &Value) -> Option<i64> {
    let info = account_info.get("server_info")?;
    let ts = match info.get("timestamp_now")? {
        Value::Number(n) => n.as_i64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    let local = info.get("time_now")?.as_str()?.trim();
    let (date, time) = local.split_once(' ')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let (h, mi, s) = (t.next()??, t.next()??, t.next().flatten().unwrap_or(0));
    let local_s = crate::sources::xmltv::days_from_civil(y, mo, da) * 86_400 + h * 3600 + mi * 60 + s;
    let raw = local_s - ts;
    Some((raw as f64 / 900.0).round() as i64 * 900)
}

/* ---------------------------------------------------------------- replay */

const DAY_MS: i64 = 86_400_000;

impl super::MediaService {
    /// The Xtream server's clock offset for a playlist (cached for six hours;
    /// UTC when the server does not say).
    async fn xtream_offset(&self, playlist: &crate::ids::PlaylistId, cancel: &tokio_util::sync::CancellationToken) -> i64 {
        use crate::sources::{detect, Origin, SourceSpec};
        let key = playlist.as_str().to_owned();
        if let Some((o, at)) = self.offsets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key) {
            if at.elapsed() < std::time::Duration::from_secs(6 * 3600) {
                return *o;
            }
        }
        let Ok(spec) = self.sources.spec_for(playlist).await else { return 0 };
        let account = match &spec {
            SourceSpec::Xtream { account, .. } => Some(account.clone()),
            SourceSpec::M3u { origin: Origin::Url(u), .. } => detect::xtream_candidate(u),
            SourceSpec::M3u { .. } | SourceSpec::Stalker { .. } => None,
        };
        let Some(account) = account else { return 0 };
        let body = crate::net::get_bytes(self.sources.http(), &account.api_url(None, &[]), spec.profile(), spec.secret_headers(), cancel, 4 * 1024 * 1024).await;
        let offset = match body.and_then(|b| crate::net::parse_json(&b)) {
            Ok(v) => server_offset(&v).unwrap_or(0),
            Err(e) => {
                tracing::warn!("catch-up: server time unknown, assuming UTC: {}", crate::logging::redact(&e.to_string()));
                0
            }
        };
        self.offsets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key, (offset, std::time::Instant::now()));
        offset
    }

    /// The stream that replays `program` on `channel`, after checking the
    /// provider still has it. Only versions with a supported method and a
    /// window that covers the programme are tried.
    pub async fn catchup_request(
        &self,
        channel: i64,
        program: i64,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> crate::error::AppResult<(crate::playback::request::StreamRequest, crate::ids::PlaylistId)> {
        use crate::catalog::library::{ItemKind, ItemRef};
        use crate::catalog::query::PlayableRef;
        use crate::error::AppError;
        let now = super::now_ms();
        let (detail, candidates) = self
            .db
            .read(move |c| {
                let d = crate::catalog::guide::program_detail(c, channel, program, now)?
                    .ok_or_else(|| AppError::InvalidInput("that programme is no longer in the guide".into()))?;
                let mut out = Vec::new();
                for v in crate::catalog::library::variants(c, ItemRef { kind: ItemKind::Channel, id: channel })? {
                    let (locator, raw, days): (String, String, i64) =
                        c.query_row("SELECT locator, raw, catchup_days FROM channel_variants WHERE id = ?1", [v.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                    let parse = |t: &str| serde_json::from_str::<Value>(t).unwrap_or(Value::Null);
                    if days <= 0 || d.program.start_ms < now - days * DAY_MS {
                        continue;
                    }
                    if let Some(m) = variant_method(&parse(&locator), &parse(&raw)) {
                        out.push((PlayableRef::Channel(crate::ids::ChannelVariantId(v.id)), m));
                    }
                }
                Ok((d, out))
            })
            .await?;
        if detail.program.start_ms >= now {
            return Err(AppError::InvalidInput("this programme has not started yet".into()));
        }
        if candidates.is_empty() {
            return Err(AppError::InvalidInput("catch-up is not available for this programme".into()));
        }
        let (start, end) = (detail.program.start_ms / 1000, detail.program.end_ms.min(now) / 1000);
        let mut last = None;
        let mut busy = None;
        for (variant, method) in candidates {
            // The main player's connection on this version's source, taken
            // before the source is contacted (resolving, the availability check).
            match self.claim_playback_for(variant, cancel).await {
                Ok(()) => {}
                Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                // Full: another version may be on a source with room.
                Err(e) => {
                    busy = Some(e);
                    continue;
                }
            }
            let resolved = match crate::playback::resolve_stream(&self.db, &self.sources, variant, cancel).await {
                Ok(r) => r,
                Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                Err(e) => {
                    last = Some(e.to_string());
                    continue;
                }
            };
            let offset = if method == Method::Xtream { self.xtream_offset(&resolved.playlist, cancel).await } else { 0 };
            let Some(url) = replay_url(&method, &resolved.req.url, start, end, now / 1000, offset) else { continue };
            let mut req = resolved.req;
            req.url = url;
            req.alternates.clear();
            req.live = false;
            req.title = format!("{} · replay", detail.program.title);
            // Availability check: the provider must still have it.
            match super::fetch::open(&self.http, &req, &req.url, None, cancel).await {
                Ok(o) if o.resp.status().is_success() && !super::fetch::is_web_page(&o.resp) => return Ok((req, resolved.playlist)),
                Ok(o) => last = Some(super::fetch::status_failure(o.resp.status()).message().to_owned()),
                Err(super::fetch::Failure::Cancelled) => return Err(AppError::Cancelled),
                Err(e) => last = Some(e.message().to_owned()),
            }
        }
        tracing::info!(channel, program, "catch-up unavailable: {}", crate::logging::redact(last.as_deref().unwrap_or("no usable address")));
        // A version that could not be checked may still have it: say why instead.
        Err(busy.unwrap_or_else(|| AppError::Provider("this programme is no longer available for replay".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // 2024-03-10 20:30:00 UTC
    const START: i64 = 1_710_102_600;

    #[test]
    fn xtream_timeshift_uses_server_time() {
        let live = "http://h:8080/live/al/pw%2F9/10.ts";
        let url = replay_url(&Method::Xtream, live, START, START + 3600, START + 7200, 3600).unwrap();
        assert_eq!(url, "http://h:8080/timeshift/al/pw%2F9/60/2024-03-10:21-30/10.ts");
        let bare = replay_url(&Method::Xtream, "http://h/al/pw/77", START, START + 90, START, 0).unwrap();
        assert_eq!(bare, "http://h/timeshift/al/pw/2/2024-03-10:20-30/77.ts");
        assert!(replay_url(&Method::Xtream, "http://h/stream/news.m3u8", START, START + 60, START, 0).is_none());
    }

    #[test]
    fn m3u_methods_build_their_addresses() {
        let now = START + 7200;
        assert_eq!(replay_url(&Method::Shift, "http://h/ch1.ts?tok=1", START, START + 60, now, 0).unwrap(), format!("http://h/ch1.ts?tok=1&utc={START}&lutc={now}"));
        let app = Method::Append("?archive={utc}&dur={duration:60}".into());
        assert_eq!(replay_url(&app, "http://h/c", START, START + 3600, now, 0).unwrap(), format!("http://h/c?archive={START}&dur=60"));
        let def = Method::Default("http://arch/{Y}/{m}/{d}/{H}-{M}.ts?from=${start}&to={utcend}&o={offset:60}".into());
        assert_eq!(
            replay_url(&def, "http://h/c", START, START + 1800, now, 0).unwrap(),
            format!("http://arch/2024/03/10/20-30.ts?from={START}&to={}&o=120", START + 1800)
        );
        assert_eq!(fill("{utc:Y-m-d H:M:S}|{end:YmdHMS}|{unknown}", START, START + 60, now), "2024-03-10 20:30:00|20240310203100|{unknown}");
        let fl = |u: &str| replay_url(&Method::Flussonic, u, START, START + 600, now, 0).unwrap();
        assert_eq!(fl("http://h/ch/index.m3u8?token=x"), format!("http://h/ch/index-{START}-600.m3u8?token=x"));
        assert_eq!(fl("http://h/ch/mpegts?token=x"), format!("http://h/ch/timeshift_abs-{START}.ts?token=x"));
        assert_eq!(fl("http://h/ch"), format!("http://h/ch/timeshift_abs-{START}.ts"));
    }

    #[test]
    fn only_supported_methods_count() {
        let url = |u: &str| json!({"type": "url", "url": u});
        let raw = |pairs: &[(&str, &str)]| json!({"line": 1, "attrs": pairs.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()});
        assert_eq!(variant_method(&json!({"type": "xtream", "id": "1"}), &json!({})), Some(Method::Xtream));
        assert_eq!(variant_method(&url("http://h/1.ts"), &raw(&[("catchup", "shift")])), Some(Method::Shift));
        assert_eq!(variant_method(&url("http://h/live/u/p/5.ts"), &raw(&[("catchup", "xc")])), Some(Method::Xtream));
        assert_eq!(variant_method(&url("http://h/news.m3u8"), &raw(&[("catchup", "xc")])), None, "not an Xtream address");
        assert_eq!(variant_method(&url("http://h/1.ts"), &raw(&[("catchup", "default")])), None, "default needs a source");
        assert_eq!(variant_method(&url("http://h/1.ts"), &raw(&[("catchup", "vod")])), None, "unknown method");
        assert_eq!(variant_method(&url("http://h/1.ts"), &json!({"line": 1})), None, "days alone are not a method");
    }

    #[test]
    fn reads_the_xtream_server_offset() {
        let info = json!({"server_info": {"timestamp_now": START, "time_now": "2024-03-10 21:30:04"}});
        assert_eq!(server_offset(&info), Some(3600));
        let utc = json!({"server_info": {"timestamp_now": START.to_string(), "time_now": "2024-03-10 20:30:00"}});
        assert_eq!(server_offset(&utc), Some(0));
        assert_eq!(server_offset(&json!({"user_info": {}})), None);
    }
}
