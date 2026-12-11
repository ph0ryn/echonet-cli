# spec — enl は何をするか

この文書が答える問い: 外部から観測できる契約（何ができ、何をどう入出力するか）。
実装の構成は docs/architecture.md、正しさの判定は docs/verification.md が扱う。

## 概要

`enl` は ECHONET Lite 機器へ 1 コマンド = 1 UDP 送受信（one-shot）でアクセスする CLI。
探査・取得・設定・内省・待受を 7 サブコマンドで行う。ステートレスで、
`listen` 以外はソケットを開いて即終了する。対象ネットワークは IPv4 のみ。

## I/O 契約

- stdout: 成功時に 1 コマンドにつき 1 JSON のみ。ログ等を混ぜない。
  唯一の例外は `listen` で、1 通知 = 1 行の NDJSON を行ごとに flush する。

- stderr: `log/slog` のログ（`ENL_LOG` で制御、既定 `warn`）と、失敗時に 1 行のエラー JSON
  （`{"error": {"kind", "detail", "context"?}}`）。

- SNA（機器リジェクト）は stdout に出さず exit 4 にする。不可応答は要求と同じ
  EPC 列を 1 フレームで返す。規格上、`Get_SNA` / `Inf_SNA` は受理した EPC が値あり
  （PDC > 0）・拒否 EPC が PDC = 0、`SetC_SNA` / `SetI_SNA` は受理した EPC が PDC = 0・
  拒否 EPC が要求値をそのまま返す（PDC > 0）。この EPC ごとの受理判定と生 EDT を
  stderr のエラー JSON の `error.context` に載せる。

- exit code:

  | code | 意味 |
  | --- | --- |
  | 0 | 成功 |
  | 1 | usage・parse（enl 側で検出した入力不正） |
  | 2 | 引数エラー（CLI パーサ） |
  | 3 | timeout（応答収集ウィンドウ内に応答なし） |
  | 4 | device_rejected（SNA = 機器リジェクト） |
  | 5 | network・bind・lock |

- stdout の JSON Schema は `enl schema` が draft 2020-12 で出す。

## サブコマンド

- `discover`: 224.0.23.0 への multicast `Get(0xD6)` でノードを列挙し、`--cidr` 指定時は
  CIDR sweep（遅延列挙）を併用する。プリフィックス長 /20 未満の指定は
  exit 1 で拒否し、上書き手段は持たない。応答 0 件は失敗でなく exit 0 + 空配列。
  sweep の送信はホスト単位の失敗（近隣解決不能時の EHOSTUNREACH / EHOSTDOWN など）を
  スキップして続行し、応答収集はそのまま行う。全ホストへ送信できなかった場合のみ
  exit 5（network）とする。
- `get <ip> <eoj> <epc…>`: プロパティ参照（1 個以上の EPC 必須）。複数 EPC を 1 フレームに載せる。
- `set <ip> <eoj> <key=value…>`: 設定（1 個以上の指定必須）。複数プロパティを 1 フレーム（OPC > 1）で
  1 RTT にまとめる。`--nowait` は SetI（応答不要）で送り、exit 0 は送信成功のみを意味する。
- `describe <ip> <eoj>`: Set / Get / 状変通知の 3 種プロパティマップ
  （EPC 0x9D / 0x9E / 0x9F）を取得する。プロパティマップの EDT は
  件数 15 以下と 16 件以上（16 バイトビットマップ）の 2 形式があり、両方を解釈する。
  各 EPC には、対象 EOJ クラスの辞書が知っている分だけ name・型・許容値（enum 候補・min–max）を
  併記する。
- `raw <ip> <eoj> <esv> [props…]`: 任意 ESV / EPC / EDT の生送受信。
  応答を生 hex で返し、SNA もエラーにしない。応答なしは timeout。
  `--nowait` は送信のみで終了する（既定は応答を待つ）。
- `listen`: 224.0.23.0:3610 で通知待受し、INFC には INFC_Res を返す。
  唯一の継続実行コマンドで、SIGINT / SIGTERM で exit 0 を返して停止する。
- `schema [command]`: 指定対象の JSON Schema。対象は各サブコマンドの出力に加え
  `error`（stderr のエラー JSON）。省略時は対象一覧の JSON。

