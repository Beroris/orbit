//! Where Windows' own DLLs and programs are: always in Windows' own folder. `build.rs` sees to the
//! DLLs the program names, `only_system_dlls` to those loaded later, `load_library` to those loaded
//! by hand, and `program` gives the full path of a program.

use std::path::PathBuf;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_LIBRARY_SEARCH_USER_DIRS, LoadLibraryExW, SetDefaultDllDirectories};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::PCWSTR;

/// Usually `C:\Windows\System32`.
pub fn folder() -> PathBuf {
    let mut buffer = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if length == 0 || length > buffer.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
}

/// The full path of a program that comes with Windows, such as `cmd.exe`.
pub fn program(name: &str) -> PathBuf {
    folder().join(name)
}

/// File Explorer, which is in the folder above.
pub fn explorer() -> PathBuf {
    folder().parent().map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("explorer.exe")
}

/// Windows Terminal, where the Store puts it for this person, or else on the PATH. `None` if
/// it isn't installed.
pub fn terminal() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join(r"Microsoft\WindowsApps\wt.exe"))
        .filter(|path| path.symlink_metadata().is_ok())
        .or_else(|| crate::integrations::find_on_path("wt.exe"))
}

/// Loads a DLL that comes with Windows.
pub fn load_library(name: PCWSTR) -> windows::core::Result<HMODULE> {
    unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
}

/// From here on, a DLL asked for by name alone comes from Windows' folder. Other programs' add-ons
/// are asked for by their full path, and still find the DLLs they're linked to beside them.
pub fn only_system_dlls() {
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_USER_DIRS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows::core::w;

    /// The linker writes what `build.rs` asked for into the program, at this place in its load
    /// configuration.
    #[test]
    #[cfg(all(target_env = "msvc", target_pointer_width = "64"))]
    fn dlls_the_program_names_come_from_the_system_folder() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        unsafe {
            let base = GetModuleHandleW(None).unwrap().0 as *const u8;
            let long = |at: usize| (base.add(at) as *const u32).read_unaligned() as usize;
            // The optional header starts 24 bytes past the signature. Its tenth directory is this one.
            let config = long(long(0x3C) + 24 + 112 + 10 * 8);
            assert!(config != 0 && long(config) >= 80, "no load configuration");
            assert_eq!((base.add(config + 78) as *const u16).read_unaligned() as u32, LOAD_LIBRARY_SEARCH_SYSTEM32.0);
        }
    }

    #[test]
    fn a_dll_that_is_not_part_of_windows_is_not_found() {
        assert!(load_library(w!("uxtheme.dll")).is_ok());
        let beside = std::env::current_exe().unwrap().with_file_name("orbit-test-beside.dll");
        std::fs::copy(program("version.dll"), &beside).unwrap();
        let found = load_library(w!("orbit-test-beside.dll")).is_ok();
        only_system_dlls();
        let found_by_name = unsafe { LoadLibraryW(w!("orbit-test-beside.dll")) }.is_ok();
        let found_by_path = unsafe { LoadLibraryW(PCWSTR(crate::util::wide_path(&beside).as_ptr())) };
        let by_path = found_by_path.is_ok();
        if let Ok(library) = found_by_path {
            let _ = unsafe { FreeLibrary(library) };
        }
        let _ = std::fs::remove_file(&beside);
        assert!(!found && !found_by_name && by_path);
    }

    #[test]
    fn programs_have_full_paths() {
        for name in ["cmd.exe", "shutdown.exe", "ping.exe", "rundll32.exe", r"WindowsPowerShell\v1.0\powershell.exe"] {
            let path = program(name);
            assert!(path.is_absolute() && path.is_file(), "{}", path.display());
        }
        assert!(explorer().is_absolute() && explorer().is_file());
    }
}
