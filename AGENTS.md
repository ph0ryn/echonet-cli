# AGENTS.md

echonet-cli（バイナリ名 `enl`）— ECHONET Lite 専用のステートレス one-shot CLI（Go 実装）。
このファイルはコードを読む・変更する際の初期判断に必要な前提を載せる入口で、
機能契約・設計判断・検証方針の詳細は docs/ 配下の各文書が正本。

## 目的と対象外

- 目的: 1 コマンド = 1 UDP 送受信で ECHONET Lite 機器を操作・観測し、stdout に
  機械可読 JSON を返すこと。AI エージェント・cron・n8n 等の自動化主体が
  安定して解釈できる I/O 契約が主価値。
- 対象外: デーモン化・状態保持・Docker イメージ・ECHONET Lite 以外のプロトコル。
  `listen` 以外はソケットを開いて即終了する。

## 参照基準

- プロトコルの正本は ECHONET Lite 規格 Version 2.3（Appendix 1 の電文形式、
  MRA のプロパティ定義）。フレーム解釈に疑義が出たらまず規格を確認する。

## 責務と依存の境界

- パッケージ依存は一方向: `cmd/enl`（cobra / slog / exit code）→ `internal/commands`
  （サブコマンド）→ `internal/transport`（UDPTransport interface）→ 実ソケット。
  `internal/codec`（標準ライブラリのみのフレーム層）、`internal/spec`（プロパティ辞書）、
  `internal/output`（stdout 型 + JSON Schema）、`internal/apperr`（エラー→exit code）は
  横から使われる。
- `internal/commands` は実ソケットを知らない。ネットワークとファイルロックの OS 差異は
  `internal/transport` のビルドタグ付きファイルに閉じ、テストは `MockTransport` で
  実ポート 3610 なしに通す。
- `internal/codec` はロスレスなダンプ層。未知の EHD2 / ESV / EOJ / EPC でも壊さず EDT を
  生で保持する。値のデコード・名前解決・値域検証は `internal/spec` の加算的辞書層に限定し、
  codec に入れない。
- stdout に出す全構造は `internal/output` の構造体で定義し、JSON Schema（`enl schema`）は
  同じ型から自動生成する。手書きスキーマは作らない。
- exit code は `internal/apperr` の `Kind.ExitCode()` だけで決める。各コマンドは
  `*apperr.AppError` を返す。

## 守る条件（理由つき）

- stdout は 1 コマンド = 1 JSON のみ（`listen` だけは 1 通知 = 1 行の NDJSON）。
  ログは stderr の `log/slog`（`ENL_LOG` 制御）、失敗時は stderr に 1 行エラー JSON +
  exit code 0/1/2/3/4/5。
  → 自動化主体が stdout のパースだけで済むようにするため。
- UDP 3610 の共存契約（one-shot / listen / ロック）は docs/spec.md の正本に従う。
  特にロックパスは環境変数 TMPDIR に従わず固定し、`ENL_LOCK_PATH` でのみ上書きする。
  → TMPDIR が cron と対話シェルで片方だけ設定されていると直列化が壊れるため。
- 応答の採用条件は宛先 IP + EHD + TID の一致 + ESV が応答または SNA。
  TID は時刻・PID・カウンタを混ぜて生成する。→ 他コントローラの要求フレームの誤認と
  衝突を防ぐため。
- discover の CIDR sweep は遅延ループ + プレフィックス下限ガード
  （/20 未満は拒否・上書きなし）で行い、ホスト一覧をスライス一括展開しない。
  → OOM と UDP フラッドの防止。
- macOS のソケットには `SO_REUSEPORT` を併用し、Windows はマルチキャストアドレスへの
  bind 不可のため `0.0.0.0` bind + join にフォールバックする。OS 分岐は `internal/transport` に閉じる。
- 辞書は手書きの宣言的 `PropSpec`（スーパークラス共通 EPC + クラス別 EPC）から開始し、
  MRA からの静的生成へ差し替え可能な構成を保つ。`0xA0..0xFF` は必ず EOJ クラスでスコープする。
- `set` は `key=value` の複数指定（1 個でも同じ構文）で、生 hex 直打ちも通す。
  → 複数 EPC を 1 フレーム（OPC > 1）に載せて 1 RTT にまとめ、
  CLI 起動回数とロック競合を減らすため。
- バイナリ単体で渡されても使えること: README と docs/ が手元にない状態で、
  `--help` / `-h` と失敗時のエラー JSON（`kind` + `detail`）だけで、引数の書式・
  オプションの効果・エラー種別が分かるようにする。`Short` は 1 行要約に限り、
  契約上の補足は `Long` 側へ分ける。

## 検証と更新

- 品質ゲートは `nix flake check` に集約（`gofmt` / `go vet` / `go test`）。
  何をどこまで自動検証するかは docs/verification.md が正本。
- 開発の前提（上の目的・境界・守る条件）が変わったとき、またはその正本が
  docs/ 側へ移動したときにこのファイルを更新する。実装詳細の変化だけでは更新しない。
