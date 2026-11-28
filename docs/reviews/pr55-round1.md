# PR #55 レビュー（round 1）

対象: cuzic/meetingram-core feat/cloud-user-grounds @ ec3312002b34d33fbcd80ecebb2d0d75faab5f56
（Issue #54、meetingram の ADR 0006 r6 §8 とタスク 2b）

## 結論（先に）
converged: yes。§8 の規則は実装と一致した: `(created_at, revision)` の照合、1 回の `BEGIN IMMEDIATE` で読んだ本文に 1 操作を当てること、
作り直しの upsert でも `revision` が進むこと、鍵と位置が動かないこと、付ける・外すの前提（D・D2 は鍵に無い）、入力だけから選ぶ `related`、入力の順の `input_uids`。
測定（50/52、無作為の期待値 31.65）は、手元で spike のデータから計算し直して同じ値になった。Blocker・Major は 0。
LLM が `inferred` に付けた `grounds` を「付ける」「外す」が消す端の場合（m1）と、nit が 3 件ある。

## 前ラウンドの解消状況
- 初回。

## 確かめたこと
- CI: build 3 ジョブと e2e-best-effort 2 ジョブがすべて pass。
- 手元（Linux）: `cargo fmt --all --check` 差分なし、`cargo test -p discussion-graph` 全 pass（lib 71 ほか）、`cargo clippy -p discussion-graph --all-targets -- -D warnings` 警告なし。
- 照合と書き込み: `apply_analysis_edit` は `begin_write`（`TransactionBehavior::Immediate`）の中で SELECT → 照合 → `apply_edit` → UPDATE → commit を行う。エラーのときは commit しないので何も書かない。
  照合は種類の検査より前にあり、行が無ければ `Missing`、組が違えば `Stale` を返す。`created_at` は操作では変わらず、upsert でだけ変わる。`revision` は upsert で `graph_analyses.revision + 1`、操作で `revision + 1`、新しい行は 0。
- `delete_session`: 行ごと消すので、その後の操作は `Missing`。作り直しで行が戻っても、`created_at` が違うので `Stale`（`a_stale_screen_cannot_edit_a_row_deleted_and_made_again`）。
- 鍵: `a`・`b`・`c`・`assumptions[i]`・`assumptions[i].injection`。`d`・`d2` は `FromStr` で `UnknownKey`。`apply_edit` は要素を足さず、消さず、並べ替えないので、`i` は動かない。
- `related`: 入力の発話（モデルに見せた、切り詰めた後の本文）だけから選び、`inferred` の a・b・c・前提・打ち手にだけ付ける。検証の後の本文で計算するので、格下げされた要素にも付く。
  同数は入力の順、重なり 0 は挙げない（Open question 2。ADR の「最大 3 件」に反しない）。`input_uids` は入力の順で、本文を含まない。
- ログ: コアにはログの依存が無く、この PR も何も出さない。`ElementOp::kind()` だけを出せるようにしてある。ADR の「ログには操作の種類だけ」は、出す側（アプリ）の責任として成り立つ（n3）。
- 公開 API: `CloudElement`・`CloudAssumption`・`CloudDiagram`・`CloudPrompt` に pub フィールドが増える（リテラルで作る側は壊れる）。新しい列挙型 `ElementKey`・`ElementOp`・`EditRejection`・`AnalysisEditError` は `#[non_exhaustive]`。
  0.x の minor（v0.16.0）で出す予定なので許容する。`CloudPrompt.utterances` は発話の本文を持つが、`CloudPrompt.user` が既にプロンプト全体を持つので、漏れる範囲は増えない。
  `#[allow(clippy::too_many_arguments, reason = …)]` は、仕様の 7 引数をそのまま受けるためのもので、妥当。
- 測定の再計算: `spike/conflict-cloud` の `results/r7/`（合成の会議）で、`JUDGE.md` の `[list: …]` から A を除いた 52 件を拾い、`runN.json` の同じ要素の本文と `prompts/` の入力の発話から計算した。
  計算は Rust と同じで、空白を除いた文字の 2-gram の集合の共通数、重なり 0 を除く、同数は入力の順、上位 3 件。
  結果は当たり **50/52**、無作為の期待値 Σ 1 − C(n−k,3)/C(n,3) = **31.65**、入力が 4 件以上の 32 件で 30 当たり（期待 11.65）。PR 本文と一致した。スクリプトはスクラッチに置き、コミットしない。
