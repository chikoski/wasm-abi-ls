# wasm-abi-ls

`wasm-abi-ls` は WebAssembly Core モジュールおよび WebAssembly Component の ABI 構造を解析する静的解析 CLI ツールです。入力バイナリを実行せずにセクション、型シグネチャ、コンポーネント配線、Canonical ABI 操作、WIT インターフェース、低レベル ABI 規約、および整合性診断を抽出して表示します。出力は人間向けの階層テキスト形式と機械可読な JSON 形式の両方に対応します。

## 主な機能

`wasm-abi-ls` は次の解析機能と出力機能を備えています。

- Core モジュールと Component の自動判別
- Core エンティティの型付きシグネチャ抽出
- ABI プロファイルと実行モデルの分類
- Component 配線グラフと Canonical ABI 操作の解析
- WIT インターフェースとモジュール役割の分類
- `producers` メタデータと機能フラグの分離抽出
- 低レベルバイナリ ABI 規約の抽出
- ABI 契約と互換性の静的診断
- 階層テキスト出力と JSON 出力

入力されたバイナリは先頭ヘッダーから Core モジュールか Component かを自動で判別します。Core モジュールに対しては `func`、`table`、`memory`、`global`、`tag` の 5 種類のエンティティ、再帰型グループ、`name` セクション、および ABI プロファイルを解析します。

Component に対してはネストしたサブ Component を再帰的にたどり、インスタンス化グラフとモジュール間の配線元を解決します。あわせて `canon lift` や `canon lower` をはじめとする Canonical ABI 操作、WIT インターフェースの境界区分、Core モジュールの役割分類、およびアダプタやシムを経由した論理的な WIT 依存関係を抽出します。

カスタムセクションについては `producers` のツールチェーン情報と `target_features` の宣言値を読み取ります。これとは独立して、型定義や命令列から実際に観測された WebAssembly 機能を `observed_features` として記録します。観測対象は `simd128`、`bulk-memory`、`memory64`、`atomics`、`gc`、`exception-handling`、`tail-call` を含む 15 種類の機能です。さらに線形メモリ構成、スタックやアロケータの規約シンボル、ライフサイクル指標をまとめ、9 種類の診断コードで ABI 契約違反や不整合を検査します。

## ビルドとインストール

ビルドには Rust ツールチェーンが必要です。本リポジトリのワークスペースは Rust 2024 エディションを採用しているため、Rust 1.85 以降の `rustc` と `cargo` を用意してください。

リポジトリ直下でリリースバイナリをビルドするには次のコマンドを実行します。

```sh
cargo build --release
```

ビルドが完了すると `target/release/wasm-abi-ls` が生成されます。バイナリをローカルの Cargo インストール先へ配置したい場合は次のコマンドを実行します。

```sh
cargo install --path wasm-abi-ls
```

インストール後は `wasm-abi-ls --version` で動作を確認できます。開発中にソースツリーから直接実行する場合は `cargo run -q -p wasm-abi-ls -- <OPTIONS> <INPUT>` を使用します。

## 使用例と出力例

以下では本リポジトリのフィクスチャバイナリに対する実行コマンドと実際の出力例を示します。各バイナリは開発者ガイドに記載したフィクスチャ生成コマンドで `.tmp/fixtures/` 配下に再現できます。

### Core モジュールの解析

単体の Core モジュールを指定すると、ABI プロファイル、実行モデル、メタデータ、機能フラグ、線形メモリ、低レベルシンボル、ライフサイクル指標が階層テキストで表示されます。

```sh
wasm-abi-ls .tmp/fixtures/03-core-reactor-lowlevel/module.wasm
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
```

この出力では `Target features` 行にカスタムセクションの宣言値が、`Observed features` 行にバイナリ構造と命令列から観測された機能が別々に出力されています。

### Component のフィルタリングと配線表示

