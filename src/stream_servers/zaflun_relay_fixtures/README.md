# ZaflunRelay test fixtures

Responses of `GET /v1/metrics/{relay_uuid}`, copied unchanged from
`crates/api/contract/v1-metrics/` in zaflun/ingest, where the relay's own
serializer writes and checks them.

Source: zaflun/ingest commit `44d132b` (2026-12-16, branch `ZAF-5174-p0c-srt-in-and-out-on-the-process-core`, P0c: `srt-live` is a real SRT publisher with RTMP and SRT outputs; every output block gained `rtt_ms`, `packets_lost`, `packets_retransmitted`, `packets_dropped`, `latency_ms`; before it reaches `next`).

When the relay's response changes, these files are replaced with the new
ones and the tests in `../zaflun_relay.rs` are updated in the same change.
