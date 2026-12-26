# テストケース仕様書

この文書は `wasm-abi-ls` の実装に先行して整備するテスト対象フィクスチャ群とテストケースの仕様を定義します。全18件のフィクスチャはソースコードとビルドスクリプトで管理し、生成バイナリはリポジトリへコミットしません。

## 目的と位置づけ

この仕様書は Phase 1からPhase 3までの主要機能と異常系を実装前に具体化するための基準です。テストコードを書く前にフィクスチャと期待値JSONをそろえることで、パーサー設計、ABI分類、診断コード体系の認識を固定します。各フィクスチャの機械可読な期待値は `fixtures/cases` 配下の `expected.json` に格納します。

## フィクスチャの分類とビルド方式

フィクスチャは生成方式の観点で次の2系統に分類します。

- 合成フィクスチャ
- 実ツールチェーン生成フィクスチャ

合成フィクスチャはWATソース、`wasm-tools` によるメタデータ操作とstrip処理、Pythonによるカスタムセクション追記、不正入力バイト列生成で構成します。不正入力バイト列生成ではプレーンテキストをそのままコピーする方式と、妥当なComponentバイナリを先頭40バイトで切断する方式を使い分けます。これにより5種類のエンティティ収録や境界異常、診断発火条件を小さく決定論的に再現します。

実ツールチェーン生成フィクスチャは `rustc` による4つのWASIターゲットのビルド結果と、`wac plug` によるコンポーネント合成結果で構成します。使用するRustターゲットは `wasm32-wasip1`、`wasm32-wasip1-threads`、`wasm32-wasip2`、`wasm32-wasip3` です。実環境で生成される複雑なセクション構成、プロデューサー情報、ターゲット機能、非同期Canonical ABI操作を確認する役割を担います。

必要ツールとディレクトリ構成は [fixtures/README.md](../fixtures/README.md) にまとめています。全フィクスチャの生成と検証は、リポジトリ直下から次のコマンドで実行します。

```sh
python3 fixtures/scripts/build_fixtures.py --verify
```

すべての生成バイナリは `.tmp/fixtures/` 配下へ出力します。このディレクトリは `.gitignore` に登録しており、追跡対象から外します。あわせて `.github/workflows/fixtures.yml` のGitHub Actionsワークフローでも、`main` へのpushおよびプルリクエストごとに同じ検証コマンドを `ubuntu-latest` 上で実行します。

## テストケース一覧

全18件のフィクスチャID、カテゴリ、ビルド種別、対象フェーズ、関連イシュー、主な検証観点は次の表のとおりです。

| ケースID | カテゴリ | ビルド種別 | 対象フェーズ | 関連イシュー | 主な検証観点 |
| --- | --- | --- | --- | --- | --- |
| `01-core-all-entities` | Core単体 | `wat-core` | 1 | `#5`, `#6`, `#7` | 5種類のCoreエンティティ、`rec` グループ、`name` セクション |
| `02-core-abi-profiles` | Core単体 | `wat-core` | 1 | `#7` | 複数ABIプロファイルの併存と根拠シンボル抽出 |
| `03-core-reactor-lowlevel` | Core単体 | `wat-core` | 1, 3 | `#6`, `#7`, `#14`, `#15` | Reactor規約、`memory64`、マルチメモリ、スタック規約、`producers`、`target_features` |
| `04-core-stripped-features` | Core単体 | `wat-core` | 3 | `#14` | strip済みモジュールの宣言値不在と観測機能の分離 |
| `05-core-rust-wasip1` | 実ビルドWASI | `rust-core` | 1, 3 | `#6`, `#7`, `#14`, `#15` | `wasm32-wasip1` 実ビルドのCommand Core Wasm |
| `06-core-rust-wasip1-threads` | 実ビルドWASI | `rust-core` | 1, 3 | `#6`, `#14`, `#15` | `wasm32-wasip1-threads` 実ビルドの `shared` メモリと `atomics` |
| `07-component-single-canonical` | Component構成 | `wat-component` | 1, 2 | `#5`, `#6`, `#7`, `#9`, `#10`, `#11` | `canon lift`、`canon lower`、`resource` 操作、独自WIT |
| `08-component-nested-multi-inst` | Component構成 | `wat-component` | 1, 2 | `#5`, `#9` | ネストComponentと同一モジュールの複数回インスタンス化 |
| `09-component-p1-adapter` | Component構成 | `wat-component` | 2 | `#9`, `#11`, `#12` | Preview 1アダプタとシムの役割分類および論理WIT関係 |
| `10-component-rust-wasip2` | 実ビルドWASI | `rust-component` | 1, 2, 3 | `#5` から `#15` | `wasm32-wasip2` 実ビルドのWASI 0.2 Component |
| `11-component-rust-wasip3` | 実ビルドWASI | `rust-component` | 1, 2, 3 | `#5` から `#15` | `wasm32-wasip3` 実ビルドのWASI 0.3と非同期Canonical ABI |
| `12-component-wac-composed` | WAC合成 | `wac-plug` | 2, 3 | `#9`, `#11`, `#12`, `#18` | `wac plug` 合成による複数Component配線と内部解決 |
| `13-diag-cabi-contract` | 診断異常系 | `wat-component` | 3 | `#16` | `cabi_realloc` 不正型、エンコーディング混在、孤立 `cabi_post_*` |
| `14-diag-wasi-version-skew` | 診断異常系 | `wat-component` | 3 | `#16` | 同一WASIパッケージのsemver混在 |
| `15-diag-lowlevel-mismatch` | 診断異常系 | `wat-component` | 3 | `#16` | `shared` メモリ混在と `target_features` 宣言衝突 |
| `16-diag-p1-adapter-anomalies` | 診断異常系 | `wat-component` | 3 | `#16` | 未アダプト境界漏出と未使用かつ重複したアダプタ |
| `17-invalid-bad-magic` | 不正入力 | `raw-bytes` | 1 | `#5`, `#8` | 不正マジックナンバーでの安全なエラー返却 |
| `18-invalid-truncated-component` | 不正入力 | `truncated-component` | 1 | `#5`, `#8` | セクション途中切断バイナリでの安全なエラー返却 |

