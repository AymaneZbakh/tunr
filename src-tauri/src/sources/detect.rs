//! Source detection: decides how a source is read.
//!
//! A playlist URL such as `…/get.php?username=…&password=…` suggests an Xtream
//! panel, but the shape alone is not trusted: the API is probed first
//! (`player_api.php` must answer with a `user_info` object that authenticates).
//! Only then is the API used, keeping the original URL as an M3U fallback.
//! In every other case the original URL is downloaded exactly as entered
//! (query, encoding and signatures untouched).

use reqwest::{Client, Url};
use tokio_util::sync::CancellationToken;

use super::m3u::CredentialMask;
use super::xtream::{self, AccountStatus};
use super::stalker::{self, StalkerAccount};
use super::{Origin, SourceSpec, XtreamAccount};
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone)]
pub enum Strategy {
    /// Verified Xtream API. `m3u` is the playlist to fall back to.
    Xtream { account: XtreamAccount, status: AccountStatus, m3u: Option<String> },
    /// Plain playlist; `mask` hides the account in stored stream URLs.
    M3u { origin: Origin, mask: CredentialMask },
    /// Stalker portal that accepted the device.
    Stalker { account: StalkerAccount },
}

impl Strategy {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Xtream { .. } => "xtream",
            Self::M3u { .. } => "m3u",
            Self::Stalker { .. } => "stalker",
        }
    }
}

/// Xtream account implied by a playlist URL, if it has that shape.
pub fn xtream_candidate(url: &str) -> Option<XtreamAccount> {
    let parsed = Url::parse(url).ok()?;
    let last = parsed.path_segments()?.next_back()?.to_ascii_lowercase();
    if last != "get.php" && last != "player_api.php" {
        return None;
    }
    let mut user = None;
    let mut pass = None;
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "username" => user = Some(v.into_owned()),
            "password" => pass = Some(v.into_owned()),
            _ => {}
        }
    }
    let (username, password) = (user.filter(|u| !u.is_empty())?, pass.filter(|p| !p.is_empty())?);
    Some(XtreamAccount { base: xtream::server_root(&parsed), username, password })
}

/// Credentials visible in a playlist URL (path or query), for masking.
fn mask_for(url: &str) -> CredentialMask {
    match xtream_candidate(url) {
        Some(a) => CredentialMask { username: Some(a.username), password: Some(a.password) },
        None => CredentialMask::default(),
    }
}

