# verification — 正しさの判定

この文書が答える問い: 動くことをどう判定するか。
何を保証したいか（契約）は docs/spec.md が正本。

## 品質ゲート

`nix flake check` に集約し、ローカルと CI で同じ検査を通す:

- `test -z "$(gofmt -l .)"`
- `go vet ./...`
- `go test -race ./...`（Nix サンドボックス内は `go test ./...`）

## 自動テストが担保するもの

- `internal/codec`: parse → build がバイト完全一致する round-trip が主契約。
  未知 ESV・未知 EHD2・任意電文形式（EHD2=0x82）・SetGet も対象。ESV の全 256 値で
  round-trip できること。切断フレーム・EHD1 不正・OPC / PDC の上限超過はパニックせず
  エラーとして拒否すること。
- `internal/apperr`: `Kind` ごとの 0/1/2/3/4/5 マッピング。
- `internal/spec`: スーパークラス共通 EPC と EOJ クラス別 EPC のスコープ分離、
  プロパティマップ 2 形式のデコード、値域検証。
- `internal/output`: `enl schema` の全 8 対象が出力型から生成され、draft 2020-12 であること。
- `internal/commands`: `MockTransport` 経由で timeout・SNA（`Get_SNA` と `SetC_SNA` で
  反転する `accepted` 判定を含む）・TID 混線・`INFC`→`INFC_Res` 応答・`discover` の
  0 件（exit 0 + 空配列）と `/20` ガード・CIDR sweep の到達不能ホストのスキップと
  全ホスト不達時の exit 5・`set` 値の解釈優先を網羅する。実ポート 3610 は使わない。
- `internal/transport`: ロック競合時の再試行と断念（exit 5）をテスト用一時ファイルで検証する。
- `cmd/enl`: 引数エラー時の exit 2 + stderr 1 行 JSON、`--help` の exit 0。

## 自動化の外

- 実機との疎通: 自動化対象外。実 LAN 上で `discover` / `raw` / `describe` / `get` / `set` の
  応答を確認する。`listen` は既定（`-i` なし）での起動と、one-shot との同時実行も
  実機（マルチホームな macOS）で確認する。
- Windows の実行検証: クロスビルドは `GOOS=windows GOARCH=amd64 go build` で常時確認できるが、
  実機挙動（`0.0.0.0` bind フォールバック・`LockFileEx`）は Windows 環境で確認する。