## カテゴリ別詳細

以下では一覧表のID順から検証カテゴリ別の順へ並べ替えて、各フィクスチャの構成を説明します。

### Core単体フィクスチャ

`01-core-all-entities` は `func`、`table`、`memory`、`global`、`tag` の5種類をimportとexportの両方に含みます。`rec` グループ、マルチバリュー、`name` セクションのモジュール名と関数名も備えます。

`02-core-abi-profiles` はWASI Preview 1、Emscripten、`wasm-bindgen`、Canonical ABIのマーカーを1モジュールに混在させます。複数プロファイルの併存判定と根拠シンボルの記録を確認します。

`03-core-reactor-lowlevel` は `_initialize` を持つReactor型モジュールです。`memory64` を含むマルチメモリ、`__stack_pointer` などのスタック関連シンボル、`__indirect_function_table`、`producers`、`target_features` を備えます。

`04-core-stripped-features` は `simd128` と `bulk-memory` の命令を含みますが、カスタムセクションを全削除してあります。宣言済み機能が空の状態で、実命令由来の観測機能を別フィールドへ記録できるかを検証します。

### Component配線、WIT、アダプタのフィクスチャ

`07-component-single-canonical` は `canon lift`、`canon lower`、`cabi_realloc`、`cabi_post_greet`、`utf8` エンコーディング、`resource.new`、`resource.drop`、`resource.rep` を含みます。バージョンなしの独自WITインターフェース `acme:demo/greeter` と `acme:demo/log` を持ちます。lower操作用のメモリを保持する補助モジュールを別で持つため、内包Coreモジュール数は2です。

`08-component-nested-multi-inst` はネストしたサブComponentを1つ含み、内包Coreモジュール数は2です。同一Coreモジュール `$worker` を `$w1` と `$w2` の2回インスタンス化します。

`09-component-p1-adapter` はユーザーモジュール、Preview 1アダプタ、転送シム、lower用メモリ保持モジュールの4つのCoreモジュールで構成します。アダプタモジュールには `wit-component:adapter` の `producers` メタデータを付与し、役割分類の根拠追跡を確認します。期待値JSONの `module_roles_include` では `user`、`adapter`、`shim` の3役割を確認します。

### 実ビルドWASIとWAC合成フィクスチャ

実ビルドおよびWAC合成の期待値は手元環境で生成したバイナリを `wasm-tools` で実測して確定させました。

`05-core-rust-wasip1` は `wasi_snapshot_preview1` の関数群をimportし、`_start` と `__main_void` をexportするCommand型Core Wasmです。`producers` には `rustc` と `clang` が記録されます。`target_features` には `+bulk-memory`、`+multivalue`、`+mutable-globals`、`+reference-types` などが含まれます。

`06-core-rust-wasip1-threads` は `rustflags` に `target-feature=+atomics,+bulk-memory,+mutable-globals` を明示指定してビルドします。`AtomicU32` を使用し、`env::memory` を `shared` メモリとしてimportしたうえでre-exportします。`start` セクション、`wasi_thread_start`、`wasi_snapshot_preview1::sched_yield`、および `+atomics` の宣言と観測命令を含みます。

