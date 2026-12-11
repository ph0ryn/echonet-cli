# architecture — 設計と構造

この文書が答える問い: どう構成され、なぜその設計か。
要求の内容は docs/spec.md が正本で、ここでは重複して記述しない。

## モジュール構成

```text
src/
  lib.rs         ライブラリルート（binary crateのdead_code警告回避と公開APIの単一入口）
  main.rs        clap / tracing / stdout・stderr / exit code
  codec.rs       依存ゼロのフレーム parse・build（ロスレス）
  spec.rs        PropSpec 辞書（decode / encode / 値域 / 名前解決）
  output.rs      stdout 型定義 + JSON Schema 生成
  error.rs       ErrKind → exit code 変換
  transport.rs   UdpTransport trait / RealSocket / MockTransport
  commands.rs    サブコマンド（Transport にのみ依存）
```

依存は一方向に流す。`commands.rs` は実ソケットを知らず、ネットワークの OS 差異は
`transport.rs` に閉じる。

## 設計判断

- Edata 型分離（Standard / SetGet / Arbitrary）: SETGET 系の二段構造と任意電文形式を
  混線させないため。未知の ESV / EHD2 は Unknown でバイト値を保持し、
  round-trip で失わせない。
- UdpTransport trait + MockTransport: timeout・SNA・TID 混線・INFC→INFC_Res 応答を
  実ポート 3610 なしで並列テストするため。
- 出力型の単一ソース化: stdout の全 JSON と `enl schema` を同じ
  `Serialize` + `JsonSchema` 型から出す。手書きスキーマと実出力の表記ズレを
  構造的に防ぐため（先行実装のレビューで確認された問題種別）。
- 加算的デコード層: codec は EDT の生 hex を保持するだけに留め、値の意味は
  spec.rs の PropSpec（Enum / U8 / I8 / U16Be / Custom）が担う。これにより
  辞書未対応のプロパティが出力から落ちない。
- 辞書は手書きの宣言的 PropSpec から開始する: 対象は共通 EPC + 手元実機クラスとし、
  `&'static [PropSpec]` 配列の形を MRA からの build.rs 静的生成と同じに保つ。
  → 全クラスの自動生成は例外処理（ビットマップ・メーカー独自型）だけで
  別規模になるため、必要になった時点で無痛に移行する。
- 3610 共存の直列化: one-shot は 0.0.0.0:3610（SO_REUSEADDR）+
  `File::try_lock()` によるファイルロックを使う。ロック取得待ちは try_lock の
  期限付き再試行で並列呼び出しの尖頭を吸収する。フィールド定義順は
  socket → lock とし、Drop でソケットクローズ後にロックを解放する。
- 非 tokio: one-shot の受信は deadline 付き同期ループで十分で、依存と
  バイナリサイズを抑える。
- CIDR sweep の遅延イテレータ + プレフィックス下限ガード: 大 CIDR 指定での
  OOM と UDP フラッドを防ぐため。
- ビルド: crane（Cargo.lock を直接読み、cargoHash 管理を省く）+ rust-overlay。
  Linux は musl 完全静的、darwin はネイティブ。Docker は廃止し、flake の出力は
  packages / checks / devShell に集約する。
- 依存方針: 直接依存は clap / serde / serde_json / schemars / socket2 / tracing /
  tracing-subscriber を基本とし、tokio・nom・binrw 等は使わない。
