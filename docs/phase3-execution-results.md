# フェーズ3 実行結果

この文書は `wasm-abi-ls` のフェーズ3実装に対するテスト実行結果、CI実行結果、およびCLI実行出力をまとめた記録です。すべての出力はPR `#23` のマージコミット `494d36a` に基づくビルド済みバイナリと `.tmp/fixtures` 配下の全18フィクスチャを用いて取得しました。

## 実行環境と再現手順

検証はmacOS環境上の `rustc 1.100.1` と `cargo 1.100.1` で実施しました。OS環境は `macOS 27.2.1`、ビルド番号 `26B131`、アーキテクチャは `arm64` です。ツールチェーンの正確なバージョン出力は次のとおりです。

```text
rustc 1.100.1 (20ddd0171 2026-11-25)
cargo 1.100.1 (3acc79c0c 2026-11-05)
```

今回の対象範囲はイシュー `#3` および `#14` から `#18` で実装したフェーズ3の全機能です。該当の変更はPR `#23` として `main` ブランチのコミット `494d36a` へマージされました。検証には `docs/test-cases.md` に定義された全18件のフィクスチャを使用しました。

この結果を再現するには、事前にリポジトリ直下でフィクスチャを生成し、CLIバイナリをビルドする必要があります。以下の2つのコマンドを実行すると、`.tmp/fixtures` 配下の全18バイナリと `target/debug/wasm-abi-ls` がそろいます。

```sh
python3 fixtures/scripts/build_fixtures.py --verify
cargo build -p wasm-abi-ls
```

本文中の実行例に記載した `wasm-abi-ls` コマンドはビルド済みの `./target/debug/wasm-abi-ls` を指します。テキスト出力の実行例では `--color never` を指定し、ANSIエスケープシーケンスを抑止しています。

## テストと品質チェックおよびCI実行結果

ワークスペース全体に対して以下の3種類の品質チェックを実行しました。

- フォーマット検査
- Clippy静的解析
- ユニットテスト、統合テスト、およびE2Eシナリオテスト

ローカルでの実行コマンドと結果の一覧は次の表のとおりです。

| コマンド | 結果 | 件数および備考 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | 通過 | 差分なし |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通過 | 警告0件 |
| `cargo test --workspace` | 通過 | 全114件通過、失敗0件 |

テスト114件は5つのテストスイートで構成されます。内訳は次の表のとおりです。なお、`wasm-abi-core` のドキュメントテストは0件です。

| テストスイート | 通過件数 | 失敗件数 | 検証範囲 |
| --- | --- | --- | --- |
| `wasm-abi-core` ユニットテスト | 73 | 0 | パーサー、プロファイル、配線、WIT、メタデータ、低レベルABI、診断 |
| `wasm-abi-core` フィクスチャ統合テスト | 2 | 0 | インラインWAT検証と `.tmp/fixtures` 全18件の期待値照合 |
| `wasm-abi-ls` ユニットテスト | 16 | 0 | CLI引数解析、色解決、フィルタ処理、テキストおよびJSON描画 |
| `wasm-abi-ls` CLI統合テスト | 16 | 0 | 全オプション、終了コード、低レベルABI、診断、色抑止 |
| `wasm-abi-ls` E2Eシナリオテスト | 7 | 0 | フェーズ1から3横断の5シナリオ、ヘルプと終了コード、フィクスチャ横断検証 |

`wasm-abi-core` のフィクスチャ統合テストは `.tmp/fixtures` 配下の全18件を生成済みの状態で実行しました。テスト実行時には18件がスキップされずに期待値JSONと照合され、全件通過しました。

PR `#23` のGitHub Actionsワークフローでもすべてのジョブが通過しています。CIの実行結果は次の表のとおりです。PR `#23` はCI通過後に `main` ブランチへマージされ、コミット `494d36a` として取り込まれました。

| ワークフローおよびジョブ | 結果 | 所要時間 | 備考 |
| --- | --- | --- | --- |
| `CI/check` | 通過 | 51秒 | フォーマット、Clippy、全テストスイートを実行 |
| `Fixtures/verify-fixtures` | 通過 | 25秒 | 全18フィクスチャの生成と `wasm-tools validate` を実行 |

`CI/check` は `ubuntu-latest` 上で `.tmp/fixtures` を事前生成せずに `cargo test --workspace` を実行する構成です。全18フィクスチャの生成と `wasm-tools validate` による妥当性検査は `Fixtures/verify-fixtures` が担います。生成済み18フィクスチャをすべて期待値JSONと照合する `cargo test --workspace` の実行はローカル環境で確認しました。

## 全18フィクスチャ実行結果一覧

`docs/test-cases.md` の全18フィクスチャについて、`wasm-abi-ls` の標準実行結果と終了コードを一覧にまとめました。正常入力および診断異常系の16件は終了コード `0` を返します。不正入力の2件はパニックせずに終了コード `3` で終了し、構造化エラーを標準エラー出力へ出力します。

