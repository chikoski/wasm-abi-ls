# フェーズ1・フェーズ2 実行結果

この文書は `wasm-abi-ls` のフェーズ1とフェーズ2の実装に対するテスト実行結果とCLI実行出力をまとめた記録です。すべての出力は `feat/phase-1-and-2` ブランチのビルド済みバイナリと `.tmp/fixtures` 配下の生成済みフィクスチャを用いて取得しました。

## 実行環境と再現手順

検証はmacOS環境上の `rustc 1.100.1` と `cargo 1.100.1` で実施しました。対象機能はイシュー `#1`、`#2`、および `#4` から `#13` で実装したフェーズ1とフェーズ2の範囲です。検証には `docs/test-cases.md` の全18件のうち、フェーズ1とフェーズ2に該当する13件のフィクスチャを使用しました。

この結果を再現するには、事前にリポジトリ直下でフィクスチャを生成し、CLIバイナリをビルドする必要があります。以下の2つのコマンドを実行すると、`.tmp/fixtures` 配下のバイナリと `target/debug/wasm-abi-ls` がそろいます。

```sh
python3 fixtures/scripts/build_fixtures.py --verify
cargo build -p wasm-abi-ls
```

本文中の実行例に記載した `wasm-abi-ls` コマンドはビルド済みの `./target/debug/wasm-abi-ls` を指します。テキスト出力の実行例では `--color never` を指定してANSIエスケープシーケンスを抑止しています。

## テストと品質チェックの実行結果

ワークスペース全体に対して以下の3種類の品質チェックを実行しました。

- フォーマット検査
- Clippy静的解析
- ユニットテストおよび統合テスト

実行コマンドと結果の一覧は次の表のとおりです。

| コマンド | 結果 | 件数および備考 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | 通過 | 差分なし |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通過 | 警告0件 |
| `cargo test --workspace` | 通過 | 全59件通過、失敗0件 |

テスト59件の内訳は `wasm-abi-core` のユニットテスト37件、`wasm-abi-core` のフィクスチャ統合テスト2件、`wasm-abi-ls` のユニットテスト9件、`wasm-abi-ls` のCLI統合テスト11件です。`wasm-abi-core` のフィクスチャ統合テストは `.tmp/fixtures` を生成済みの状態で実行しており、対象13件すべてをスキップせずに検証しました。

## フィクスチャ実行結果一覧

フェーズ1とフェーズ2の対象となる13件のフィクスチャについて、`wasm-abi-ls` の標準実行結果と終了コードを一覧にまとめました。以下に示す各セクションの実行例はID順ではなく検証カテゴリ別に並べています。具体的には、単体Core Wasm、合成およびWAC構成のComponent、実ビルドWASIコンポーネント、JSON出力、不正入力およびエラーの順に掲載しています。

| フィクスチャID | 入力種別 | 終了コード | 主な検出結果 |
| --- | --- | --- | --- |
| `01-core-all-entities` | Core Module | 0 | 5種類のエンティティ、`rec` グループ、`name` セクション、`custom-core` |
| `02-core-abi-profiles` | Core Module | 0 | 4つのABIプロファイル併存、根拠シンボル6件、`command` |
| `03-core-reactor-lowlevel` | Core Module | 0 | `canonical-abi`、`reactor`、`memory64`、`multi-memory` |
| `05-core-rust-wasip1` | Core Module | 0 | `wasi-preview1`、`command`、実ビルドCommandモジュール |
| `06-core-rust-wasip1-threads` | Core Module | 0 | `wasi-preview1`、`command` と `start-section`、`shared-memory` |
| `07-component-single-canonical` | Component | 0 | 2モジュール、`user` と `shim`、`lift`、`lower`、resource操作、独自WIT |
| `08-component-nested-multi-inst` | Component | 0 | 2モジュール、ネストComponent1件、同一モジュールの2回インスタンス化 |
| `09-component-p1-adapter` | Component | 0 | 4モジュール、`adapter` と `shim` と `user`、論理WIT関係1件 |
| `10-component-rust-wasip2` | Component | 0 | 3モジュール、ネストComponent1件、WASI 0.2インターフェース、`--hide-shims` で2シム除外 |
| `11-component-rust-wasip3` | Component | 0 | 3モジュール、ネストComponent1件、WASI 0.3と非同期Canonical操作、`--hide-shims` で2シム除外 |
| `12-component-wac-composed` | Component | 0 | 2モジュール、ネストComponent2件、`internal` と `host` のWIT区別 |
| `17-invalid-bad-magic` | 不正入力 | 3 | `invalid_magic` エラー返却、パニックなし |
| `18-invalid-truncated-component` | 不正入力 | 3 | `unexpected_eof` エラー返却、パニックなし |

## Core Wasm単体フィクスチャの実行結果

単体Core Wasmフィクスチャでは5種類のエンティティの型シグネチャ抽出、複数ABIプロファイルの併存判定と根拠シンボル出力、およびWASI Preview 1実ビルドの解析結果を確認しました。

### 01-core-all-entities の詳細表示

`01-core-all-entities` に `--verbose` を指定すると、`func`、`table`、`memory`、`global`、`tag` の全importとexportの型シグネチャが展開されます。あわせて `rec` グループの有無、`name` セクションのモジュール名、セクション一覧も出力されます。

```sh
wasm-abi-ls .tmp/fixtures/01-core-all-entities/module.wasm --verbose --color never
```

```text
Core Module (437 bytes) [multi-memory]
└── module[0] "all_entities" (437 bytes)
    ABI: custom-core  exec: library  [multi-memory]
    Summary: 6 imports, 7 exports, 10 sections, rec-group, name-section
    Imports (6):
      - func ext::add_pair : (i32, i64) -> (i32, i64)
      - table ext::tbl : table 1 4 funcref
      - memory ext::mem : memory 1 8
      - global ext::g_imm : global i32
      - global ext::g_mut : global (mut i64)
      - tag ext::err_tag : tag (i32)
    Exports (7):
      - func compute_pair : (i32, i64) -> (i32, i64)
      - func echo_ref : (funcref) -> externref
      - table tbl : table 2 4 funcref
      - memory mem : memory 1 4
      - global g_imm : global i32
      - global g_mut : global (mut f32)
      - tag err_tag : tag (i32)
    Sections: type (19B), import (82B), function (3B), table (5B), memory (4B), tag (3B), global (14B), export (65B), code (15B), custom:name (198B)
```

### 02-core-abi-profiles の詳細表示

`02-core-abi-profiles` に `--verbose` を指定すると、`wasi-preview1`、`emscripten`、`wasm-bindgen`、`canonical-abi` の4区分が併存して検出されます。各区分の判定理由となった根拠シンボルも一覧で表示されます。

