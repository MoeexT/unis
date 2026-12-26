//! Read-only facts for ownership lookup: file or folder observations and
//! visible top-level windows with their executable paths.

use std::path::{Path, PathBuf};

use unis_core::OwnerWindow;

use crate::PlatformError;

/// Result of inspecting a file or folder the user pointed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathObservation {
    pub path: PathBuf,
    pub directory: bool,
}

/// Resolve a typed path, read whether it is a folder, and normalize the
/// spelling for matching.
pub fn observe_path(input: &str) -> Result<PathObservation, PlatformError> {
    let trimmed = input.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err(PlatformError::OwnerLookupPath);
    }
    let path = Path::new(trimmed);
    let metadata = std::fs::metadata(path).map_err(|_| PlatformError::OwnerLookupPath)?;
    let canonical = std::fs::canonicalize(path).map_err(|_| PlatformError::OwnerLookupPath)?;
    Ok(PathObservation {
        path: without_verbatim_prefix(canonical),
        directory: metadata.is_dir(),
    })
}

fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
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

/// List visible top-level windows that have a title, sorted by title.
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
            && let Some(window) = describe_window(hwnd)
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
            .to_lowercase()
            .cmp(&right.title.to_lowercase())
            .then_with(|| left.process_id.cmp(&right.process_id))
    });
    Ok(collector.windows)
}

#[cfg(windows)]
fn describe_window(hwnd: windows::Win32::Foundation::HWND) -> Option<OwnerWindow> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    // SAFETY: hwnd was supplied by EnumWindows and is valid inside the callback.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return None;
    }
    // SAFETY: the call only reads the title length of a valid window handle.
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    if length <= 0 {
        return None;
    }
    let capacity = (length as usize + 1).min(512);
    let mut buffer = vec![0_u16; capacity];
    // SAFETY: buffer is valid for `capacity` u16 elements and the handle is valid.
    let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if copied <= 0 {
        return None;
    }
    let title = String::from_utf16_lossy(&buffer[..(copied as usize).min(capacity)])
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let mut process_id = 0_u32;
    // SAFETY: process_id is a valid pointer for the optional output parameter.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process_id)) };
    if process_id == 0 || process_id == std::process::id() {
        return None;
    }
    Some(OwnerWindow {
        title,
        process_id,
        executable: process_executable(process_id),
    })
}

#[cfg(windows)]
fn process_executable(process_id: u32) -> Option<PathBuf> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    // SAFETY: the access mask only requests a read-only image-name query.
    let process =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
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
    result.ok()?;
    let length = (length as usize).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..length]);
    (!text.is_empty()).then(|| without_verbatim_prefix(PathBuf::from(text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observes_existing_files_and_folders_without_verbatim_prefixes() {
        let directory = tempfile::tempdir().expect("tempdir");
        let folder = observe_path(&directory.path().to_string_lossy()).expect("folder");
        assert!(folder.directory);
        assert!(!folder.path.to_string_lossy().starts_with(r"\\?\"));

        let file_path = directory.path().join("Contoso.txt");
        std::fs::write(&file_path, b"contenu").expect("write");
        let quoted = format!("\"{}\"", file_path.display());
        let file = observe_path(&quoted).expect("file");
        assert!(!file.directory);
        assert!(file.path.ends_with("Contoso.txt"));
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