WASI Preview 1 アダプタやシムを含む Component では、`--hide-shims` と `--wiring` を組み合わせることで補助シムを隠しつつモジュール間の配線と論理 WIT 関係を確認できます。

```sh
wasm-abi-ls --hide-shims --wiring .tmp/fixtures/09-component-p1-adapter/component.wasm
```

```text
Component (1007 bytes, 2 core modules)
Filter: hidden 2 shims, showing 2 of 4 core modules
root (1007 bytes, 1 import, 1 export)
│ WIT interfaces (1):
│   - import [host] wasi:cli/stdout@0.2.0
│ Logical WIT relations (1):
│   - module[2] --(via adapter module[1] -> shim module[0])--> import wasi:cli/stdout@0.2.0#write-via-stream [from wasi_snapshot_preview1::fd_write]
│ Wiring:
│   instance core_inst[0] = instantiate module[3]
│   instance core_inst[1] = synthetic (1 export)
│   instance core_inst[2] = instantiate module[0]
│   instance core_inst[3] = synthetic (1 export)
│   instance core_inst[4] = instantiate module[1]
│   instance core_inst[5] = synthetic (1 export)
│   instance core_inst[6] = instantiate module[2]
│   comp-instance comp_inst[0] = import wasi:cli/stdout@0.2.0
│   core_inst[4] (module[1]) import env::stdout_write <- core-export core_inst[2] (module[0])::fwd
│   core_inst[6] (module[2]) import wasi_snapshot_preview1::fd_write <- core-export core_inst[4] (module[1])::fd_write
├── module[1] "p1_adapter" (206 bytes) [role: adapter (command)]
│   ABI: canonical-abi  exec: library
│   Summary: 1 import, 3 exports, 8 sections, name-section
│   Producers:
│     - processed-by: wit-component:adapter=0.1.0
│   Memory (1): mem[0] memory32 1.. (defined, export: memory)
│   Low-level symbols: cabi_realloc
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

フィルタが有効な場合はヘッダー直下に `Filter:` 行が表示され、非表示にしたシム数と表示対象のモジュール数が明示されます。

### 診断専用モードの表示

`--diagnostics` を指定すると、モジュールツリーを省略してヘッダー、有効なフィルタ情報、および診断セクションのみを表示します。

```sh
wasm-abi-ls --diagnostics .tmp/fixtures/13-diag-cabi-contract/component.wasm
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

診断が 0 件の場合、`--diagnostics` モードでは `Diagnostics: none` と出力されます。通常表示モードでは診断が 1 件以上あるときのみ末尾に診断セクションが表示されます。

### JSON 形式の出力

`--format json` を指定すると、解析レポート全体を整形済み JSON で標準出力へ出力します。以下はカスタムセクションを持たない strip 済み Core モジュールの出力例です。

```sh
wasm-abi-ls --format json .tmp/fixtures/04-core-stripped-features/module.wasm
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
      { "name": "type", "offset": 10, "byte_size": 5 },
      { "name": "function", "offset": 17, "byte_size": 2 },
      { "name": "memory", "offset": 21, "byte_size": 3 },
      { "name": "export", "offset": 26, "byte_size": 26 },
      { "name": "code", "offset": 54, "byte_size": 31 }
    ],
    "types": [
      {
        "index": 0,
        "kind": { "kind": "func", "params": [], "results": ["v128"] },
        "display": "() -> v128"
      }
    ],
    "has_rec_group": false,
    "has_name_section": false,
    "has_start_section": false,
    "function_names": {},
    "defined_function_count": 1,
    "memories": [
      { "initial": 1, "memory64": false, "shared": false }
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
        "signature": { "kind": "memory", "initial": 1, "memory64": false, "shared": false }
      },
      {
        "name": "fill_and_simd",
        "kind": "func",
        "index": 0,
        "signature": { "kind": "func", "type_index": 0, "params": [], "results": ["v128"] }
      }
    ],
    "producers": [],
    "observed_features": ["bulk-memory", "simd128"],
    "abi_profiles": ["custom-core"],
    "abi_evidence": [],
    "execution_models": ["library"],
    "wit_interfaces": [],
    "canonical_ops": [],
    "low_level_abi": {
      "memory": {
        "count": 1,
        "memories": [
          {
            "index": 0,
            "origin": "defined",
            "exported_names": ["memory"],
            "signature": { "initial": 1, "memory64": false, "shared": false }
          }
        ],
        "has_memory32": true,
        "has_memory64": false,
        "has_shared_memory": false,
        "has_multi_memory": false
      },
      "stack_allocator": { "symbols": [] },
      "lifecycle": {
        "execution_models": ["library"],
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

診断情報のみを JSON で取得したい場合は `--diagnostics --format json` を併用します。

```sh
wasm-abi-ls --diagnostics --format json .tmp/fixtures/13-diag-cabi-contract/component.wasm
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

