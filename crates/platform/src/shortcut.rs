//! Read-only Windows `.lnk` shortcut resolution and bounded 2-level discovery.
//!
//! Uses COM `IShellLinkW` + `IPersistFile::Load(..., STGM_READ)` and
//! `SLGP_RAWPATH`. Never calls `IShellLinkW::Resolve`, so inspecting broken or
//! offline shortcuts never triggers MSI self-repair or network timeouts.

use std::path::Path;

use unis_core::{DiscoveredShortcut, ShortcutInfo};

use crate::PlatformError;
use crate::discovery::LeftoverDiscoveryObserver;

const MAX_SHORTCUT_SUBDIRS: usize = 256;
const MAX_SHORTCUTS_PER_ROOT: usize = 512;

/// Resolve a `.lnk` file read-only without following reparse points or
/// invoking shell repair.
pub fn resolve_shortcut(path: &Path) -> Result<ShortcutInfo, PlatformError> {
    #[cfg(windows)]
    {
        windows_impl::resolve_shortcut(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(PlatformError::Unsupported)
    }
}

/// Discover `.lnk` files up to 2 levels beneath a Desktop or Start Menu root,
/// resolving each target path read-only without following reparse points.
pub fn discover_shortcuts_observed(
    root: &Path,
    observer: &mut dyn LeftoverDiscoveryObserver,
) -> Result<Vec<DiscoveredShortcut>, PlatformError> {
    #[cfg(windows)]
    {
        windows_impl::discover_shortcuts_observed(root, observer)
    }
    #[cfg(not(windows))]
    {
        let _ = (root, observer);
        Ok(Vec::new())
    }
}

/// Whether `path` has a `.lnk` extension (case-insensitive).
pub fn is_shortcut_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

#[cfg(windows)]
mod windows_impl {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    use unis_core::{DiscoveredShortcut, ShortcutInfo};
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
    use windows::core::{Interface, PCWSTR};

    use super::{MAX_SHORTCUT_SUBDIRS, MAX_SHORTCUTS_PER_ROOT, is_shortcut_file};
    use crate::PlatformError;
    use crate::discovery::LeftoverDiscoveryObserver;
    use crate::owner::without_verbatim_prefix;

    struct ComApartment {
        initialized: bool,
    }

    impl ComApartment {
        fn enter() -> Self {
            // SAFETY: initializing COM STA on the current thread is thread-local
            // and paired with `CoUninitialize` in `Drop` when it succeeds.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self {
                initialized: hr.0 >= 0 && hr != RPC_E_CHANGED_MODE,
            }
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            if self.initialized {
                // SAFETY: balances the matching `CoInitializeEx` on this thread.
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }

    fn to_wide_nul(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn utf16_slice_to_string(buffer: &[u16]) -> String {
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..len]).trim().to_string()
    }

    fn create_shell_link() -> Result<IShellLinkW, PlatformError> {
        // SAFETY: `ShellLink` is the standard Windows CLSID for `.lnk` parsing
        // and COM has been initialized on this thread.
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| PlatformError::OwnerLookupPath)
    }

    fn read_link_with(
        link: &IShellLinkW,
        shortcut_path: &Path,
    ) -> Result<ShortcutInfo, PlatformError> {
        let persist: IPersistFile = link.cast().map_err(|_| PlatformError::OwnerLookupPath)?;
        let wide = to_wide_nul(shortcut_path);
        // SAFETY: `wide` is NUL-terminated for the duration of `Load` and
        // `STGM_READ` opens the shortcut strictly read-only.
        unsafe { persist.Load(PCWSTR(wide.as_ptr()), STGM_READ) }
            .map_err(|_| PlatformError::OwnerLookupPath)?;

        let mut target_buf = vec![0_u16; 4_096];
        // SAFETY: `target_buf` is valid for its length and `SLGP_RAWPATH` reads
        // the stored path without calling `Resolve` or triggering repair.
        let target_result =
            unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) };
        let raw_target = target_result
            .ok()
            .map(|()| utf16_slice_to_string(&target_buf))
            .filter(|text| !text.is_empty());

        let target_path = raw_target.map(|raw| {
            let expanded = expand_env_vars_local(&raw);
            without_verbatim_prefix(PathBuf::from(expanded))
        });

        let mut args_buf = vec![0_u16; 4_096];
        // SAFETY: `args_buf` is a valid writable UTF-16 buffer for `GetArguments`.
        let arguments = unsafe { link.GetArguments(&mut args_buf) }
            .ok()
            .map(|()| utf16_slice_to_string(&args_buf))
            .filter(|text| !text.is_empty());

        let mut workdir_buf = vec![0_u16; 4_096];
        // SAFETY: `workdir_buf` is a valid writable UTF-16 buffer for `GetWorkingDirectory`.
        let working_dir = unsafe { link.GetWorkingDirectory(&mut workdir_buf) }
            .ok()
            .map(|()| utf16_slice_to_string(&workdir_buf))
            .filter(|text| !text.is_empty())
            .map(|raw| without_verbatim_prefix(PathBuf::from(expand_env_vars_local(&raw))));

        let target_exists = target_path.as_deref().is_some_and(local_target_exists);

        Ok(ShortcutInfo {
            shortcut_path: without_verbatim_prefix(shortcut_path.to_path_buf()),
            target_path,
            arguments,
            working_dir,
            target_exists,
        })
    }

    fn local_target_exists(path: &Path) -> bool {
        let text = path.to_string_lossy();
        // Never probe UNC network shares while inspecting shortcuts.
        if text.starts_with(r"\\") {
            return false;
        }
        std::fs::symlink_metadata(path).is_ok()
    }

    fn expand_env_vars_local(raw: &str) -> String {
        if !raw.contains('%') {
            return raw.to_string();
        }
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(start) = rest.find('%') {
            out.push_str(&rest[..start]);
            let after_start = &rest[start + 1..];
            if let Some(end) = after_start.find('%') {
                let var = &after_start[..end];
                if !var.is_empty()
                    && let Ok(val) = std::env::var(var)
                {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(var);
                    out.push('%');
                }
                rest = &after_start[end + 1..];
            } else {
                out.push_str(&rest[start..]);
                return out;
            }
        }
        out.push_str(rest);
        out
    }

    pub(super) fn resolve_shortcut(path: &Path) -> Result<ShortcutInfo, PlatformError> {
        let meta = std::fs::symlink_metadata(path).map_err(|_| PlatformError::OwnerLookupPath)?;
        if !meta.is_file() || is_reparse_point(&meta) {
            return Err(PlatformError::OwnerLookupPath);
        }
        let canonical = std::fs::canonicalize(path).map_err(|_| PlatformError::OwnerLookupPath)?;
        let clean = without_verbatim_prefix(canonical);
        let _com = ComApartment::enter();
        let link = create_shell_link()?;
        read_link_with(&link, &clean)
    }

    pub(super) fn discover_shortcuts_observed(
        root: &Path,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<Vec<DiscoveredShortcut>, PlatformError> {
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        let root_meta = match std::fs::symlink_metadata(root) {
            Ok(meta) => meta,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(Vec::new());
            }
            Err(_) => return Err(PlatformError::LeftoverDiscoveryIo),
        };
        if !root_meta.is_dir() || is_reparse_point(&root_meta) {
            return Ok(Vec::new());
        }

        let _com = ComApartment::enter();
        let link = create_shell_link().ok();
        let mut results = Vec::new();
        let mut subdirs = Vec::new();

        collect_dir_shortcuts(
            root,
            link.as_ref(),
            &mut results,
            Some(&mut subdirs),
            observer,
        )?;
        for subdir in subdirs {
            if results.len() >= MAX_SHORTCUTS_PER_ROOT {
                break;
            }
            collect_dir_shortcuts(&subdir, link.as_ref(), &mut results, None, observer)?;
        }

        results.sort_by_cached_key(|item| item.shortcut_path.to_string_lossy().to_lowercase());
        Ok(results)
    }

    fn collect_dir_shortcuts(
        dir: &Path,
        link: Option<&IShellLinkW>,
        out: &mut Vec<DiscoveredShortcut>,
        mut subdirs: Option<&mut Vec<PathBuf>>,
        observer: &mut dyn LeftoverDiscoveryObserver,
    ) -> Result<(), PlatformError> {
        if observer.should_cancel() {
            return Err(PlatformError::ScanCancelled);
        }
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => return Ok(()),
        };
        for entry in entries {
            if observer.should_cancel() {
                return Err(PlatformError::ScanCancelled);
            }
            if out.len() >= MAX_SHORTCUTS_PER_ROOT {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if is_reparse_point(&meta) {
                continue;
            }
            if meta.is_dir() {
                if let Some(dirs) = subdirs.as_deref_mut()
                    && dirs.len() < MAX_SHORTCUT_SUBDIRS
                {
                    dirs.push(path);
                }
                continue;
            }
            if !meta.is_file() || !is_shortcut_file(&path) {
                continue;
            }
            let (target_path, arguments) = link
                .and_then(|shell_link| read_link_with(shell_link, &path).ok())
                .map(|info| (info.target_path, info.arguments))
                .unwrap_or((None, None));
            out.push(DiscoveredShortcut {
                shortcut_path: without_verbatim_prefix(path),
                target_path,
                arguments,
            });
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn create_test_shortcut(
        shortcut_path: &Path,
        target: &Path,
        arguments: Option<&str>,
        working_dir: Option<&Path>,
    ) {
        let _com = ComApartment::enter();
        let link = create_shell_link().expect("create IShellLinkW");
        let target_wide = to_wide_nul(target);
        // SAFETY: `target_wide` is a valid NUL-terminated UTF-16 path.
        unsafe { link.SetPath(PCWSTR(target_wide.as_ptr())) }.expect("SetPath");
        if let Some(args) = arguments {
            let args_wide: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `args_wide` is a valid NUL-terminated UTF-16 string.
            unsafe { link.SetArguments(PCWSTR(args_wide.as_ptr())) }.expect("SetArguments");
        }
        if let Some(wd) = working_dir {
            let wd_wide = to_wide_nul(wd);
            // SAFETY: `wd_wide` is a valid NUL-terminated UTF-16 path.
            unsafe { link.SetWorkingDirectory(PCWSTR(wd_wide.as_ptr())) }
                .expect("SetWorkingDirectory");
        }
        let persist: IPersistFile = link.cast().expect("cast IPersistFile");
        let lnk_wide = to_wide_nul(shortcut_path);
        // SAFETY: `lnk_wide` is a valid NUL-terminated UTF-16 path in tempdir.
        unsafe { persist.Save(PCWSTR(lnk_wide.as_ptr()), true) }.expect("Save .lnk");
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::discovery::NoopLeftoverDiscoveryObserver;

    #[test]
    fn resolves_valid_and_broken_shortcuts_and_discovers_two_levels() {
        let root = tempfile::tempdir().expect("tempdir");
        let app_dir = root.path().join("Contoso");
        std::fs::create_dir_all(&app_dir).expect("app dir");
        let exe_path = app_dir.join("contoso.exe");
        std::fs::write(&exe_path, b"fake").expect("write exe");

        let start_menu = root.path().join("Programs");
        let sub_folder = start_menu.join("Contoso Suite");
        std::fs::create_dir_all(&sub_folder).expect("sub folder");

        let valid_lnk = sub_folder.join("Contoso Editor.lnk");
        windows_impl::create_test_shortcut(&valid_lnk, &exe_path, Some("--open"), Some(&app_dir));

        let missing_exe = app_dir.join("removed.exe");
        let broken_lnk = start_menu.join("Removed Tool.lnk");
        windows_impl::create_test_shortcut(&broken_lnk, &missing_exe, None, None);

        let resolved = resolve_shortcut(&valid_lnk).expect("resolve valid");
        assert!(resolved.target_exists);
        assert_eq!(resolved.arguments.as_deref(), Some("--open"));
        assert!(
            resolved
                .target_path
                .as_ref()
                .is_some_and(|p| p.to_string_lossy().to_lowercase().ends_with("contoso.exe"))
        );

        let broken = resolve_shortcut(&broken_lnk).expect("resolve broken");
        assert!(!broken.target_exists);
        assert!(
            broken
                .target_path
                .as_ref()
                .is_some_and(|p| p.to_string_lossy().to_lowercase().ends_with("removed.exe"))
        );

        let discovered =
            discover_shortcuts_observed(&start_menu, &mut NoopLeftoverDiscoveryObserver)
                .expect("discover");
        assert_eq!(discovered.len(), 2);
        assert!(
            discovered
                .iter()
                .any(|item| item.shortcut_path.ends_with("Contoso Editor.lnk")
                    && item.arguments.as_deref() == Some("--open"))
        );
    }
}
