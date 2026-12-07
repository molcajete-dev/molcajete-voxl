# molcajete-voxl

External protocol plugin (`apiVersion: 1`) that adds [voxl](https://github.com/tembo/voxl) low-latency H.264/WebCodecs remote desktop streaming support to [molcajete](https://github.com/molcajete-dev/molcajete).

## Architecture

```text
Browser (molcajete React UI)
  ├── /api/*                      ──▶ molcajete-gateway (auth, RBAC, AES-256-GCM secrets, audit, history)
  └── <iframe src="/plugins/voxl/client/index.html?session=...">
        ├── Assets, WS & /files/* ──▶ molcajete-gateway (/plugins/voxl/* proxy)
        │                                └──▶ molcajete-voxl (:4832) ──▶ voxl host (:6901)
```

- **Pure HTTP + WebSocket**: Works through reverse proxies and NATs without extra UDP/WebRTC ports.
- **Gateway-managed credentials**: Upstream `voxl` passwords are stored encrypted with AES-256-GCM in `molcajete-gateway`, never sent to the browser, and injected server-side as `Authorization: Bearer` (or `Basic` when `username` is configured).
- **Server-side policy enforcement**: Gateway `restrictions` (`readOnly`, `disableCopy`, `disablePaste`) and connection parameters (`audio`, `microphone`, `dynamic-resize`, `file-transfer`) are enforced in `molcajete-voxl` across both WebSocket frames and `/files/*` HTTP endpoints.
- **Single self-contained binary**: Built frontend assets from `web/dist/` are embedded into the Rust binary via `rust-embed`.

## Gateway Configuration

Configure the plugin in `molcajete-gateway` (see [External Protocol Plugins](https://github.com/molcajete-dev/molcajete/blob/main/docs/plugins.md)):

```toml
[[plugins]]
id = "voxl"
url = "http://127.0.0.1:4832"
shared_secret_file = "/etc/molcajete/voxl.key"
timeout_secs = 10
```

Or via CLI / environment variable:

```sh
MOLCAJETE_PLUGINS=voxl=http://127.0.0.1:4832
MOLCAJETE_PLUGIN_VOXL_SHARED_SECRET_FILE=/etc/molcajete/voxl.key
```

The shared secret is required on both sides: the gateway does not start with a plugin that has none, and `molcajete-voxl` does not start without `--shared-secret-file` or `--shared-secret`.

## Prebuilt Releases

Prebuilt multi-arch container images (`linux/amd64`, `linux/arm64`) and native binary archives (Linux, macOS, Windows) are published for each release tag:

- **Docker (GHCR)**:

  ```sh
  docker run -d --name molcajete-voxl \
    -p 4832:4832 \
    -e MOLCAJETE_VOXL_SHARED_SECRET_FILE=/etc/molcajete/voxl.key \
    -v /etc/molcajete/voxl.key:/etc/molcajete/voxl.key:ro \
    ghcr.io/molcajete-dev/molcajete-voxl:latest
  ```

- **Native archives**: Download `molcajete-voxl-<tag>-<target>.{tar.gz,zip}` and verify checksums against `SHA256SUMS.txt` on the [Releases page](https://github.com/molcajete-dev/molcajete-voxl/releases). Linux archives include `systemd/molcajete-voxl.service`, and Windows archives include `run-voxl.ps1`.
- **Homebrew / Scoop** (stable releases):

  ```sh
  brew install molcajete-dev/tap/molcajete-voxl
  brew services start molcajete-voxl
  ```

  ```powershell
  # Windows (Scoop):
  scoop bucket add molcajete https://github.com/molcajete-dev/scoop-bucket
  scoop install molcajete-voxl
  ```

## Connection Parameters

| Section | Parameter | Default | Description |
| --- | --- | --- | --- |
| Connection | `hostname` | required | `voxl` host IP or DNS name |
| Connection | `port` | `6901` | `voxl` listen port |
| Connection | `scheme` | `http` | `http` or `https` (use `https` with `voxl --tls` / `--tls-cert`) |
| Connection | `password` | none | Upstream `voxl` password (`secret`); leave empty for `--enable-basic-auth=false` |
| Connection | `username` | none | Optional username when `voxl` uses `--basic-auth-user` |
| Security | `tls-insecure` | `false` | Allow self-signed TLS certificates (`voxl --tls`) |
| Security | `tls-fingerprint` | none | Optional SHA-256 hex digest to pin a self-signed certificate |
| Security | `host-header` | none | Optional HTTP `Host` header override for `--allowed-hosts` setups |
| Display | `dynamic-resize` | `true` | Resize remote desktop to viewer window when supported by host |
| Display | `present-mode` | `auto` | `auto` (`MediaStreamTrackGenerator` -> Canvas) or `canvas` |
| Input | `audio` | `true` | Forward desktop Opus audio |
| Input | `microphone` | `false` | Allow browser microphone input |
| Input | `file-transfer` | `both` | `both`, `download`, `upload`, or `none` |

Use the **Test connection** setup action in the connection form to verify reachability, TLS settings, and credentials before launching a session.

### Connecting to `voxl --tls` Hosts

If the upstream `voxl` host uses `--tls` (self-signed certificate):
1. Set `scheme` to `https`.
2. Either provide the certificate SHA-256 digest in `tls-fingerprint` (recommended), or enable `tls-insecure`.
3. If connecting by hostname rather than IP/`localhost`, pass `--allowed-hosts <hostname>` on the `voxl` host (or set `host-header`).

## Running

```sh
# 1. Build embedded web player
(cd web && bun install && bun run build)

# 2. Run plugin server
cargo run -- \
  --listen 0.0.0.0:4832 \
  --shared-secret-file /etc/molcajete/voxl.key
```

### Options

| Flag / Env | Default | Description |
| --- | --- | --- |
| `--listen` / `MOLCAJETE_VOXL_LISTEN` | `0.0.0.0:4832` | HTTP/WebSocket bind address for manifest, `/internal/*`, `/ws`, `/files/*`, and `/client/*` |
| `--shared-secret` / `MOLCAJETE_VOXL_SHARED_SECRET` | required (or the file) | Bearer token required on `/manifest.json` and `/internal/*` |
| `--shared-secret-file` / `MOLCAJETE_VOXL_SHARED_SECRET_FILE` | required (or the secret) | Path to file containing the trimmed shared secret |
| `--log-level` / `MOLCAJETE_VOXL_LOG_LEVEL` | `info` | `tracing` env filter |

## Development Checks

```sh
(cd web && bun install && bun run typecheck && bun run build)
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Local Testing with Containerized voxl

If you do not have a physical `voxl` host available, [docker/compose.yml](docker/compose.yml) runs a headless `voxl-server` instance (`Xvfb` + `openbox` + `xclock` + UTF-8 `xterm` with `NanumGothicCoding` + sample download file) bound to `127.0.0.1`:

```sh
docker compose -f docker/compose.yml up -d --build
```

- `voxl` HTTP/WebSocket endpoint: `http://127.0.0.1:6901` (default password: `voxl-test-pass`, configurable via `VOXL_PASSWORD`)

## License

Licensed under the [Apache License 2.0](LICENSE); see [NOTICE](NOTICE).
The embedded web player includes code derived from [tembo/voxl](https://github.com/tembo/voxl) (MIT License) and bundles the Inter font (SIL Open Font License 1.1).
