# Cornix Custom RMK Firmware

`cornix-health` 向けのカスタム **RMK（Rust / nRF52840）** ファームウェア土台です。
ピン配置・USB VID/PID・Vial UID・Flash 開始アドレスはすべて **純正 V1.12 UF2（`cornix-left.uf2` / `cornix-right.uf2`）の実バイナリと突合検証済み** です。

## 検証済みハードウェア構成

| 項目 | Central（左） | Peripheral（右） |
|---|---|---|
| MCU | nRF52840 | nRF52840 |
| Flash base | `0x00001000` (Adafruit BL) | `0x00001000` (Adafruit BL) |
| `row_pins` | `P0_30, P0_31, P0_29, P0_02` | `P1_09, P0_28, P0_03, P1_10` |
| `col_pins` | `P0_28, P0_03, P1_10, P1_11, P1_13, P0_09, P0_10` | `P0_30, P0_31, P0_29, P0_02, P1_13, P0_10, P0_09` |
| Encoder | `P1_04, P1_06` | `P1_04, P1_06` |
| Battery ADC | `P0_05` (`2000 / 2806`) | `P0_05` (`2000 / 2806`) |
| USB VID / PID | `0xE118 / 0x0001` | — |
| Vial UID | `16882930253541522617` | — |

## 省電力動作（health-0.10）

- **左右間リンクのスリープ**: 60 秒間打鍵がないと通信間隔を 7.5ms から 20ms へ落とします。ホスト未接続・サスペンド時は 100ms です。秒数は `keyboard.toml` の `split_central_sleep_timeout_seconds`（`0` で無効）で変更します。
- **復帰直後**: 通常速度に戻るまでの約 1.5〜2 秒は、左右の入力順を守るため左手側の待ち時間を 10ms に広げます（待ち時間を 0 に設定している場合は 0 のまま）。
- **LED 電源**: 電池駆動時は LED の点灯中と消灯後 2 秒だけ通電します。USB 給電中は従来どおり左手側を常時通電します。

## BT 接続中の打鍵順（health-0.11）

- **通信枠の短縮**: 左手側は PC と右手側の両方と 1 つの無線で通信します。1 回の通信枠を既定の 7.5ms から 1.25ms に縮め、衝突を減らします。
- **左手補正は 5ms のまま**: 左手側の待ち時間は右手側の通信の遅れ（0〜7.5ms）の中間に合わせています。長くすると、先に打った左手側を右手側が追い越します。

## 連打の修正と打鍵時間の計測（health-0.12）

- **連打の取りこぼしを修正**: 2 連タップを割り当てていないタップダンスのキー（Space、Backspace など）を素早く連打すると、すべての入力が消えていました。続きの割り当てがなければ、前のタップを確定して数え直します。
- **打鍵時間の集計**: タップダンスのキーごとに、押していた長さと連打の間隔を 10ms 刻みで数えます。集計は RAM のみで、電源を切ると消えます。打鍵の順序やほかのキーの内容は記録しません。右手側のキーは、無線の間隔（約 7.5ms）の分だけ時間が揺れます。
- 判定時間そのものは変えません。右手側のファームウェアの更新も不要です。

## 今後の拡張予定

1. まず純正互換のカスタム UF2 をビルドして動作確認（純正 UF2 バックアップを必ず保管）
2. **左右個別バッテリー残量（L / R）** の公開
3. **`LayerChangeEvent` の PC 通知**（Raw HID 経由 → `cornix-health` にリアルタイム表示）
4. **PC からの BT プロファイル切替コマンド**（`BT0 / BT1 / BT2 / SWITCH`）

## ビルド手順（Windows 検証済み）

```powershell
# 1. 初回のみ
rustup target add thumbv7em-none-eabihf
rustup component add llvm-tools
cargo install flip-link cargo-binutils cargo-hex-to-uf2
winget install --id LLVM.LLVM -e

# 2. Windows のみ: git checkout で nrf-sdc-sys/third_party がテキストファイル化された場合、
#    ../nrf-mpsl-sys/third_party への NTFS ジャンクションに張り替える

# 3. ビルド & UF2 生成
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
Set-Location firmware
cargo build --release
rust-objcopy -O ihex target\thumbv7em-none-eabihf\release\central cornix-left-custom.hex
rust-objcopy -O ihex target\thumbv7em-none-eabihf\release\peripheral cornix-right-custom.hex
cargo hex-to-uf2 --input-path cornix-left-custom.hex --output-path cornix-left-custom.uf2 --family nrf52840
cargo hex-to-uf2 --input-path cornix-right-custom.hex --output-path cornix-right-custom.uf2 --family nrf52840
```

> **注意**: 書き込む前に必ず純正の `cornix-left.uf2` / `cornix-right.uf2` をバックアップとして手元に残してください。