上記の JSON 出力例は標準出力の内容と同一のキー構造です。可読性のため、一部の配列要素とオブジェクトの改行のみ詰めています。

## CLI オプション

コマンド構文は `wasm-abi-ls [OPTIONS] <INPUT>` です。`<INPUT>` には解析対象の WebAssembly Core モジュールまたは Component のファイルパスを指定します。

| オプション | 引数と既定値 | 説明 |
| --- | --- | --- |
| `--format` | `text` または `json`、既定値 `text` | 出力形式を選択します |
| `-v`, `--verbose` | なし | Core モジュールの全 import・export シグネチャ、ABI 根拠、役割根拠、低レベルシンボル詳細、セクション一覧に加え、Component の `WIT interfaces` 項目シグネチャ、`Component imports`、`Component exports`、`Canonical ops` を展開します |
| `--module` | `<SELECTOR>` | インデックス `0`、パス `component[0]/module[1]`、またはモジュール名で Core モジュールを絞り込みます |
| `--color` | `auto`、`always`、`never`、既定値 `auto` | テキスト出力時の ANSI カラー制御を指定します |
| `--hide-shims` | なし | 役割が `shim` と判定されたシムおよびトランポリンモジュールを非表示にします |
| `--hide-adapters` | なし | 役割が `adapter` と判定された WASI Preview 1 アダプタモジュールを非表示にします |
| `--wiring` | なし | Component 内のインスタンス定義とモジュール間の配線元・配線先を展開します |
| `--interface` | `<NAME>` | 指定した WIT または WASI インターフェース名に前方一致または部分一致するモジュールへ絞り込みます |
| `--diagnostics` | なし | ヘッダー、有効なフィルタ情報、診断セクションのみを表示する診断専用モードにします |
| `--only-warnings` | なし | 診断出力を `warning` と `error` に限定し、`info` 重大度を除外します |
| `--abi` | `<PROFILE>` | 指定した ABI プロファイルを持つ Core モジュールへ絞り込みます |
| `--section-summary` | なし | `-v` を付けずにセクション名、バイトサイズ、合計サイズを表示します |
| `-h`, `--help` | なし | ヘルプメッセージを表示します |
| `-V`, `--version` | なし | バージョン情報を表示します |

`--abi` に指定できる値は `wasi-preview1`、`emscripten`、`wasm-bindgen`、`canonical-abi`、`custom-core` の 5 種類です。`--module`、`--interface`、`--abi`、`--hide-shims`、`--hide-adapters` を複数組み合わせた場合はすべて AND 条件で適用されます。`--module` のモジュール名指定では先頭に `$` が付いた表記も一致対象になります。

### カラー出力の挙動

テキスト出力時の ANSI エスケープコードは `--color` の設定、標準出力が TTY かどうか、および環境変数 `NO_COLOR` に従って決まります。`--format json` を指定した場合は `--color` の設定にかかわらず ANSI カラーは出力されません。