`10-component-rust-wasip2` は実測時点で3つのCoreモジュールと1つのネストComponentを内包し、期待値JSONでは下限値で規定します。`wasi:cli/stdout`、`wasi:cli/exit`、`wasi:io/streams`、`wasi:cli/run` などのWASI 0.2インターフェースを持ちます。`producers` には `rustc`、`clang`、`wit-component`、`wit-bindgen-rust` が含まれ、`canon lift`、`canon lower`、`resource.drop` を観測しています。

`11-component-rust-wasip3` は実測時点で3つのCoreモジュールと1つのネストComponentを内包し、期待値JSONでは下限値で規定します。実測では `wasi:cli/stdout@0.3.0` や `wasi:cli/run@0.3.0` などのWASI 0.3インターフェースを持ちました。パッチバージョン変動を避けるため、期待値JSONでは `wasi:cli/stdout@0.3` のようにマイナーバージョンまでを指定します。通常のCanonical ABI操作に加え、`stream.new`、`stream.write`、`future.read`、`subtask.cancel`、`subtask.drop`、`context.get`、`context.set` といった非同期操作を観測しています。

`12-component-wac-composed` は `plug.wat` と `socket.wat` を `wac plug` で合成します。出力は2つのネストComponent配下に `math` と `app` のCoreモジュールを持ちます。`acme:math/ops@0.1.0` を内部配線で閉じて、`acme:app/run@0.1.0` のみを外部へexportします。

### 診断異常系フィクスチャ

診断異常系の各ケースは `wasm-tools validate --features all` を通過する妥当なバイナリとして構成します。構文エラーではなくABI契約違反や不整合を検出できるかを確認します。

`13-diag-cabi-contract` では、モジュール0が引数の不足した `cabi_realloc` と、`canon lift` から参照されない `cabi_post_orphan` をexportします。`canon lift` 自体は正常シグネチャの `real_realloc` を参照させて、バイナリ全体の妥当性を保ちます。さらにモジュール0は `utf8`、モジュール1は `utf16` で `canon lift` します。

`14-diag-wasi-version-skew` は同一パッケージ `wasi:io` に対して `0.2.0` と `0.2.2` を混在してlowerします。

`15-diag-lowlevel-mismatch` はモジュール0に非 `shared` メモリ、モジュール1に `shared` メモリと `v128` 命令を配置します。モジュール1の `target_features` には `-simd128` と `+atomics` を付与し、宣言と実命令の衝突を再現します。

`16-diag-p1-adapter-anomalies` は未アダプトの境界importと、参照されない2つの重複アダプタモジュールを含みます。Component Modelはextern名にアンダースコアを許容しません。そのためバイナリ妥当性を保つ目的で、境界import名はkebab-caseの `wasi-snapshot-preview1` と `fd-write` を使用します。

### 不正入力系フィクスチャ

`17-invalid-bad-magic` はWasmマジックナンバーを持たないプレーンテキストバイト列です。`expected.json` では `valid_wasm: false` と `parse_error: "invalid_magic"` を規定します。

`18-invalid-truncated-component` は妥当なComponentバイナリを先頭40バイトで切断したデータです。`expected.json` では `valid_wasm: false` と `parse_error: "unexpected_eof"` を規定します。

両ケースともパーサーがパニックせず構造化エラーを返す前提です。CLIテスト実装時には、これらが非0終了コードを返すこともあわせて検証します。

## 期待値JSON契約の設計方針

`expected.json` は `fixtures/schema/expected.schema.json` に沿ったアサーション仕様です。将来の `wasm-abi-ls --format json` 出力契約の雛形として位置づけています。環境差による脆い失敗を避けるため、厳密一致と包含判定を使い分けます。

| キー区分 | 主なフィールド | 判定方針 |
| --- | --- | --- |
| 入力とエラー種別 | `input_kind`, `parse_error` | 厳密一致 |
| 固定できる構成数 | `core_module_count` | 厳密一致 |
| 構成数の下限 | `core_module_count_min`, `nested_component_count_min` | 下限判定 |
| 論理フラグ | `has_rec_group`, `has_name_section`, `has_multi_instantiation`, `has_shared_memory`, `has_memory64`, `has_multi_memory`, `producers_present`, `declared_target_features_empty`, `diagnostics_none` | 厳密一致 |
| 識別名 | `module_name` | 厳密一致 |
| 集合とシグネチャ | `abi_profiles_include`, `abi_evidence_include`, `entity_kinds_include`, `function_names_include`, `imports_include`, `exports_include`, `wit_interfaces_include`, `canonical_ops_include`, `string_encodings_include`, `module_roles_include`, `execution_models_include`, `stack_symbols_include`, `producers_include`, `declared_target_features_include`, `observed_features_include`, `diagnostics_include` | 包含判定 |
| 補足情報 | `notes` | テスト判定対象外 |

