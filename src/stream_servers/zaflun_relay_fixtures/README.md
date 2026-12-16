# ZaflunRelay test fixtures

Responses of `GET /v1/metrics/{relay_uuid}`, copied unchanged from
`crates/api/contract/v1-metrics/` in zaflun/ingest, where the relay's own
serializer writes and checks them.

Source: zaflun/ingest commit `95d9f7b` (2026-12-16, branch `ZAF-5132-noalbs-provider-zaflunrelay-in-the-zaflun-fork-cruex-de-identity`, on top of `next` 2026.12.11, before it reaches `next`).

When the relay's response changes, these files are replaced with the new
ones and the tests in `../zaflun_relay.rs` are updated in the same change.