```sh
wasm-abi-ls .tmp/fixtures/02-core-abi-profiles/module.wasm --verbose --color never
```

```text
Core Module (268 bytes)
└── module[0] "mixed_abi_profiles" (268 bytes)
    ABI: wasi-preview1, emscripten, wasm-bindgen, canonical-abi  exec: command
    Summary: 2 imports, 5 exports, 7 sections, name-section
    ABI evidence:
      - [wasi-preview1] _start (exports WASI Preview 1 command entry point)
      - [wasi-preview1] wasi_snapshot_preview1::fd_write (imports WASI Preview 1 interface)
      - [emscripten] __wasm_call_ctors (exports Emscripten/Clang static constructor hook)
      - [emscripten] env::emscripten_notify_memory_growth (imports Emscripten runtime hook)
      - [wasm-bindgen] __wbindgen_malloc (exports wasm-bindgen glue symbol)
      - [canonical-abi] cabi_realloc (exports Canonical ABI realloc)
    Imports (2):
      - func wasi_snapshot_preview1::fd_write : (i32, i32, i32, i32) -> i32
      - func env::emscripten_notify_memory_growth : (i32)
    Exports (5):
      - memory memory : memory 1
      - func _start : ()
      - func __wasm_call_ctors : ()
      - func __wbindgen_malloc : (i32, i32) -> i32
      - func cabi_realloc : (i32, i32, i32, i32) -> i32
    Sections: type (22B), import (73B), function (5B), memory (3B), export (74B), code (19B), custom:name (50B)
```

### 03-core-reactor-lowlevel の標準表示

`03-core-reactor-lowlevel` では Reactor規約と `memory64`、マルチメモリ構成が検出されます。

```sh
wasm-abi-ls .tmp/fixtures/03-core-reactor-lowlevel/module.wasm --color never
```

```text
Core Module (437 bytes) [memory64, multi-memory]
└── module[0] "reactor_lowlevel" (437 bytes)
    ABI: canonical-abi  exec: reactor  [memory64, multi-memory]
    Summary: 0 imports, 9 exports, 10 sections, name-section
```

### 05-core-rust-wasip1 と 06-core-rust-wasip1-threads の標準表示

Rustの `wasm32-wasip1` と `wasm32-wasip1-threads` の実ビルド結果では `wasi-preview1` プロファイルが判定されます。スレッド対応ビルドでは `command` と `start-section` の2つの実行モデルと `shared-memory` フラグが記録されます。

```sh
wasm-abi-ls .tmp/fixtures/05-core-rust-wasip1/module.wasm --color never
```

```text
Core Module (2188013 bytes)
└── module[0] "module.wasm" (2188013 bytes)
    ABI: wasi-preview1  exec: command
    Summary: 5 imports, 3 exports, 19 sections, name-section
```

```sh
wasm-abi-ls .tmp/fixtures/06-core-rust-wasip1-threads/module.wasm --color never
```

```text
Core Module (2250084 bytes) [shared-memory]
└── module[0] "module.wasm" (2250084 bytes)
    ABI: wasi-preview1  exec: command, start-section  [shared-memory]
    Summary: 7 imports, 4 exports, 21 sections, name-section
```

## Component構成と配線の実行結果

この節では合成フィクスチャとWAC合成フィクスチャの実行結果を掲載します。ネストComponentの階層走査、インスタンス化配線、Canonical ABIオプション、WITインターフェースの境界区分、アダプタとシムの役割分類、および論理WIT関係の追跡結果を確認しました。

### 07-component-single-canonical の配線表示

`07-component-single-canonical` に `--wiring` を指定すると、合成インスタンス経由の配線と独自WITインターフェース `acme:demo/log` および `acme:demo/greeter` が表示されます。Canonical ABI操作として `lift`、`lower`、`resource.new`、`resource.drop`、`resource.rep` が抽出されます。さらに `utf8` エンコーディング、`memory`、`realloc`、`post-return` の参照先もモジュール単位で解決されます。

```sh
wasm-abi-ls .tmp/fixtures/07-component-single-canonical/component.wasm --wiring --color never
```

```text
Component (869 bytes, 2 core modules)
root (869 bytes, 1 import, 1 export)
│ WIT interfaces (2):
│   - import [host] acme:demo/log
│   - export [host] acme:demo/greeter
│ Wiring:
│   instance core_inst[0] = instantiate module[1]
│   instance core_inst[1] = synthetic (4 exports)
│   instance core_inst[2] = instantiate module[0]
│   comp-instance comp_inst[0] = import acme:demo/log
│   comp-instance comp_inst[1] = synthetic (1 export)
│   core_inst[2] (module[0]) import env::log_write <- canon[0] lower acme:demo/log#write
│   core_inst[2] (module[0]) import env::res_new <- canon[1] resource.new
│   core_inst[2] (module[0]) import env::res_drop <- canon[2] resource.drop
│   core_inst[2] (module[0]) import env::res_rep <- canon[3] resource.rep
├── module[0] "m" (309 bytes) [role: user]
│   ABI: canonical-abi  exec: library
│   Summary: 4 imports, 7 exports, 7 sections, name-section
│   WIT:
│     - export [host] acme:demo/greeter (via lift) [greet]
│     - import [host] acme:demo/log (via lower) [write]
│   Canonical ABI:
│     - lower (component-func=0, encoding=utf8, memory=module[1]::memory, realloc=module[1]::cabi_realloc)
│     - resource.new (resource-type=1)
│     - resource.drop (resource-type=1)
│     - resource.rep (resource-type=1)
│     - lift (func=module[0]::greet, encoding=utf8, memory=module[0]::memory, realloc=module[0]::cabi_realloc, post-return=module[0]::cabi_post_greet)
└── module[1] "mem_holder" (84 bytes) [role: shim]
    ABI: canonical-abi
    Summary: 0 imports, 2 exports, 6 sections, name-section
    Canonical ABI:
      - lower (component-func=0, encoding=utf8, memory=module[1]::memory, realloc=module[1]::cabi_realloc)
```

### 08-component-nested-multi-inst の配線表示

`08-component-nested-multi-inst` では、ルートComponent内の同一Coreモジュール `worker` の2回インスタンス化と、ネストComponent配下の `inner` モジュールが表示されます。

```sh
wasm-abi-ls .tmp/fixtures/08-component-nested-multi-inst/component.wasm --wiring --color never
```

