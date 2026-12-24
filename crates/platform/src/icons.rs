//! Shell icon extraction and a content-addressed on-disk icon cache.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use parking_lot::Mutex;
use unis_core::IconLocation;

use crate::PlatformError;

/// Edge length requested from the shell when extracting an icon.
pub const ICON_EXTRACTION_SIZE: i32 = 64;

const MAX_ICON_DIMENSION: u32 = 1024;
const MAX_CACHED_ICON_BYTES: usize = 64 * 1024 * 1024;
const BLOB_MAGIC: &[u8; 8] = b"UNISICO1";

/// A decoded icon in row-major RGBA order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl IconImage {
    /// Build an icon after checking its dimensions and pixel count.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, PlatformError> {
        let image = Self {
            width,
            height,
            rgba,
        };
        if image.is_valid() {
            Ok(image)
        } else {
            Err(PlatformError::IconInvalid)
        }
    }

    fn is_valid(&self) -> bool {
        let Some(expected) = self
            .width
            .checked_mul(self.height)
            .and_then(|pixels| pixels.checked_mul(4))
        else {
            return false;
        };
        self.width > 0
            && self.height > 0
            && self.width <= MAX_ICON_DIMENSION
            && self.height <= MAX_ICON_DIMENSION
            && self.rgba.len() == expected as usize
    }
}

/// Extracts an icon for an application icon location.
pub trait IconExtractor: Send + Sync {
    fn extract(&self, location: &IconLocation) -> Result<IconImage, PlatformError>;
}

/// Persistent cache keyed by icon location and content hash.
pub trait IconCache: Send + Sync {
    fn load(&self, location: &IconLocation) -> Option<IconImage>;
    fn store(&self, location: &IconLocation, image: &IconImage) -> Result<(), PlatformError>;
}

/// The real Windows Shell icon extractor.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsIconExtractor;

impl IconExtractor for WindowsIconExtractor {
    fn extract(&self, location: &IconLocation) -> Result<IconImage, PlatformError> {
        system::extract_icon(location)
    }
}

/// Return `%LOCALAPPDATA%\unis\cache\icons`, or the sandboxed cache root.
pub fn default_icon_cache_dir() -> Option<PathBuf> {
    icon_cache_dir_with(
        std::env::var_os("UNIS_SANDBOX_ROOT").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
    )
}

/// Pure directory-resolution helper used by production code and tests.
pub fn icon_cache_dir_with(
    sandbox_root: Option<&OsStr>,
    local_app_data: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(root) = sandbox_root.filter(|value| !value.is_empty()) {
        return Some(Path::new(root).join("cache").join("icons"));
    }
    local_app_data
        .filter(|value| !value.is_empty())
        .map(|base| Path::new(base).join("unis").join("cache").join("icons"))
}

/// An on-disk icon cache with a content-addressed blob store.
pub struct FileIconCache {
    root: PathBuf,
    state: Mutex<CacheState>,
    temp_counter: AtomicU64,
}

#[derive(Default)]
struct CacheState {
    index: Option<HashMap<u128, u128>>,
}

impl FileIconCache {
    /// Create a cache rooted at `root`; directories are created lazily.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            state: Mutex::new(CacheState::default()),
            temp_counter: AtomicU64::new(0),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn index_path(&self) -> PathBuf {
        self.root.join("index.txt")
    }

    fn blob_path(&self, content_hash: u128) -> PathBuf {
        self.root
            .join("blobs")
            .join(format!("{content_hash:032x}.bin"))
    }

    fn load_index_on_disk(&self) -> HashMap<u128, u128> {
        let mut index = HashMap::new();
        let Ok(text) = fs::read_to_string(self.index_path()) else {
            return index;
        };
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let (Some(key), Some(content), None) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if let (Ok(key), Ok(content)) = (
                u128::from_str_radix(key, 16),
                u128::from_str_radix(content, 16),
            ) {
                index.insert(key, content);
            }
        }
        index
    }

    fn save_index(&self, index: &HashMap<u128, u128>) -> Result<(), PlatformError> {
        let mut entries: Vec<(u128, u128)> = index
            .iter()
            .map(|(&key, &content)| (key, content))
            .collect();
        entries.sort_unstable();
        let mut text = String::with_capacity(entries.len() * 66);
        for (key, content) in entries {
            text.push_str(&format!("{key:032x} {content:032x}\n"));
        }
        self.write_atomic(&self.index_path(), text.as_bytes())
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|_| PlatformError::IconCache)?;
        }
        let sequence = self.temp_counter.fetch_add(1, Ordering::Relaxed);
        let file_name = path.file_name().and_then(OsStr::to_str).unwrap_or("cache");
        let temp =
            path.with_file_name(format!("{file_name}.{}.{sequence}.tmp", std::process::id()));
        if fs::write(&temp, bytes).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(PlatformError::IconCache);
        }
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        if fs::rename(&temp, path).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(PlatformError::IconCache);
        }
        Ok(())
    }
}

