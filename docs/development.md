# development — 開発の手順

この文書が答える問い: どう開発し、何をどの順で作るか。

## 環境

- `nix develop`: Go ツールチェーン、`jq`、`govulncheck` を提供。
- nix なしでも通常の `go` コマンドで `gofmt` / `go vet` / `go test -race` がそのまま走る。
- `go.mod` と `go.sum` はコミットする。
- `flake.nix` の `vendorHash` は依存更新時に `nix build` の出力ハッシュへ合わせて更新する。

## クロスビルド

`CGO_ENABLED=0` で macOS / Linux のどちらからでも全対象 OS の単一静的バイナリを出力できる:

```bash
CGO_ENABLED=0 GOOS=linux   GOARCH=amd64 go build -trimpath -ldflags="-s -w" -o dist/enl-linux-amd64   ./cmd/enl
CGO_ENABLED=0 GOOS=linux   GOARCH=arm64 go build -trimpath -ldflags="-s -w" -o dist/enl-linux-arm64   ./cmd/enl
CGO_ENABLED=0 GOOS=darwin  GOARCH=arm64 go build -trimpath -ldflags="-s -w" -o dist/enl-darwin-arm64  ./cmd/enl
CGO_ENABLED=0 GOOS=windows GOARCH=amd64 go build -trimpath -ldflags="-s -w" -o dist/enl-windows-amd64.exe ./cmd/enl
```

## 実装の順序

1. 骨格: `go.mod` + `internal/codec`（round-trip テスト）+ `internal/output` / `internal/apperr`。
2. 疎通: `internal/transport`（`MockTransport` → `RealSocket`）+ `discover` / `raw`。
   実機の生応答 hex を取得できること。
3. 操作: `describe`（プロパティマップ 2 形式 + クラス別辞書メタ情報）+ `internal/spec` +
   `get` / `set`。手元実機の取得・設定が 1 RTT で通ること。
4. 仕上げ: `listen`（224.0.23.0:3610 + `INFC_Res`）+ `schema` の全対象 + `README.md`。
