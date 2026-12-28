//! Registry keys. Paths are relative to an open key and always mean the 64-bit view.

use std::{ffi::OsStr, io, path::Path, ptr};

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW,
    RegLoadAppKeyW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_ALL_ACCESS, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_EXPAND_SZ, REG_LINK,
    REG_OPTION_OPEN_LINK, REG_SZ,
};

use super::api::wide;

/// Longest names that Windows allows, plus the final NUL.
const MAX_KEY_NAME: usize = 256;
const MAX_VALUE_NAME: usize = 16_384;

/// An open registry key.
#[derive(Debug)]
pub struct Key {
    handle: HKEY,
    /// The predefined keys are not ours to close.
    owned: bool,
}

// SAFETY: registry handles belong to the process, not to a thread, and Windows
// synchronizes access to them.
unsafe impl Send for Key {}
// SAFETY: see above; no method changes the handle itself.
unsafe impl Sync for Key {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    /// Empty for the default value of a key.
    pub name: String,
    pub kind: u32,
    pub data: Vec<u8>,
}

/// What an existing key is opened for.
#[derive(Debug, Clone, Copy)]
pub enum Access {
    Read,
    /// To remove values.
    Change,
    /// To remove the key itself.
    Delete,
}

impl Value {
    pub fn text(name: &str, text: &str) -> Value {
        let data = wide(text).into_iter().flat_map(u16::to_le_bytes).collect();
        Value { name: name.to_owned(), kind: REG_SZ, data }
    }

    /// The content of a text value up to the first NUL.
    pub fn as_text(&self) -> Option<String> {
        if self.kind != REG_SZ && self.kind != REG_EXPAND_SZ {
            return None;
        }
        let units = self.data.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair));
        String::from_utf16(&units.take_while(|&unit| unit != 0).collect::<Vec<_>>()).ok()
    }

    pub fn as_number(&self) -> Option<u32> {
        let bytes = self.data.as_slice().try_into().ok()?;
        (self.kind == REG_DWORD).then(|| u32::from_le_bytes(bytes))
    }
}

impl Key {
    pub fn local_machine() -> Key {
        Key { handle: HKEY_LOCAL_MACHINE, owned: false }
    }

    pub fn current_user() -> Key {
        Key { handle: HKEY_CURRENT_USER, owned: false }
    }

    /// Opens a hive file that only this process sees, creating it if needed.
    pub fn private(file: &Path) -> io::Result<Key> {
        let file = wide(file);
        let mut handle = ptr::null_mut();
        // SAFETY: `file` is NUL-terminated and `handle` is a live local.
        check(unsafe { RegLoadAppKeyW(file.as_ptr(), &mut handle, KEY_ALL_ACCESS, 0, 0) })?;
        Ok(Key { handle, owned: true })
    }

    pub fn open(&self, path: &str) -> io::Result<Key> {
        self.open_with(path, 0, Access::Read)
    }

    /// Opens the key at exactly this path, even if it is a link to another one.
    pub fn open_itself(&self, path: &str, access: Access) -> io::Result<Key> {
        self.open_with(path, REG_OPTION_OPEN_LINK, access)
    }

    fn open_with(&self, path: &str, options: u32, access: Access) -> io::Result<Key> {
        let rights = match access {
            Access::Read => KEY_READ,
            Access::Change => KEY_READ | KEY_SET_VALUE,
            Access::Delete => KEY_READ | DELETE,
        };
        let path = name(path)?;
        let mut handle = ptr::null_mut();
        // SAFETY: the key is open, `path` is NUL-terminated and `handle` is a live local.
        check(unsafe {
            let rights = rights | KEY_WOW64_64KEY;
            RegOpenKeyExW(self.handle, path.as_ptr(), options, rights, &mut handle)
        })?;
        Ok(Key { handle, owned: true })
    }

