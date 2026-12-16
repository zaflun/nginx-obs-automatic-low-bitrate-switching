use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tracing::{error, trace};

use super::{Bsl, StreamServersCommands, SwitchLogic, default_reqwest_client};
use crate::switcher::{SwitchType, Triggers};

/// Response of `GET /v1/metrics/{relay_uuid}` on a zaflun cloud ingest relay.
/// Units: bit/s, ms and percent. A value the input protocol does not know is
/// `null`, never `0`.
#[derive(Deserialize, Debug)]
pub struct RelayMetrics {
    /// `live`, `no_publisher` or `paused`
    pub state: String,
    /// Statistics of the current publisher, `null` without one
    pub input: Option<Input>,
}

/// The `input` block, tagged by `protocol` (`rtmp`, `srt`, `srtla`, `rist`).
/// Fields a protocol does not report are missing or `null`.
#[derive(Deserialize, Debug, Default)]
pub struct Input {
    pub protocol: String,
    /// Ingest bitrate over the last second (RTMP, RIST)
    #[serde(default)]
    pub bitrate_bps: Option<u64>,
    /// SRT link capacity estimate; only a fallback for the bitrate when a
    /// relay does not send `bitrate_bps`
    #[serde(default)]
    pub bandwidth_bps: Option<u64>,
    /// `null` over RTMP when the publisher does not answer pings
    #[serde(default)]
    pub rtt_ms: Option<f64>,
    #[serde(default)]
    pub video_codec: Option<String>,
    #[serde(default)]
    pub audio_codec: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub framerate: Option<f64>,
    #[serde(default)]
    pub packet_loss_percent: Option<f64>,
    #[serde(default)]
    pub packets_lost: Option<u64>,
    #[serde(default)]
    pub packets_received: Option<u64>,
    /// SRT receive buffer in ms
    #[serde(default)]
    pub recv_buffer_ms: Option<u64>,
    /// SRT receive buffer in packets
    #[serde(default)]
    pub recv_buffer: Option<u64>,
    /// Bonded links of an SRTLA input
    #[serde(default)]
    pub links: Vec<Link>,
}

/// One bonded link of an SRTLA input. The relay never sends a link's
/// address: a running number and the network provider name it.
#[derive(Deserialize, Debug, Default)]
pub struct Link {
    /// Running number within the group, from 1
    #[serde(default)]
    pub link: Option<u32>,
    /// Network provider from the relay's ASN lookup
    #[serde(default)]
    pub provider: Option<String>,
    /// `active`, `stale` or `disconnected`
    #[serde(default)]
    pub state: Option<String>,
    /// `null` from ingest: a receiver cannot measure a link's RTT
    #[serde(default)]
    pub rtt_ms: Option<f64>,
    #[serde(default)]
    pub bitrate_bps: Option<u64>,
    /// Share of the group's bitrate over 5 s, percent
    #[serde(default)]
    pub bitrate_share_percent: Option<f64>,
    /// One-way delay above the group's fastest link, ms
    #[serde(default)]
    pub delay_ms: Option<f64>,
}

impl Link {
    /// A link that still carries the stream (not `disconnected`)
    pub fn is_connected(&self) -> bool {
        self.state.as_deref() != Some("disconnected")
    }
}

impl Input {
    /// Ingest bitrate in kbit/s, `None` while the relay does not know it yet
    pub fn kbps(&self) -> Option<u64> {
        self.bitrate_bps
            .or(self.bandwidth_bps)
            .map(|bps| bps / 1000)
    }

    /// RTT of the publisher. For bonded links the bitrate-weighted average of
    /// all active links with a valid RTT.
    pub fn rtt(&self) -> Option<f64> {
        if let Some(rtt) = self.rtt_ms.filter(|rtt| rtt.is_finite() && *rtt >= 0.0) {
            return Some(rtt);
        }

        let (weighted_sum, bitrate_sum) = self
            .links
            .iter()
            .filter(|link| link.is_connected())
            .filter_map(|link| match (link.rtt_ms, link.bitrate_bps) {
                (Some(rtt), Some(bitrate)) if bitrate > 0 && rtt.is_finite() && rtt >= 0.0 => {
                    Some((rtt, bitrate))
                }
                _ => None,
            })
            .fold(
                (0.0, 0u64),
                |(weighted_sum, bitrate_sum), (rtt, bitrate)| {
                    (weighted_sum + rtt * bitrate as f64, bitrate_sum + bitrate)
                },
            );

        if bitrate_sum == 0 {
            return None;
        }

        Some(weighted_sum / bitrate_sum as f64)
    }

