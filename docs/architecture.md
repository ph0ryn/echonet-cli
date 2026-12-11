# architecture — 設計と構造

この文書が答える問い: どう構成され、なぜその設計か。
要求の内容は docs/spec.md が正本で、ここでは重複して記述しない。

## パッケージ構成

```text
cmd/
  enl/
    main.go            cobra / log/slog / stdout・stderr / exit code
internal/
  codec/               標準ライブラリのみのフレーム parse・build（ロスレス）
  spec/                EOJクラス別 PropSpec 辞書（decode / encode / 値域 / 名前解決）
  apperr/              Kind → exit code 変換
  output/              stdout 型定義 + JSON Schema 生成（invopop/jsonschema）
  transport/           UDPTransport interface / RealSocket / MockTransport / OS別ロック・ソケット
  commands/            サブコマンド（UDPTransport にのみ依存）
```

依存は一方向に流す。`internal/commands` は実ソケットを知らず、ネットワークと
ファイルロックの OS 差異は `internal/transport` のビルドタグ付きファイル
（`*_unix.go` / `*_darwin.go` / `*_windows.go`）に閉じる。

## 設計判断

- Edata 型分離（`Standard` / `SetGet` / `Arbitrary` / `Unknown`）: SETGET 系の二段構造と
  任意電文形式を混線させないため。未知の ESV / EHD2 も `Unknown` 等でバイト値を保持し、
  round-trip で失わせない。
- `UDPTransport` interface + `MockTransport`: timeout・SNA・TID 混線・INFC→INFC_Res 応答を
  実ポート 3610 なしで並列テストするため。
- 出力型の単一ソース化: stdout の全 JSON と `enl schema` を同じ構造体から
  `invopop/jsonschema` で生成する。手書きスキーマと実出力の表記ズレを構造的に防ぐ。
- 加算的・クラス別デコード層: `codec` は EDT の生 hex を保持するだけに留め、値の意味は
  `spec` の `PropSpec`（`Enum` / `U8` / `I8` / `U16Be` / `Raw`）が担う。
  `0x80..0x9F` は `SuperClass` 共通、`0xA0..0xFF` は 2 バイトの EOJ クラス単位で引くことで
  異種クラス間の EPC 衝突を防ぐ。フラットなスライス構造により将来の MRA 自動生成へ
  無痛に移行できる。
- 3610 共存の直列化: one-shot は宛先の routed source IP:3610
  （特定できないときは `0.0.0.0:3610`、`SO_REUSEADDR`）+ ノンブロッキング
  ファイルロック（Unix: `unix.Flock`, Windows: `windows.LockFileEx`）の期限付き再試行で
  直列化する。listen は `SO_REUSEPORT` なしで 224.0.23.0:3610 に bind し、
  one-shot の特定アドレス bind と合わせてユニキャスト応答の取りこぼしを防ぐ。
  `RealSocket.Close()` は必ずソケットを閉じてからロックを解放する。
- CIDR sweep の遅延ループ + プレフィックス下限ガード: 大 CIDR 指定での OOM と
  UDP フラッドを防ぐため。
- ビルド・配布: `CGO_ENABLED=0` の純 Go 静的バイナリとし、開発機（macOS / Linux）単体で
  Linux (amd64/arm64)・macOS (arm64)・Windows (amd64) を直接クロスビルドできる構成とする。
  Nix は `pkgs.buildGoModule` に集約する。
- 依存方針: 直接依存は `github.com/spf13/cobra` / `github.com/invopop/jsonschema` /
  `golang.org/x/net` / `golang.org/x/sys` の 4 つに絞り、ログは標準 `log/slog` を使う。