`--color auto` が指定されている場合、標準出力が TTY かつ `NO_COLOR` が無効なときのみカラー出力を有効にします。標準出力がパイプやリダイレクトなどの非 TTY の場合は自動的に無効になります。`NO_COLOR` は `no-color.org` 仕様に従い、環境変数が設定されていて空文字列でない場合にカラーを無効化します。未設定または空文字列 `NO_COLOR=""` の場合は無効化しません。

`--color always` は非 TTY 環境や `NO_COLOR` 設定時でも強制的に ANSI カラーを出力します。`--color never` は TTY 環境でも常に ANSI カラーを無効化します。

### 終了コード

`wasm-abi-ls` はエラー種別ごとに異なる終了コードを返します。

| 終了コード | 意味 | 主な発生条件 |
| --- | --- | --- |
| `0` | 正常終了 | 解析、フィルタリング、出力がすべて成功した場合 |
| `1` | I/O または出力エラー | 入力ファイルの読み込み失敗、JSON シリアライズ失敗、標準出力書き込み失敗 |
| `2` | 引数エラー | 未知のオプションや不正な引数など `clap` によるコマンドライン解析失敗 |
| `3` | Wasm 解析エラー | 不正マジックナンバー、セクション途中切断、破損バイナリなどのパース失敗 |
| `4` | フィルタ一致なし | モジュールフィルタ適用後に残る Core モジュールが 0 件になった場合 |

診断結果に `error` または `warning` が含まれていても、バイナリ解析と出力自体が成功すれば終了コードとして `0` を返します。また、`--only-warnings` により表示対象の診断が 0 件になっても終了コードは `0` です。終了コード `4` が返るのは、`--module` や `--abi` などのモジュール系フィルタ適用後に残る Core モジュールが 0 件になった場合のみです。CI などで診断エラーの有無により処理を失敗させたい場合は、`--diagnostics --format json` の出力から `summary.error_count` を検査してください。なお、パイプ先が先に終了したときの `BrokenPipe` は異常終了とみなさず `0` で終了します。

## JSON 出力構造

`--format json` は `jq` などのツールで処理しやすい整形済み JSON を出力します。通常モードのトップレベルは次のキーで構成されます。

- `schema_version`
- `input_kind`
- `file_size`
- `summary`
- `core_module`
- `root_component`
- `diagnostics`
- `filter`

`schema_version` は現在の出力スキーマのバージョンを示す文字列 `"1.0"` です。`input_kind` は入力バイナリの種別を表し、Core モジュールでは `"core-module"`、Component では `"component"` になります。`file_size` には入力ファイル全体のバイト数が入ります。

`summary` は解析対象全体の集計値オブジェクトです。`core_module_count`、`nested_component_count`、`has_multi_instantiation`、`has_shared_memory`、`has_memory64`、`has_multi_memory`、`diagnostic_count`、`error_count`、`warning_count`、`info_count` を保持します。フィルタが有効な場合、これらの集計値はフィルタ適用後のツリーと診断リストに基づいて再計算されます。

`core_module` と `root_component` は排他的です。Core モジュール入力時は `core_module` のみが出力され、Component 入力時は `root_component` のみが出力されます。`core_module` にはセクション情報、型定義、import と export の型付きシグネチャ、`producers`、`declared_target_features`、`observed_features`、`abi_profiles`、`abi_evidence`、`execution_models`、`wit_interfaces`、`canonical_ops`、`role`、および `low_level_abi` が格納されます。`declared_target_features`、`observed_features`、および単体 Core モジュール時の `role` は空または未設定の場合に省略されます。

`root_component` は再帰的な Component ツリーを表します。`path`、`index`、`offset`、`byte_size`、`sections` に加え、直下の `core_modules` と `nested_components` を持ちます。さらに `imports`、`exports`、`wiring`、`canonical_ops`、`wit_interfaces`、`wit_mappings`、`logical_wit_relations`、`producers`、`declared_target_features` を格納します。`root_component` 上の `producers` と `declared_target_features` も空の場合に省略されます。

