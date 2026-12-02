//! Thin, safe-ish wrappers over the handful of registry calls this app needs.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::Registry::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// RAII wrapper so early returns cannot leak an `HKEY`.
pub struct Key(HKEY);

impl Key {
    pub fn open(path: &str, access: REG_SAM_FLAGS) -> Option<Key> {
        let w = wide(path);
        let mut h = HKEY::default();
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(w.as_ptr()), None, access, &mut h) }
            .is_ok()
            .then_some(Key(h))
    }

    pub fn open_read(path: &str) -> Option<Key> {
        Key::open(path, KEY_READ)
    }

    /// Names of the immediate child keys.
    pub fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0u32;
        loop {
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let rc = unsafe {
                RegEnumKeyExW(
                    self.0,
                    i,
                    Some(PWSTR(buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if rc.is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
            i += 1;
        }
        out
    }

    pub fn get_binary(&self, value: &str) -> Option<Vec<u8>> {
        self.get_typed(value).map(|(_, data)| data)
    }

    /// A value's data and its registry type.
    fn get_typed(&self, value: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let v = wide(value);
        let mut size = 0u32;
        let mut ty = REG_VALUE_TYPE::default();
        unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(v.as_ptr()),
                None,
                Some(&mut ty),
                None,
                Some(&mut size),
            )
            .ok()
            .ok()?;
            let mut buf = vec![0u8; size as usize];
            RegQueryValueExW(
                self.0,
                PCWSTR(v.as_ptr()),
                None,
                Some(&mut ty),
                Some(buf.as_mut_ptr()),
                Some(&mut size),
            )
            .ok()
            .ok()?;
            buf.truncate(size as usize);
            Some((ty, buf))
        }
    }

    pub fn get_u32(&self, value: &str) -> Option<u32> {
        let v = wide(value);
        let mut data = 0u32;
        let mut size = std::mem::size_of_val(&data) as u32;
        let mut ty = REG_VALUE_TYPE::default();
        unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(v.as_ptr()),
                None,
                Some(&mut ty),
                Some(std::ptr::from_mut(&mut data).cast()),
                Some(&mut size),
            )
            .ok()
            .ok()?;
        }
        (ty == REG_DWORD && size == std::mem::size_of_val(&data) as u32).then_some(data)
    }

    /// A `REG_SZ` value, or `None` when the value is missing or of another type.
    pub fn get_string(&self, value: &str) -> Option<String> {
        let (ty, bytes) = self.get_typed(value)?;
        if ty != REG_SZ {
            return None;
        }
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    pub fn set_string(&self, value: &str, text: &str) -> bool {
        let v = wide(value);
        let data: Vec<u8> = wide(text).iter().flat_map(|u| u.to_le_bytes()).collect();
        unsafe { RegSetValueExW(self.0, PCWSTR(v.as_ptr()), None, REG_SZ, Some(&data)) }.is_ok()
    }

    pub fn delete(&self, value: &str) -> bool {
        let v = wide(value);
        unsafe { RegDeleteValueW(self.0, PCWSTR(v.as_ptr())) }.is_ok()
    }

    pub fn set_binary(&self, value: &str, data: &[u8]) -> bool {
        let v = wide(value);
        unsafe { RegSetValueExW(self.0, PCWSTR(v.as_ptr()), None, REG_BINARY, Some(data)) }.is_ok()
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