impl IconCache for FileIconCache {
    fn load(&self, location: &IconLocation) -> Option<IconImage> {
        let key = location_key(location);
        let expected_hash = {
            let mut state = self.state.lock();
            let index = state.index.get_or_insert_with(|| self.load_index_on_disk());
            *index.get(&key)?
        };
        let bytes = fs::read(self.blob_path(expected_hash)).ok()?;
        if bytes.len() > MAX_CACHED_ICON_BYTES {
            return None;
        }
        let image = decode_icon(&bytes)?;
        (content_hash(&image) == expected_hash).then_some(image)
    }

    fn store(&self, location: &IconLocation, image: &IconImage) -> Result<(), PlatformError> {
        if !image.is_valid() {
            return Err(PlatformError::IconInvalid);
        }
        let key = location_key(location);
        let content = content_hash(image);
        let mut state = self.state.lock();
        let index = state.index.get_or_insert_with(|| self.load_index_on_disk());
        if index.get(&key) == Some(&content) {
            return Ok(());
        }
        let blob = self.blob_path(content);
        if !blob.is_file() {
            self.write_atomic(&blob, &encode_icon(image))?;
        }
        index.insert(key, content);
        self.save_index(index)
    }
}

fn encode_icon(image: &IconImage) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(16 + image.rgba.len());
    bytes.extend_from_slice(BLOB_MAGIC);
    bytes.extend_from_slice(&image.width.to_le_bytes());
    bytes.extend_from_slice(&image.height.to_le_bytes());
    bytes.extend_from_slice(&image.rgba);
    bytes
}

fn decode_icon(bytes: &[u8]) -> Option<IconImage> {
    if bytes.len() < 16 || &bytes[..8] != BLOB_MAGIC {
        return None;
    }
    let width = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let height = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
    let rgba = bytes[16..].to_vec();
    IconImage::new(width, height, rgba).ok()
}

fn content_hash(image: &IconImage) -> u128 {
    let mut hash = FNV_OFFSET;
    hash_bytes(&mut hash, &image.width.to_le_bytes());
    hash_bytes(&mut hash, &image.height.to_le_bytes());
    hash_bytes(&mut hash, &image.rgba);
    hash
}

fn location_key(location: &IconLocation) -> u128 {
    let path = location
        .path
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    let (length, seconds, nanos) = fs::metadata(&location.path)
        .ok()
        .map(|metadata| {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| (duration.as_secs(), duration.subsec_nanos()))
                .unwrap_or((0, 0));
            (metadata.len(), modified.0, modified.1)
        })
        .unwrap_or((0, 0, 0));
    let mut hash = FNV_OFFSET;
    hash_bytes(&mut hash, path.as_bytes());
    hash_bytes(&mut hash, &location.index.to_le_bytes());
    hash_bytes(&mut hash, &length.to_le_bytes());
    hash_bytes(&mut hash, &seconds.to_le_bytes());
    hash_bytes(&mut hash, &nanos.to_le_bytes());
    hash
}

const FNV_OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
const FNV_PRIME: u128 = 0x0000000001000000000000000000013B;

