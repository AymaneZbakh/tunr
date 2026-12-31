//! Finding and controlling DLNA/UPnP media renderers (most smart TVs):
//! discovery over SSDP, device descriptions, and SOAP control, all plain
//! HTTP inside the home network. Answers are only trusted from private
//! addresses, and a device can only point at itself.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::{Client, Url};
use tokio::net::UdpSocket;

use crate::error::{AppError, AppResult};

const SSDP: (Ipv4Addr, u16) = (Ipv4Addr::new(239, 255, 255, 250), 1900);
const RENDERER: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";
const MAX_XML: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub kind: String,
    pub control: Url,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renderer {
    pub id: String,
    pub name: String,
    pub model: String,
    pub ip: Ipv4Addr,
    pub transport: Service,
    /// Volume, when the device offers it.
    pub rendering: Option<Service>,
}

/// The client for devices at home: no proxy, no redirects, short waits.
pub fn client() -> AppResult<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(6))
        .build()?)
}

fn is_home(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

/// This computer's addresses on its networks.
fn own_addresses() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    // Where traffic goes by default (nothing is sent: a UDP connect only picks a route).
    if let Ok(s) = std::net::UdpSocket::bind(("0.0.0.0", 0)) {
        if s.connect(SSDP).is_ok() {
            if let Ok(SocketAddr::V4(a)) = s.local_addr() {
                out.push(*a.ip());
            }
        }
    }
    if let Some(all) = std::env::var("COMPUTERNAME").ok().and_then(|n| (n, 0u16).to_socket_addrs().ok()) {
        out.extend(all.filter_map(|a| if let IpAddr::V4(v) = a.ip() { Some(v) } else { None }));
    }
    let mut seen = HashSet::new();
    out.retain(|ip| is_home(*ip) && seen.insert(*ip));
    out
}

/// Asks every network for media renderers and reads their descriptions.
pub async fn discover(http: &Client, wait: Duration) -> Vec<Renderer> {
    let mut asks = tokio::task::JoinSet::new();
    let own = tokio::task::spawn_blocking(own_addresses).await.unwrap_or_default();
    for ip in own {
        asks.spawn(ask(ip, wait));
    }
    let mut places = HashSet::new();
    while let Some(r) = asks.join_next().await {
        places.extend(r.unwrap_or_default());
    }
    let mut reads = tokio::task::JoinSet::new();
    for (url, ip) in places.into_iter().take(40) {
        let http = http.clone();
        reads.spawn(async move { describe(&http, &url, ip).await });
    }
    let mut out: Vec<Renderer> = Vec::new();
    while let Some(r) = reads.join_next().await {
        if let Ok(Some(r)) = r {
            if !out.iter().any(|o| o.id == r.id) {
                out.push(r);
            }
        }
    }
    out.sort_by_key(|r| r.name.to_lowercase());
    out
}

async fn ask(own: Ipv4Addr, wait: Duration) -> Vec<(String, Ipv4Addr)> {
    let Ok(sock) = UdpSocket::bind((own, 0)).await else { return Vec::new() };
    let msg = format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {RENDERER}\r\n\r\n");
    let mut out = Vec::new();
    let end = tokio::time::Instant::now() + wait;
    let mut again = tokio::time::interval(Duration::from_millis(900));
    let mut buf = [0u8; 2048];
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(end) => return out,
            _ = again.tick() => { let _ = sock.send_to(msg.as_bytes(), SSDP).await; }
            r = sock.recv_from(&mut buf) => {
                let Ok((n, SocketAddr::V4(from))) = r else { continue };
                if let (true, Some(url)) = (is_home(*from.ip()), location(&String::from_utf8_lossy(&buf[..n]))) {
                    out.push((url, *from.ip()));
                }
            }
        }
    }
}

fn location(answer: &str) -> Option<String> {
    answer.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("location").then(|| v.trim().to_owned())
    })
}

/// `url`, if it is plain HTTP on the device that gave it.
fn on_device(url: Url, ip: Ipv4Addr) -> Option<Url> {
    (url.scheme() == "http" && url.host_str() == Some(ip.to_string().as_str())).then_some(url)
}

async fn describe(http: &Client, url: &str, ip: Ipv4Addr) -> Option<Renderer> {
    let url = on_device(Url::parse(url).ok()?, ip)?;
    let xml = text(http.get(url.clone()).send().await.ok()?).await?;
    parse_description(&xml, &url, ip)
}

async fn text(mut resp: reqwest::Response) -> Option<String> {
    let mut out = Vec::new();
    while let Some(c) = resp.chunk().await.ok()? {
        if out.len() + c.len() > MAX_XML {
            return None;
        }
        out.extend_from_slice(&c);
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// The text elements of an XML document, in order: (name, text).
pub fn leaves(xml: &str) -> Vec<(String, String)> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = false;
    let mut out = Vec::new();
    let mut text = String::new();
    let mut open: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                open = Some(e.local_name().as_ref().to_string());
                text.clear();
            }
            Ok(Event::Text(t)) => text.push_str(&t.xml10_content()),
            Ok(Event::CData(t)) => text.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) => match r.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => text.push_str(match &*r {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    _ => "",
                }),
            },
            Ok(Event::End(_)) => {
                if let Some(name) = open.take() {
                    out.push((name, text.trim().to_owned()));
                }
                text.clear();
            }
            Ok(Event::Eof) | Err(_) => return out,
            _ => {}
        }
    }
}

