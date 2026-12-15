# ZaflunRelay test fixtures

Responses of `GET /v1/metrics/{relay_uuid}`, copied unchanged from
`crates/api/contract/v1-metrics/` in zaflun/ingest, where the relay's own
serializer writes and checks them.

Source: zaflun/ingest commit `d2dd00d` (2026-12-15).

When the relay's response changes, these files are replaced with the new
ones and the tests in `../zaflun_relay.rs` are updated in the same change.
