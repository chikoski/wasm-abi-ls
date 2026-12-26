# テストフィクスチャ

このディレクトリは、`wasm-abi-ls` の解析機能と診断機能を検証するためのフィクスチャ群を管理します。バイナリファイルである `.wasm` はコミットせず、ソースと再現スクリプトから都度生成します。

## ディレクトリ構成

フィクスチャは以下の3つのディレクトリに分けて配置します。

- `cases`
- `schema`
- `scripts`

`cases` 配下には18件のテストケースをディレクトリ単位で格納します。各ディレクトリにはWATやRustなどの入力ソースと、機械可読な期待値仕様である `expected.json` を置きます。`schema` には `expected.json` のJSON Schemaである `expected.schema.json` を配置します。`scripts` には全ケースを一括生成および検証する `build_fixtures.py` を格納します。

## 必要ツール

全フィクスチャの生成と検証には、次のツールが必要です。

- Python 3
- `rustc`
- `wasm-tools`
- `wac`

`rustc` では次の4つのWebAssemblyターゲットを使用します。

- `wasm32-wasip1`
- `wasm32-wasip1-threads`
- `wasm32-wasip2`
- `wasm32-wasip3`

`wasm-tools` はWAT解析、メタデータ付与、strip処理、および妥当性検証に利用します。`wac` は `12-component-wac-composed` における `wac plug` 合成に利用します。

## 実行方法

リポジトリ直下から次のコマンドを実行すると、全18フィクスチャが `.tmp/fixtures/` へ生成され、検証まで連続して実行されます。

```sh
python3 fixtures/scripts/build_fixtures.py --verify
```

特定のフィクスチャのみを再生成したい場合は、`--only` オプションにケースIDを指定します。

```sh
python3 fixtures/scripts/build_fixtures.py --verify --only 11-component-rust-wasip3
```

検証処理では、妥当な16フィクスチャに対して `wasm-tools validate --features all` が成功することを確認します。あわせて不正な2フィクスチャに対して同じコマンドが失敗することを確認し、全18件の `expected.json` の必須キーと整合性も検査します。

## 期待値JSONの概要

各 `expected.json` は将来の `wasm-abi-ls --format json` 出力契約の雛形となるアサーション仕様です。固定できる構造は厳密値で定義します。一方で実ビルド時に環境差で変動するバイトサイズ、コンパイラパッチバージョン、補助モジュール数は `core_module_count_min` や各種 `*_include` で表現します。各ケースの詳しい検証観点は [test-cases.md](../docs/test-cases.md) を参照してください。
