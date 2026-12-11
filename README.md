# echonet-cli (enl)

`enl` は ECHONET Lite 機器へ 1 コマンド = 1 UDP 送受信でアクセスし、結果を stdout に JSON で返すステートレス one-shot CLI である。

## Requirements

- ECHONET Lite 機器のある IPv4 LAN

## Install

### nix

```bash
nix build
```

### cargo

```bash
cargo build --release
```

ビルドすると `enl` バイナリが得られる（cargo の場合は `target/release/enl`）。

## Usage

`discover` で機器を列挙し、得られた IP アドレスとインスタンス（EOJ）を `describe` と `get` に渡す。

```bash
enl discover
enl describe 192.168.1.10 013001
enl get 192.168.1.10 013001 80
```

`<eoj>` はクラス + インスタンスの 6 桁 hex（例: `013001`）、`<epc>` は 2 桁 hex（例: `80`）で指定する。

出力の形式例（抜粋。値は例示であり、実機で得た値ではない）:

```json
{"nodes": [{"ip": "192.168.1.10", "instances": ["013001"]}]}
```

```json
{"ip": "192.168.1.10", "eoj": "013001", "esv": "72", "properties": [{"epc": "80", "edt_hex": "30", "value": "on"}]}
```

成功時は stdout に 1 コマンド = 1 JSON のみを出す（`listen` の場合は 1 通知 = 1 行の NDJSON）。

## Commands

| Command | Role |
| --- | --- |
| `discover` | マルチキャストでノードを列挙する |
| `get` | プロパティを取得する |
| `set` | プロパティを設定する（`key=value` 形式で複数指定できる） |
| `describe` | プロパティマップと、辞書が知っている分のメタ情報を取得する |
| `raw` | 任意の ESV / EPC / EDT を生 hex で送受信する |
| `listen` | 通知を待受する（唯一の継続実行コマンド） |
| `schema` | 出力の JSON Schema を出す |

詳細な引数とオプションは各サブコマンドの `--help` を参照する。

## Configuration

設定ファイルはない。環境変数は次の 2 つだけを使う。

| Env var | Purpose |
| --- | --- |
| `RUST_LOG` | stderr に出す tracing ログを制御する |
| `ENL_LOCK_PATH` | ロックファイルのパスを上書きする（既定は Unix で `/tmp` 直下固定、Windows で既定 temp。`TMPDIR` には従わない） |

## Troubleshooting

| Exit code | Meaning |
| --- | --- |
| 0 | 成功 |
| 1 | usage・parse（入力不正） |
| 2 | 引数エラー（clap） |
| 3 | timeout（応答収集ウィンドウ内に応答なし） |
| 4 | device_rejected（SNA。EPC ごとの結果は stderr のエラー JSON の `error.context` に載る） |
| 5 | network・bind・lock |

- timeout（exit 3）: 機器と同一 LAN に接続しているか、IP アドレスと EOJ が正しいかを確認する。応答収集ウィンドウは `--timeout-ms` で調整できる（既定 2000ms）。
- lock 競合（exit 5）: 別の `enl` が実行中なら終了を待ってから再実行する。ロックの取得は `--timeout-ms` と同じ上限まで再試行され、上限で断念すると exit 5 になる。

## Documentation

- [docs/spec.md](docs/spec.md)
- [docs/architecture.md](docs/architecture.md)
- [docs/development.md](docs/development.md)
- [docs/verification.md](docs/verification.md)

## Development

```bash
nix develop
nix flake check
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## License

[MIT](LICENSE)