```text
Component (404 bytes, 2 core modules, 1 nested component) [multi-instantiation]
root (404 bytes, 3 exports, multi-instantiation)
│ WIT interfaces (1):
│   - export [host] nested
│ Wiring:
│   instance core_inst[0] = instantiate module[0] (2x instantiated)
│   instance core_inst[1] = instantiate module[0] (2x instantiated)
│   comp-instance comp_inst[0] = instantiate component[0]
├── module[0] "worker" (51 bytes) [role: user]
│   ABI: custom-core  exec: library
│   Summary: 0 imports, 1 export, 5 sections, name-section
│   Canonical ABI:
│     - lift (func=module[0]::id)
│     - lift (func=module[0]::id)
└── component[0] (168 bytes, 1 export)
    │ Wiring:
    │   instance component[0]/core_inst[0] = instantiate component[0]/module[0]
    └── component[0]/module[0] "inner" (54 bytes) [role: user]
        ABI: custom-core  exec: library
        Summary: 0 imports, 1 export, 5 sections, name-section
        Canonical ABI:
          - lift (func=component[0]/module[0]::answer)
```

### 09-component-p1-adapter の標準表示・フィルタ・配線表示

`09-component-p1-adapter` では4つのCoreモジュールが `shim`、`adapter`、`user`、`shim` に分類されます。ユーザーモジュール `user_app` からアダプタとシムを経由した `wasi:cli/stdout@0.2.0` への論理WIT関係も導出されます。

```sh
wasm-abi-ls .tmp/fixtures/09-component-p1-adapter/component.wasm --color never
```

```text
Component (1007 bytes, 4 core modules)
root (1007 bytes, 1 import, 1 export)
│ WIT interfaces (1):
│   - import [host] wasi:cli/stdout@0.2.0
│ Logical WIT relations (1):
│   - module[2] --(via adapter module[1] -> shim module[0])--> import wasi:cli/stdout@0.2.0#write-via-stream [from wasi_snapshot_preview1::fd_write]
├── module[0] "shim" (94 bytes) [role: shim]
│   ABI: custom-core  exec: library
│   Summary: 1 import, 1 export, 6 sections, name-section
│   WIT:
│     - import [host] wasi:cli/stdout@0.2.0 (via lower) [write-via-stream]
│   Canonical ABI:
│     - lower (component-func=0, encoding=utf8, memory=module[3]::memory, realloc=module[3]::cabi_realloc)
├── module[1] "p1_adapter" (206 bytes) [role: adapter (command)]
│   ABI: canonical-abi  exec: library
│   Summary: 1 import, 3 exports, 8 sections, name-section
├── module[2] "user_app" (138 bytes) [role: user]
│   ABI: wasi-preview1  exec: command
│   Summary: 1 import, 2 exports, 7 sections, name-section
│   WIT:
│     - import [host] wasi:cli/stdout@0.2.0 (via logical-via-adapter) [write-via-stream]
│   Canonical ABI:
│     - lift (func=module[2]::_start)
└── module[3] "canon_mem" (83 bytes) [role: shim]
    ABI: canonical-abi
    Summary: 0 imports, 2 exports, 6 sections, name-section
    Canonical ABI:
      - lower (component-func=0, encoding=utf8, memory=module[3]::memory, realloc=module[3]::cabi_realloc)
```

`--hide-shims` と `--hide-adapters` を併用すると、補助モジュールが非表示になります。これにより、ユーザーモジュールと論理WIT関係に絞った表示へ切り替わります。

```sh
wasm-abi-ls .tmp/fixtures/09-component-p1-adapter/component.wasm --hide-shims --hide-adapters --color never
```

```text
Component (1007 bytes, 1 core module)
Filter: hidden 2 shims, hidden 1 adapter, showing 1 of 4 core modules
root (1007 bytes, 1 import, 1 export)
│ WIT interfaces (1):
│   - import [host] wasi:cli/stdout@0.2.0
│ Logical WIT relations (1):
│   - module[2] --(via adapter module[1] -> shim module[0])--> import wasi:cli/stdout@0.2.0#write-via-stream [from wasi_snapshot_preview1::fd_write]
└── module[2] "user_app" (138 bytes) [role: user]
    ABI: wasi-preview1  exec: command
    Summary: 1 import, 2 exports, 7 sections, name-section
    WIT:
      - import [host] wasi:cli/stdout@0.2.0 (via logical-via-adapter) [write-via-stream]
    Canonical ABI:
      - lift (func=module[2]::_start)
```

`--wiring` を指定すると、各インスタンスとCoreモジュール間のインポート接続元が展開されます。

```sh
wasm-abi-ls .tmp/fixtures/09-component-p1-adapter/component.wasm --wiring --color never
```

```text
Component (1007 bytes, 4 core modules)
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
│   core_inst[2] (module[0]) import env::stdout_write <- canon[0] lower wasi:cli/stdout@0.2.0#write-via-stream
│   core_inst[4] (module[1]) import env::stdout_write <- core-export core_inst[2] (module[0])::fwd
│   core_inst[6] (module[2]) import wasi_snapshot_preview1::fd_write <- core-export core_inst[4] (module[1])::fd_write
├── module[0] "shim" (94 bytes) [role: shim]
│   ABI: custom-core  exec: library
│   Summary: 1 import, 1 export, 6 sections, name-section
│   WIT:
│     - import [host] wasi:cli/stdout@0.2.0 (via lower) [write-via-stream]
│   Canonical ABI:
│     - lower (component-func=0, encoding=utf8, memory=module[3]::memory, realloc=module[3]::cabi_realloc)
├── module[1] "p1_adapter" (206 bytes) [role: adapter (command)]
│   ABI: canonical-abi  exec: library
│   Summary: 1 import, 3 exports, 8 sections, name-section
├── module[2] "user_app" (138 bytes) [role: user]
│   ABI: wasi-preview1  exec: command
│   Summary: 1 import, 2 exports, 7 sections, name-section
│   WIT:
│     - import [host] wasi:cli/stdout@0.2.0 (via logical-via-adapter) [write-via-stream]
│   Canonical ABI:
│     - lift (func=module[2]::_start)
└── module[3] "canon_mem" (83 bytes) [role: shim]
    ABI: canonical-abi
    Summary: 0 imports, 2 exports, 6 sections, name-section
    Canonical ABI:
      - lower (component-func=0, encoding=utf8, memory=module[3]::memory, realloc=module[3]::cabi_realloc)
```

### 12-component-wac-composed の配線表示とインターフェース絞り込み

`wac plug` で合成した `12-component-wac-composed` ではWITインターフェースの境界区分が判別されます。内部で解決された `acme:math/ops@0.1.0` は `internal` と表示されます。外部へ公開される `acme:app/run@0.1.0` は `host` と表示されます。

```sh
wasm-abi-ls .tmp/fixtures/12-component-wac-composed/component.wasm --wiring --color never
```

