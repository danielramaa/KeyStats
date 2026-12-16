//! "KeyStats" shortcut in the Start menu, so Windows search finds the app.
//!
//! Created on start when the `.exe` is somewhere it has not been seen before (the first run, or
//! after the person moved it). The path it was created for is kept in the `shortcut_for`
//! setting, so a shortcut the person deleted is not created again while the `.exe` stays put.
//! Updates keep the same path, so they never touch it.
//!
//! windows-sys has no COM interfaces, so `IShellLinkW` and `IPersistFile` are called through
//! their vtables by index.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_Programs, SHGetKnownFolderPath, ShellLink};
use windows_sys::core::{GUID, HRESULT, PWSTR};

use crate::db::Db;
use crate::win::wide;

const IID_ISHELLLINKW: GUID = GUID::from_u128(0x000214F9_0000_0000_C000_000000000046);
const IID_IPERSISTFILE: GUID = GUID::from_u128(0x0000010B_0000_0000_C000_000000000046);

/// Vtable slots (IUnknown takes 0–2).
const QUERY_INTERFACE: usize = 0;
const RELEASE: usize = 2;
const SHELL_LINK_SET_DESCRIPTION: usize = 7;
const SHELL_LINK_SET_WORKING_DIRECTORY: usize = 9;
const SHELL_LINK_SET_PATH: usize = 20;
const PERSIST_FILE_SAVE: usize = 6;

const DESCRIPTION: &str = "Keyboard and mouse statistics";

/// Creates or fixes the shortcut if the `.exe` is somewhere new. Errors are only logged: the app
/// works the same without the shortcut.
pub fn ensure(db: &Db) {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe_text = exe.display().to_string();
    if db.setting("shortcut_for").ok().flatten().is_some_and(|done| done.eq_ignore_ascii_case(&exe_text)) {
        return;
    }
    let result = programs_folder().and_then(|folder| create(&folder.join("KeyStats.lnk"), &exe));
    match result {
        Ok(()) => {
            let _ = db.set_setting("shortcut_for", &exe_text);
        }
        Err(e) => eprintln!("Start menu shortcut: {e}"),
    }
}

/// The current user's Start menu programs folder.
fn programs_folder() -> Result<PathBuf, String> {
    unsafe {
        let mut path: PWSTR = ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Programs, 0, ptr::null_mut(), &mut path);
        let result = if hr >= 0 {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            Ok(PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(path, len))))
        } else {
            Err(format!("SHGetKnownFolderPath failed (0x{:08X})", hr as u32))
        };
        CoTaskMemFree(path as *const c_void);
        result
    }
}

/// Writes a shortcut at `lnk` that starts `target` (in its own folder). Runs on a thread of its
/// own, so COM is set up and torn down there and the UI thread is left as it was.
pub fn create(lnk: &Path, target: &Path) -> Result<(), String> {
    let (lnk, target) = (lnk.to_path_buf(), target.to_path_buf());
    std::thread::spawn(move || unsafe { create_on_this_thread(&lnk, &target) })
        .join()
        .map_err(|_| "the shortcut thread panicked".to_string())?
}

unsafe fn create_on_this_thread(lnk: &Path, target: &Path) -> Result<(), String> {
    let check = |hr: HRESULT, what: &str| if hr >= 0 { Ok(()) } else { Err(format!("{what} failed (0x{:08X})", hr as u32)) };
    unsafe {
        check(CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32), "CoInitializeEx")?;
        let result = (|| {
            let mut link: *mut c_void = ptr::null_mut();
            check(
                CoCreateInstance(&ShellLink, ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_ISHELLLINKW, &mut link),
                "creating the shell link",
            )?;
            let link = ComPtr(link);

            let (path, description) = (wide(&target.display().to_string()), wide(DESCRIPTION));
            let folder = wide(&target.parent().map(|p| p.display().to_string()).unwrap_or_default());
            check(link.call_str(SHELL_LINK_SET_PATH, path.as_ptr()), "SetPath")?;
            check(link.call_str(SHELL_LINK_SET_WORKING_DIRECTORY, folder.as_ptr()), "SetWorkingDirectory")?;
            check(link.call_str(SHELL_LINK_SET_DESCRIPTION, description.as_ptr()), "SetDescription")?;

            let mut file: *mut c_void = ptr::null_mut();
            check(link.query_interface(&IID_IPERSISTFILE, &mut file), "QueryInterface(IPersistFile)")?;
            let file = ComPtr(file);
            let lnk = wide(&lnk.display().to_string());
            check(file.save(PERSIST_FILE_SAVE, lnk.as_ptr()), "saving the shortcut")
        })();
        CoUninitialize();
        result
    }
}

/// A COM interface pointer, released on drop.
struct ComPtr(*mut c_void);

impl ComPtr {
    /// Slot `index` of the vtable.
    unsafe fn slot(&self, index: usize) -> *const c_void {
        unsafe { *(*(self.0 as *const *const *const c_void)).add(index) }
    }

    /// A method that takes one string: `HRESULT (this, LPCWSTR)`.
    unsafe fn call_str(&self, index: usize, text: *const u16) -> HRESULT {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT = std::mem::transmute(self.slot(index));
            f(self.0, text)
        }
    }

    unsafe fn query_interface(&self, iid: &GUID, out: &mut *mut c_void) -> HRESULT {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
                std::mem::transmute(self.slot(QUERY_INTERFACE));
            f(self.0, iid, out)
        }
    }

    /// `IPersistFile::Save(this, LPCOLESTR, BOOL remember)`.
    unsafe fn save(&self, index: usize, path: *const u16) -> HRESULT {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT = std::mem::transmute(self.slot(index));
            f(self.0, path, 1)
        }
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(self.slot(RELEASE));
                f(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_folder_is_in_the_start_menu() {
        let folder = programs_folder().unwrap();
        assert!(folder.ends_with(r"Start Menu\Programs"), "{}", folder.display());
    }

    /// Writes a real shortcut to a temporary file and checks it is a shell link.
    #[test]
    fn creates_a_shell_link() {
        let lnk = std::env::temp_dir().join(format!("keystats-test-{}.lnk", std::process::id()));
        let target = std::env::current_exe().unwrap();
        create(&lnk, &target).unwrap();
        let bytes = std::fs::read(&lnk).unwrap();
        let _ = std::fs::remove_file(&lnk);
        // Every .lnk starts with its header size (0x4C) and the ShellLink CLSID.
        assert_eq!(&bytes[..4], &[0x4C, 0, 0, 0]);
        assert_eq!(&bytes[4..8], &[0x01, 0x14, 0x02, 0x00]);
        let target_utf16: Vec<u8> = target.display().to_string().encode_utf16().flat_map(u16::to_le_bytes).collect();
        let target_ansi = target.display().to_string().into_bytes();
        let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(contains(&target_utf16) || contains(&target_ansi), "the target path is not in the shortcut");
    }

    #[test]
    fn remembers_where_it_was_created() {
        let db = Db::open_in_memory().unwrap();
        let exe = std::env::current_exe().unwrap().display().to_string();
        // Already created for this path (in another case): nothing is done.
        db.set_setting("shortcut_for", &exe.to_uppercase()).unwrap();
        ensure(&db);
        assert_eq!(db.setting("shortcut_for").unwrap().unwrap(), exe.to_uppercase());
    }
}