| フィクスチャID | 入力種別 | 終了コード | 主なフェーズ3検出および診断結果 |
| --- | --- | --- | --- |
| `01-core-all-entities` | Core Module | 0 | `Target features: none`、観測機能6件、メモリ2件、診断なし |
| `02-core-abi-profiles` | Core Module | 0 | メモリ1件、低レベルシンボル2件、ライフサイクル2件、診断なし |
| `03-core-reactor-lowlevel` | Core Module | 0 | `producers`、`target_features` 5件、観測機能5件、`memory64` とマルチメモリ、低レベルシンボル5件、診断なし |
| `04-core-stripped-features` | Core Module | 0 | `Target features: none`、観測機能 `bulk-memory` と `simd128`、メモリ1件、診断なし |
| `05-core-rust-wasip1` | Core Module | 0 | `producers` に `rustc` と `clang`、`target_features` 9件、観測機能2件、`_start`、診断なし |
| `06-core-rust-wasip1-threads` | Core Module | 0 | `producers`、`+atomics` 宣言と観測、`shared` メモリ、`_start` と `start` セクションと `wasi_thread_start`、診断なし |
| `07-component-single-canonical` | Component | 0 | 各モジュールのメモリと `cabi_realloc`、診断なし |
| `08-component-nested-multi-inst` | Component | 0 | ネストComponentと2回インスタンス化、診断なし |
| `09-component-p1-adapter` | Component | 0 | アダプタの `wit-component:adapter` メタデータ、ユーザーモジュールの `_start`、診断なし |
| `10-component-rust-wasip2` | Component | 0 | ルートとCoreモジュールの `producers`、`target_features` 9件、観測機能2件、診断なし |
| `11-component-rust-wasip3` | Component | 0 | `producers`、`target_features` 9件、`__indirect_function_table` と `start` セクション、診断なし |
| `12-component-wac-composed` | Component | 0 | 2つのネストComponent配線と `internal` および `host` 境界区別、診断なし |
| `13-diag-cabi-contract` | Component | 0 | `ABI001` エラー1件、`ABI002` 警告1件、`ABI003` 警告1件 |
| `14-diag-wasi-version-skew` | Component | 0 | `WASI001` 警告1件 |
| `15-diag-lowlevel-mismatch` | Component | 0 | `FEAT001` エラー1件、`MEM002` 警告1件 |
| `16-diag-p1-adapter-anomalies` | Component | 0 | `ADAPT001` 警告1件、`ADAPT002` 警告3件 |
| `17-invalid-bad-magic` | 不正入力 | 3 | `invalid_magic` エラー返却、パニックなし |
| `18-invalid-truncated-component` | 不正入力 | 3 | `unexpected_eof` エラー返却、パニックなし |

## 低レベルABI・ツールチェーンメタデータ・観測機能の実行結果

フェーズ3ではカスタムセクション由来の `producers` と `target_features`、実命令およびモジュール構造由来の `observed_features`、そしてメモリ・スタック関連シンボル・ライフサイクルの構造化解析を追加しました。以下では代表的な5つのフィクスチャに対する実測出力を示します。

### 03-core-reactor-lowlevel の詳細表示とセクションサマリ

`03-core-reactor-lowlevel` に `--verbose` を指定すると、`producers`、`Target features`、`Observed features`、2つのリニアメモリ、カテゴリ付きの低レベルシンボル一覧、ライフサイクル情報、およびセクションサマリが展開されます。`memory32` と `memory64` の初期ページ数と上限ページ数、さらに `__stack_pointer` や `cabi_realloc` の型シグネチャも出力されます。

```sh
wasm-abi-ls .tmp/fixtures/03-core-reactor-lowlevel/module.wasm --verbose --color never
```

```text
Core Module (437 bytes) [memory64, multi-memory]
└── module[0] "reactor_lowlevel" (437 bytes)
    ABI: canonical-abi  exec: reactor  [memory64, multi-memory]
    Summary: 0 imports, 9 exports, 10 sections, name-section
    Producers:
      - language: WAT=1.0
      - processed-by: wasm-abi-ls-fixture=0.1.0
    Target features: +simd128, +bulk-memory, +memory64, +multi-memory, -atomics
    Observed features: bulk-memory, memory64, multi-memory, mutable-globals, simd128
    Memory (2):
      - mem[0] memory32 1..4 (defined, export: memory)
      - mem[1] memory64 1..2 (defined, export: memory64)
    Low-level symbols (5):
      - [indirect-table] export table __indirect_function_table : table 4 funcref
      - [stack] export global __stack_pointer : global (mut i32)
      - [stack] export global __data_end : global i32
      - [stack] export global __heap_base : global i32
      - [allocator] export func cabi_realloc : (i32, i32, i32, i32) -> i32
    Lifecycle: _initialize, indirect-table (4.. funcref)
    ABI evidence:
      - [canonical-abi] cabi_realloc (exports Canonical ABI realloc)
    Exports (9):
      - memory memory : memory 1 4
      - memory memory64 : memory memory64 1 2
      - table __indirect_function_table : table 4 funcref
      - global __stack_pointer : global (mut i32)
      - global __data_end : global i32
      - global __heap_base : global i32
      - func _initialize : ()
      - func cabi_realloc : (i32, i32, i32, i32) -> i32
      - func simd_zero : () -> v128
    Section summary (10 sections, 408 bytes total):
      - type: 16 bytes
      - function: 4 bytes
      - table: 4 bytes
      - memory: 7 bytes
      - global: 20 bytes
      - export: 135 bytes
      - code: 40 bytes
      - custom:name: 41 bytes
      - custom:producers: 69 bytes
      - custom:target_features: 72 bytes
```

同じフィクスチャに `--section-summary` のみを指定すると、全importおよびexportの展開を省いたままセクション別のバイト数と合計サイズを確認できます。

```sh
wasm-abi-ls .tmp/fixtures/03-core-reactor-lowlevel/module.wasm --section-summary --color never
```

```text
Core Module (437 bytes) [memory64, multi-memory]
└── module[0] "reactor_lowlevel" (437 bytes)
    ABI: canonical-abi  exec: reactor  [memory64, multi-memory]
    Summary: 0 imports, 9 exports, 10 sections, name-section
    Producers:
      - language: WAT=1.0
      - processed-by: wasm-abi-ls-fixture=0.1.0
    Target features: +simd128, +bulk-memory, +memory64, +multi-memory, -atomics
    Observed features: bulk-memory, memory64, multi-memory, mutable-globals, simd128
    Memory (2):
      - mem[0] memory32 1..4 (defined, export: memory)
      - mem[1] memory64 1..2 (defined, export: memory64)
    Low-level symbols: __indirect_function_table, __stack_pointer, __data_end, __heap_base, cabi_realloc
    Lifecycle: _initialize, indirect-table (4.. funcref)
    Section summary (10 sections, 408 bytes total):
      - type: 16 bytes
      - function: 4 bytes
      - table: 4 bytes
      - memory: 7 bytes
      - global: 20 bytes
      - export: 135 bytes
      - code: 40 bytes
      - custom:name: 41 bytes
      - custom:producers: 69 bytes
      - custom:target_features: 72 bytes
```