fn parse_description(xml: &str, base: &Url, ip: Ipv4Addr) -> Option<Renderer> {
    let all = leaves(xml);
    let first = |name: &str| all.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let mut services: Vec<Service> = Vec::new();
    let mut kind = String::new();
    for (k, v) in &all {
        match k.as_str() {
            "serviceType" => kind.clone_from(v),
            "controlURL" if !kind.is_empty() => {
                if let Some(control) = base.join(v).ok().and_then(|u| on_device(u, ip)) {
                    services.push(Service { kind: std::mem::take(&mut kind), control });
                }
            }
            _ => {}
        }
    }
    let service = |what: &str| services.iter().find(|s| s.kind.contains(what)).cloned();
    let short = |s: String| s.chars().filter(|c| !c.is_control()).take(80).collect::<String>();
    Some(Renderer {
        id: short(first("UDN")?),
        name: short(first("friendlyName").filter(|n| !n.is_empty()).unwrap_or_else(|| ip.to_string())),
        model: short(first("modelName").unwrap_or_default()),
        ip,
        transport: service(":service:AVTransport:")?,
        rendering: service(":service:RenderingControl:"),
    })
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Calls an action on a device; the answer's values.
pub async fn soap(http: &Client, s: &Service, action: &str, args: &[(&str, &str)]) -> AppResult<Vec<(String, String)>> {
    let mut body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{}\"><InstanceID>0</InstanceID>",
        escape(&s.kind)
    );
    for (k, v) in args {
        body.push_str(&format!("<{k}>{}</{k}>", escape(v)));
    }
    body.push_str(&format!("</u:{action}></s:Body></s:Envelope>"));
    let resp = http
        .post(s.control.clone())
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPACTION", format!("\"{}#{action}\"", s.kind))
        .body(body)
        .send()
        .await
        .map_err(|_| AppError::Playback("The TV did not answer".into()))?;
    let ok = resp.status().is_success();
    let values = leaves(&text(resp).await.unwrap_or_default());
    if !ok {
        return Err(AppError::Playback(match value(&values, "errorCode").unwrap_or("?") {
            "704" | "714" | "716" => "The TV cannot play this kind of video".into(),
            "701" | "705" | "715" => "The TV is busy".into(),
            "710" | "711" => "The TV cannot skip in this video".into(),
            code => format!("The TV refused ({action}, error {})", code.chars().take(8).collect::<String>()),
        }));
    }
    Ok(values)
}

pub fn value<'a>(values: &'a [(String, String)], name: &str) -> Option<&'a str> {
    values.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// "1:02:03.5" in seconds (None for NOT_IMPLEMENTED and the like).
pub fn seconds(t: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut parts = 0;
    for p in t.trim().split(':') {
        total = total * 60.0 + p.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)?;
        parts += 1;
    }
    (parts == 3).then_some(total)
}

pub fn clock(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// What the stream is, for the device.
pub fn protocol_info(mime: &str, seekable: bool) -> String {
    let (op, flags) = if seekable { ("01", "01700000") } else { ("00", "8D700000") };
    format!("http-get:*:{mime}:DLNA.ORG_OP={op};DLNA.ORG_CI=0;DLNA.ORG_FLAGS={flags}000000000000000000000000")
}

pub fn didl(title: &str, url: &str, mime: &str, seekable: bool, size: Option<u64>) -> String {
    let size = size.map(|s| format!(" size=\"{s}\"")).unwrap_or_default();
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\"><item id=\"0\" parentID=\"-1\" restricted=\"1\"><dc:title>{}</dc:title><upnp:class>object.item.videoItem</upnp:class><res protocolInfo=\"{}\"{size}>{}</res></item></DIDL-Lite>",
        escape(title),
        escape(&protocol_info(mime, seekable)),
        escape(url)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: &str = r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device><friendlyName>Living &amp; room</friendlyName><modelName>X1</modelName><UDN>uuid:abc</UDN><serviceList>
      <service><serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType><controlURL>/rc</controlURL></service>
      <service><serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType><controlURL>av/ctl</controlURL></service></serviceList></device></root>"#;

    #[test]
    fn reads_a_device_description() {
        let ip = Ipv4Addr::new(192, 168, 1, 9);
        let base = Url::parse("http://192.168.1.9:8080/desc.xml").unwrap();
        let r = parse_description(DESC, &base, ip).unwrap();
        assert_eq!((r.name.as_str(), r.model.as_str(), r.id.as_str()), ("Living & room", "X1", "uuid:abc"));
        assert_eq!(r.transport.control.as_str(), "http://192.168.1.9:8080/av/ctl");
        assert_eq!(r.rendering.unwrap().control.as_str(), "http://192.168.1.9:8080/rc");
    }

    #[test]
    fn a_device_can_only_point_at_itself() {
        let ip = Ipv4Addr::new(192, 168, 1, 9);
        let base = Url::parse("http://192.168.1.9:8080/desc.xml").unwrap();
        let elsewhere = DESC.replace("av/ctl", "http://192.168.1.1/admin");
        assert_eq!(parse_description(&elsewhere, &base, ip), None);
        assert!(on_device(Url::parse("http://evil.example/").unwrap(), ip).is_none());
        assert!(!is_home(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn times_and_locations() {
        assert_eq!(seconds("1:02:03"), Some(3723.0));
        assert_eq!(seconds("00:00:05.500"), Some(5.5));
        assert_eq!(seconds("NOT_IMPLEMENTED"), None);
        assert_eq!(clock(3723.4), "1:02:03");
        assert_eq!(location("HTTP/1.1 200 OK\r\nLOCATION: http://h/d.xml\r\n").as_deref(), Some("http://h/d.xml"));
    }
}
