# development — 開発の手順

この文書が答える問い: どう開発し、何をどの順で作るか。

## 環境

- `nix develop`: Rust ツールチェーン（flake.nix で pin。`File::try_lock()` が
  安定している 1.89 以降の下限を維持する）、cargo-audit、jq。
- nix なしでも通常の cargo で fmt / clippy / test は同一コマンドで走る。
  品質ゲートの内容は docs/verification.md 参照。
- Cargo.lock はコミットする。crane はそれを直接読むため cargoHash の手動管理がない。
  cargo-audit は advisory-db の外部取得を伴うため devShell からの手動実行とし、
  `nix flake check` には含めない。

## 実装の順序

後戻りコストが最小になる順。各 Phase の完了条件:

1. 骨格: flake.nix + codec.rs（round-trip テスト）+ output.rs / error.rs。
   `nix flake check` が通ること。
2. 疎通: transport.rs（MockTransport → RealSocket）+ discover / raw。
   実機の生応答 hex を取得できること。
3. 操作: describe（プロパティマップ 2 形式 + 辞書メタ情報）+ spec.rs（PropSpec）+
   get / set。手元実機の取得・設定が 1 RTT で通ること。
4. 仕上げ: listen（224.0.23.0:3610 + INFC_Res）+ schema の全対象。

## 位置づけ

- ユーザー向けの使い方（README）は Phase 4 の仕上げで整える。
- Windows 向けビルドは GitHub Actions（windows-latest）で行い、flake の管理外とする。