    /// Loss in percent, lost / (received + lost)
    pub fn loss_percent(&self) -> Option<f64> {
        if let Some(loss) = self.packet_loss_percent {
            return Some(loss);
        }

        let lost = self.packets_lost?;
        let total = self.packets_received? + lost;
        if total == 0 {
            return None;
        }

        Some(lost as f64 * 100.0 / total as f64)
    }

    fn rtt_message(&self) -> String {
        match self.rtt() {
            Some(rtt) => format!(", {} ms", rtt.round()),
            None => String::new(),
        }
    }

    fn bitrate_message(&self) -> String {
        match self.kbps() {
            Some(kbps) => format!("{} Kbps{}", kbps, self.rtt_message()),
            None => format!("? Kbps{}", self.rtt_message()),
        }
    }

    fn source_info(&self) -> String {
        let mut parts = vec![format!(
            "{} {}",
            self.protocol.to_uppercase(),
            self.bitrate_message()
        )];

        let mut video = Vec::new();
        if let Some(codec) = &self.video_codec {
            video.push(codec_name(codec).to_string());
        }
        if let (Some(width), Some(height)) = (self.width, self.height) {
            video.push(format!("{}x{}", width, height));
        }
        if let Some(fps) = self.framerate {
            video.push(format!("{} fps", (fps * 100.0).round() / 100.0));
        }
        if !video.is_empty() {
            parts.push(video.join(" "));
        }

        if let Some(codec) = &self.audio_codec {
            parts.push(codec_name(codec).to_string());
        }

        if let Some(loss) = self.loss_percent() {
            parts.push(format!("{:.2}% loss", loss));
        }

        if let Some(ms) = self.recv_buffer_ms {
            parts.push(format!("{} ms buffer", ms));
        } else if let Some(packets) = self.recv_buffer {
            parts.push(format!("{} pkts buffer", packets));
        }

        let links: Vec<String> = self
            .links
            .iter()
            .enumerate()
            .filter(|(_, link)| link.is_connected())
            .map(|(i, link)| self.link_message(i + 1, link))
            .collect();
        if !links.is_empty() {
            parts.push(format!("{} links: {}", links.len(), links.join(", ")));
        }

        parts.join(" | ")
    }

    fn link_message(&self, position: usize, link: &Link) -> String {
        let total: u64 = self
            .links
            .iter()
            .filter(|l| l.is_connected())
            .filter_map(|l| l.bitrate_bps)
            .sum();
        let number = link.link.map_or(position, |n| n as usize);
        let mut message = format!("#{}", number);
        if let Some(provider) = &link.provider {
            message.push_str(&format!(" {}", provider));
        }
        if let Some(rtt) = link.rtt_ms {
            message.push_str(&format!(" {} ms", rtt.round()));
        }
        if let Some(share) = link.bitrate_share_percent {
            message.push_str(&format!(" {}%", share.round()));
        } else if let Some(bitrate) = link.bitrate_bps
            && total > 0
        {
            message.push_str(&format!(" {}%", (bitrate * 100 + total / 2) / total));
        }
        if let Some(delay) = link.delay_ms.filter(|d| *d >= 1.0) {
            message.push_str(&format!(" +{} ms", delay.round()));
        }
        message
    }
}

/// Readable name for a FourCC codec id
fn codec_name(codec: &str) -> &str {
    match codec {
        "avc1" => "H.264",
        "hvc1" | "hev1" => "HEVC",
        "av01" => "AV1",
        "mp4a" => "AAC",
        "Opus" | "opus" => "Opus",
        other => other,
    }
}

impl RelayMetrics {
    /// The publisher's input, `None` when the relay has no publisher or is
    /// paused
    pub fn live_input(&self) -> Option<&Input> {
        match self.state.as_str() {
            "live" => self.input.as_ref(),
            _ => None,
        }
    }
}