### 04-core-stripped-features の宣言不在と実命令観測の分離

`04-core-stripped-features` はカスタムセクションをすべて削除したCoreモジュールです。宣言値である `Target features` は `none` と表示されます。一方、命令列から解析した `Observed features` には `bulk-memory` と `simd128` が独立して出力されます。

```sh
wasm-abi-ls .tmp/fixtures/04-core-stripped-features/module.wasm --color never
```

```text
Core Module (85 bytes)
└── module[0] (85 bytes)
    ABI: custom-core  exec: library
    Summary: 0 imports, 2 exports, 5 sections
    Target features: none
    Observed features: bulk-memory, simd128
    Memory (1): mem[0] memory32 1.. (defined, export: memory)
```

### 06-core-rust-wasip1-threads のメタデータと共有メモリ

Rustの `wasm32-wasip1-threads` 実ビルドである `06-core-rust-wasip1-threads` では `producers` に `C11`、`Rust`、`clang`、`rustc` が記録されます。`Target features` の `+atomics` に加え、`Observed features` でも `atomics` を観測しています。リニアメモリは `env::memory` からimportされre-exportされる `shared` メモリです。ライフサイクル行には `_start`、`start` セクション、および `wasi_thread_start` が並びます。

```sh
wasm-abi-ls .tmp/fixtures/06-core-rust-wasip1-threads/module.wasm --color never
```

```text
Core Module (2250084 bytes) [shared-memory]
└── module[0] "module.wasm" (2250084 bytes)
    ABI: wasi-preview1  exec: command, start-section  [shared-memory]
    Summary: 7 imports, 4 exports, 21 sections, name-section
    Producers:
      - language: C11, Rust
      - processed-by: clang=23.1.0-wasi-sdk (https://github.com/llvm/llvm-project 895aa2c896ada719451be2e3673c83da8ddf1141), rustc=1.100.1 (20ddd0171 2026-11-25)
    Target features: +atomics, +bulk-memory, +bulk-memory-opt, +call-indirect-overlong, +extended-const, +multivalue, +mutable-globals, +nontrapping-fptoint, +reference-types, +sign-ext
    Observed features: atomics, bulk-memory, sign-ext
    Memory (1): mem[0] memory32 shared 17..16384 (imported env::memory, export: memory)
    Lifecycle: _start, start(func[8]), wasi_thread_start
```

### 10-component-rust-wasip2 と 11-component-rust-wasip3 の診断クリーン確認

実ビルドのWASI 0.2コンポーネントとWASI 0.3コンポーネントでは、ルートComponentの `wit-component` とCoreモジュール内の `clang`、`rustc`、`wit-bindgen-rust`、`wit-bindgen-c` の各 `producers` が抽出されます。`11-component-rust-wasip3` では `__indirect_function_table` と `start` セクションも低レベルABI情報として検出されます。これらのメタデータと低レベルABI項目は標準実行とJSON出力で確認しました。以下では `--diagnostics` を実行し、両コンポーネントで誤検知が発生せず `Diagnostics: none` となる結果を示します。

```sh
wasm-abi-ls .tmp/fixtures/10-component-rust-wasip2/component.wasm --diagnostics --color never
```

```text
Component (2836083 bytes, 3 core modules, 1 nested component)
Diagnostics: none
```

```sh
wasm-abi-ls .tmp/fixtures/11-component-rust-wasip3/component.wasm --diagnostics --color never
```

```text
Component (2972573 bytes, 3 core modules, 1 nested component)
Diagnostics: none
```

## ABI不整合診断エンジンの実行結果

フェーズ3の診断エンジンは `wasm-tools validate --features all` を通過する妥当なバイナリに対して、ABI契約違反や不整合を9種類の診断コードで検出します。ここでは4つの診断異常系フィクスチャに対する実測出力を示します。

なお、同一Component内で `memory32` と `memory64` が混在する場合に発火する `MEM001` は、`.tmp/fixtures` 配下の独立フィクスチャには含まれていません。`MEM001` の検出動作は `wasm-abi-core/src/diagnostics.rs` のユニットテストと `wasm-abi-ls/tests/e2e_scenarios.rs` のE2Eシナリオテストにおいて、妥当な合成Component Wasmを用いて検証済みです。

### 13-diag-cabi-contract の標準表示・診断特化・警告絞り込み

`13-diag-cabi-contract` ではCanonical ABI契約違反3件が検出されます。内訳は引数不足の `cabi_realloc` を指摘する `ABI001` の `error`、`utf8` と `utf16` の文字列エンコーディング混在を示す `ABI002` の `warning`、および参照されない `cabi_post_orphan` を示す `ABI003` の `warning` です。標準表示ではモジュールツリーの下部に診断一覧が付加されます。

```sh
wasm-abi-ls .tmp/fixtures/13-diag-cabi-contract/component.wasm --color never
```