```text
Component (682 bytes, 2 core modules, 2 nested components)
root (682 bytes, 1 export)
│ WIT interfaces (1):
│   - export [host] acme:app/run@0.1.0
│ Wiring:
│   comp-instance comp_inst[0] = instantiate component[0]
│   comp-instance comp_inst[2] = instantiate component[1]
├── component[0] (196 bytes, 1 export)
│   │ WIT interfaces (1):
│   │   - export [internal] acme:math/ops@0.1.0
│   │ Wiring:
│   │   instance component[0]/core_inst[0] = instantiate component[0]/module[0]
│   │   comp-instance component[0]/comp_inst[0] = synthetic (1 export)
│   └── component[0]/module[0] "math" (55 bytes) [role: user]
│       ABI: custom-core  exec: library
│       Summary: 0 imports, 1 export, 5 sections, name-section
│       WIT:
│         - export [internal] acme:math/ops@0.1.0 (via lift) [add]
│       Canonical ABI:
│         - lift (func=component[0]/module[0]::add)
└── component[1] (361 bytes, 1 import, 1 export)
    │ WIT interfaces (2):
    │   - import [internal] acme:math/ops@0.1.0
    │   - export [host] acme:app/run@0.1.0
    │ Wiring:
    │   instance component[1]/core_inst[0] = synthetic (1 export)
    │   instance component[1]/core_inst[1] = instantiate component[1]/module[0]
    │   comp-instance component[1]/comp_inst[0] = import acme:math/ops@0.1.0
    │   comp-instance component[1]/comp_inst[1] = synthetic (1 export)
    │   component[1]/core_inst[1] (component[1]/module[0]) import acme:math/ops@0.1.0::add <- canon[0] lower acme:math/ops@0.1.0#add
    └── component[1]/module[0] "app" (96 bytes) [role: user]
        ABI: canonical-abi  exec: library
        Summary: 1 import, 1 export, 6 sections, name-section
        WIT:
          - export [host] acme:app/run@0.1.0 (via lift) [run]
          - import [internal] acme:math/ops@0.1.0 (via lower) [add]
        Canonical ABI:
          - lower (component-func=0)
          - lift (func=component[1]/module[0]::run)
```

`--interface acme:math/ops` を指定すると、そのインターフェースに関わるネストComponentとCoreモジュール、およびComponentレベルのWIT一覧へ絞り込まれます。抽出された各モジュール内部のWIT一覧はモジュールの全容を保持するためそのまま表示されます。

```sh
wasm-abi-ls .tmp/fixtures/12-component-wac-composed/component.wasm --interface acme:math/ops --color never
```

```text
Component (682 bytes, 2 core modules, 2 nested components)
Filter: interface=acme:math/ops, showing 2 of 2 core modules
root (682 bytes, 1 export)
├── component[0] (196 bytes, 1 export)
│   │ WIT interfaces (1):
│   │   - export [internal] acme:math/ops@0.1.0
│   └── component[0]/module[0] "math" (55 bytes) [role: user]
│       ABI: custom-core  exec: library
│       Summary: 0 imports, 1 export, 5 sections, name-section
│       WIT:
│         - export [internal] acme:math/ops@0.1.0 (via lift) [add]
│       Canonical ABI:
│         - lift (func=component[0]/module[0]::add)
└── component[1] (361 bytes, 1 import, 1 export)
    │ WIT interfaces (1):
    │   - import [internal] acme:math/ops@0.1.0
    └── component[1]/module[0] "app" (96 bytes) [role: user]
        ABI: canonical-abi  exec: library
        Summary: 1 import, 1 export, 6 sections, name-section
        WIT:
          - export [host] acme:app/run@0.1.0 (via lift) [run]
          - import [internal] acme:math/ops@0.1.0 (via lower) [add]
        Canonical ABI:
          - lower (component-func=0)
          - lift (func=component[1]/module[0]::run)
```

## 実ビルドWASIコンポーネントの実行結果

この節ではRustツールチェーンで生成したWASI 0.2とWASI 0.3の実ビルドコンポーネントの結果を掲載します。`wit-component` が生成するシムモジュールを識別できるため、`--hide-shims` を使ってユーザー本体と論理WIT関係へ絞り込めます。

### 10-component-rust-wasip2 のシム除外表示とインターフェース絞り込み

`10-component-rust-wasip2` をフィルタなしで実行すると、3つのCoreモジュールと1つのネストComponentが検出されます。`--hide-shims` を指定すると、2つのシムモジュールが除外されます。あわせてCoreモジュールを含まない空のネストComponentも剪定されるため、出力のヘッダは `1 core module` のみとなります。

```sh
wasm-abi-ls .tmp/fixtures/10-component-rust-wasip2/component.wasm --hide-shims --color never
```