`diagnostics` は検出された診断オブジェクトの配列です。各要素は `code`、`severity`、`scope`、`message`、および `evidence` 配列を持ち、`evidence` は空の場合に省略されます。`filter` は何らかのフィルタオプションが指定された場合のみ出力され、指定条件と `total_core_modules`、`matched_core_modules`、`hidden_shims`、`hidden_adapters`、`total_diagnostics`、`matched_diagnostics`、`hidden_info_diagnostics` を記録します。フィルタ未指定時は `filter` キー自体が省略されます。

`--diagnostics --format json` を指定した場合は診断専用エンベロープが出力されます。このモードでは `core_module` と `root_component` が省略され、`schema_version`、`input_kind`、`file_size`、`summary`、`diagnostics`、およびフィルタ有効時の `filter` のみが出力されます。

## ABI プロファイルとモジュール役割の分類

`wasm-abi-ls` は Core モジュール単位の ABI プロファイル分類と、Component 内におけるモジュール役割分類の 2 軸で構造を整理します。

### ABI プロファイル分類基準

ABI プロファイルは Core モジュールの import と export に現れるシンボル規約から決定論的に判定します。1 つのモジュールが複数の規約を満たす場合は複数のプロファイルが併存して記録されます。

| プロファイル | 主な判定基準 |
| --- | --- |
| `wasi-preview1` | `wasi_snapshot_preview1` または `wasi_unstable` からの import、あるいは `wasi_thread_start` の export |
| `emscripten` | `emscripten_` や `_emscripten_` 接頭辞のシンボル、`GOT.mem` や `GOT.func` の import、`env` の `__syscall_`・`__cxa_`・`invoke_*` や `setTempRet0` 等のランタイムフック、`__wasm_call_ctors` や `stackSave` 等の export |
| `wasm-bindgen` | `__wbindgen_` や `__wbg_` 接頭辞の import または export、`__wbindgen_placeholder__` や `__wbindgen_externref_xform__` からの import |
| `canonical-abi` | `cabi_realloc`・`cabi_export_realloc`・`cabi_import_realloc`・`cabi_post_*` の export、`ns:pkg/iface#item` 形式の WIT 名 export、`$root`・`[export]*`・WIT インターフェース名からの import、または `[resource-drop]`・`[resource-new]`・`[resource-rep]` の import |
| `custom-core` | 上記 4 種類のいずれのマーカーも検出されない場合のフォールバック |

`wasi-preview1` については誤判定を避けるため、`_start` や `_initialize` の export 単独では `wasi-preview1` と判定しません。`wasi_snapshot_preview1` などの import または `wasi_thread_start` の export が存在する場合に限り、`_start` と `_initialize` も根拠シンボルとして追加記録します。

あわせて実行モデルとして 4 種類を分類します。`_start` の export による `command`、`_initialize` の export による `reactor`、`start` セクションによる `start-section`、およびこれらを持たず通常の関数 export を持つ場合の `library` です。

### モジュール役割分類

Component に内包される各 Core モジュールは、配線グラフ、Canonical ABI 操作、`producers` メタデータ、および入出力シンボルの構造に基づいて 4 種類の役割へ分類されます。判定は次の優先順位で行います。

- `adapter`
- `resource-helper`
- `shim`
- `user`

最初に `adapter` を判定します。`producers` に `wit-component:adapter` などのメタデータがある場合、または配線グラフ上で他の Core モジュールへ `wasi_snapshot_preview1` や `wasi_unstable` の import を供給している場合は決定論的に `adapter` と分類します。これに加えて、自身は Preview 1 を import せず `_start` も export しない状態で複数の既知 Preview 1 システムコール関数を export している場合もヒューリスティックに `adapter` と判定します。`adapter` にはさらに `command`、`reactor`、`proxy`、`unknown` のサブタイプが付与されます。