```text
Component (529 bytes, 2 core modules) [1 error, 2 warnings]
root (529 bytes, 2 exports)
├── module[0] "utf8_bad_realloc" (169 bytes) [role: user]
│   ABI: canonical-abi  exec: library
│   Summary: 0 imports, 5 exports, 6 sections, name-section
│   Memory (1): mem[0] memory32 1.. (defined, export: memory)
│   Low-level symbols: cabi_realloc
│   Canonical ABI:
│     - lift (func=module[0]::hello_utf8, encoding=utf8, memory=module[0]::memory, realloc=module[0]::real_realloc)
└── module[1] "utf16_mod" (107 bytes) [role: user]
    ABI: canonical-abi  exec: library
    Summary: 0 imports, 3 exports, 6 sections, name-section
    Memory (1): mem[0] memory32 1.. (defined, export: memory)
    Low-level symbols: cabi_realloc
    Canonical ABI:
      - lift (func=module[1]::hello_utf16, encoding=utf16, memory=module[1]::memory, realloc=module[1]::cabi_realloc)

Diagnostics (3: 1 error, 2 warnings):
  - [error] ABI001 (module[0]): exported `cabi_realloc` has invalid signature (i32, i32) -> i32; expected (i32, i32, i32, i32) -> i32
      evidence: export: module[0]::cabi_realloc
      evidence: actual: (i32, i32) -> i32
      evidence: expected: (i32, i32, i32, i32) -> i32
  - [warning] ABI002 (root): mixed canonical ABI string encodings within component: utf8, utf16
      evidence: encoding utf8: root canon lift[0] (module[0])
      evidence: encoding utf16: root canon lift[1] (module[1])
  - [warning] ABI003 (module[0]): orphan `cabi_post_orphan` export is not referenced by any `canon lift` post-return option
      evidence: export: module[0]::cabi_post_orphan
```

`--diagnostics` を指定すると、モジュールツリーを省略してヘッダと診断一覧のみを表示します。診断は `error`、`warning` の重大度順かつ診断コード順に整列されます。

```sh
wasm-abi-ls .tmp/fixtures/13-diag-cabi-contract/component.wasm --diagnostics --color never
```

```text
Component (529 bytes, 2 core modules) [1 error, 2 warnings]
Diagnostics (3: 1 error, 2 warnings):
  - [error] ABI001 (module[0]): exported `cabi_realloc` has invalid signature (i32, i32) -> i32; expected (i32, i32, i32, i32) -> i32
      evidence: export: module[0]::cabi_realloc
      evidence: actual: (i32, i32) -> i32
      evidence: expected: (i32, i32, i32, i32) -> i32
  - [warning] ABI002 (root): mixed canonical ABI string encodings within component: utf8, utf16
      evidence: encoding utf8: root canon lift[0] (module[0])
      evidence: encoding utf16: root canon lift[1] (module[1])
  - [warning] ABI003 (module[0]): orphan `cabi_post_orphan` export is not referenced by any `canon lift` post-return option
      evidence: export: module[0]::cabi_post_orphan
```

`--only-warnings` を併用すると、`info` 重大度の診断を除外して `warning` と `error` のみを残します。`13-diag-cabi-contract` は `error` 1件と `warning` 2件のみを含むため、3件すべてが出力対象です。あわせて出力には `Filter: only-warnings` 行が付与されます。`info` 重大度を実際に除外して件数を再集計する挙動は `wasm-abi-ls` のユニットテストで検証済みです。

```sh
wasm-abi-ls .tmp/fixtures/13-diag-cabi-contract/component.wasm --diagnostics --only-warnings --color never
```

```text
Component (529 bytes, 2 core modules) [1 error, 2 warnings]
Filter: only-warnings, showing 2 of 2 core modules
Diagnostics (3: 1 error, 2 warnings):
  - [error] ABI001 (module[0]): exported `cabi_realloc` has invalid signature (i32, i32) -> i32; expected (i32, i32, i32, i32) -> i32
      evidence: export: module[0]::cabi_realloc
      evidence: actual: (i32, i32) -> i32
      evidence: expected: (i32, i32, i32, i32) -> i32
  - [warning] ABI002 (root): mixed canonical ABI string encodings within component: utf8, utf16
      evidence: encoding utf8: root canon lift[0] (module[0])
      evidence: encoding utf16: root canon lift[1] (module[1])
  - [warning] ABI003 (module[0]): orphan `cabi_post_orphan` export is not referenced by any `canon lift` post-return option
      evidence: export: module[0]::cabi_post_orphan
```

### 14-diag-wasi-version-skew の実行結果

`14-diag-wasi-version-skew` では同一パッケージ `wasi:io` に対して `0.2.0` と `0.2.2` が混在している状態を `WASI001` 警告として検出します。標準表示と `--diagnostics` 表示の結果は次のとおりです。

```sh
wasm-abi-ls .tmp/fixtures/14-diag-wasi-version-skew/component.wasm --color never
```

```text
Component (622 bytes, 2 core modules) [1 warning]
root (622 bytes, 2 imports, 2 exports)
│ WIT interfaces (2):
│   - import [host] wasi:io/streams@0.2.0
│   - import [host] wasi:io/streams@0.2.2
├── module[0] "mod_a" (101 bytes) [role: user]
│   ABI: canonical-abi  exec: library
│   Summary: 1 import, 1 export, 6 sections, name-section
│   WIT:
│     - import [host] wasi:io/streams@0.2.0 (via lower) [write]
│   Canonical ABI:
│     - lower (component-func=0)
│     - lift (func=module[0]::run_a)
└── module[1] "mod_b" (101 bytes) [role: user]
    ABI: canonical-abi  exec: library
    Summary: 1 import, 1 export, 6 sections, name-section
    WIT:
      - import [host] wasi:io/streams@0.2.2 (via lower) [write]
    Canonical ABI:
      - lower (component-func=1)
      - lift (func=module[1]::run_b)

Diagnostics (1: 1 warning):
  - [warning] WASI001 (root): multiple semver versions of WASI package `wasi:io` are mixed: 0.2.0, 0.2.2
      evidence: @0.2.0: wasi:io/streams@0.2.0
      evidence: @0.2.2: wasi:io/streams@0.2.2
```

```sh
wasm-abi-ls .tmp/fixtures/14-diag-wasi-version-skew/component.wasm --diagnostics --color never
```

```text
Component (622 bytes, 2 core modules) [1 warning]
Diagnostics (1: 1 warning):
  - [warning] WASI001 (root): multiple semver versions of WASI package `wasi:io` are mixed: 0.2.0, 0.2.2
      evidence: @0.2.0: wasi:io/streams@0.2.0
      evidence: @0.2.2: wasi:io/streams@0.2.2
```

### 15-diag-lowlevel-mismatch の実行結果