- 変異（手書き。コミットしない。1 つずつ当てて戻した）:

| 変異 | 結果 |
| --- | --- |
| `MAX_RELATED` を 4 に | 落ちる |
| `assumptions[i].injection` の鍵が前提そのものに当たる | 落ちる |
| `stated` の前提にも `related` を付ける | 落ちる |
| 打ち手に `related` を付けない | 落ちる |
| `related` を切り詰める前の本文で計算する | 落ちる |
| 重なりを共通数でなく発話の 2-gram の数にする | 落ちる |
| 種類の検査を外す（crt も編集できる） | 落ちる |
| `stated` の要素にも付けられる | 落ちる |
| `input_uids` を `allowed_uids`（uid の昇順）にする | 落ちる |
| 照合から `created_at` を外す | 落ちる |
| 付けるとき `grounds` を置き換えず足す（`push`） | **通る**（m1） |
| 2-gram で空白を除かない | **通る**（n1） |

## Findings

### m1（Minor）: LLM が `inferred` に付けた `grounds` を、「付ける」は置き換え、「外す」は消すので、付ける前の本文に戻らない
- 根拠: `Checker::element` は `basis` にかかわらず入力にある `grounds` を残す（`cloud.rs` の `let grounds = self.list(…)`。`stated` でなければ格下げしないだけ）。
  `basis` が `"inferred"` か未知で `grounds` を持つ要素に「付ける」と、`*grounds = vec![uid]` で LLM の根拠を捨てる。「外す」は `grounds.clear()` なので、元の `grounds` は戻らない。
  テストの「外すと付ける前の本文に戻る（バイト単位で一致）」は `grounds` が空の `inferred` だけで作っているので、この場合を見ていない。上の変異の `push` が通るのもそのため。
  spike の出力（r1〜r8 の `inferred` の要素 3,888 件）では、`grounds` を持つ `inferred` は 0 件なので、起きるのはまれ。
- 修正案: 検証で `inferred` の `grounds` を空にする（ADR §1「`inferred` は根拠を持たなくてよい」。関係は `nids` が担う）。
  または、付ける前の `grounds` を残して外すときに戻す。どちらでも、`grounds` を持つ `inferred` に付けて外すテストを 1 つ足す。

### n1（nit）: 2-gram で空白を除くことをテストが見ていない
- 根拠: 変異「`.filter(|ch| !ch.is_whitespace())` を外す」で全テストが通る。空白をまたぐ 2-gram が重なりに入るかどうかは、並びを変えうる。
- 修正案: 空白の位置だけが違う 2 つの発話で、同じ重なりになるテストを 1 つ足す。

### n2（nit）: v0.15.0 で作った DB には `revision` 列が無く、分析の読み書きがすべて失敗する
- 根拠: `schema.sql` は `CREATE TABLE IF NOT EXISTS` なので、既にある表に列は足されない。`COLUMNS` と upsert が `revision` を参照するので、
  `analysis`・`analyses`・`save_analysis`・`apply_analysis_edit` はどれも「no such column」の `StoreError` になる。グラフの表と `delete_session` は `revision` を参照しないので影響しない。
  アプリの main はコアを v0.14.0 で参照していて（v0.14.0 に `graph_analyses` は無い）、spike は `GraphStore` を開かないので、v0.15.0 の表を持つ DB は開発者の手元にしかありえない。ADR のとおり、移行が無くても許容できる。
- 修正案（任意）: 開くときに `pragma table_info(graph_analyses)` で列が無ければ `ALTER TABLE graph_analyses ADD COLUMN revision INTEGER NOT NULL DEFAULT 0` を当てる。
  既存の `opening_an_older_database_creates_…` と同じ形のテストで守れる。足さないなら、v0.15.0 を誰も採らないことを v0.16.0 のタグの説明に書く。

### n3（nit）: 「ログには操作の種類だけ」はアプリ側で満たす
- 根拠: コアは何も出さない（ログの依存が無い）。Issue #54 の「ログには操作の種類だけを出す」は、コアで出さないことで本文と uid が漏れないことは保たれるが、操作の記録はアプリで出す。
- 修正案: アプリのタスク 3 の仕様に「操作のたびに `ElementOp::kind()` だけをログに出す」と書く（この PR の変更は不要）。

## 判定
converged: yes（Blocker 0 / Major 0 / Minor 1 / nit 3）