```text
Component (2836083 bytes, 1 core module)
Filter: hidden 2 shims, showing 1 of 3 core modules
root (2836083 bytes, 15 imports, 1 export)
│ WIT interfaces (16):
│   - import [host] wasi:cli/environment@0.2.12
│   - import [host] wasi:cli/exit@0.2.12
│   - import [host] wasi:io/error@0.2.12
│   - import [host] wasi:io/poll@0.2.12
│   - import [host] wasi:io/streams@0.2.12
│   - import [host] wasi:cli/stdin@0.2.12
│   - import [host] wasi:cli/stdout@0.2.12
│   - import [host] wasi:cli/stderr@0.2.12
│   - import [host] wasi:cli/terminal-input@0.2.12
│   - import [host] wasi:cli/terminal-output@0.2.12
│   - import [host] wasi:cli/terminal-stdin@0.2.12
│   - import [host] wasi:cli/terminal-stdout@0.2.12
│   - import [host] wasi:cli/terminal-stderr@0.2.12
│   - import [host] wasi:clocks/monotonic-clock@0.2.12
│   - import [host] wasi:clocks/wall-clock@0.2.12
│   - export [host] wasi:cli/run@0.2.12
│ Logical WIT relations (9):
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/environment@0.2.12#get-environment [from wasi:cli/environment@0.2.12::get-environment]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/terminal-stderr@0.2.12#get-terminal-stderr [from wasi:cli/terminal-stderr@0.2.12::get-terminal-stderr]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/terminal-stdin@0.2.12#get-terminal-stdin [from wasi:cli/terminal-stdin@0.2.12::get-terminal-stdin]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/terminal-stdout@0.2.12#get-terminal-stdout [from wasi:cli/terminal-stdout@0.2.12::get-terminal-stdout]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:clocks/wall-clock@0.2.12#now [from wasi:clocks/wall-clock@0.2.12::now]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:io/poll@0.2.12#poll [from wasi:io/poll@0.2.12::poll]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:io/streams@0.2.12#[method]output-stream.blocking-flush [from wasi:io/streams@0.2.12::[method]output-stream.blocking-flush]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:io/streams@0.2.12#[method]output-stream.check-write [from wasi:io/streams@0.2.12::[method]output-stream.check-write]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:io/streams@0.2.12#[method]output-stream.write [from wasi:io/streams@0.2.12::[method]output-stream.write]
└── module[0] "component.wasm" (2827800 bytes) [role: user]
    ABI: canonical-abi  exec: library
    Summary: 24 imports, 4 exports, 19 sections, name-section
    WIT:
      - import [host] wasi:cli/exit@0.2.12 (via lower) [exit, exit-with-code]
      - export [host] wasi:cli/run@0.2.12 (via lift) [run]
      - import [host] wasi:cli/stderr@0.2.12 (via lower) [get-stderr]
      - import [host] wasi:cli/stdin@0.2.12 (via lower) [get-stdin]
      - import [host] wasi:cli/stdout@0.2.12 (via lower) [get-stdout]
      - import [host] wasi:cli/terminal-input@0.2.12 (via resource.drop) [terminal-input]
      - import [host] wasi:cli/terminal-output@0.2.12 (via resource.drop) [terminal-output]
      - import [host] wasi:clocks/monotonic-clock@0.2.12 (via lower) [now, subscribe-duration]
      - import [host] wasi:io/error@0.2.12 (via resource.drop) [error]
      - import [host] wasi:io/poll@0.2.12 (via lower) [[method]pollable.block, poll, pollable]
      - import [host] wasi:io/streams@0.2.12 (via lower) [[method]output-stream.blocking-flush, [method]output-stream.check-write, [method]output-stream.subscribe, [method]output-stream.write, input-stream, output-stream]
      - import [host] wasi:cli/environment@0.2.12 (via logical-via-shim) [get-environment]
      - import [host] wasi:cli/terminal-stderr@0.2.12 (via logical-via-shim) [get-terminal-stderr]
      - import [host] wasi:cli/terminal-stdin@0.2.12 (via logical-via-shim) [get-terminal-stdin]
      - import [host] wasi:cli/terminal-stdout@0.2.12 (via logical-via-shim) [get-terminal-stdout]
      - import [host] wasi:clocks/wall-clock@0.2.12 (via logical-via-shim) [now]
    Canonical ABI:
      - resource.drop (resource-type=24)
      - resource.drop (resource-type=25)
      - lower (component-func=0)
      - resource.drop (resource-type=26)
      - resource.drop (resource-type=27)
      - lower (component-func=1)
      - resource.drop (resource-type=28)
      - resource.drop (resource-type=29)
      - lower (component-func=2)
      - lower (component-func=3)
      - lower (component-func=4)
      - lower (component-func=5)
      - lower (component-func=6)
      - lower (component-func=7)
      - lower (component-func=8)
      - lower (component-func=9, memory=module[0]::memory, realloc=module[0]::cabi_realloc)
      - lower (component-func=10, memory=module[0]::memory)
      - lower (component-func=11, memory=module[0]::memory)
      - lower (component-func=12, memory=module[0]::memory)
      - lower (component-func=13, encoding=utf8, memory=module[0]::memory, realloc=module[0]::cabi_realloc)
      - lower (component-func=14, memory=module[0]::memory)
      - lower (component-func=15, memory=module[0]::memory)
      - lower (component-func=16, memory=module[0]::memory)
      - lower (component-func=17, memory=module[0]::memory)
      - lift (func=module[0]::wasi:cli/run@0.2.12#run)
```

`--interface wasi:cli/stdout` を指定すると、対象インターフェースに関わるCoreモジュールとComponentレベルのWIT一覧へ絞り込まれます。抽出されたモジュール内部のWIT一覧とCanonical ABI一覧はモジュールの全容を保持するためそのまま表示されます。

```sh
wasm-abi-ls .tmp/fixtures/10-component-rust-wasip2/component.wasm --interface wasi:cli/stdout --color never
```

```text
Component (2836083 bytes, 1 core module)
Filter: interface=wasi:cli/stdout, showing 1 of 3 core modules
root (2836083 bytes, 15 imports, 1 export)
│ WIT interfaces (1):
│   - import [host] wasi:cli/stdout@0.2.12
└── module[0] "component.wasm" (2827800 bytes) [role: user]
    ABI: canonical-abi  exec: library
    Summary: 24 imports, 4 exports, 19 sections, name-section
    WIT:
      - import [host] wasi:cli/exit@0.2.12 (via lower) [exit, exit-with-code]
      - export [host] wasi:cli/run@0.2.12 (via lift) [run]
      - import [host] wasi:cli/stderr@0.2.12 (via lower) [get-stderr]
      - import [host] wasi:cli/stdin@0.2.12 (via lower) [get-stdin]
      - import [host] wasi:cli/stdout@0.2.12 (via lower) [get-stdout]
      - import [host] wasi:cli/terminal-input@0.2.12 (via resource.drop) [terminal-input]
      - import [host] wasi:cli/terminal-output@0.2.12 (via resource.drop) [terminal-output]
      - import [host] wasi:clocks/monotonic-clock@0.2.12 (via lower) [now, subscribe-duration]
      - import [host] wasi:io/error@0.2.12 (via resource.drop) [error]
      - import [host] wasi:io/poll@0.2.12 (via lower) [[method]pollable.block, poll, pollable]
      - import [host] wasi:io/streams@0.2.12 (via lower) [[method]output-stream.blocking-flush, [method]output-stream.check-write, [method]output-stream.subscribe, [method]output-stream.write, input-stream, output-stream]
      - import [host] wasi:cli/environment@0.2.12 (via logical-via-shim) [get-environment]
      - import [host] wasi:cli/terminal-stderr@0.2.12 (via logical-via-shim) [get-terminal-stderr]
      - import [host] wasi:cli/terminal-stdin@0.2.12 (via logical-via-shim) [get-terminal-stdin]
      - import [host] wasi:cli/terminal-stdout@0.2.12 (via logical-via-shim) [get-terminal-stdout]
      - import [host] wasi:clocks/wall-clock@0.2.12 (via logical-via-shim) [now]
    Canonical ABI:
      - resource.drop (resource-type=24)
      - resource.drop (resource-type=25)
      - lower (component-func=0)
      - resource.drop (resource-type=26)
      - resource.drop (resource-type=27)
      - lower (component-func=1)
      - resource.drop (resource-type=28)
      - resource.drop (resource-type=29)
      - lower (component-func=2)
      - lower (component-func=3)
      - lower (component-func=4)
      - lower (component-func=5)
      - lower (component-func=6)
      - lower (component-func=7)
      - lower (component-func=8)
      - lower (component-func=9, memory=module[0]::memory, realloc=module[0]::cabi_realloc)
      - lower (component-func=10, memory=module[0]::memory)
      - lower (component-func=11, memory=module[0]::memory)
      - lower (component-func=12, memory=module[0]::memory)
      - lower (component-func=13, encoding=utf8, memory=module[0]::memory, realloc=module[0]::cabi_realloc)
      - lower (component-func=14, memory=module[0]::memory)
      - lower (component-func=15, memory=module[0]::memory)
      - lower (component-func=16, memory=module[0]::memory)
      - lower (component-func=17, memory=module[0]::memory)
      - lift (func=module[0]::wasi:cli/run@0.2.12#run)
```