`15-diag-lowlevel-mismatch` で検出される低レベル不整合は2種類です。`FEAT001` は `module[1]` の `-simd128` 禁止宣言と観測された `simd128` 命令の衝突を `error` として報告します。`MEM002` は `module[0]` の非 `shared` メモリと `module[1]` の `shared` メモリの混在を `warning` として報告します。

```sh
wasm-abi-ls .tmp/fixtures/15-diag-lowlevel-mismatch/component.wasm --color never
```

```text
Component (379 bytes, 2 core modules) [shared-memory] [1 error, 1 warning]
root (379 bytes, 2 exports)
├── module[0] "mod_unshared" (74 bytes) [role: user]
│   ABI: custom-core  exec: library
│   Summary: 0 imports, 2 exports, 6 sections, name-section
│   Memory (1): mem[0] memory32 1..4 (defined, export: memory)
│   Canonical ABI:
│     - lift (func=module[0]::ping)
└── module[1] "mod_shared_simd" (136 bytes) [role: user]
    ABI: custom-core  exec: library  [shared-memory]
    Summary: 0 imports, 2 exports, 7 sections, name-section
    Target features: -simd128, +atomics
    Observed features: atomics, simd128
    Memory (1): mem[0] memory32 shared 1..4 (defined, export: memory)
    Canonical ABI:
      - lift (func=module[1]::simd_op)

Diagnostics (2: 1 error, 1 warning):
  - [error] FEAT001 (module[1]): target_features declares `-simd128` (disallowed), but `simd128` usage was observed in module
      evidence: declared: -simd128
      evidence: observed: simd128
  - [warning] MEM002 (root): both non-shared and shared linear memories are mixed within component
      evidence: non-shared: module[0]
      evidence: shared: module[1]
```

```sh
wasm-abi-ls .tmp/fixtures/15-diag-lowlevel-mismatch/component.wasm --diagnostics --color never
```

```text
Component (379 bytes, 2 core modules) [shared-memory] [1 error, 1 warning]
Diagnostics (2: 1 error, 1 warning):
  - [error] FEAT001 (module[1]): target_features declares `-simd128` (disallowed), but `simd128` usage was observed in module
      evidence: declared: -simd128
      evidence: observed: simd128
  - [warning] MEM002 (root): both non-shared and shared linear memories are mixed within component
      evidence: non-shared: module[0]
      evidence: shared: module[1]
```

### 16-diag-p1-adapter-anomalies の実行結果

`16-diag-p1-adapter-anomalies` で検出されるPreview 1アダプタ関連の警告は4件です。`ADAPT001` はComponent境界へ露出した未アダプトの `wasi-snapshot-preview1` importを指摘します。`ADAPT002` は配線されていない2つの未使用アダプタモジュールと、同一Componentスコープ内での重複配置をそれぞれ警告します。

```sh
wasm-abi-ls .tmp/fixtures/16-diag-p1-adapter-anomalies/component.wasm --color never
```

```text
Component (665 bytes, 3 core modules) [4 warnings]
root (665 bytes, 1 import, 1 export)
│ WIT interfaces (1):
│   - import [host] wasi-snapshot-preview1
├── module[0] "user" (107 bytes) [role: user]
│   ABI: wasi-preview1  exec: library
│   Summary: 1 import, 1 export, 6 sections, name-section
│   WIT:
│     - import [host] wasi-snapshot-preview1 (via lower) [fd-write]
│   Canonical ABI:
│     - lower (component-func=0)
│     - lift (func=module[0]::run)
├── module[1] "adapter_unused_1" (123 bytes) [role: adapter]
│   ABI: custom-core  exec: library
│   Summary: 0 imports, 1 export, 6 sections, name-section
│   Producers:
│     - processed-by: wit-component:adapter=0.1.0
└── module[2] "adapter_unused_2" (123 bytes) [role: adapter]
    ABI: custom-core  exec: library
    Summary: 0 imports, 1 export, 6 sections, name-section
    Producers:
      - processed-by: wit-component:adapter=0.1.0

Diagnostics (4: 4 warnings):
  - [warning] ADAPT001 (root): unadapted WASI Preview 1 interface `wasi-snapshot-preview1` is exposed as a component import
      evidence: component import: wasi-snapshot-preview1
  - [warning] ADAPT002 (module[1]): WASI Preview 1 adapter module `module[1]` is unused (not wired as a CoreModuleExport provider)
      evidence: unused adapter: module[1]
  - [warning] ADAPT002 (module[2]): WASI Preview 1 adapter module `module[2]` is unused (not wired as a CoreModuleExport provider)
      evidence: unused adapter: module[2]
  - [warning] ADAPT002 (root): duplicate WASI Preview 1 adapter modules (2) present in component scope
      evidence: adapter: module[1]
      evidence: adapter: module[2]
```

```sh
wasm-abi-ls .tmp/fixtures/16-diag-p1-adapter-anomalies/component.wasm --diagnostics --color never
```

```text
Component (665 bytes, 3 core modules) [4 warnings]
Diagnostics (4: 4 warnings):
  - [warning] ADAPT001 (root): unadapted WASI Preview 1 interface `wasi-snapshot-preview1` is exposed as a component import
      evidence: component import: wasi-snapshot-preview1
  - [warning] ADAPT002 (module[1]): WASI Preview 1 adapter module `module[1]` is unused (not wired as a CoreModuleExport provider)
      evidence: unused adapter: module[1]
  - [warning] ADAPT002 (module[2]): WASI Preview 1 adapter module `module[2]` is unused (not wired as a CoreModuleExport provider)
      evidence: unused adapter: module[2]
  - [warning] ADAPT002 (root): duplicate WASI Preview 1 adapter modules (2) present in component scope
      evidence: adapter: module[1]
      evidence: adapter: module[2]
```

## 新規CLIフィルタオプションと色抑止の実行結果

フェーズ3では以下の4つのCLIオプションと、非TTY環境および `NO_COLOR` 環境変数によるANSI色抑止を追加しました。

