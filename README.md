# cornix-health

Rust + [iced](https://iced.rs/) で作る、分割キーボード **Cornix**（RMK V1.12 / nRF52840）向けの軽量トレイ常駐ヘルスモニタです。

## 目的 / ロードマップ

- [x] `iced` の最小ウィンドウ雛形
- [x] Windows PnP（`CfgMgr32`）経由で USB 認識状態（`VID_E118&PID_0001`）を取得
- [x] BLE 接続状態・バッテリー残量（`{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`）・最終更新時刻を表示
- [x] 定期更新（`iced::time::every` の `Subscription`、3秒間隔）
- [x] `--dump` CLI 確認モード
- [x] タスクトレイ常駐起動（`tray-icon`）— 左クリックで表示切替、右クリックで「表示 / 隠す・今すぐ更新・終了」、`×` でトレイに収納
- [x] 専用分割キーボードアイコン（`.exe` 埋め込み / ウィンドウ / 動的カラートレイ）
- [ ] （将来・ファームウェア改修時）左右個別バッテリー残量（`L`/`R`）・RMK の `LayerChangeEvent` 受信表示

## トレイアイコンの色

- **青**: USB 接続中（BLE 切断）
- **緑**: BLE 接続中（リアルタイム残量取得可）
- **黄**: バッテリー残量 20% 未満
- **灰**: USB / BLE ともに未接続

## 判明している制約（実機確認済み）

- **USB モード中は PC との BLE 接続が切れる**ため、BLE バッテリー残量は最後に接続していた時のキャッシュ値になります（USB 接続中の充電で残量が上がることは確認済み）。
- 純正 V1.12 ファームウェアは **BLE `Battery Service (0x180F)` / `0x2A19` を 1 本のみ公開** しており（RMK の `Peripheral Battery Service` `061686b6-...` も未搭載）、右ハーフ個別の残量は PC から取得できません。
- 純正 V1.12 ファームウェアは **`LayerChangeEvent` を内部バスのみで扱っており、USB/BLE 経由で PC へ通知する機能は未搭載**です。

## ビルド・実行

```sh
# タスクトレイ起動（ウィンドウ非表示で常駐）
cargo run

# 起動直後にウィンドウを表示する
cargo run -- --show

# GUI を開かずに現在値だけ確認
cargo run -- --dump

# タップダンスの打鍵時間の集計を表示（health-0.12 以降を USB 接続時）
cargo run -- --tap-stats
```

## カスタムファームウェア

[firmware/](./firmware/) に、純正 V1.12 UF2 の実バイナリとピン配置を突合検証済みの RMK（nRF52840）ビルド土台を配置しています。
詳細は [firmware/README.md](./firmware/README.md) を参照してください。