    pub fn create(&self, path: &str) -> io::Result<Key> {
        let path = name(path)?;
        let mut handle = ptr::null_mut();
        // SAFETY: the key is open, `path` is NUL-terminated, `handle` is a live local
        // and all other pointers are optional.
        check(unsafe {
            RegCreateKeyExW(
                self.handle,
                path.as_ptr(),
                0,
                ptr::null(),
                0,
                KEY_ALL_ACCESS | KEY_WOW64_64KEY,
                ptr::null(),
                &mut handle,
                ptr::null_mut(),
            )
        })?;
        Ok(Key { handle, owned: true })
    }

    /// Names of the keys directly below. Fails if any cannot be represented exactly.
    pub fn subkeys(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        let mut buffer = [0u16; MAX_KEY_NAME];
        loop {
            let mut length = buffer.len() as u32;
            // SAFETY: the key is open; the buffer is live and passed with its exact
            // length; unused outputs are null.
            let result = unsafe {
                RegEnumKeyExW(
                    self.handle,
                    names.len() as u32,
                    buffer.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if result == ERROR_NO_MORE_ITEMS {
                return Ok(names);
            }
            check(result)?;
            names.push(exact(&buffer[..length as usize])?);
        }
    }

    /// All values. Fails if a name cannot be represented exactly.
    pub fn values(&self) -> io::Result<Vec<Value>> {
        let mut values = Vec::new();
        let mut name = vec![0u16; MAX_VALUE_NAME];
        let mut data = vec![0u8; 1024];
        loop {
            let (mut name_length, mut length, mut kind) = (name.len() as u32, data.len() as u32, 0);
            // SAFETY: the key is open; both buffers are live and passed with their
            // exact lengths; `kind` is a live local.
            let result = unsafe {
                RegEnumValueW(
                    self.handle,
                    values.len() as u32,
                    name.as_mut_ptr(),
                    &mut name_length,
                    ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut length,
                )
            };
            match result {
                ERROR_NO_MORE_ITEMS => return Ok(values),
                // The needed length is a hint: the value may grow in between.
                ERROR_MORE_DATA => data.resize((length as usize).max(data.len() * 2), 0),
                result => {
                    check(result)?;
                    values.push(Value {
                        name: exact(&name[..name_length as usize])?,
                        kind,
                        data: data[..length as usize].to_vec(),
                    });
                }
            }
        }
    }

    pub fn is_link(&self) -> io::Result<bool> {
        Ok(self.values()?.iter().any(|value| value.kind == REG_LINK))
    }

    pub fn set(&self, value: &Value) -> io::Result<()> {
        let name = name(&value.name)?;
        // SAFETY: the key is open, `name` is NUL-terminated and the data is passed with
        // its exact length.
        check(unsafe {
            RegSetValueExW(
                self.handle,
                name.as_ptr(),
                0,
                value.kind,
                value.data.as_ptr(),
                value.data.len() as u32,
            )
        })
    }

    pub fn delete_value(&self, value: &str) -> io::Result<()> {
        let value = name(value)?;
        // SAFETY: the key is open and the name is NUL-terminated.
        check(unsafe { RegDeleteValueW(self.handle, value.as_ptr()) })
    }

    /// Deletes this key. Fails if there are keys below it.
    pub fn delete(self) -> io::Result<()> {
        let itself = [0u16];
        // SAFETY: the key is open and the empty name, which means the key itself, is
        // NUL-terminated.
        check(unsafe { RegDeleteKeyExW(self.handle, itself.as_ptr(), KEY_WOW64_64KEY, 0) })
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: the handle was opened by this object and is closed only here.
            unsafe { RegCloseKey(self.handle) };
        }
    }
}

/// A name with a NUL inside would silently mean another key or value.
fn name(text: &str) -> io::Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(wide(OsStr::new(text)))
}

fn exact(units: &[u16]) -> io::Result<String> {
    String::from_utf16(units).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn check(result: u32) -> io::Result<()> {
    match result {
        ERROR_SUCCESS => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}