- `--abi`
- `--section-summary`
- `--diagnostics`
- `--only-warnings`

`--diagnostics` と `--only-warnings` の出力例は前節の `13-diag-cabi-contract` で示しました。以下では `--abi`、`--section-summary`、未一致時の終了コード `4`、および色抑止の検証結果を示します。

### --abi によるモジュール絞り込みと診断剪定

`--abi wasi-preview1` を `09-component-p1-adapter` に適用すると、4つのCoreモジュールのうち `wasi-preview1` プロファイルを持つ `user_app` のみが抽出されます。

```sh
wasm-abi-ls .tmp/fixtures/09-component-p1-adapter/component.wasm --abi wasi-preview1 --color never
```

```text
Component (1007 bytes, 1 core module)
Filter: abi=wasi-preview1, showing 1 of 4 core modules
root (1007 bytes, 1 import, 1 export)
│ WIT interfaces (1):
│   - import [host] wasi:cli/stdout@0.2.0
│ Logical WIT relations (1):
│   - module[2] --(via adapter module[1] -> shim module[0])--> import wasi:cli/stdout@0.2.0#write-via-stream [from wasi_snapshot_preview1::fd_write]
└── module[2] "user_app" (138 bytes) [role: user]
    ABI: wasi-preview1  exec: command
    Summary: 1 import, 2 exports, 7 sections, name-section
    Memory (1): mem[0] memory32 1.. (defined, export: memory)
    Lifecycle: _start
    WIT:
      - import [host] wasi:cli/stdout@0.2.0 (via logical-via-adapter) [write-via-stream]
    Canonical ABI:
      - lift (func=module[2]::_start)
```

同じオプションを `16-diag-p1-adapter-anomalies` に適用すると、対象モジュールは `module[0]` のみになります。除外された `module[1]` と `module[2]` にスコープが限定される `ADAPT002` 警告2件もあわせて剪定され、`root` スコープの警告2件のみが残ります。

```sh
wasm-abi-ls .tmp/fixtures/16-diag-p1-adapter-anomalies/component.wasm --abi wasi-preview1 --color never
```

```text
Component (665 bytes, 1 core module) [2 warnings]
Filter: abi=wasi-preview1, showing 1 of 3 core modules
root (665 bytes, 1 import, 1 export)
│ WIT interfaces (1):
│   - import [host] wasi-snapshot-preview1
└── module[0] "user" (107 bytes) [role: user]
    ABI: wasi-preview1  exec: library
    Summary: 1 import, 1 export, 6 sections, name-section
    WIT:
      - import [host] wasi-snapshot-preview1 (via lower) [fd-write]
    Canonical ABI:
      - lower (component-func=0)
      - lift (func=module[0]::run)

Diagnostics (2: 2 warnings):
  - [warning] ADAPT001 (root): unadapted WASI Preview 1 interface `wasi-snapshot-preview1` is exposed as a component import
      evidence: component import: wasi-snapshot-preview1
  - [warning] ADAPT002 (root): duplicate WASI Preview 1 adapter modules (2) present in component scope
      evidence: adapter: module[1]
      evidence: adapter: module[2]
```

### --section-summary の単独利用

`--section-summary` は `--verbose` を付けずにセクション種別ごとのサイズと合計を表示します。`04-core-stripped-features` のようにカスタムセクションを含まないバイナリでは、5つの標準セクションの内訳のみが出力されます。

```sh
wasm-abi-ls .tmp/fixtures/04-core-stripped-features/module.wasm --section-summary --color never
```

```text
Core Module (85 bytes)
└── module[0] (85 bytes)
    ABI: custom-core  exec: library
    Summary: 0 imports, 2 exports, 5 sections
    Target features: none
    Observed features: bulk-memory, simd128
    Memory (1): mem[0] memory32 1.. (defined, export: memory)
    Section summary (5 sections, 67 bytes total):
      - type: 5 bytes
      - function: 2 bytes
      - memory: 3 bytes
      - export: 26 bytes
      - code: 31 bytes
```

### 未一致の --abi フィルタと終了コード 4

`--abi` に該当するモジュールが1件も存在しない場合は、終了コード `4` と標準エラー出力のメッセージを返します。

```sh
wasm-abi-ls .tmp/fixtures/01-core-all-entities/module.wasm --abi wasi-preview1 --color never
```

```text
error: no modules matched filter (--abi 'wasi-preview1')
```

### 非TTYおよび NO_COLOR=1 におけるANSI色抑止

標準の `--color auto` は標準出力が非TTYのパイプ先である場合や、`NO_COLOR=1` が設定されている場合にANSIエスケープシーケンスを出力しません。`13-diag-cabi-contract` をパイプ経由で実行し、出力に含まれるESCバイト `0x1b` の件数を計測した結果は次の表のとおりです。

| 実行条件 | 終了コード | 検出されたESCバイト数 |
| --- | --- | --- |
| `--diagnostics` のみでパイプ出力 | 0 | 0 |
| `NO_COLOR=1` 指定かつ `--diagnostics` でパイプ出力 | 0 | 0 |
| `--diagnostics --color always` でパイプ出力 | 0 | 36 |

検証に使用した計測コマンドは次のとおりです。

```sh
wasm-abi-ls .tmp/fixtures/13-diag-cabi-contract/component.wasm --diagnostics | python3 -c "import sys; s=sys.stdin.read(); print('ESC count:', s.count('\x1b'))"
NO_COLOR=1 wasm-abi-ls .tmp/fixtures/13-diag-cabi-contract/component.wasm --diagnostics | python3 -c "import sys; s=sys.stdin.read(); print('ESC count:', s.count('\x1b'))"
wasm-abi-ls .tmp/fixtures/13-diag-cabi-contract/component.wasm --diagnostics --color always | python3 -c "import sys; s=sys.stdin.read(); print('ESC count:', s.count('\x1b'))"
```

## JSON出力の例

