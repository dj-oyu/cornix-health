# cornix-health

Rust + [iced](https://iced.rs/) で作る、分割キーボード **Cornix**（RMK V1.12 / nRF52840）向けの軽量ヘルスモニタです。

## 目的 / ロードマップ

- [x] `iced` の最小ウィンドウ雛形
- [x] Windows PnP（`CfgMgr32`）経由で USB 認識状態（`VID_E118&PID_0001`）を取得
- [x] BLE 接続状態・バッテリー残量（`{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`）・最終更新時刻を表示
- [x] 定期更新（`iced::time::every` の `Subscription`、3秒間隔）
- [x] `--dump` CLI 確認モード
- [ ] タスクトレイ常駐（`tray-icon`）
- [ ] （将来・任意）`RegisterHotKey` で `F13`〜`F24` のみを受け取る手動レイヤー表示
- [ ] （将来・ファームウェア改修時）RMK の `LayerChangeEvent` を Raw HID で受信表示

## 判明している制約（実機確認済み）

- **USB モード中は PC との BLE 接続が切れる**ため、BLE バッテリー残量は最後に接続していた時のキャッシュ値になります（USB 接続中の充電で残量が上がることは確認済み）。
- 純正 V1.12 ファームウェアは **`LayerChangeEvent` を内部バスのみで扱っており、USB/BLE 経由で PC へ通知する機能は未搭載**です。

## ビルド・実行

```sh
cargo run
```

GUI を開かずに現在値だけ確認する場合:

```sh
cargo run -- --dump
```
