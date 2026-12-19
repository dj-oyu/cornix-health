//! Windows PnP / CfgMgr32 probe for Cornix USB & BLE status.
//!
//! Verified against Cornix V1.12 (RMK / nRF52840, VID 0xE118, PID 0x0001):
//! - USB composite device appears under `USB\VID_E118&PID_0001\...`
//! - BLE device appears under `BTHLE\DEV_<MAC>\...` with friendly name `Cornix`
//! - Battery % is exposed via `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`
//! - Battery flag is `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 3`
//! - Battery last-updated FILETIME is `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 7`
//! - Connected flag is `{83DA6326-97A6-4088-9453-A1923F573B29} 15`

#[derive(Debug, Clone, Default)]
pub struct CornixStatus {
    pub usb_connected: bool,
    pub usb_instance: Option<String>,
    pub ble_paired: bool,
    pub ble_connected: bool,
    pub ble_name: Option<String>,
    pub ble_mac: Option<String>,
    pub battery_percent: Option<u8>,
    pub battery_charging_flag: Option<bool>,
    pub battery_updated_at: Option<String>,
    pub last_checked_at: String,
    pub probe_error: Option<String>,
}

#[cfg(windows)]
pub fn read_status() -> CornixStatus {
    windows_impl::read_status()
}

#[cfg(not(windows))]
pub fn read_status() -> CornixStatus {
    CornixStatus {
        last_checked_at: "--:--:--".to_string(),
        probe_error: Some("Windows のみ対応しています".to_string()),
        ..Default::default()
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::CornixStatus;
    use std::ptr;
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW,
        CM_Locate_DevNodeW, CM_GETIDLIST_FILTER_NONE, CM_LOCATE_DEVNODE_NORMAL,
        CM_LOCATE_DEVNODE_PHANTOM, CR_BUFFER_SMALL, CR_SUCCESS,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPROPTYPE, DEVPROP_TRUE, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE,
        DEVPROP_TYPE_FILETIME, DEVPROP_TYPE_STRING,
    };
    use windows_sys::Win32::Foundation::{DEVPROPKEY, FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    const PKEY_DEVICE_NAME: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0xB725F130_47EF_101A_A5F1_02608C9EEBAC),
        pid: 10,
    };
    const PKEY_DEVICE_IS_CONNECTED: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x83DA6326_97A6_4088_9453_A1923F573B29),
        pid: 15,
    };
    const PKEY_BATTERY_PERCENT: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
        pid: 2,
    };
    const PKEY_BATTERY_CHARGING: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
        pid: 3,
    };
    const PKEY_BATTERY_UPDATED: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
        pid: 7,
    };

    const USB_PREFIX: &str = "USB\\VID_E118&PID_0001\\";
    const BTHLE_PREFIX: &str = "BTHLE\\DEV_";
    const CORNIX_BTHLE_SVC_TOKEN: &str = "VID&02E118_PID&0001";

    pub fn read_status() -> CornixStatus {
        let mut status = CornixStatus {
            last_checked_at: current_local_time_hms(),
            ..Default::default()
        };

        let ids = match enumerate_device_ids() {
            Ok(ids) => ids,
            Err(e) => {
                status.probe_error = Some(e);
                return status;
            }
        };

        // 1. Check USB composite device (normal = currently attached)
        for id in &ids {
            let upper = id.to_ascii_uppercase();
            if upper.starts_with(USB_PREFIX) && is_devnode_present(id) {
                let connected = locate_devnode(id, CM_LOCATE_DEVNODE_NORMAL)
                    .and_then(|dn| read_prop_bool(dn, &PKEY_DEVICE_IS_CONNECTED))
                    .unwrap_or(true);
                if connected {
                    status.usb_connected = true;
                    status.usb_instance = Some(id.clone());
                    break;
                }
            }
        }

        // 2. Collect MAC addresses that belong to VID 0xE118 / PID 0x0001 BLE child services
        //    so detection still works even if the Bluetooth device was renamed.
        let mut cornix_macs: Vec<String> = Vec::new();
        for id in &ids {
            let upper = id.to_ascii_uppercase();
            if upper.starts_with("BTHLEDEVICE\\") && upper.contains(CORNIX_BTHLE_SVC_TOKEN) {
                if let Some(mac) = extract_mac_from_bthledevice(&upper) {
                    if !cornix_macs.contains(&mac) {
                        cornix_macs.push(mac);
                    }
                }
            }
        }

        // 3. Inspect matching BTHLE\DEV_<MAC>\... device node (phantom allowed for cached battery)
        for id in &ids {
            let upper = id.to_ascii_uppercase();
            if !upper.starts_with(BTHLE_PREFIX) {
                continue;
            }
            let Some(dn) = locate_devnode(id, CM_LOCATE_DEVNODE_PHANTOM) else {
                continue;
            };
            let mac = extract_mac_from_bthle(&upper);
            let name = read_prop_string(dn, &PKEY_DEVICE_NAME);
            let name_matches = name
                .as_deref()
                .map(|n| n.to_ascii_lowercase().contains("cornix"))
                .unwrap_or(false);
            let mac_matches = mac
                .as_deref()
                .map(|m| cornix_macs.iter().any(|c| c == m))
                .unwrap_or(false);

            if !name_matches && !mac_matches {
                continue;
            }

            let connected = read_prop_bool(dn, &PKEY_DEVICE_IS_CONNECTED).unwrap_or(false);
            let battery = read_prop_byte(dn, &PKEY_BATTERY_PERCENT);
            let charging = read_prop_bool(dn, &PKEY_BATTERY_CHARGING);
            let updated = read_prop_filetime(dn, &PKEY_BATTERY_UPDATED).and_then(format_filetime_local);

            // Prefer a connected node if multiple pairings exist
            let should_replace = !status.ble_paired || (connected && !status.ble_connected);
            if should_replace {
                status.ble_paired = true;
                status.ble_connected = connected;
                status.ble_name = name;
                status.ble_mac = mac.map(|m| format_mac(&m));
                status.battery_percent = battery;
                status.battery_charging_flag = charging;
                status.battery_updated_at = updated;
            }
        }

        status
    }

    fn enumerate_device_ids() -> Result<Vec<String>, String> {
        let mut len: u32 = 0;
        let cr = unsafe { CM_Get_Device_ID_List_SizeW(&mut len, ptr::null(), CM_GETIDLIST_FILTER_NONE) };
        if cr != CR_SUCCESS {
            return Err(format!("CM_Get_Device_ID_List_SizeW failed (CR={cr})"));
        }
        if len == 0 {
            return Ok(Vec::new());
        }

        let mut buf = vec![0u16; len as usize];
        let cr = unsafe {
            CM_Get_Device_ID_ListW(ptr::null(), buf.as_mut_ptr(), len, CM_GETIDLIST_FILTER_NONE)
        };
        if cr != CR_SUCCESS {
            return Err(format!("CM_Get_Device_ID_ListW failed (CR={cr})"));
        }

        let mut ids = Vec::new();
        for slice in buf.split(|&c| c == 0) {
            if slice.is_empty() {
                break;
            }
            ids.push(String::from_utf16_lossy(slice));
        }
        Ok(ids)
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn is_devnode_present(instance_id: &str) -> bool {
        locate_devnode(instance_id, CM_LOCATE_DEVNODE_NORMAL).is_some()
    }

    fn locate_devnode(instance_id: &str, flags: u32) -> Option<u32> {
        let mut devinst: u32 = 0;
        let wide = to_wide_null(instance_id);
        let cr = unsafe { CM_Locate_DevNodeW(&mut devinst, wide.as_ptr() as *mut u16, flags) };
        if cr == CR_SUCCESS {
            Some(devinst)
        } else {
            None
        }
    }

    fn read_prop_raw(devinst: u32, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, Vec<u8>)> {
        let mut prop_type: DEVPROPTYPE = 0;
        let mut size: u32 = 0;
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(devinst, key, &mut prop_type, ptr::null_mut(), &mut size, 0)
        };
        if cr != CR_BUFFER_SMALL || size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let cr = unsafe {
            CM_Get_DevNode_PropertyW(devinst, key, &mut prop_type, buf.as_mut_ptr(), &mut size, 0)
        };
        if cr == CR_SUCCESS {
            buf.truncate(size as usize);
            Some((prop_type, buf))
        } else {
            None
        }
    }

    fn read_prop_byte(devinst: u32, key: &DEVPROPKEY) -> Option<u8> {
        let (ty, buf) = read_prop_raw(devinst, key)?;
        if ty == DEVPROP_TYPE_BYTE && !buf.is_empty() {
            Some(buf[0])
        } else {
            None
        }
    }

    fn read_prop_bool(devinst: u32, key: &DEVPROPKEY) -> Option<bool> {
        let (ty, buf) = read_prop_raw(devinst, key)?;
        if ty == DEVPROP_TYPE_BOOLEAN && !buf.is_empty() {
            Some(buf[0] == DEVPROP_TRUE)
        } else {
            None
        }
    }

    fn read_prop_string(devinst: u32, key: &DEVPROPKEY) -> Option<String> {
        let (ty, buf) = read_prop_raw(devinst, key)?;
        if ty != DEVPROP_TYPE_STRING || buf.len() < 2 {
            return None;
        }
        let u16s: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        Some(String::from_utf16_lossy(&u16s))
    }

    fn read_prop_filetime(devinst: u32, key: &DEVPROPKEY) -> Option<FILETIME> {
        let (ty, buf) = read_prop_raw(devinst, key)?;
        if ty == DEVPROP_TYPE_FILETIME && buf.len() == 8 {
            let low = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
            let high = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
            Some(FILETIME {
                dwLowDateTime: low,
                dwHighDateTime: high,
            })
        } else {
            None
        }
    }

    fn format_filetime_local(ft: FILETIME) -> Option<String> {
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        let ok1 = unsafe { FileTimeToSystemTime(&ft, &mut utc) };
        if ok1 == 0 {
            return None;
        }
        let ok2 = unsafe { SystemTimeToTzSpecificLocalTime(ptr::null(), &utc, &mut local) };
        if ok2 == 0 {
            return None;
        }
        Some(format!(
            "{:04}/{:02}/{:02} {:02}:{:02}:{:02}",
            local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
        ))
    }

    fn current_local_time_hms() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        // Convert UNIX epoch (1970-01-01) to Windows FILETIME (1601-01-01, 100ns ticks)
        const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
        let now_100ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| (d.as_nanos() / 100) as u64 + EPOCH_DIFF_100NS)
            .unwrap_or(EPOCH_DIFF_100NS);
        let ft = FILETIME {
            dwLowDateTime: now_100ns as u32,
            dwHighDateTime: (now_100ns >> 32) as u32,
        };
        format_filetime_local(ft)
            .and_then(|s| s.split(' ').nth(1).map(|t| t.to_string()))
            .unwrap_or_else(|| "--:--:--".to_string())
    }

    fn extract_mac_from_bthle(upper_id: &str) -> Option<String> {
        let rest = upper_id.strip_prefix(BTHLE_PREFIX)?;
        let mac = rest.split('\\').next()?;
        if mac.len() == 12 && mac.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some(mac.to_string())
        } else {
            None
        }
    }

    fn extract_mac_from_bthledevice(upper_id: &str) -> Option<String> {
        let first = upper_id.split('\\').nth(1)?;
        let mac = first.rsplit('_').next()?;
        if mac.len() == 12 && mac.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some(mac.to_string())
        } else {
            None
        }
    }

    fn format_mac(mac12: &str) -> String {
        mac12
            .as_bytes()
            .chunks(2)
            .filter_map(|c| std::str::from_utf8(c).ok())
            .collect::<Vec<_>>()
            .join(":")
    }
}