フェーズ3ではJSON出力に `diagnostics`、`low_level_abi`、`declared_target_features`、`observed_features`、およびサマリ内の診断件数フィールドを追加しました。以下では診断特化JSON、strip済みCoreモジュールの完全JSON、および宣言済み機能を含む `core_module` の抜粋を示します。

### 13-diag-cabi-contract の診断特化JSON出力

`--diagnostics --format json` を指定すると、ツリー本体を省いたうえで `summary` の診断件数と `diagnostics` 配列を返します。

```sh
wasm-abi-ls .tmp/fixtures/13-diag-cabi-contract/component.wasm --diagnostics --format json
```

```json
{
  "schema_version": "1.0",
  "input_kind": "component",
  "file_size": 529,
  "summary": {
    "core_module_count": 2,
    "nested_component_count": 0,
    "has_multi_instantiation": false,
    "has_shared_memory": false,
    "has_memory64": false,
    "has_multi_memory": false,
    "diagnostic_count": 3,
    "error_count": 1,
    "warning_count": 2,
    "info_count": 0
  },
  "diagnostics": [
    {
      "code": "ABI001",
      "severity": "error",
      "scope": "module[0]",
      "message": "exported `cabi_realloc` has invalid signature (i32, i32) -> i32; expected (i32, i32, i32, i32) -> i32",
      "evidence": [
        "export: module[0]::cabi_realloc",
        "actual: (i32, i32) -> i32",
        "expected: (i32, i32, i32, i32) -> i32"
      ]
    },
    {
      "code": "ABI002",
      "severity": "warning",
      "scope": "root",
      "message": "mixed canonical ABI string encodings within component: utf8, utf16",
      "evidence": [
        "encoding utf8: root canon lift[0] (module[0])",
        "encoding utf16: root canon lift[1] (module[1])"
      ]
    },
    {
      "code": "ABI003",
      "severity": "warning",
      "scope": "module[0]",
      "message": "orphan `cabi_post_orphan` export is not referenced by any `canon lift` post-return option",
      "evidence": [
        "export: module[0]::cabi_post_orphan"
      ]
    }
  ]
}
```

### 04-core-stripped-features の完全JSON出力

`04-core-stripped-features` に `--format json` を指定すると、`observed_features`、`low_level_abi`、および空の `diagnostics` 配列が出力されます。`declared_target_features` は空の場合にシリアライズを省略する仕様です。そのため、strip済みのこのモジュールではキー自体が出力されません。

```sh
wasm-abi-ls .tmp/fixtures/04-core-stripped-features/module.wasm --format json
```

```json
{
  "schema_version": "1.0",
  "input_kind": "core-module",
  "file_size": 85,
  "summary": {
    "core_module_count": 1,
    "nested_component_count": 0,
    "has_multi_instantiation": false,
    "has_shared_memory": false,
    "has_memory64": false,
    "has_multi_memory": false,
    "diagnostic_count": 0,
    "error_count": 0,
    "warning_count": 0,
    "info_count": 0
  },
  "core_module": {
    "path": "module[0]",
    "index": 0,
    "offset": 0,
    "byte_size": 85,
    "sections": [
      {
        "name": "type",
        "offset": 10,
        "byte_size": 5
      },
      {
        "name": "function",
        "offset": 17,
        "byte_size": 2
      },
      {
        "name": "memory",
        "offset": 21,
        "byte_size": 3
      },
      {
        "name": "export",
        "offset": 26,
        "byte_size": 26
      },
      {
        "name": "code",
        "offset": 54,
        "byte_size": 31
      }
    ],
    "types": [
      {
        "index": 0,
        "kind": {
          "kind": "func",
          "params": [],
          "results": [
            "v128"
          ]
        },
        "display": "() -> v128"
      }
    ],
    "has_rec_group": false,
    "has_name_section": false,
    "has_start_section": false,
    "function_names": {},
    "defined_function_count": 1,
    "memories": [
      {
        "initial": 1,
        "memory64": false,
        "shared": false
      }
    ],
    "tables": [],
    "globals": [],
    "has_shared_memory": false,
    "has_memory64": false,
    "has_multi_memory": false,
    "imports": [],
    "exports": [
      {
        "name": "memory",
        "kind": "memory",
        "index": 0,
        "signature": {
          "kind": "memory",
          "initial": 1,
          "memory64": false,
          "shared": false
        }
      },
      {
        "name": "fill_and_simd",
        "kind": "func",
        "index": 0,
        "signature": {
          "kind": "func",
          "type_index": 0,
          "params": [],
          "results": [
            "v128"
          ]
        }
      }
    ],
    "producers": [],
    "observed_features": [
      "bulk-memory",
      "simd128"
    ],
    "abi_profiles": [
      "custom-core"
    ],
    "abi_evidence": [],
    "execution_models": [
      "library"
    ],
    "wit_interfaces": [],
    "canonical_ops": [],
    "low_level_abi": {
      "memory": {
        "count": 1,
        "memories": [
          {
            "index": 0,
            "origin": "defined",
            "exported_names": [
              "memory"
            ],
            "signature": {
              "initial": 1,
              "memory64": false,
              "shared": false
            }
          }
        ],
        "has_memory32": true,
        "has_memory64": false,
        "has_shared_memory": false,
        "has_multi_memory": false
      },
      "stack_allocator": {
        "symbols": []
      },
      "lifecycle": {
        "execution_models": [
          "library"
        ],
        "has_start_section": false,
        "has_command_entry": false,
        "has_reactor_init": false,
        "has_ctors": false,
        "has_dtors": false,
        "has_thread_start": false,
        "has_indirect_function_table": false
      }
    }
  },
  "diagnostics": []
}
```

### 03-core-reactor-lowlevel の宣言機能と低レベルABIフィールドの抜粋

`target_features` セクションを持つモジュールでは `core_module` 配下に `declared_target_features` が出力されます。以下は `03-core-reactor-lowlevel` の `--format json` 出力から `producers`、`declared_target_features`、`observed_features`、および `low_level_abi` の抜粋です。

