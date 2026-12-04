# Instructions for coding agents

`molcajete-voxl` is an out-of-process external protocol plugin
(`apiVersion: 1`, `Apache-2.0`) that adds [voxl](https://github.com/tembo/voxl)
low-latency desktop streaming support to `molcajete`. It exposes
`/manifest.json` and `/internal/*` for `molcajete-gateway`, relays
WebSocket media/input/clipboard and `/files/*` HTTP transfers while
enforcing gateway restrictions and connection policies server-side, and
embeds its web player via `rust-embed`.

## Layout

| Path | What |
|-|-|
| `src/` | Rust plugin server (`axum`, `tokio-tungstenite`, `reqwest`, `rustls`) |
| `web/` | Embedded browser player (TypeScript, Bun bundler, WebCodecs + AudioWorklet) |
| `tests/` | Mock `voxl` host and end-to-end integration tests |
| `deploy/` | Systemd unit and Windows launcher script |

Everything that is committed or posted to GitHub is written in English:
code, comments, docs, commit messages, issues and pull requests.

## Checks

Run the checks for what you touched before every commit.

```sh
# web player (must be built before Rust embeds web/dist/)
(cd web && bun run typecheck && bun run build)

# Rust server
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Commit messages

`.gitmessage` is the commit template and the authority on the format.
Read it before the first commit of a session and follow it exactly.
`git config commit.template .gitmessage` shows it in the editor.