### 11-component-rust-wasip3 のシム除外表示

`11-component-rust-wasip3` もフィルタなしの標準実行では3つのCoreモジュールと1つのネストComponentが検出されます。`--hide-shims` を指定すると、WASI 0.3用の2つのシムモジュールと空のネストComponentが除外されます。残ったユーザーモジュールにはWASI 0.3インターフェース群と非同期Canonical操作が紐づいて表示されます。観測された非同期操作には `stream.new`、`stream.write`、`future.read`、`subtask.cancel`、`subtask.drop`、`context.get`、`context.set` などが含まれます。

```sh
wasm-abi-ls .tmp/fixtures/11-component-rust-wasip3/component.wasm --hide-shims --color never
```

```text
Component (2972573 bytes, 1 core module)
Filter: hidden 2 shims, showing 1 of 3 core modules
root (2972573 bytes, 14 imports, 1 export)
│ WIT interfaces (15):
│   - import [host] wasi:cli/environment@0.3.0
│   - import [host] wasi:cli/exit@0.3.0
│   - import [host] wasi:cli/types@0.3.0
│   - import [host] wasi:cli/stdin@0.3.0
│   - import [host] wasi:cli/stdout@0.3.0
│   - import [host] wasi:cli/stderr@0.3.0
│   - import [host] wasi:cli/terminal-input@0.3.0
│   - import [host] wasi:cli/terminal-output@0.3.0
│   - import [host] wasi:cli/terminal-stdin@0.3.0
│   - import [host] wasi:cli/terminal-stdout@0.3.0
│   - import [host] wasi:cli/terminal-stderr@0.3.0
│   - import [host] wasi:clocks/types@0.3.0
│   - import [host] wasi:clocks/monotonic-clock@0.3.0
│   - import [host] wasi:clocks/system-clock@0.3.0
│   - export [host] wasi:cli/run@0.3.0
│ Logical WIT relations (7):
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/environment@0.3.0#get-environment [from wasi:cli/environment@0.3.0::get-environment]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/stdin@0.3.0#read-via-stream [from wasi:cli/stdin@0.3.0::read-via-stream]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/terminal-stderr@0.3.0#get-terminal-stderr [from wasi:cli/terminal-stderr@0.3.0::get-terminal-stderr]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/terminal-stdin@0.3.0#get-terminal-stdin [from wasi:cli/terminal-stdin@0.3.0::get-terminal-stdin]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:cli/terminal-stdout@0.3.0#get-terminal-stdout [from wasi:cli/terminal-stdout@0.3.0::get-terminal-stdout]
│   - module[0] --(via shim module[1] -> shim module[2])--> import wasi:clocks/system-clock@0.3.0#now [from wasi:clocks/system-clock@0.3.0::now]
│   - module[0] --(via shim module[2])--> export wasi:cli/run@0.3.0#run [from wasi:cli/run@0.3.0#run]
└── module[0] "component.wasm" (2964236 bytes) [role: user]
    ABI: canonical-abi  exec: start-section
    Summary: 36 imports, 6 exports, 22 sections, name-section
    WIT:
      - import [host] wasi:cli/exit@0.3.0 (via lower) [exit, exit-with-code]
      - import [host] wasi:cli/stderr@0.3.0 (via lower) [write-via-stream]
      - import [host] wasi:cli/stdout@0.3.0 (via lower) [write-via-stream]
      - import [host] wasi:cli/terminal-input@0.3.0 (via resource.drop) [terminal-input]
      - import [host] wasi:cli/terminal-output@0.3.0 (via resource.drop) [terminal-output]
      - import [host] wasi:clocks/monotonic-clock@0.3.0 (via lower) [now, wait-for]
      - import [host] wasi:cli/environment@0.3.0 (via logical-via-shim) [get-environment]
      - import [host] wasi:cli/stdin@0.3.0 (via logical-via-shim) [read-via-stream]
      - import [host] wasi:cli/terminal-stderr@0.3.0 (via logical-via-shim) [get-terminal-stderr]
      - import [host] wasi:cli/terminal-stdin@0.3.0 (via logical-via-shim) [get-terminal-stdin]
      - import [host] wasi:cli/terminal-stdout@0.3.0 (via logical-via-shim) [get-terminal-stdout]
      - import [host] wasi:clocks/system-clock@0.3.0 (via logical-via-shim) [now]
      - export [host] wasi:cli/run@0.3.0 (via logical-via-shim) [run]
    Canonical ABI:
      - context.get
      - context.set
      - stream.new
      - stream.drop-readable
      - future.drop-readable
      - future.drop-readable
      - lower (component-func=0)
      - resource.drop (resource-type=28)
      - resource.drop (resource-type=29)
      - stream.cancel-read
      - stream.cancel-write
      - stream.drop-readable
      - stream.drop-writable
      - subtask.cancel
      - subtask.drop
      - waitable-set.new
      - waitable.join
      - waitable-set.drop
      - lower (component-func=1)
      - lower (component-func=2)
      - lower (component-func=3)
      - lower (component-func=4)
      - lower (component-func=5, async)
      - future.read (memory=module[0]::memory, async)
      - lower (component-func=6, memory=module[0]::memory)
      - future.read (memory=module[0]::memory, async)
      - stream.write (memory=module[0]::memory, async)
      - waitable-set.wait (memory=module[0]::memory)
      - waitable-set.poll (memory=module[0]::memory)
      - lower (component-func=7, encoding=utf8, memory=module[0]::memory, realloc=module[1]::7)
      - lower (component-func=8, memory=module[0]::memory)
      - lower (component-func=9, memory=module[0]::memory)
      - lower (component-func=10, memory=module[0]::memory)
      - lower (component-func=11, memory=module[0]::memory)
```

## JSON出力の例

