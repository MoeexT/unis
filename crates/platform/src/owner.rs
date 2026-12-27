//! Read-only facts for ownership lookup: file/folder/shortcut observations and
//! visible top-level windows with class names, PE info, and executable paths.

use std::path::{Path, PathBuf};

use unis_core::{OwnerWindow, PeVersionInfo, ShortcutInfo};

use crate::PlatformError;
use crate::pe_info::read_pe_version_info;
use crate::shortcut::{is_shortcut_file, resolve_shortcut};

/// Result of inspecting a file, folder, or `.lnk` shortcut the user pointed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathObservation {
    FileOrDir {
        path: PathBuf,
        directory: bool,
        pe_info: Option<PeVersionInfo>,
    },
    Shortcut {
        shortcut: ShortcutInfo,
        pe_info: Option<PeVersionInfo>,
    },
}

impl PathObservation {
    /// The canonical path observed directly on disk (shortcut path for `.lnk`,
    /// file/folder path otherwise).
    pub fn observed_path(&self) -> &Path {
        match self {
            Self::FileOrDir { path, .. } => path,
            Self::Shortcut { shortcut, .. } => &shortcut.shortcut_path,
        }
    }
}

/// Resolve a typed or dropped path, inspect `.lnk` shortcuts read-only, read PE
/// version metadata for executables, and normalize the spelling for matching.
pub fn observe_path(input: &str) -> Result<PathObservation, PlatformError> {
    let trimmed = input.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err(PlatformError::OwnerLookupPath);
    }
    let path = Path::new(trimmed);
    let metadata = std::fs::metadata(path).map_err(|_| PlatformError::OwnerLookupPath)?;
    let canonical = std::fs::canonicalize(path).map_err(|_| PlatformError::OwnerLookupPath)?;
    let clean = without_verbatim_prefix(canonical);

    if metadata.is_file()
        && is_shortcut_file(&clean)
        && let Ok(shortcut) = resolve_shortcut(&clean)
    {
        let pe_info = shortcut
            .target_exists
            .then_some(shortcut.target_path.as_deref())
            .flatten()
            .and_then(read_pe_version_info);
        return Ok(PathObservation::Shortcut { shortcut, pe_info });
    }

    let directory = metadata.is_dir();
    let pe_info = (!directory).then(|| read_pe_version_info(&clean)).flatten();
    Ok(PathObservation::FileOrDir {
        path: clean,
        directory,
        pe_info,
    })
}

pub(crate) fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return PathBuf::from(rest);
        }
    }
    path
}

/// List visible top-level windows (including visible untitled popup/tool windows
/// with non-trivial bounds), sorted with titled windows first.
pub fn list_owner_windows() -> Result<Vec<OwnerWindow>, PlatformError> {
    #[cfg(windows)]
    {
        windows_list()
    }
    #[cfg(not(windows))]
    {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(windows)]
fn windows_list() -> Result<Vec<OwnerWindow>, PlatformError> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;
    use windows::core::BOOL;

    const MAX_WINDOWS: usize = 256;

    struct Collector {
        windows: Vec<OwnerWindow>,
    }

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: EnumWindows passes back the pointer supplied by windows_list,
        // which stays valid for the synchronous duration of the enumeration.
        let collector = unsafe { &mut *(lparam.0 as *mut Collector) };
        if collector.windows.len() < MAX_WINDOWS
            && let Some(window) = describe_window_hwnd(hwnd, false, false)
        {
            collector.windows.push(window);
        }
        BOOL(1)
    }

    let mut collector = Collector {
        windows: Vec::new(),
    };
    // SAFETY: the callback runs synchronously and only dereferences the
    // stack-local collector pointer for the duration of this call.
    unsafe {
        EnumWindows(
            Some(collect),
            LPARAM((&mut collector as *mut Collector) as isize),
        )
    }
    .map_err(|_| PlatformError::OwnerLookupWindows)?;
    collector.windows.sort_by(|left, right| {
        left.title
            .is_empty()
            .cmp(&right.title.is_empty())
            .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            .then_with(|| left.process_id.cmp(&right.process_id))
    });
    Ok(collector.windows)
}

