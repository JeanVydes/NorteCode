# Dependency policy exceptions

The advisories and license checks in [the CI policy](../../../.github/deny.toml)
remain enforced. There are two narrow exceptions:

- **Existing chrono usage, RUSTSEC-2026-0543 only.** The maintained replacement
  must preserve RFC 3339 on the API and persisted timestamps, calendar and DST
  semantics, serde compatibility and store interoperability. Inventory direct
  users with `cargo tree -i chrono`; migrate wire/core representations and
  store adapters together, then update calendar and client call sites. Check the
  remaining SQLx/SeaORM paths separately. Remove the exception when the direct
  migration and dependency-policy check pass; reassess by **2027-01-09**. No
  other unmaintained or vulnerability advisory is excepted.
- **webpki-roots 1.0.12, CDLA-Permissive-2.0 only.** This permits the
  existing Mozilla trust-anchor data without changing TLS verification or the
  trust source. Both release archives carry the full agreement in
  [THIRD-PARTY-NOTICES.md](../../../THIRD-PARTY-NOTICES.md). Review the license
  and notice when the pinned dataset changes.