次に `resource-helper` を判定します。Component 境界へ lift されておらずエントリポイントも持たないモジュールのうち、線形メモリを持たず流入配線がすべて Canonical ABI の `resource.*` 操作である場合、または入出力シンボルがリソースライフサイクル用組み込み名のみで構成される場合に `resource-helper` と分類します。

続いて `shim` を判定します。対象となるのはエントリポイントを持たず、言語プロデューサーも持たないモジュールです。具体的には、`$imports` テーブルと転送トランポリン関数を export する `wit-component` 生成シムや、`$imports` テーブルをパッチする fixup モジュールが該当します。これに加え、メモリと `cabi_realloc` のみを保持する Canonical ABI 用補助モジュールや、メモリとグローバルを持たず関数転送のみを行う最小合成シムも `shim` に分類します。

上記 3 種類のいずれにも該当しないモジュールは安全な既定値として `user` に分類します。役割分類の各根拠には構造やメタデータから一意に確定した `deterministic` と、命名や形状から推定した `heuristic` の確信度が付与されます。また、ユーザーモジュールが `adapter` や `shim` を経由してホストの WIT インターフェースを利用している場合、その論理的な対応関係が `logical_wit_relations` として追跡されます。

## 診断コードリファレンス

`wasm-abi-ls` は 9 種類の診断コードで Canonical ABI 契約違反やモジュール間の不整合を検査します。診断結果は重大度順で `error`、`warning`、`info` の順に並び、同一重大度内ではコード、スコープ、メッセージ、根拠の辞書順で決定論的に整列されます。

| 診断コード | 重大度 | 対象スコープ | 発火条件 |
| --- | --- | --- | --- |
| `ABI001` | `error` | Core モジュール | export された `cabi_realloc` が関数でない場合、または型シグネチャが `memory32` 向け `(i32, i32, i32, i32) -> i32` や `memory64` 向け `(i64, i64, i64, i64) -> i64` に一致しない場合。`canon lift` や `canon lower` の `realloc` 指定関数の型違反、または `post-return` 指定関数が戻り値を持つ場合にも発火します |
| `ABI002` | `warning` | Component | 同一 Component ツリー内の Canonical ABI 操作で明示された `string_encoding` が複数種類混在している場合 |
| `ABI003` | `warning` | Core モジュール | Component 内の Core モジュールが `cabi_post_*` 関数を export しているが、どの `canon lift` の `post-return` オプションからも参照されていない場合 |
| `WASI001` | `warning` | Component | Component ツリー内で同一の `wasi:<package>` に対して複数の異なる semver バージョンが混在している場合 |
| `MEM001` | `error` | ルート Component | 同一 Component 内の Core モジュール間で `memory32` と `memory64` が混在している場合 |
| `MEM002` | `warning` | ルート Component | 同一 Component 内の Core モジュール間で非 `shared` メモリと `shared` メモリが混在している場合 |
| `FEAT001` | `error` | Core モジュール | `target_features` の禁止宣言 `-feature` が `observed_features` で観測された機能と衝突している場合、または同一機能に対して `-` と `+`・`=` の宣言が矛盾している場合 |
| `ADAPT001` | `warning` | Component | Component の境界 import、export、または WIT インターフェースに未アダプトの Preview 1 名称 `wasi_snapshot_preview1`・`wasi-snapshot-preview1`・`wasi_unstable`・`wasi-unstable` が露出している場合 |
| `ADAPT002` | `warning` | Core モジュールまたは Component | Component スコープ内に他モジュールへ配線されていない未使用の Preview 1 アダプタが存在する場合、または同一スコープ内に複数のアダプタが重複している場合 |

スキーマと `--only-warnings` フィルタは `info` 重大度にも対応していますが、現在実装されている上記 9 種類の組み込み診断ルールが出力する重大度は `error` と `warning` のみです。

## 制約事項と対象外範囲

本ツールには設計上の制約と対象外としている範囲があります。利用時は次の 4 点を前提としてください。