実ビルドケースにおけるバイトサイズ、`rustc` や `wasi-sdk` のバージョン、WASI 0.2やWASI 0.3のパッチバージョン、ツールが生成する補助モジュール数は環境で変動します。そのため下限値と包含判定で規定します。また `nested_component_count_min` は合成ケースの `08` と `wac plug` ケースの `12` でも利用します。`declared_target_features_include` と `declared_target_features_empty` はカスタムセクションの宣言値を表し、`observed_features_include` は実命令や構造から観測した使用機能を表します。

`expected.schema.json` に定義されている enum 値のうち、`parse_error` の `malformed`、`string_encodings_include` の `compact-utf16`、`module_roles_include` の `resource-helper`、`execution_models_include` の `library`、診断重大度の `info`、`target_features.prefix` の `=` は現18フィクスチャでは未使用です。これらは今後の拡張に向けた予約値です。

## 診断コードリファレンス

診断異常系フィクスチャで検証する診断コードと重大度は次の表のとおりです。

| 診断コード | 重大度 | 発火条件 | 検証フィクスチャ |
| --- | --- | --- | --- |
| `ABI001` | `error` | `cabi_realloc` の型シグネチャが規定と一致しない | `13-diag-cabi-contract` |
| `ABI002` | `warning` | 同一Component内で異なる文字列エンコーディングが混在する | `13-diag-cabi-contract` |
| `ABI003` | `warning` | `canon lift` から参照されない孤立した `cabi_post_*` export が存在する | `13-diag-cabi-contract` |
| `WASI001` | `warning` | 同一WASIパッケージで異なるsemverバージョンが混在する | `14-diag-wasi-version-skew` |
| `MEM001` | `error` | 同一Component内で `memory32` と `memory64` が混在する | 未作成 |
| `MEM002` | `warning` | 同一Component内で非 `shared` メモリと `shared` メモリが混在する | `15-diag-lowlevel-mismatch` |
| `FEAT001` | `error` | `target_features` の禁止宣言と実命令の使用機能が衝突する | `15-diag-lowlevel-mismatch` |
| `ADAPT001` | `warning` | 未アダプトのPreview 1系インターフェースがComponent境界に露出している | `16-diag-p1-adapter-anomalies` |
| `ADAPT002` | `warning` | 未使用または重複したPreview 1アダプタモジュールが存在する | `16-diag-p1-adapter-anomalies` |

## 制約事項と対象外範囲

このフィクスチャ集には次の制約事項と対象外範囲があります。

- Component内での `memory64` 混在ケースの未収録
- 検証スクリプトによる部分検査の範囲
- 特定ランタイムのバージョン固有の互換性判定
- strip済みバイナリにおける宣言メタデータの復元
- Rustコンパイラおよびツールチェーン更新に伴う実ビルド細部の変動

`MEM001` は診断コード体系に含めています。現時点のComponentフィクスチャでは `memory32` と `memory64` の混在ケースは未収録です。これはPhase 3の診断実装イシュー `#16` にて、Component Model仕様と `wasm-tools validate --features all` の許容範囲を確認したうえで追加する方針です。単体Core Wasmの `memory64` 自体は `03-core-reactor-lowlevel` で検証します。

現在の `build_fixtures.py --verify` は `expected.json` の必須キー、ID一致、ビルド種別、診断コードなどの部分検査と、`wasm-tools validate --features all` の実行のみを行います。`expected.schema.json` による完全なJSON Schema検証や、`expect` 内のシンボルおよび診断結果とバイナリの自動照合はまだ行っていません。自動照合は `wasm-abi-ls` 本体の実装後にテストスイートとして整備します。

`wasmtime` など特定ランタイム固有のバージョン互換性マトリクスは対象外です。`04-core-stripped-features` のようにstripされたバイナリでは、`producers` や宣言済み `target_features` を復元できません。そのため実命令から観測された機能との区別のみを要求します。

CIとローカルで `rustc`、`wasm-tools`、`wac` のバージョンを厳密に固定していないため、ツール更新時に生成バイナリのサイズ、内部補助モジュール数、パッチバージョンが変わる可能性があります。この変動は `expected.json` の下限値と包含判定で吸収しますが、将来的に破壊的な出力変更が起きた場合は `expected.json` の再観測と更新が必要です。
