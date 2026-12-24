# Review guide: bacnet-simulator

## What this is
Public (Apache-2.0) single-binary Rust BACnet/IP building simulator. It reads `config.yaml` (templates of points with value profiles, plus instance blocks), expands it into a few hundred virtual devices, ticks their values once a second, and answers Who-Is, ReadProperty and ReadPropertyMultiple on one UDP socket (default 47808). It has a ratatui TUI and a headless `--no-tui` mode.
It does not use netix-protocol-core: it mixes `bacnet-rs` 0.3 (APDU/NPDU and RPM types) with `bacnet-services`/`bacnet-types` 0.9. No tenant model, no network writes, no secrets. The worst failures are a panic or hang on a malformed datagram, devices answering with another device's points, and a change to device ids or object ids that breaks republisher configs built against it.

## Map
- `src/main.rs`, `src/app/mod.rs` args (`--config`, `--no-tui`, `CONFIG_PATH`, `BACNET_SIM_NO_TUI`), `bootstrap_config`, `run`, `restart_process`; `src/app/metrics.rs`, `src/app/log.rs`, `src/app/snapshot.rs` TUI state
- `src/config.rs` `SimulatorConfig`, `IdPolicy`, `expand` (device and object id assignment), `DEFAULT_CONFIG` embedded from `config.yaml`; `src/config/minimal.rs` wizard presets
- `src/bacnet_server/mod.rs` `BacnetServer::run`, `handle_datagram`, `extract_apdu`, `handle_whois`, `MAX_APDU_LENGTH`; `src/bacnet_server/properties.rs` `resolve_property_read`; `src/bacnet_server/rpm.rs` `RPM_ACK_MAX_BYTES`; `src/bacnet_server/whois_compat.rs`
- `src/simulation/` `Simulation`, `SimulatedDevice::tick`, `ProfileSpec`/`ProfileState` (`profiles.rs`), `SeasonalityEngine`, `build_device_registry`
- `src/tui/` dashboard, devices, config panel, `wizard.rs` (writes `config.yaml`)
- Never review line by line: `Cargo.lock`

## Invariants
- INV-1 Datagram handling never panics. Code on received bytes checks length before indexing, as `extract_apdu` does, and any decode error returns early (`Option`/`.ok()?`). Why: the server is one receive loop in `BacnetServer::run`; a panic ends the simulator for every client. Check: added non-test lines in `src/bacnet_server/` for `.unwrap()`, `.expect(`, `data[`, `[a..b]` without a guard above.
- INV-2 Each `(object_type, instance)` pair is owned by exactly one device across the whole simulation. `expand` uses one counter per object type shared by all devices. Why: a ReadProperty for a point names no device, so `resolve_property_read` returns the first owner; per-device numbering scrambled names and values across devices (commit 697ba53). Check: `expand` still uses the shared `instance_counters`; `real_config_expands_to_target_size_and_unique_ids` still asserts global uniqueness.
- INV-3 Device ids follow `id_policy`: `device_id_base + (block_index + 1) * per_template_block + n`, where `block_index` is the position in `instances`. Do not change the formula, and treat reordering or inserting entries in `instances` of `config.yaml` as breaking. Why: republisher configs and the bacnet-republisher seed points name devices by these ids (for example 10700). Check: diffs to `expand` or to the `instances:` list order in `config.yaml`.
- INV-4 Object instances in `config.yaml` depend on template and point order. Adding a point in the middle of a template, or a template before others, renumbers every later object of that type. Append new points at the end of a template and new instance blocks at the end of `instances`. Why: same consumers as INV-3. Check: inserted (not appended) lines under `templates:` or `instances:`.
- INV-5 A `config.yaml` written by an older release still loads: a new field in `SimulatorConfig`, `TemplatePointSpec`, `AssetInstanceSpec` or a `ProfileSpec` variant needs `#[serde(default)]` or `#[serde(default = "...")]`; renaming a `kind` or field keeps an `alias`. Why: on first run the bundled file is written to the working directory and later runs reuse that file. Check: added fields in `src/config.rs`, `src/simulation/profiles.rs`.
- INV-6 The server never segments. `MaxApduLengthAccepted` stays `MAX_APDU_LENGTH` (1476), `SegmentationSupported` stays 4 (none), and an RPM ACK above `RPM_ACK_MAX_BYTES` returns `None` so the caller sends an Error PDU. Why: clients size their requests from these values; a larger claim yields responses the server cannot send. Check: edits to `read_device_property` or `RPM_ACK_MAX_BYTES`.
- INV-7 No lock is held across a send or sleep. `handle_confirmed_request` drops the simulation guard before `send_to`, and `handle_whois` collects I-Am frames inside a block before sending. Why: the one-second tick task needs the same `tokio::sync::Mutex`; holding it while pacing hundreds of I-Am replies freezes values. Check: `simulation.lock().await` scopes in `src/bacnet_server/mod.rs`.
- INV-8 Every `object_type` string used in `config.yaml` or `src/config/minimal.rs` maps in `object_type_from_str`, and every `units` string maps in `units_from_str`. Why: `SimulatedDevice::from_spec` drops unknown types silently with `filter_map`, and unknown units encode as a default, so the error only shows as missing points. Check: new template points against `src/simulation/models.rs`.

