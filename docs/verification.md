# verification — 正しさの判定

この文書が答える問い: 動くことをどう判定するか。
何を保証したいか（契約）は docs/spec.md が正本。

## 品質ゲート

`nix flake check` に集約し、ローカルと CI で同じコマンドを通す:

- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`

nix なしの環境でも同じ cargo コマンドがそのまま使える。

## 自動テストが担保するもの

- codec: parse → build がバイト完全一致する round-trip が主契約。
  未知 ESV・未知 EHD2・任意電文形式（EHD2=0x82）も対象。ESV の全 256 値で
  from_u8 / to_u8 の対応が一致すること。切断フレーム・EHD1 不正・PDC / OPC の
  上限超過はパニックせずエラーとして拒否すること。
- exit code: ErrKind ごとの 0/1/2/3/4/5 マッピング。
- schema: `enl schema` の出力が出力型から生成され、draft 2020-12 であること。
- transport / commands: MockTransport 経由で timeout・SNA（`error.context` に載る
  EPC ごとの結果を含む）・TID 混線・INFC→INFC_Res 応答を網羅する。discover の
  0 件（exit 0 + 空配列）と `set` 値の解釈優先（0x → 生 hex、既知 EPC は辞書定義、
  未知 EPC は生 hex）もこの層で担保する。実ポート 3610 を使うテストは書かない。
- lock: 競合時の再試行と断念（exit 5）を、`ENL_LOCK_PATH` を一時パスへ向けて
  検証する。

## 自動化の外

- 実機との疎通: 自動化対象外。Phase 2 で `raw` により実機の生応答 hex を取得し、
  規格と突き合わせて確認する（describe でプロパティマップ、get / set で動作確認）。
- Linux musl ビルド: 開発機（darwin）ではビルドできないため、Linux 上の
  `nix flake check`（CI）で担保する。darwin ではネイティブビルドの checks を通す。

## 既知の制約

- Windows のビルド・実行は flake 管理外（GitHub Actions 前提）で、
  この文書の品質ゲートでは検証されない。