- strip 済みバイナリにおける宣言メタデータの復元不可
- 特定ランタイム固有のバージョン互換性マトリクス
- 静的解析に起因する実行時挙動の未検証
- 診断エラーと終了コードの分離

`wasm-tools strip` などでカスタムセクションが削除されたバイナリでは、`producers` と `declared_target_features` を復元できません。この場合は宣言情報が空として扱われ、型定義や命令列から抽出できる `observed_features` のみが記録されます。また、モジュール名や関数名を含む `name` セクションが削除されている場合はインデックスベースで表示されます。

Wasmtime、WasmEdge、JCO など特定ランタイムのバージョン別サポート状況やホスト実装固有の互換性マトリクスは判定対象外です。`wasm-abi-ls` は WebAssembly バイナリ自身が内包する ABI 構造、機能フラグ、およびモジュール間の整合性のみを報告します。

解析はすべてバイナリ構造に対する静的な検査です。入力コードの実行は行いません。そのため、ホスト側ランタイムが実行時に供給する実装の正しさは検証できません。関数テーブルの実行時書き換えや、動的ロードされる別モジュールとの整合性も検査対象外です。また、Component 内のモジュール役割分類やアダプタサブタイプ推定の一部には、シンボル名や構造に基づくヒューリスティック判定が含まれます。

前述のとおり、`error` 重大度の診断が検出された場合でも解析処理自体は成功とみなして終了コード `0` を返します。診断結果を合否判定の条件として扱う運用では、JSON 出力の `summary.error_count` や `diagnostics` を参照して呼び出し側で判定してください。

## 開発者ガイド

本リポジトリは 2 つの Rust クレートとフィクスチャ群、設計ドキュメントで構成される Cargo ワークスペースです。

- `wasm-abi-core`
- `wasm-abi-ls`
- `fixtures`
- `docs`

`wasm-abi-core` は解析ロジック全体を担うライブラリクレートです。`wasmparser` によるバイナリ解析、データモデル定義、ABI プロファイル分類、Component 配線解析、Canonical ABI 解析、WIT マッピング、モジュール役割分類、機能フラグ抽出、低レベル ABI 抽出、および診断エンジンを提供します。

`wasm-abi-ls` は CLI エントリポイントを提供するバイナリクレートです。`clap` による引数解析、モジュールおよび診断フィルタリング、階層テキスト出力、JSON 出力を担当します。

`fixtures` には 18 件のテストフィクスチャのソースコードと期待値 JSON、およびビルド検証スクリプトを格納しています。バイナリファイルである `.wasm` はリポジトリに含めず、スクリプトで都度 `.tmp/fixtures/` 配下へ生成します。`docs` には [docs/test-cases.md](docs/test-cases.md) などの仕様ドキュメントを配置しています。

### フィクスチャの生成と検証

全 18 件のフィクスチャを生成して `wasm-tools validate --features all` で検証するには、Python 3、`rustc`、`wasm-tools`、`wac`、および Rust の 4 つの WASI ターゲット `wasm32-wasip1`、`wasm32-wasip1-threads`、`wasm32-wasip2`、`wasm32-wasip3` を用意したうえで次のコマンドを実行します。

```sh
python3 fixtures/scripts/build_fixtures.py --verify
```

フィクスチャの詳細は [fixtures/README.md](fixtures/README.md) と [docs/test-cases.md](docs/test-cases.md) を参照してください。

### フォーマット・静的解析・テストの実行

変更をコミットする前に、CI と同じ次の 3 つのコマンドがすべて通過することを確認します。

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

テストスイートはフィクスチャバイナリの生成有無にかかわらず動作する単体テストおよび統合テストを含みます。`.tmp/fixtures/` にフィクスチャを生成した状態で `cargo test --workspace` を実行すると、実ビルド WASI や WAC 合成バイナリを含む検証もあわせて実行されます。

## ライセンス

本プロジェクトは Apache-2.0 ライセンスの下で公開されています。詳細は [LICENSE](LICENSE) を参照してください。
