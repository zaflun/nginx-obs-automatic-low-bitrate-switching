# ZaflunRelay test fixtures

Responses of `GET /v1/metrics/{relay_uuid}`, copied unchanged from
`crates/api/contract/v1-metrics/` in zaflun/ingest, where the relay's own
serializer writes and checks them.

Source: zaflun/ingest commit `e57477a` (2026-12-16, branch `ZAF-5187-p4-srtla-bonding-receive-on-the-process-core`, P4: new `srtla-live`, an SRTLA publisher whose `input` carries the SRT values plus `links[]` (`link`, `provider`, `asn`, `state`, `connected_since`, `bitrate_bps`, `bitrate_share_percent`, `packets_received`, `packets_retransmitted`, `packet_loss_percent`, `delay_ms`, `rtt_ms` always `null`); the other five files are unchanged since `44d132b`; before it reaches `next`).

When the relay's response changes, these files are replaced with the new
ones and the tests in `../zaflun_relay.rs` are updated in the same change.
