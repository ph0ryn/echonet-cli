# echonet-cli (enl)

ECHONET Lite 機器へ 1 コマンド = 1 UDP 送受信でアクセスし、結果を stdout に JSON で返すステートレス one-shot CLI（Go 製・単一静的バイナリ）。

## Install

### Build from source

Go 1.24 以上が必要。

```bash
CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o enl ./cmd/enl
./enl --version
```

### nix

```bash
nix build
./result/bin/enl --version
nix profile install github:ph0ryn/echonet-cli
```

overlay 経由でも install できる（nix-darwin / home-manager の
`nixpkgs.overlays` にこの flake の `overlays.default` を載せ、素の
`pkgs.enl` として使う）。

```nix
# inputs
echonet-cli.url = "github:ph0ryn/echonet-cli";

# module
nixpkgs.overlays = [ echonet-cli.overlays.default ];

# home.packages など
home.packages = [ pkgs.enl ];
```

## Usage

```bash
enl discover
```

```json
{"nodes":[{"ip":"192.168.1.10","instances":["013001"]}]}
```

得られた `ip` と `instances` を引数にして、情報を確認し、プロパティを取得・設定する。

```bash
enl describe 192.168.1.10 013001
enl get 192.168.1.10 013001 80 b3
enl set 192.168.1.10 013001 80=on b0=cool b3=25
```

`get` の出力：

```json
{"ip":"192.168.1.10","eoj":"013001","esv":"72","properties":[{"epc":"80","edt_hex":"30","value":"on"},{"epc":"b3","edt_hex":"19","value":25}]}
```

EOJ はクラス＋インスタンスの 6 桁 hex、EPC は 2 桁 hex で指定する。`set` の値は対象 EOJ クラスの辞書定義に従って解釈され、`80=off` のような enum 名や数値のほか、`0x` 接頭辞で生 hex を直接指定できる。

## Commands

| コマンド | できること |
| --- | --- |
| `discover` | マルチキャスト `Get(0xD6)` でノードを列挙する。`--cidr` 指定時は CIDR sweep を併用する |
| `get` | プロパティを取得する。複数の EPC を 1 フレームに載せられる |
| `set` | プロパティを設定する。複数の `key=value` を 1 フレームにまとめる |
| `describe` | プロパティマップを取得し、辞書にある EPC には名前・型・許容値を併記する |
| `raw` | 任意の ESV / EPC / EDT を生 hex で送受信する。応答も生 hex で返す |
| `listen` | 通知を待受する。唯一の継続実行コマンド（NDJSON） |
| `schema` | 出力 JSON の JSON Schema を表示する。`enl schema get` のように対象を指定できる |

各コマンドのオプションは `enl <コマンド> --help` で確認できる。

## Configuration

設定ファイルはない。使う環境変数は次の 2 つ。

| 環境変数 | 用途 |
| --- | --- |
| `ENL_LOG` | stderr のログレベルを制御する（`debug` / `info` / `warn` / `error`、既定 `warn`） |
| `ENL_LOCK_PATH` | ロックファイルのパスを上書きする |

## Troubleshooting

| exit code | 意味 |
| --- | --- |
| 0 | 成功 |
| 1 | 入力不正（パースエラー） |
| 2 | 引数エラー |
| 3 | タイムアウト（応答なし） |
| 4 | 機器に拒否された（SNA） |
| 5 | ネットワーク・bind・ロックの失敗 |

- タイムアウト（exit 3）: 機器と同じ LAN に接続しているか、IP アドレスと EOJ が正しいかを確認する。応答を待つ時間は `--timeout-ms` で調整できる（既定 2000ms）。
- ロック競合（exit 5）: 別の `enl` が実行中なら、終了を待ってから再実行する。
- SNA（exit 4）: どの EPC が受理・拒否されたかは、stderr のエラー JSON の `error.context` に載る。
- `discover` が 0 件（exit 0 + `{"nodes":[]}`）: 機器がマルチキャスト `Get(0xD6)` に応答しない環境では、
  自ホストのサブネットを `--cidr` で渡して sweep を併用する（例: `enl discover --cidr 192.168.0.0/24`）。
  自ホストのプレフィックスは `ifconfig` / `ip addr` で確認でき、`/20` より広い範囲は指定できない。

## Documentation

- [docs/spec.md](docs/spec.md)
- [docs/architecture.md](docs/architecture.md)
- [docs/development.md](docs/development.md)
- [docs/verification.md](docs/verification.md)

## Development

```bash
go vet ./...
go test -race ./...
```

## License

[MIT](LICENSE)