#[cfg(windows)]
pub(crate) fn describe_window_hwnd(
    hwnd: windows::Win32::Foundation::HWND,
    allow_tiny_untitled: bool,
    include_pe_and_parent: bool,
) -> Option<OwnerWindow> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible,
    };

    // SAFETY: hwnd is a valid window handle supplied by the caller.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return None;
    }
    let mut cloaked = 0_u32;
    // SAFETY: queries the 4-byte `DWMWA_CLOAKED` attribute on `hwnd`.
    let cloaked_res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if cloaked_res.is_ok() && cloaked != 0 {
        return None;
    }

    let mut process_id = 0_u32;
    // SAFETY: process_id is a valid pointer for the optional output parameter.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process_id)) };
    if process_id == 0 || process_id == std::process::id() {
        return None;
    }

    let mut class_buf = [0_u16; 256];
    // SAFETY: `class_buf` is a valid UTF-16 buffer for `GetClassNameW`.
    let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    let class_name = if class_len > 0 {
        let text =
            String::from_utf16_lossy(&class_buf[..(class_len as usize).min(class_buf.len())])
                .trim()
                .to_string();
        (!text.is_empty()).then_some(text)
    } else {
        None
    };

    if matches!(
        class_name.as_deref(),
        Some("Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
    ) {
        return None;
    }

    // SAFETY: the call only reads the title length of a valid window handle.
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    let title = if length > 0 {
        let capacity = (length as usize + 1).min(512);
        let mut buffer = vec![0_u16; capacity];
        // SAFETY: buffer is valid for `capacity` u16 elements and the handle is valid.
        let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) };
        if copied > 0 {
            String::from_utf16_lossy(&buffer[..(copied as usize).min(capacity)])
                .trim()
                .to_string()
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    if title.is_empty() && !allow_tiny_untitled {
        let mut rect = RECT::default();
        // SAFETY: queries outer bounds of `hwnd`.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return None;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        // Include visible untitled popup/ad windows with non-trivial on-screen size,
        // while filtering out tiny 0x0 or 1x1 hidden message helper windows.
        if width < 80 || height < 40 {
            return None;
        }
    }

    let (executable, access_limited) = process_executable_checked(process_id);
    let pe_info = if include_pe_and_parent {
        executable.as_deref().and_then(read_pe_version_info)
    } else {
        None
    };
    let parent_process = if include_pe_and_parent {
        crate::pe_info::query_parent_process(process_id)
    } else {
        None
    };
    Some(OwnerWindow {
        title,
        process_id,
        executable,
        class_name,
        pe_info,
        parent_process,
        access_limited,
    })
}

#[cfg(windows)]
pub(crate) fn process_executable_checked(process_id: u32) -> (Option<PathBuf>, bool) {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    // SAFETY: the access mask only requests a read-only image-name query.
    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }
    {
        Ok(handle) => handle,
        Err(error) => {
            let limited = crate::windows_error_code(&error) == ERROR_ACCESS_DENIED.0;
            return (None, limited);
        }
    };
    let mut buffer = vec![0_u16; 32_768];
    let mut length = buffer.len() as u32;
    // SAFETY: buffer is valid for `length` u16 elements written by the API.
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    };
    // SAFETY: the handle was opened in this function and is closed exactly once.
    let _ = unsafe { CloseHandle(process) };
    if let Err(error) = result {
        let limited = crate::windows_error_code(&error) == ERROR_ACCESS_DENIED.0;
        return (None, limited);
    }
    let length = (length as usize).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..length]);
    let path = (!text.is_empty()).then(|| without_verbatim_prefix(PathBuf::from(text)));
    (path, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observes_existing_files_and_folders_without_verbatim_prefixes() {
        let directory = tempfile::tempdir().expect("tempdir");
        let folder = observe_path(&directory.path().to_string_lossy()).expect("folder");
        assert!(matches!(
            folder,
            PathObservation::FileOrDir {
                directory: true,
                ..
            }
        ));
        assert!(
            !folder
                .observed_path()
                .to_string_lossy()
                .starts_with(r"\\?\")
        );

        let file_path = directory.path().join("Contoso.txt");
        std::fs::write(&file_path, b"contenu").expect("write");
        let quoted = format!("\"{}\"", file_path.display());
        let file = observe_path(&quoted).expect("file");
        assert!(matches!(
            file,
            PathObservation::FileOrDir {
                directory: false,
                ..
            }
        ));
        assert!(file.observed_path().ends_with("Contoso.txt"));
    }

    #[test]
    fn rejects_missing_and_empty_paths() {
        let directory = tempfile::tempdir().expect("tempdir");
        let missing = directory.path().join("missing");
        assert!(matches!(
            observe_path(&missing.to_string_lossy()),
            Err(PlatformError::OwnerLookupPath)
        ));
        assert!(matches!(
            observe_path("   "),
            Err(PlatformError::OwnerLookupPath)
        ));
        assert!(matches!(
            observe_path("\"\""),
            Err(PlatformError::OwnerLookupPath)
        ));
    }

    #[test]
    fn strips_verbatim_and_unc_prefixes_for_display() {
        assert_eq!(
            without_verbatim_prefix(PathBuf::from(r"\\?\C:\Program Files\Contoso")),
            PathBuf::from(r"C:\Program Files\Contoso")
        );
        assert_eq!(
            without_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\Contoso")),
            PathBuf::from(r"\\server\share\Contoso")
        );
        assert_eq!(
            without_verbatim_prefix(PathBuf::from(r"C:\Program Files\Contoso")),
            PathBuf::from(r"C:\Program Files\Contoso")
        );
    }
}