```sh
wasm-abi-ls .tmp/fixtures/03-core-reactor-lowlevel/module.wasm --format json | python3 -c "import sys, json; cm=json.load(sys.stdin)['core_module']; print(json.dumps({k: cm[k] for k in ['producers', 'declared_target_features', 'observed_features', 'low_level_abi']}, indent=2))"
```

```json
{
  "producers": [
    {
      "field": "language",
      "entries": [
        {
          "name": "WAT",
          "version": "1.0"
        }
      ]
    },
    {
      "field": "processed-by",
      "entries": [
        {
          "name": "wasm-abi-ls-fixture",
          "version": "0.1.0"
        }
      ]
    }
  ],
  "declared_target_features": [
    {
      "prefix": "used",
      "name": "simd128"
    },
    {
      "prefix": "used",
      "name": "bulk-memory"
    },
    {
      "prefix": "used",
      "name": "memory64"
    },
    {
      "prefix": "used",
      "name": "multi-memory"
    },
    {
      "prefix": "disallowed",
      "name": "atomics"
    }
  ],
  "observed_features": [
    "bulk-memory",
    "memory64",
    "multi-memory",
    "mutable-globals",
    "simd128"
  ],
  "low_level_abi": {
    "memory": {
      "count": 2,
      "memories": [
        {
          "index": 0,
          "origin": "defined",
          "exported_names": [
            "memory"
          ],
          "signature": {
            "initial": 1,
            "maximum": 4,
            "memory64": false,
            "shared": false
          }
        },
        {
          "index": 1,
          "origin": "defined",
          "exported_names": [
            "memory64"
          ],
          "signature": {
            "initial": 1,
            "maximum": 2,
            "memory64": true,
            "shared": false
          }
        }
      ],
      "has_memory32": true,
      "has_memory64": true,
      "has_shared_memory": false,
      "has_multi_memory": true
    },
    "stack_allocator": {
      "symbols": [
        {
          "name": "__indirect_function_table",
          "direction": "export",
          "kind": "table",
          "category": "indirect-table",
          "signature_display": "table 4 funcref",
          "signature": {
            "kind": "table",
            "element_type": "funcref",
            "initial": 4,
            "table64": false,
            "shared": false
          }
        },
        {
          "name": "__stack_pointer",
          "direction": "export",
          "kind": "global",
          "category": "stack",
          "signature_display": "global (mut i32)",
          "signature": {
            "kind": "global",
            "value_type": "i32",
            "mutable": true,
            "shared": false
          }
        },
        {
          "name": "__data_end",
          "direction": "export",
          "kind": "global",
          "category": "stack",
          "signature_display": "global i32",
          "signature": {
            "kind": "global",
            "value_type": "i32",
            "mutable": false,
            "shared": false
          }
        },
        {
          "name": "__heap_base",
          "direction": "export",
          "kind": "global",
          "category": "stack",
          "signature_display": "global i32",
          "signature": {
            "kind": "global",
            "value_type": "i32",
            "mutable": false,
            "shared": false
          }
        },
        {
          "name": "cabi_realloc",
          "direction": "export",
          "kind": "func",
          "category": "allocator",
          "signature_display": "(i32, i32, i32, i32) -> i32",
          "signature": {
            "kind": "func",
            "type_index": 1,
            "params": [
              "i32",
              "i32",
              "i32",
              "i32"
            ],
            "results": [
              "i32"
            ]
          }
        }
      ]
    },
    "lifecycle": {
      "execution_models": [
        "reactor"
      ],
      "has_start_section": false,
      "has_command_entry": false,
      "has_reactor_init": true,
      "has_ctors": false,
      "has_dtors": false,
      "has_thread_start": false,
      "has_indirect_function_table": true,
      "indirect_table": {
        "element_type": "funcref",
        "initial": 4,
        "table64": false,
        "shared": false
      }
    }
  }
}
```

## 制限事項と対象外範囲

この実行結果と現行実装には次の制限事項と対象外範囲があります。

- `MEM001` 専用フィクスチャの未収録
- strip済みバイナリにおける宣言メタデータの復元不可
- ツールチェーン更新に伴う実ビルドフィクスチャの変動
- 特定ランタイム固有の互換性マトリクス判定の対象外
- `info` 重大度診断の現時点での未発火

`MEM001` は `.tmp/fixtures` 配下の独立フィクスチャとしては未収録です。ただし、診断ロジック自体は実装済みです。`wasm-abi-core` のユニットテストと `wasm-abi-ls` のE2Eシナリオテストで妥当な合成Component Wasmを使って動作を検証しています。

`04-core-stripped-features` のようにカスタムセクションを削除したバイナリからは、`producers` や宣言済み `target_features` を復元できません。現行実装では宣言値の欠如を明示します。同時に、命令列やセクション構造から得られる `observed_features` を別フィールドとして出力する設計です。

`05`、`06`、`10`、`11` の実ビルドフィクスチャは手元環境およびCI環境の `rustc`、`clang`、`wit-component` のバージョンに依存します。ツールチェーンの更新により、バイトサイズ、セクション数、補助モジュール数、WASIのパッチバージョン、および `producers` に記録されるバージョン表記が変動する可能性があります。

`wasmtime` など特定ランタイムの各バージョンに対する互換性マトリクス判定は対象外です。本ツールはバイナリ内部の構造、メタデータ、およびABI契約上の不整合を静的に抽出して報告する範囲に責務を限定しています。

現行の9種類の診断ルールはすべて `error` または `warning` として定義されています。実入力から `info` 重大度の診断が発火するケースは現時点ではありません。`--only-warnings` による `info` 除外と件数再集計の動作は、`wasm-abi-ls` のユニットテストで合成データを用いて検証しています。CLI統合テストでは実バイナリに対する `Filter: only-warnings` 表示とJSONの `only_warnings` フラグを確認しています。
