//! Read-only Windows appearance and accessibility state.
//!
//! The UI never calls these functions directly. The app layer exposes a
//! snapshot, and the UI refreshes it off its render thread so Windows changes
//! can be applied without blocking input or painting.

use unis_core::{ColorHex, MaterialCapabilities, MaterialUnavailableReason, Rgb, SystemAppearance};

/// Read the current Windows appearance, animation, transparency, high-contrast,
/// accent, and material state.
pub fn current_system_appearance() -> SystemAppearance {
    platform::current_system_appearance()
}

/// Report only the renderer/OS material capability.
pub fn material_capabilities() -> MaterialCapabilities {
    platform::material_capabilities()
}

/// Pure material capability decision used by the Windows query and unit tests.
///
/// Acrylic uses the window-composition accent policy introduced in Windows 10
/// 1809 (build 17763). Mica and Mica Alt use DWM system backdrops available on
/// Windows 11 22H2 (build 22621) and later.
pub fn material_capabilities_for(
    windows_build: u32,
    composition_enabled: bool,
    renderer_supports_mica: bool,
) -> MaterialCapabilities {
    let acrylic_unavailable = if windows_build < 17_763 {
        Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
    } else if !composition_enabled {
        Some(MaterialUnavailableReason::CompositionDisabled)
    } else {
        None
    };
    let mica_unavailable = if windows_build < 22_621 {
        Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
    } else if !composition_enabled {
        Some(MaterialUnavailableReason::CompositionDisabled)
    } else if !renderer_supports_mica {
        Some(MaterialUnavailableReason::RendererUnsupported)
    } else {
        None
    };
    MaterialCapabilities {
        acrylic_unavailable,
        mica_unavailable,
        mica_alt_unavailable: mica_unavailable,
    }
}

/// Backwards-compatible alias for callers that only inspect Mica.
pub fn mica_capability(
    windows_build: u32,
    composition_enabled: bool,
    renderer_supports_mica: bool,
) -> MaterialCapabilities {
    material_capabilities_for(windows_build, composition_enabled, renderer_supports_mica)
}