fn hash_bytes(hash: &mut u128, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u128::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;
    use std::mem::size_of;

    use unis_core::IconLocation;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
        GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, HICON, ICONINFO, LR_DEFAULTCOLOR, PrivateExtractIconsW,
    };
    use windows::core::PCWSTR;

    use super::{ICON_EXTRACTION_SIZE, IconImage, MAX_ICON_DIMENSION};
    use crate::PlatformError;

    struct OwnedIcon(HICON);

    impl Drop for OwnedIcon {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful icon extraction call
            // and is not used after this drop.
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }

    struct OwnedBitmap(HBITMAP);

    impl OwnedBitmap {
        fn is_null(&self) -> bool {
            self.0.0.is_null()
        }
    }

    impl Drop for OwnedBitmap {
        fn drop(&mut self) {
            if !self.is_null() {
                // SAFETY: the bitmap handle came from GetIconInfo and is not
                // used after this drop.
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(self.0.0));
                }
            }
        }
    }

    struct OwnedDc(HDC);

    impl Drop for OwnedDc {
        fn drop(&mut self) {
            // SAFETY: the device context came from GetDC(None).
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }

    fn wide_null(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn extract_icon(location: &IconLocation) -> Result<IconImage, PlatformError> {
        let path = location.path.to_string_lossy();
        let icon = extract_with_private_api(&path, location.index)
            .or_else(|| extract_with_shell(&path))
            .ok_or(PlatformError::IconNotFound)?;
        icon_to_image(&icon)
    }

    fn extract_with_private_api(path: &str, index: i32) -> Option<OwnedIcon> {
        let wide = wide_null(path);
        if wide.len() > 260 {
            return None;
        }
        let mut buffer = [0u16; 260];
        buffer[..wide.len()].copy_from_slice(&wide);
        let mut icon = HICON::default();
        // SAFETY: buffer is a fixed 260-unit NUL-terminated path, icon is a
        // valid output slot for one handle, and no icon id output is needed.
        let count = unsafe {
            PrivateExtractIconsW(
                &buffer,
                index,
                ICON_EXTRACTION_SIZE,
                ICON_EXTRACTION_SIZE,
                Some(std::slice::from_mut(&mut icon)),
                None,
                LR_DEFAULTCOLOR.0,
            )
        };
        (count > 0 && !icon.0.is_null()).then_some(OwnedIcon(icon))
    }

    fn extract_with_shell(path: &str) -> Option<OwnedIcon> {
        let wide = wide_null(path);
        let mut info = SHFILEINFOW::default();
        // SAFETY: wide is NUL-terminated and info is a valid output struct.
        let result = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(0),
                Some(&mut info),
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        (result != 0 && !info.hIcon.0.is_null()).then_some(OwnedIcon(info.hIcon))
    }

    fn bitmap_size(bitmap: HBITMAP) -> Result<(i32, i32), PlatformError> {
        let mut info = BITMAP::default();
        // SAFETY: info is a valid BITMAP output buffer for the GDI handle.
        let copied = unsafe {
            GetObjectW(
                HGDIOBJ(bitmap.0),
                size_of::<BITMAP>() as i32,
                Some((&raw mut info).cast::<c_void>()),
            )
        };
        if copied != size_of::<BITMAP>() as i32 {
            return Err(PlatformError::IconDecode);
        }
        if info.bmWidth <= 0 || info.bmHeight == 0 {
            return Err(PlatformError::IconInvalid);
        }
        let width = info.bmWidth;
        let height = info.bmHeight.abs();
        if width as u32 > MAX_ICON_DIMENSION || height as u32 > MAX_ICON_DIMENSION {
            return Err(PlatformError::IconInvalid);
        }
        Ok((width, height))
    }

    fn icon_to_image(icon: &OwnedIcon) -> Result<IconImage, PlatformError> {
        let mut info = ICONINFO::default();
        // SAFETY: icon is a live handle for the duration of this call.
        unsafe { GetIconInfo(icon.0, &raw mut info) }.map_err(|error| {
            PlatformError::IconExtract {
                code: crate::windows_error_code(&error),
            }
        })?;
        let color = OwnedBitmap(info.hbmColor);
        let mask = OwnedBitmap(info.hbmMask);

        let (width, height) = if !color.is_null() {
            bitmap_size(color.0)?
        } else if !mask.is_null() {
            let (width, mask_height) = bitmap_size(mask.0)?;
            (width, mask_height / 2)
        } else {
            return Err(PlatformError::IconDecode);
        };
        if width <= 0 || height <= 0 {
            return Err(PlatformError::IconInvalid);
        }

        let width_u32 = width as u32;
        let height_u32 = height as u32;
        let mut pixels = vec![0u8; width_u32 as usize * height_u32 as usize * 4];
        // SAFETY: GetDC(None) returns a screen DC that is released by OwnedDc.
        let dc = OwnedDc(unsafe { GetDC(None) });
        if dc.0.0.is_null() {
            return Err(PlatformError::IconDecode);
        }

        if !color.is_null() {
            let mut bitmap_info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: pixels is large enough for width * height 32-bit pixels
            // and bitmap_info describes the requested top-down layout.
            let lines = unsafe {
                GetDIBits(
                    dc.0,
                    color.0,
                    0,
                    height_u32,
                    Some(pixels.as_mut_ptr().cast::<c_void>()),
                    &raw mut bitmap_info,
                    DIB_RGB_COLORS,
                )
            };
            if lines == 0 {
                return Err(PlatformError::IconDecode);
            }
        }

        let has_alpha = pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0);
        if !has_alpha && !mask.is_null() {
            let mask_height = height;
            if apply_mask(&dc, mask.0, width_u32, mask_height as u32, &mut pixels).is_err() {
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
            }
        } else if !has_alpha {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }

        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        IconImage::new(width_u32, height_u32, pixels)
    }

    fn apply_mask(
        dc: &OwnedDc,
        mask: HBITMAP,
        width: u32,
        height: u32,
        pixels: &mut [u8],
    ) -> Result<(), PlatformError> {
        let stride = (width.div_ceil(32) * 4) as usize;
        let mut bits = vec![0u8; stride * height as usize];
        let mut bitmap_info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 1,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: bits is sized for a 1-bit top-down bitmap of this size.
        let lines = unsafe {
            GetDIBits(
                dc.0,
                mask,
                0,
                height,
                Some(bits.as_mut_ptr().cast::<c_void>()),
                &raw mut bitmap_info,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            return Err(PlatformError::IconDecode);
        }
        for y in 0..height as usize {
            for x in 0..width as usize {
                let bit = (bits[y * stride + x / 8] >> (7 - (x % 8))) & 1;
                pixels[(y * width as usize + x) * 4 + 3] = if bit == 1 { 0 } else { 255 };
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod system {
    use unis_core::IconLocation;

    use super::IconImage;
    use crate::PlatformError;

    pub fn extract_icon(_location: &IconLocation) -> Result<IconImage, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use tempfile::tempdir;
    use unis_core::IconLocation;

    use super::*;

    fn image(r: u8, g: u8, b: u8) -> IconImage {
        IconImage::new(2, 2, [r, g, b, 255].repeat(4)).expect("valid icon")
    }

    fn location(path: &Path, index: i32) -> IconLocation {
        IconLocation {
            path: path.to_path_buf(),
            index,
        }
    }

    #[test]
    fn cache_round_trips_and_dedupes_identical_icons() {
        let dir = tempdir().expect("temp dir");
        let first_file = dir.path().join("first.exe");
        let second_file = dir.path().join("second.exe");
        fs::write(&first_file, b"first").expect("fixture");
        fs::write(&second_file, b"second").expect("fixture");
        let cache = FileIconCache::new(dir.path().join("cache"));
        let first = location(&first_file, 0);
        let second = location(&second_file, -101);
        let icon = image(10, 20, 30);

        assert!(cache.load(&first).is_none());
        cache.store(&first, &icon).expect("stored");
        assert_eq!(cache.load(&first), Some(icon.clone()));
        assert!(cache.load(&second).is_none());

        cache.store(&second, &icon).expect("stored");
        assert_eq!(cache.load(&second), Some(icon));
        let blobs = fs::read_dir(cache.root().join("blobs"))
            .expect("blobs")
            .count();
        assert_eq!(blobs, 1);
    }

    #[test]
    fn cache_rejects_corrupted_or_truncated_blobs() {
        let dir = tempdir().expect("temp dir");
        let file = dir.path().join("app.exe");
        fs::write(&file, b"fixture").expect("fixture");
        let cache = FileIconCache::new(dir.path().join("cache"));
        let entry = location(&file, 0);
        let icon = image(1, 2, 3);
        cache.store(&entry, &icon).expect("stored");

        let blob = fs::read_dir(cache.root().join("blobs"))
            .expect("blobs")
            .next()
            .expect("one blob")
            .expect("blob entry")
            .path();
        fs::write(&blob, b"broken").expect("corrupt");
        assert!(cache.load(&entry).is_none());
    }

    #[test]
    fn cache_key_changes_with_metadata_and_location() {
        let dir = tempdir().expect("temp dir");
        let file = dir.path().join("app.exe");
        fs::write(&file, b"one").expect("fixture");
        let first = location(&file, 0);
        let with_index = location(&file, 1);
        assert_ne!(location_key(&first), location_key(&with_index));

        let before = location_key(&first);
        fs::write(&file, b"updated contents").expect("update");
        let after = location_key(&first);
        assert_ne!(before, after);
    }

    #[test]
    fn cache_directory_prefers_sandbox_root() {
        assert_eq!(
            icon_cache_dir_with(
                Some(OsStr::new(r"C:\Sandbox")),
                Some(OsStr::new(r"C:\Users\Fake\AppData\Local")),
            ),
            Some(PathBuf::from(r"C:\Sandbox\cache\icons"))
        );
        assert_eq!(
            icon_cache_dir_with(None, Some(OsStr::new(r"C:\Users\Fake\AppData\Local"))),
            Some(PathBuf::from(
                r"C:\Users\Fake\AppData\Local\unis\cache\icons"
            ))
        );
        assert_eq!(icon_cache_dir_with(None, None), None);
    }

    #[test]
    fn rejects_invalid_icon_dimensions() {
        assert!(IconImage::new(0, 1, vec![]).is_err());
        assert!(IconImage::new(2, 2, vec![0; 3]).is_err());
        assert!(IconImage::new(2048, 1, vec![0; 2048 * 4]).is_err());
    }
}