## Quality checks
- Q-1 A new profile `kind` has an arm in `ProfileState::from_spec` and `tick`, an `initial_value`, and a unit test in `src/simulation/profiles.rs`. `rate_source` and derived references name a sibling `label` in the same template.
- Q-2 New service handling replies unicast to `src` with `wrap_unicast_npdu`, and unsupported services fall through to the Error PDU path, not silence.
- Q-3 No `std::thread::sleep` or blocking file I/O inside the async server; the tick stays on `tokio::time::interval`.
- Q-4 Tests that touch the real `config.yaml` keep asserting unique device ids and unique object pairs; a test for a new decode path covers one valid and one truncated frame like the `extract_apdu_*` tests.
- Q-5 CI (`.github/workflows/release.yml`) only runs `cargo build --release --locked` and `cargo test --release --locked`; there is no fmt or clippy gate, so review formatting and clippy-level issues by eye.
- Q-6 Comments are single-line (PR #3). README run instructions stay in step with `print_help`.

## Cross-repo contracts
- bacnet-republisher's seed points and its `write_config` helper assume this repo's default `config.yaml`, device-id formula and global object numbering (INV-2 to INV-4). A change needs a note in the PR description and a matching change there.
- Vendor id `VENDOR_ID` (260) and device names are visible to every BACnet client; changing them changes discovery output.

## Verify
No system packages needed; the TUI needs a real terminal, so use `--no-tui` when running it.
- `cargo test --locked` (CI runs it with `--release`)
- `cargo test --locked config::` id assignment and the real config
- `cargo test --locked bacnet_server::` frame bounds, property and RPM encoding
- `cargo test --locked simulation::` profiles and seasonality
- `cargo clippy --locked --all-targets` advisory only; not gated
- `cargo run -- --no-tui -c config.yaml` serves on UDP 47808

## Do not flag
- `decode_whois` treating an undecodable Who-Is as unbounded, and `handle_datagram` dropping undecodable frames without logging.
- `ConnectionReset` ignored in the receive loop: a Windows ICMP quirk.
- The 500 microsecond sleep between I-Am replies in `handle_whois`: pacing for slow clients.
- `unwrap_or(0)` on schedule times in `src/simulation/seasonality.rs`: keeps the old `24:00` behaviour.
- The linear point scan in `resolve_property_read`: device counts are small.
- `.unwrap()`, `.expect(` and indexing in `#[cfg(test)]` modules.
- `pause_on_fatal_error` on Windows and `+crt-static` in `.cargo/config.toml`: deliberate for the double-click binary.
- Building names and locations in `config.yaml`: sample data.