/// Which scene the relay's values ask for
pub fn decide(metrics: Option<&RelayMetrics>, triggers: &Triggers) -> SwitchType {
    let Some(input) = metrics.and_then(RelayMetrics::live_input) else {
        return SwitchType::Offline;
    };

    let kbps = input.kbps().unwrap_or(0);
    let rtt = input.rtt();

    if let Some(offline) = triggers.offline
        && kbps > 0
        && kbps <= offline.into()
    {
        return SwitchType::Offline;
    }

    if let Some(rtt_offline) = triggers.rtt_offline
        && let Some(rtt) = rtt
        && rtt >= rtt_offline.into()
    {
        return SwitchType::Offline;
    }

    // Publisher connected but nothing arrived in the last second: hold the scene
    if kbps == 0 {
        return SwitchType::Previous;
    }

    if let Some(low) = triggers.low
        && kbps <= low.into()
    {
        return SwitchType::Low;
    }

    if let Some(rtt_trigger) = triggers.rtt
        && let Some(rtt) = rtt
        && rtt >= rtt_trigger.into()
    {
        return SwitchType::Low;
    }

    SwitchType::Normal
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZaflunRelay {
    /// URL to the relay's metrics (ex; https://ingest.example/v1/metrics/0b6f2c1e-6a7d-4f3b-9c55-2d8e7a1f4c90 )
    pub stats_url: String,

    /// Read key of this relay, sent as `Authorization: Bearer`, never in the URL
    pub read_key: Option<String>,

    /// Client to make HTTP requests with
    #[serde(skip, default = "default_reqwest_client")]
    pub client: reqwest::Client,
}

impl std::fmt::Debug for ZaflunRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZaflunRelay")
            .field("stats_url", &self.log_url())
            .field("read_key", &self.read_key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl ZaflunRelay {
    /// The stats URL without its query string, so a key someone put into
    /// the URL never reaches a log line
    fn log_url(&self) -> String {
        match reqwest::Url::parse(&self.stats_url) {
            Ok(mut url) => {
                url.set_query(None);
                url.to_string()
            }
            Err(_) => "<invalid statsUrl>".to_string(),
        }
    }

    pub async fn get_stats(&self) -> Option<RelayMetrics> {
        let mut request = self.client.get(&self.stats_url);

        if let Some(read_key) = &self.read_key {
            request = request.bearer_auth(read_key);
        }

        let res = match request.send().await {
            Ok(res) => res,
            Err(_) => {
                error!("Stats page ({}) is unreachable", self.log_url());
                return None;
            }
        };

        match res.status() {
            reqwest::StatusCode::OK => {}
            status @ (reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN) => {
                error!(
                    "Unauthorized ({}) access to stats page ({}). Check readKey.",
                    status.as_u16(),
                    self.log_url()
                );
                return None;
            }
            reqwest::StatusCode::NOT_FOUND => {
                error!(
                    "Relay not found ({}). Check the relay id in statsUrl, or the relay has not been active yet.",
                    self.log_url()
                );
                return None;
            }
            reqwest::StatusCode::TOO_MANY_REQUESTS => {
                error!("Rate limited by stats page ({})", self.log_url());
                return None;
            }
            status => {
                error!(
                    "Error accessing stats page ({}), status {}",
                    self.log_url(),
                    status.as_u16()
                );
                return None;
            }
        }

        let text = res.text().await.ok()?;
        let metrics: RelayMetrics = match serde_json::from_str(&text) {
            Ok(metrics) => metrics,
            Err(error) => {
                error!("Error parsing stats ({}) {}", self.log_url(), error);
                return None;
            }
        };

        trace!("{:#?}", metrics);
        Some(metrics)
    }
}

#[async_trait]
#[typetag::serde]
impl SwitchLogic for ZaflunRelay {
    /// Which scene to switch to
    async fn switch(&self, triggers: &Triggers) -> SwitchType {
        decide(self.get_stats().await.as_ref(), triggers)
    }
}

#[async_trait]
#[typetag::serde]
impl StreamServersCommands for ZaflunRelay {
    async fn bitrate(&self) -> super::Bitrate {
        let stats = self.get_stats().await;
        let message = stats
            .as_ref()
            .and_then(RelayMetrics::live_input)
            .map(Input::bitrate_message);

        super::Bitrate { message }
    }

    async fn source_info(&self) -> Option<String> {
        let stats = self.get_stats().await?;
        stats.live_input().map(Input::source_info)
    }
}

#[typetag::serde]
impl Bsl for ZaflunRelay {
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Copied from zaflun/ingest `crates/api/contract/v1-metrics/`, see
    // `zaflun_relay_fixtures/README.md` for the ingest commit.
    const NO_PUBLISHER: &str = include_str!("zaflun_relay_fixtures/no-publisher.json");
    const RTMP_LIVE: &str = include_str!("zaflun_relay_fixtures/rtmp-live.json");
    const RTMP_ZERO: &str = include_str!("zaflun_relay_fixtures/rtmp-live-zero-bitrate.json");
    const SRT_LIVE: &str = include_str!("zaflun_relay_fixtures/srt-live.json");
    const SRTLA_LIVE: &str = include_str!("zaflun_relay_fixtures/srtla-live.json");
    const RIST_LIVE: &str = include_str!("zaflun_relay_fixtures/rist-live.json");

    fn parse(s: &str) -> RelayMetrics {
        serde_json::from_str(s).unwrap()
    }

    fn triggers() -> Triggers {
        Triggers {
            low: Some(2500),
            rtt: Some(2500),
            offline: Some(450),
            rtt_offline: Some(3500),
        }
    }

    #[test]
    fn no_publisher_is_offline() {
        let m = parse(NO_PUBLISHER);
        assert!(m.live_input().is_none());
        assert_eq!(decide(Some(&m), &triggers()), SwitchType::Offline);
    }

    #[test]
    fn unreachable_is_offline() {
        assert_eq!(decide(None, &triggers()), SwitchType::Offline);
    }

    #[test]
    fn paused_is_offline() {
        let m = parse(&RTMP_LIVE.replace(r#""state": "live""#, r#""state": "paused""#));
        assert_eq!(decide(Some(&m), &triggers()), SwitchType::Offline);
    }

    #[test]
    fn rtmp_live_is_normal_without_rtt() {
        let m = parse(RTMP_LIVE);
        let input = m.live_input().unwrap();
        assert_eq!(input.kbps(), Some(6000));
        assert_eq!(input.rtt(), None);
        assert_eq!(decide(Some(&m), &triggers()), SwitchType::Normal);
        assert_eq!(input.bitrate_message(), "6000 Kbps");
        assert_eq!(
            input.source_info(),
            "RTMP 6000 Kbps | HEVC 1920x1080 30 fps | AAC"
        );
    }

    #[test]
    fn rtmp_zero_bitrate_holds_the_scene() {
        let m = parse(RTMP_ZERO);
        assert_eq!(m.live_input().unwrap().kbps(), Some(0));
        assert_eq!(decide(Some(&m), &triggers()), SwitchType::Previous);
    }

    #[test]
    fn bitrate_triggers() {
        let m = parse(RTMP_LIVE);
        let mut t = triggers();
        t.low = Some(6000);
        assert_eq!(decide(Some(&m), &t), SwitchType::Low);
        t.offline = Some(6000);
        assert_eq!(decide(Some(&m), &t), SwitchType::Offline);
    }

    #[test]
    fn srt_live() {
        let m = parse(SRT_LIVE);
        let input = m.live_input().unwrap();
        // The relay measures the ingest bitrate itself; `bandwidth_bps` is
        // SRT's link capacity estimate and does not count as the bitrate.
        assert_eq!(input.kbps(), Some(6000));
        assert_eq!(input.rtt(), Some(48.5));
        assert_eq!(decide(Some(&m), &triggers()), SwitchType::Normal);
        assert_eq!(input.bitrate_message(), "6000 Kbps, 49 ms");
        assert_eq!(
            input.source_info(),
            "SRT 6000 Kbps, 49 ms | H.264 | AAC | 0.04% loss | 1480 ms buffer"
        );

        let mut t = triggers();
        t.rtt = Some(40);
        assert_eq!(decide(Some(&m), &t), SwitchType::Low);
        t.rtt_offline = Some(48);
        assert_eq!(decide(Some(&m), &t), SwitchType::Offline);
    }

    #[test]
    fn srtla_live() {
        let m = parse(SRTLA_LIVE);
        let input = m.live_input().unwrap();
        assert_eq!(input.protocol, "srtla");
        assert_eq!(input.kbps(), Some(6000));
        // The group's RTT; links have none (the receiver cannot measure it).
        assert_eq!(input.rtt(), Some(48.5));
        assert_eq!(input.links.len(), 3);
        assert!(input.links.iter().all(|l| l.rtt_ms.is_none()));
        assert_eq!(decide(Some(&m), &triggers()), SwitchType::Normal);
        // A disconnected link is not listed.
        assert_eq!(
            input.source_info(),
            "SRTLA 6000 Kbps, 49 ms | H.264 | AAC | 0.04% loss | 1480 ms buffer | \
             2 links: #1 Telekom Deutschland GmbH 65%, #2 Vodafone GmbH 30% +39 ms"
        );
    }

    #[test]
    fn rist_live() {
        let m = parse(RIST_LIVE);
        let input = m.live_input().unwrap();
        assert_eq!(input.kbps(), Some(5700));
        assert_eq!(input.rtt(), Some(62.0));
        assert_eq!(decide(Some(&m), &triggers()), SwitchType::Normal);
        assert_eq!(input.source_info(), "RIST 5700 Kbps, 62 ms | 0.25% loss");
    }

    #[test]
    fn bonded_links_weight_rtt_by_bitrate() {
        let input: Input = serde_json::from_str(
            r#"{"protocol":"srtla","bitrate_bps":763000,"rtt_ms":null,"links":[
                {"rtt_ms":20.501,"bitrate_bps":479000},
                {"rtt_ms":84.249,"bitrate_bps":284000},
                {"rtt_ms":5.0,"bitrate_bps":0}]}"#,
        )
        .unwrap();
        let expected = (20.501 * 479.0 + 84.249 * 284.0) / 763.0;
        assert!((input.rtt().unwrap() - expected).abs() < 0.000_001);
        assert_eq!(
            input.source_info(),
            "SRTLA 763 Kbps, 44 ms | 3 links: #1 21 ms 63%, #2 84 ms 37%, #3 5 ms 0%"
        );
    }

    #[test]
    fn debug_never_prints_the_read_key() {
        let relay = ZaflunRelay {
            stats_url: "https://h/v1/metrics/x?key=ing_read_secret".into(),
            read_key: Some("ing_read_secret".into()),
            client: default_reqwest_client(),
        };
        let debug = format!("{:?}", relay);
        assert!(!debug.contains("secret"), "{}", debug);
    }

    /// Serves `body` with `status` once per request and records whether the
    /// read key arrived in the header and never in the URL
    async fn serve(
        status: u16,
        body: &'static str,
    ) -> (
        String,
        tokio::sync::mpsc::Receiver<(Option<String>, String)>,
    ) {
        use warp::Filter;
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let route = warp::path!("v1" / "metrics" / String)
            .and(warp::header::optional::<String>("authorization"))
            .and(warp::query::raw().or(warp::any().map(String::new)).unify())
            .map(move |_relay: String, auth: Option<String>, query: String| {
                let _ = tx.try_send((auth, query));
                warp::reply::with_status(body, warp::http::StatusCode::from_u16(status).unwrap())
            });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(warp::serve(route).incoming(listener).run());
        (
            format!(
                "http://{}/v1/metrics/0b6f2c1e-6a7d-4f3b-9c55-2d8e7a1f4c90",
                addr
            ),
            rx,
        )
    }

    fn relay(url: String) -> ZaflunRelay {
        ZaflunRelay {
            stats_url: url,
            read_key: Some("ing_read_0123456789abcdef0123456789abcdef".into()),
            client: default_reqwest_client(),
        }
    }

    #[tokio::test]
    async fn sends_the_read_key_as_bearer_header() {
        let (url, mut seen) = serve(200, SRT_LIVE).await;
        let relay = relay(url);
        assert_eq!(relay.switch(&triggers()).await, SwitchType::Normal);
        assert_eq!(
            relay.bitrate().await.message.as_deref(),
            Some("6000 Kbps, 49 ms")
        );
        let (auth, query) = seen.recv().await.unwrap();
        assert_eq!(
            auth.as_deref(),
            Some("Bearer ing_read_0123456789abcdef0123456789abcdef")
        );
        assert_eq!(query, "");
    }

    #[tokio::test]
    async fn unauthorized_is_offline_without_message() {
        let (url, _seen) = serve(401, r#"{"error":"unauthorized"}"#).await;
        let relay = relay(url);
        assert_eq!(relay.switch(&triggers()).await, SwitchType::Offline);
        assert!(relay.bitrate().await.message.is_none());
        assert!(relay.source_info().await.is_none());
    }
}
