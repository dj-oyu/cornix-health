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

## 今後の拡張予定

1. まず純正互換のカスタム UF2 をビルドして動作確認（純正 UF2 バックアップを必ず保管）
2. **左右個別バッテリー残量（L / R）** の公開
3. **`LayerChangeEvent` の PC 通知**（Raw HID 経由 → `cornix-health` にリアルタイム表示）
4. **PC からの BT プロファイル切替コマンド**（`BT0 / BT1 / BT2 / SWITCH`）

## ビルド準備（未実行）

```sh
rustup target add thumbv7em-none-eabihf
rustup component add llvm-tools
cargo install flip-link cargo-binutils cargo-hex-to-uf2 cargo-make
cd firmware
cargo make uf2
```