`--format json` を指定すると、`schema_version` を含む機械可読なJSONが出力されます。以下は `09-component-p1-adapter` に `--hide-shims --hide-adapters --format json` を指定した実際の出力結果です。

```sh
wasm-abi-ls .tmp/fixtures/09-component-p1-adapter/component.wasm --hide-shims --hide-adapters --format json
```

```json
{
  "schema_version": "1.0",
  "input_kind": "component",
  "file_size": 1007,
  "summary": {
    "core_module_count": 1,
    "nested_component_count": 0,
    "has_multi_instantiation": false,
    "has_shared_memory": false,
    "has_memory64": false,
    "has_multi_memory": false
  },
  "root_component": {
    "path": "root",
    "index": 0,
    "offset": 0,
    "byte_size": 1007,
    "sections": [
      {
        "name": "component-type",
        "offset": 10,
        "byte_size": 35
      },
      {
        "name": "component-import",
        "offset": 47,
        "byte_size": 26
      },
      {
        "name": "alias",
        "offset": 75,
        "byte_size": 21
      },
      {
        "name": "core-module",
        "offset": 98,
        "byte_size": 94
      },
      {
        "name": "core-module",
        "offset": 195,
        "byte_size": 206
      },
      {
        "name": "core-module",
        "offset": 404,
        "byte_size": 138
      },
      {
        "name": "core-module",
        "offset": 544,
        "byte_size": 83
      },
      {
        "name": "core-instance",
        "offset": 629,
        "byte_size": 4
      },
      {
        "name": "alias",
        "offset": 635,
        "byte_size": 29
      },
      {
        "name": "canon",
        "offset": 666,
        "byte_size": 10
      },
      {
        "name": "core-instance",
        "offset": 678,
        "byte_size": 27
      },
      {
        "name": "alias",
        "offset": 707,
        "byte_size": 9
      },
      {
        "name": "core-instance",
        "offset": 718,
        "byte_size": 27
      },
      {
        "name": "alias",
        "offset": 747,
        "byte_size": 14
      },
      {
        "name": "core-instance",
        "offset": 763,
        "byte_size": 42
      },
      {
        "name": "component-type",
        "offset": 807,
        "byte_size": 5
      },
      {
        "name": "alias",
        "offset": 814,
        "byte_size": 12
      },
      {
        "name": "canon",
        "offset": 828,
        "byte_size": 6
      },
      {
        "name": "component-export",
        "offset": 836,
        "byte_size": 9
      },
      {
        "name": "custom:component-name",
        "offset": 848,
        "byte_size": 159
      }
    ],
    "core_modules": [
      {
        "path": "module[2]",
        "index": 2,
        "offset": 404,
        "byte_size": 138,
        "name": "user_app",
        "sections": [
          {
            "name": "type",
            "offset": 414,
            "byte_size": 12
          },
          {
            "name": "import",
            "offset": 428,
            "byte_size": 35
          },
          {
            "name": "function",
            "offset": 465,
            "byte_size": 2
          },
          {
            "name": "memory",
            "offset": 469,
            "byte_size": 3
          },
          {
            "name": "export",
            "offset": 474,
            "byte_size": 19
          },
          {
            "name": "code",
            "offset": 495,
            "byte_size": 16
          },
          {
            "name": "custom:name",
            "offset": 513,
            "byte_size": 29
          }
        ],
        "types": [
          {
            "index": 0,
            "kind": {
              "kind": "func",
              "params": [
                "i32",
                "i32",
                "i32",
                "i32"
              ],
              "results": [
                "i32"
              ]
            },
            "display": "(i32, i32, i32, i32) -> i32"
          },
          {
            "index": 1,
            "kind": {
              "kind": "func",
              "params": [],
              "results": []
            },
            "display": "()"
          }
        ],
        "has_rec_group": false,
        "has_name_section": true,
        "has_start_section": false,
        "function_names": {
          "0": "fd_write"
        },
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
        "imports": [
          {
            "module": "wasi_snapshot_preview1",
            "name": "fd_write",
            "kind": "func",
            "index": 0,
            "signature": {
              "kind": "func",
              "type_index": 0,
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
        ],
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
            "name": "_start",
            "kind": "func",
            "index": 1,
            "signature": {
              "kind": "func",
              "type_index": 1,
              "params": [],
              "results": []
            }
          }
        ],
        "producers": [],
        "abi_profiles": [
          "wasi-preview1"
        ],
        "abi_evidence": [
          {
            "profile": "wasi-preview1",
            "symbol": "_start",
            "reason": "exports WASI Preview 1 command entry point"
          },
          {
            "profile": "wasi-preview1",
            "symbol": "wasi_snapshot_preview1::fd_write",
            "reason": "imports WASI Preview 1 interface"
          }
        ],
        "execution_models": [
          "command"
        ],
        "wit_interfaces": [
          {
            "id": {
              "raw": "wasi:cli/stdout@0.2.0",
              "namespace": "wasi",
              "package": "cli",
              "interface": "stdout",
              "version": "0.2.0"
            },
            "direction": "import",
            "scope": "host",
            "items": [
              "write-via-stream"
            ],
            "via_canonical_op": "logical-via-adapter"
          }
        ],
        "canonical_ops": [
          {
            "index": 1,
            "op": "lift",
            "is_async": false,
            "options": {
              "is_async": false,
              "gc": false
            },
            "core_func": {
              "module_index": 2,
              "module_path": "module[2]",
              "instance_id": "core_inst[6]",
              "entity_index": 1,
              "export_name": "_start"
            },
            "type_index": 1,
            "associated_modules": [
              "module[2]"
            ]
          }
        ],
        "role": {
          "role": "user",
          "evidence": [
            {
              "confidence": "deterministic",
              "signal": "component-export-provider",
              "detail": "module exports are lifted to the Component boundary"
            },
            {
              "confidence": "deterministic",
              "signal": "entry-point-export",
              "detail": "exports `_start` or `_initialize` entry point"
            },
            {
              "confidence": "heuristic",
              "signal": "wasi-p1-consumer",
              "detail": "imports WASI Preview 1 functions as an application consumer"
            }
          ]
        }
      }
    ],
    "nested_components": [],
    "imports": [
      {
        "index": 0,
        "name": "wasi:cli/stdout@0.2.0",
        "kind": "instance",
        "type_summary": "instance (1 exports)"
      }
    ],
    "exports": [
      {
        "index": 0,
        "name": "run",
        "kind": "func",
        "item_index": 1,
        "source_instance_id": "core_inst[6]",
        "source_module_path": "module[2]"
      }
    ],
    "wiring": {
      "core_instances": [
        {
          "id": "core_inst[0]",
          "index": 0,
          "kind": {
            "kind": "instantiate",
            "module_index": 3,
            "module_path": "module[3]"
          }
        },
        {
          "id": "core_inst[1]",
          "index": 1,
          "kind": {
            "kind": "from-exports",
            "export_count": 1
          }
        },
        {
          "id": "core_inst[2]",
          "index": 2,
          "kind": {
            "kind": "instantiate",
            "module_index": 0,
            "module_path": "module[0]"
          }
        },
        {
          "id": "core_inst[3]",
          "index": 3,
          "kind": {
            "kind": "from-exports",
            "export_count": 1
          }
        },
        {
          "id": "core_inst[4]",
          "index": 4,
          "kind": {
            "kind": "instantiate",
            "module_index": 1,
            "module_path": "module[1]"
          }
        },
        {
          "id": "core_inst[5]",
          "index": 5,
          "kind": {
            "kind": "from-exports",
            "export_count": 1
          }
        },
        {
          "id": "core_inst[6]",
          "index": 6,
          "kind": {
            "kind": "instantiate",
            "module_index": 2,
            "module_path": "module[2]"
          }
        }
      ],
      "component_instances": [
        {
          "id": "comp_inst[0]",
          "index": 0,
          "kind": {
            "kind": "imported",
            "import_name": "wasi:cli/stdout@0.2.0"
          }
        }
      ],
      "edges": [
        {
          "id": "edge[2]",
          "target_instance_id": "core_inst[6]",
          "target_module_index": 2,
          "target_module_path": "module[2]",
          "import_module": "wasi_snapshot_preview1",
          "import_name": "fd_write",
          "source": {
            "kind": "core-module-export",
            "instance_id": "core_inst[4]",
            "module_index": 1,
            "module_path": "module[1]",
            "export_name": "fd_write"
          }
        }
      ],
      "module_instantiation_counts": {
        "0": 1,
        "1": 1,
        "2": 1,
        "3": 1
      },
      "has_multi_instantiation": false
    },
    "canonical_ops": [
      {
        "index": 1,
        "op": "lift",
        "is_async": false,
        "options": {
          "is_async": false,
          "gc": false
        },
        "core_func": {
          "module_index": 2,
          "module_path": "module[2]",
          "instance_id": "core_inst[6]",
          "entity_index": 1,
          "export_name": "_start"
        },
        "type_index": 1,
        "associated_modules": [
          "module[2]"
        ]
      }
    ],
    "wit_interfaces": [
      {
        "id": {
          "raw": "wasi:cli/stdout@0.2.0",
          "namespace": "wasi",
          "package": "cli",
          "interface": "stdout",
          "version": "0.2.0"
        },
        "direction": "import",
        "scope": "host",
        "items": [
          {
            "name": "write-via-stream",
            "kind": "func",
            "signature": "(data: string)"
          }
        ]
      }
    ],
    "wit_mappings": [],
    "logical_wit_relations": [
      {
        "user_module_path": "module[2]",
        "user_module_index": 2,
        "direction": "import",
        "interface_id": "wasi:cli/stdout@0.2.0",
        "item_name": "write-via-stream",
        "via_modules": [
          "module[1]",
          "module[0]"
        ],
        "via_roles": [
          "adapter",
          "shim"
        ],
        "source_core_import": "wasi_snapshot_preview1::fd_write"
      }
    ]
  },
  "filter": {
    "hide_shims": true,
    "hide_adapters": true,
    "total_core_modules": 4,
    "matched_core_modules": 1,
    "hidden_shims": 2,
    "hidden_adapters": 1
  }
}
```