入力の書式:

- `<ip>` は IPv4 アドレス。`<eoj>` はクラス + インスタンスの 6 桁 hex（`013001`）、
  `<epc>` は 2 桁 hex（`80`）。`0x` 付きと大文字小文字の違いは許容するが、
  EOJ・EPC を名前で指定することはできない。
- `set` のキーは EPC の 2 桁 hex。値は次の優先で解釈する:
  1. `0x` プレフィックス → 常に生 hex（既知 EPC の辞書定義より優先）
  2. 既知 EPC（対象 EOJ クラスまたはスーパークラス）→ 辞書定義に従う（enum 名 `on` / `off` や 10 進数）
  3. 未知 EPC（または Raw 型）→ 生 hex（`80=30` の直打ち）
  いずれにも当てはまらない値、または空 EDT は exit 1（usage）。

応答収集ウィンドウは `--timeout-ms`（既定 2000）で指定する。マルチキャスト送出
インタフェースは `-i` で明示指定できる（マルチホーム環境向け）。送信元 EOJ（SEOJ）は
コントローラ `05FF01` に固定し、変更手段は持たない。

## 振る舞いの契約

- ロスレス: 未知の EHD2 / ESV / EOJ / EPC で失敗しない。EDT は生 hex（`edt_hex`）として
  保持し、既知分だけ追加デコードする。
- 空 EDT（SetRes の PDC=0 等）は `value` を出力しない。`"unknown"` の類は混ぜない。
- UDP 3610 の共存: 実機は応答を送信元ポートではなく 3610 固定へ返すため、
  - `listen` は 224.0.23.0:3610 に bind する。macOS では `SO_REUSEPORT` を
    付けない（付けるとユニキャスト応答が listen 側へ振り分けられ、同時実行中の
    one-shot が timeout するため）。
  - one-shot は宛先への routed source IP（`-i` 指定時はその IP）:3610 に
    `SO_REUSEADDR` で bind し、ファイルロックで直列化する。routed source を
    特定できないときだけ 0.0.0.0:3610 にフォールバックする。特定アドレス bind に
    より、応答宛先 IP と完全一致するソケットが選ばれ、listen 起動中でも
    ユニキャスト応答を取りこぼさない。
    ロックが取れないときは `--timeout-ms` と同じ上限まで取得を再試行し、
    上限で断念したら exit 5 とする（並列呼び出しの尖頭を吸収するため）。
    `--nowait` はエフェメラルポートから送るためロック不要。
  - ロックパスは Unix では `/tmp/enl.lock` 固定、Windows は既定 temp、
    `ENL_LOCK_PATH` で上書きできる。環境変数 `TMPDIR` には従わない。
- 応答の採用条件: 宛先 IP + EHD + TID の一致、かつ ESV が応答または SNA。
  TID は時刻・PID・カウンタを混ぜて生成する。`discover` だけは宛先 IP を条件に含めず、
  TID + EHD の一致で任意の送信元から応答を収集する。

## 対象外

- `get --all`（Get プロパティマップの一括取得）: 一括 Get に SNA を返す実機が多く、
  1 RTT 原則も崩れるため。対象 EPC の把握は `describe` で行う。
- `set --verify`（設定後の自動再取得）: SetC で Set_Res を待てるため十分で、
  再取得は呼び出し側の `get` に任せる。
- `--pretty`・テーブル出力: 機械可読 JSON 専用とし、人間向け整形は jq に任せる。
- `listen` の `--count` / `--duration-ms`: 常駐ストリーム前提。1 件だけ待つ用途が
  実際に生まれたら追加を検討する。

## 対応環境

- Linux（x86_64 / arm64）: `CGO_ENABLED=0` 完全静的バイナリ。機能面の基準環境。
- macOS（arm64）: one-shot は `SO_REUSEPORT` を併用し、宛先の routed source
  アドレスに bind する。listen は `SO_REUSEPORT` なしで 224.0.23.0:3610 に
  bind する。これにより listen と one-shot の同時実行に対応する。
- Windows（amd64）: 224.0.23.0:3610 への bind ができないため、`0.0.0.0` bind + join に
  フォールバックする。one-shot との同時実行は `--nowait` 併用が安全。