/// Convert a Win32 `COLORREF` (`0x00BBGGRR`) into sRGB.
pub fn rgb_from_colorref(value: u32) -> Rgb {
    Rgb::new(
        (value & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        ((value >> 16) & 0xFF) as u8,
    )
}

/// Convert DWM's `0xAARRGGBB` colorization value into an RGB accent.
pub fn accent_from_dwm(value: u32) -> ColorHex {
    ColorHex::from_rgb(
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
    )
}

#[cfg(windows)]
mod platform {
    use std::{ffi::c_void, mem::size_of};

    use unis_core::{
        ColorHex, MaterialCapabilities, SystemAppearance, SystemHighContrastColors, SystemTheme,
    };
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Graphics::Dwm::{DwmGetColorizationColor, DwmIsCompositionEnabled};
    use windows::Win32::Graphics::Gdi::{
        COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW,
        COLOR_WINDOWTEXT, GetSysColor,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::Win32::UI::Accessibility::{
        HCF_HIGHCONTRASTON, HIGHCONTRASTW, HIGHCONTRASTW_FLAGS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        SystemParametersInfoW,
    };
    use windows::core::{BOOL, PCWSTR};

    use super::{accent_from_dwm, material_capabilities_for, rgb_from_colorref};

    const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    pub(super) fn current_system_appearance() -> SystemAppearance {
        let theme = registry_dword(HKEY_CURRENT_USER, PERSONALIZE_KEY, "AppsUseLightTheme")
            .map(|value| {
                if value == 0 {
                    SystemTheme::Dark
                } else {
                    SystemTheme::Light
                }
            })
            .unwrap_or(SystemTheme::Light);
        let transparency_enabled =
            registry_dword(HKEY_CURRENT_USER, PERSONALIZE_KEY, "EnableTransparency")
                .is_some_and(|value| value != 0);
        let animations_enabled = bool_system_parameter(SPI_GETCLIENTAREAANIMATION).unwrap_or(true);
        let accent = dwm_accent().unwrap_or_else(|| {
            registry_dword(
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\DWM",
                "AccentColor",
            )
            .map(accent_colorregistry)
            .unwrap_or_default()
        });
        SystemAppearance {
            theme,
            accent,
            transparency_enabled,
            animations_enabled,
            high_contrast: high_contrast_colors(),
            materials: material_capabilities(),
        }
    }

    pub(super) fn material_capabilities() -> MaterialCapabilities {
        let build = registry_string(
            HKEY_LOCAL_MACHINE,
            CURRENT_VERSION_KEY,
            "CurrentBuildNumber",
        )
        .or_else(|| registry_string(HKEY_LOCAL_MACHINE, CURRENT_VERSION_KEY, "CurrentBuild"))
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
        let composition_enabled = unsafe {
            // SAFETY: DwmIsCompositionEnabled has no pointer arguments and
            // returns a BOOL result owned by this call.
            DwmIsCompositionEnabled()
        }
        .map(|enabled| enabled.as_bool())
        .unwrap_or(false);
        // unis ships GPUI's Windows renderer, which maps the background
        // appearance to DWMWA_SYSTEMBACKDROP_TYPE on build 22621+.
        material_capabilities_for(build, composition_enabled, true)
    }

    fn dwm_accent() -> Option<ColorHex> {
        let mut color = 0u32;
        let mut opaque = BOOL::default();
        unsafe {
            // SAFETY: both out pointers refer to live local variables and are
            // valid for the duration of this single DwmGetColorizationColor call.
            DwmGetColorizationColor(&raw mut color, &raw mut opaque).ok()?;
        }
        Some(accent_from_dwm(color))
    }

    fn accent_colorregistry(value: u32) -> ColorHex {
        // AccentColor is stored as 0xAABBGGRR.
        ColorHex::from_rgb(
            (value & 0xFF) as u8,
            ((value >> 8) & 0xFF) as u8,
            ((value >> 16) & 0xFF) as u8,
        )
    }

    fn bool_system_parameter(
        action: windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_ACTION,
    ) -> Option<bool> {
        let mut enabled = BOOL::default();
        unsafe {
            // SAFETY: `enabled` is a live BOOL out parameter matching the
            // boolean query actions used by this module (SPI_GET*).
            SystemParametersInfoW(
                action,
                0,
                Some((&raw mut enabled).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .ok()?;
        }
        Some(enabled.as_bool())
    }

    fn high_contrast_colors() -> Option<SystemHighContrastColors> {
        let mut high_contrast = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            dwFlags: HIGHCONTRASTW_FLAGS::default(),
            lpszDefaultScheme: windows::core::PWSTR::null(),
        };
        unsafe {
            // SAFETY: `high_contrast` is initialized with its byte size and is
            // a valid writable out buffer for SPI_GETHIGHCONTRAST.
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                high_contrast.cbSize,
                Some((&raw mut high_contrast).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .ok()?;
        }
        if !high_contrast.dwFlags.contains(HCF_HIGHCONTRASTON) {
            return None;
        }
        let color = |index| {
            // SAFETY: GetSysColor reads a process-global system color and has
            // no pointer or lifetime arguments.
            rgb_from_colorref(unsafe { GetSysColor(index) })
        };
        let background = color(COLOR_WINDOW);
        let text = color(COLOR_WINDOWTEXT);
        let highlight = color(COLOR_HIGHLIGHT);
        let highlight_text = color(COLOR_HIGHLIGHTTEXT);
        let control = color(COLOR_BTNFACE);
        let control_text = color(COLOR_BTNTEXT);
        Some(SystemHighContrastColors {
            background,
            text,
            highlight,
            highlight_text,
            control,
            control_text,
        })
    }

    fn registry_dword(root: HKEY, subkey: &str, name: &str) -> Option<u32> {
        let subkey = wide(subkey);
        let name = wide(name);
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;
        let status = unsafe {
            // SAFETY: both strings are NUL-terminated and `value`/`size`
            // describe a valid writable DWORD buffer for RegGetValueW.
            RegGetValueW(
                root,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&raw mut size),
            )
        };
        (status == ERROR_SUCCESS).then_some(value)
    }

    fn registry_string(root: HKEY, subkey: &str, name: &str) -> Option<String> {
        let subkey = wide(subkey);
        let name = wide(name);
        let mut buffer = [0u16; 64];
        let mut size = (buffer.len() * size_of::<u16>()) as u32;
        let status = unsafe {
            // SAFETY: the strings are NUL-terminated and `buffer` is a live,
            // correctly sized writable UTF-16 buffer for RegGetValueW.
            RegGetValueW(
                root,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let length = (size as usize / size_of::<u16>()).saturating_sub(1);
        String::from_utf16(buffer.get(..length)?).ok()
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(not(windows))]
mod platform {
    use unis_core::{MaterialCapabilities, MaterialUnavailableReason, SystemAppearance};

    pub(super) fn current_system_appearance() -> SystemAppearance {
        SystemAppearance::default()
    }

    pub(super) fn material_capabilities() -> MaterialCapabilities {
        MaterialCapabilities::unsupported()
    }
}

#[cfg(test)]
mod tests {
    use unis_core::MaterialUnavailableReason;

    use super::*;

    #[test]
    fn converts_platform_color_representations() {
        assert_eq!(rgb_from_colorref(0x0033_2211), Rgb::new(0x11, 0x22, 0x33));
        assert_eq!(
            accent_from_dwm(0xFF11_2233),
            ColorHex::from_rgb(0x11, 0x22, 0x33)
        );
    }

    #[test]
    fn mica_requires_windows_11_composition_and_renderer_support() {
        let supported = material_capabilities_for(22_621, true, true);
        assert_eq!(supported.mica_unavailable, None);
        assert_eq!(supported.mica_alt_unavailable, None);
        assert_eq!(supported.acrylic_unavailable, None);
        assert_eq!(
            material_capabilities_for(19_045, true, true).mica_unavailable,
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );
        let win10 = material_capabilities_for(19_045, true, true);
        assert_eq!(win10.acrylic_unavailable, None);
        assert_eq!(
            win10.mica_alt_unavailable,
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );
        assert_eq!(
            material_capabilities_for(22_621, false, true).mica_unavailable,
            Some(MaterialUnavailableReason::CompositionDisabled)
        );
        assert_eq!(
            material_capabilities_for(22_621, true, false).mica_unavailable,
            Some(MaterialUnavailableReason::RendererUnsupported)
        );
        let old = material_capabilities_for(17_762, true, true);
        assert_eq!(
            old.acrylic_unavailable,
            Some(MaterialUnavailableReason::UnsupportedWindowsVersion)
        );
    }

    #[ignore = "reads real Windows settings; run only on disposable machines or CI"]
    #[test]
    fn reads_real_system_appearance() {
        let snapshot = current_system_appearance();
        assert!(!snapshot.accent.to_string().is_empty());
    }
}