pub async fn detect(client: &Client, spec: &SourceSpec, cancel: &CancellationToken) -> AppResult<Strategy> {
    match spec {
        SourceSpec::M3u { origin: Origin::File(p), .. } => Ok(Strategy::M3u { origin: Origin::File(p.clone()), mask: CredentialMask::default() }),
        SourceSpec::M3u { origin: Origin::Url(url), profile, secret_headers } => {
            let Some(account) = xtream_candidate(url) else {
                return Ok(Strategy::M3u { origin: Origin::Url(url.clone()), mask: CredentialMask::default() });
            };
            match xtream::probe(client, &account, profile, secret_headers, cancel).await {
                Ok(Some(status)) => Ok(Strategy::Xtream { account, status, m3u: Some(url.clone()) }),
                Err(AppError::Cancelled) => Err(AppError::Cancelled),
                // Not an API, the API refused, or it is unreachable: the playlist
                // itself may still work, and its download reports its own error.
                Ok(None) | Err(_) => {
                    tracing::info!("playlist URL looks like an Xtream panel but the API did not verify; reading it as M3U");
                    Ok(Strategy::M3u { origin: Origin::Url(url.clone()), mask: mask_for(url) })
                }
            }
        }
        SourceSpec::Xtream { account, profile, secret_headers } => match xtream::probe(client, account, profile, secret_headers, cancel).await? {
            Some(status) => Ok(Strategy::Xtream { account: account.clone(), status, m3u: Some(account.m3u_url()) }),
            None => {
                tracing::info!("server did not answer as an Xtream API; trying its M3U export");
                let url = account.m3u_url();
                Ok(Strategy::M3u { origin: Origin::Url(url.clone()), mask: mask_for(&url) })
            }
        },
        SourceSpec::Stalker { account, profile, secret_headers } => {
            stalker::connect(client, account, profile, secret_headers, cancel).await?;
            Ok(Strategy::Stalker { account: account.clone() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{self, RequestProfile};
    use crate::testkit::{Reply, TestServer};

    const ACCOUNT_OK: &str = r#"{"user_info":{"auth":1,"status":"Active"},"server_info":{}}"#;

    fn m3u_spec(url: &str) -> SourceSpec {
        SourceSpec::M3u { origin: Origin::Url(url.into()), profile: RequestProfile::default(), secret_headers: vec![] }
    }

    #[test]
    fn candidates_need_shape_and_credentials() {
        let a = xtream_candidate("http://h:8080/get.php?username=al&password=p%40ss&type=m3u_plus").unwrap();
        assert_eq!((a.base.as_str(), a.username.as_str(), a.password.as_str()), ("http://h:8080/", "al", "p@ss"));
        assert!(xtream_candidate("http://h/get.php?username=al").is_none());
        assert!(xtream_candidate("http://h/list.m3u?username=a&password=b").is_none());
        assert!(xtream_candidate("not a url").is_none());
    }

    #[tokio::test]
    async fn get_php_is_verified_before_using_the_api() {
        let server = TestServer::start(|r| match r.path.as_str() {
            "/player_api.php" => Reply::text(200, ACCOUNT_OK),
            _ => Reply::text(200, "#EXTM3U\n"),
        })
        .await;
        let url = server.url("/get.php?username=a&password=b&type=m3u_plus&output=ts");
        let client = net::build_client().unwrap();
        match detect(&client, &m3u_spec(&url), &CancellationToken::new()).await.unwrap() {
            Strategy::Xtream { account, m3u, .. } => {
                assert_eq!(account.username, "a");
                assert_eq!(m3u.as_deref(), Some(url.as_str()), "fallback keeps the original URL verbatim");
            }
            s => panic!("expected xtream, got {s:?}"),
        }
    }

    #[tokio::test]
    async fn unverified_panels_fall_back_to_the_untouched_url() {
        // player_api.php returns a playlist / HTML / 404: not an API.
        let replies: [fn() -> Reply; 3] = [|| Reply::text(200, "<html>panel</html>"), || Reply::status(404), || Reply::text(200, r#"{"user_info":{"auth":0}}"#)];
        for reply in replies {
            let server = TestServer::start(move |r| if r.path == "/player_api.php" { reply() } else { Reply::text(200, "#EXTM3U\n") }).await;
            let url = server.url("/get.php?username=a&password=b&sig=A%2Bb%3D%3D");
            let client = net::build_client().unwrap();
            match detect(&client, &m3u_spec(&url), &CancellationToken::new()).await.unwrap() {
                Strategy::M3u { origin: Origin::Url(u), mask } => {
                    assert_eq!(u, url);
                    assert_eq!(mask.password.as_deref(), Some("b"));
                }
                s => panic!("expected m3u, got {s:?}"),
            }
        }
    }

    #[tokio::test]
    async fn plain_playlists_are_not_probed() {
        let server = TestServer::start(|_| Reply::text(200, "#EXTM3U\n")).await;
        let client = net::build_client().unwrap();
        let s = detect(&client, &m3u_spec(&server.url("/list.m3u")), &CancellationToken::new()).await.unwrap();
        assert_eq!(s.name(), "m3u");
        assert_eq!(server.requests().len(), 0);
    }

    #[tokio::test]
    async fn xtream_sources_report_rejected_credentials() {
        let server = TestServer::start(|_| Reply::text(200, r#"{"user_info":{"auth":0}}"#)).await;
        let spec = SourceSpec::Xtream {
            account: XtreamAccount { base: Url::parse(&server.url("/")).unwrap(), username: "a".into(), password: "b".into() },
            profile: RequestProfile::default(),
            secret_headers: vec![],
        };
        let client = net::build_client().unwrap();
        assert!(matches!(detect(&client, &spec, &CancellationToken::new()).await, Err(AppError::Unauthorized(_))));
    }
}