## 不正入力とエラー終了コードの実行結果

不正なバイナリ入力、存在しないファイル、およびフィルタ未一致のケースでも、CLIはパニックしません。エラー種別に応じた終了コードと構造化エラーメッセージを標準エラー出力へ返します。終了コード `2` はCLI引数の解析エラー用として `clap` に予約されています。なお、`--module` の正常一致や `--color` の切替挙動はユニットテストおよびCLI統合テストで検証しています。

| ケース | 終了コード | エラー種別 |
| --- | --- | --- |
| `17-invalid-bad-magic` | 3 | `invalid_magic` |
| `18-invalid-truncated-component` | 3 | `unexpected_eof` |
| 未一致の `--module` フィルタ | 4 | 該当モジュールなし |
| 存在しないファイル指定 | 1 | `io` |

各ケースの実行コマンドと標準エラー出力は次のとおりです。

```sh
wasm-abi-ls .tmp/fixtures/17-invalid-bad-magic/invalid.wasm --color never
```

```text
error [invalid_magic]: invalid WebAssembly magic number at offset 0
```

```sh
wasm-abi-ls .tmp/fixtures/18-invalid-truncated-component/truncated.wasm --color never
```

```text
error [unexpected_eof]: unexpected end of WebAssembly input at offset 10: truncated embedded section: expected bytes 10..103, available 40
```

```sh
wasm-abi-ls .tmp/fixtures/01-core-all-entities/module.wasm --module nonexistent --color never
```

```text
error: no modules matched filter (--module 'nonexistent')
```

```sh
wasm-abi-ls .tmp/fixtures/does-not-exist.wasm --color never
```

```text
error [io]: I/O error reading '.tmp/fixtures/does-not-exist.wasm': No such file or directory (os error 2)
```

## 制限事項と対象外範囲

この実行結果には次の制限事項と対象外範囲があります。

- フェーズ3専用の機能とフィクスチャ5件
- ツールチェーン更新に伴う実ビルド出力の変動
- フィルタ適用時の詳細一覧の粒度

フェーズ3で実装予定の `target_features` 解析、低レベルメモリおよびスタック規約の詳細解析、ABI不整合診断エンジンは今回の出力対象に含まれていません。これに伴い、`docs/test-cases.md` の全18フィクスチャのうちフェーズ3専用の5件である `04-core-stripped-features`、`13-diag-cabi-contract`、`14-diag-wasi-version-skew`、`15-diag-lowlevel-mismatch`、`16-diag-p1-adapter-anomalies` は本記録の対象外としています。

`05`、`06`、`10`、`11` などの実ビルドケースでは、`rustc` や `wit-component` のバージョン更新に伴ってバイトサイズ、セクション数、補助モジュール数、WASIのパッチバージョンが変わる可能性があります。

`--interface` は対象インターフェースに関わるCoreモジュールとComponentレベルのWIT一覧を絞り込む動作です。抽出されたモジュール内部のWIT一覧とCanonical ABI一覧は省略されません。また、`--hide-shims` や `--hide-adapters` などのフィルタ適用時は配下に表示対象のCoreモジュールが残らないネストComponentをツリーから剪定します。
