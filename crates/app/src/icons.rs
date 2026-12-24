//! Resolve application icon locations and load them through the platform layer.

use std::path::PathBuf;

use unis_core::{
    IconLocation, InstalledApp, UninstallCommand, expand_environment_variables,
    parse_icon_location, parse_uninstall_string,
};
use unis_platform::{
    FileIconCache, IconCache, IconExtractor, WindowsIconExtractor, default_icon_cache_dir,
};

/// A decoded application icon ready to be turned into a UI texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIcon {
    pub app_id: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Load icons for the current snapshot, using the real Shell and disk cache.
pub fn load_app_icons(apps: &[InstalledApp]) -> Vec<AppIcon> {
    let extractor = WindowsIconExtractor;
    let cache = default_icon_cache_dir().map(FileIconCache::new);
    load_app_icons_with(
        apps,
        &extractor,
        cache.as_ref().map(|cache| cache as &dyn IconCache),
    )
}

/// Load icons with injected extraction and cache implementations.
pub fn load_app_icons_with(
    apps: &[InstalledApp],
    extractor: &dyn IconExtractor,
    cache: Option<&dyn IconCache>,
) -> Vec<AppIcon> {
    let mut icons = Vec::new();
    for app in apps {
        for location in app_icon_candidates(app) {
            if let Some(image) = cache.and_then(|cache| cache.load(&location)) {
                icons.push(AppIcon {
                    app_id: app.id.clone(),
                    width: image.width,
                    height: image.height,
                    rgba: image.rgba,
                });
                break;
            }
            let Ok(image) = extractor.extract(&location) else {
                continue;
            };
            if let Some(cache) = cache {
                let _ = cache.store(&location, &image);
            }
            icons.push(AppIcon {
                app_id: app.id.clone(),
                width: image.width,
                height: image.height,
                rgba: image.rgba,
            });
            break;
        }
    }
    icons
}

/// Candidate icon locations for an application, in preference order.
pub fn app_icon_candidates(app: &InstalledApp) -> Vec<IconLocation> {
    app_icon_candidates_with(app, |name| std::env::var(name).ok())
}

/// Candidate icon locations with an injected environment lookup.
pub fn app_icon_candidates_with(
    app: &InstalledApp,
    lookup: impl Fn(&str) -> Option<String>,
) -> Vec<IconLocation> {
    let mut candidates = Vec::new();

    if let Some(raw) = &app.display_icon {
        let expanded = expand_environment_variables(raw, &lookup);
        if let Some(location) = parse_icon_location(&expanded) {
            push_unique(&mut candidates, location);
        }
    }

    if let Some(command) = &app.uninstall_string {
        let expanded = expand_environment_variables(command, &lookup);
        if let Some(UninstallCommand::Exe { program, .. }) = parse_uninstall_string(&expanded)
            && has_icon_extension(&program)
        {
            push_unique(
                &mut candidates,
                IconLocation {
                    path: PathBuf::from(program),
                    index: 0,
                },
            );
        }
    }

    if let Some(location) = &app.install_location {
        let value = location.to_string_lossy();
        if has_icon_extension(&value) {
            push_unique(
                &mut candidates,
                IconLocation {
                    path: location.clone(),
                    index: 0,
                },
            );
        }
    }

    candidates
}

fn push_unique(candidates: &mut Vec<IconLocation>, location: IconLocation) {
    if !candidates.contains(&location) {
        candidates.push(location);
    }
}

fn has_icon_extension(value: &str) -> bool {
    let trimmed = value.trim().trim_matches('"');
    let extension = trimmed.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|extension| {
        extension.eq_ignore_ascii_case("exe")
            || extension.eq_ignore_ascii_case("dll")
            || extension.eq_ignore_ascii_case("ico")
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use parking_lot::Mutex;
    use unis_core::{AppSource, InstallScope, RegistryHive, RegistryView};
    use unis_platform::{IconImage, PlatformError};

    use super::*;

    fn app(id: &str, name: &str) -> InstalledApp {
        InstalledApp {
            id: id.to_string(),
            name: name.to_string(),
            version: None,
            publisher: None,
            install_location: None,
            display_icon: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            estimated_size_kb: None,
            install_date: None,
            source: AppSource::Registry {
                hive: RegistryHive::LocalMachine,
                view: RegistryView::Registry64,
                key: id.to_string(),
            },
            install_scope: InstallScope::Machine,
            system_component: false,
            is_update: false,
        }
    }

    fn sample_icon(value: u8) -> IconImage {
        IconImage::new(2, 2, [value, 1, 2, 255].repeat(4)).expect("valid icon")
    }

    #[test]
    fn candidates_prefer_display_icon_and_fall_back_to_installer() {
        let mut entry = app("contoso", "Contoso Editor");
        entry.display_icon = Some(r#""%ProgramFiles%\Contoso\app.exe",-101"#.to_string());
        entry.uninstall_string = Some(r#""C:\Contoso\unins000.exe" /S"#.to_string());
        entry.install_location = Some(PathBuf::from(r"C:\Contoso"));

        let candidates = app_icon_candidates_with(&entry, |name| match name {
            "ProgramFiles" => Some(r"C:\Program Files".to_string()),
            _ => None,
        });
        assert_eq!(
            candidates,
            vec![
                IconLocation {
                    path: PathBuf::from(r"C:\Program Files\Contoso\app.exe"),
                    index: -101,
                },
                IconLocation {
                    path: PathBuf::from(r"C:\Contoso\unins000.exe"),
                    index: 0,
                },
            ]
        );
    }

    #[test]
    fn candidates_skip_directories_and_duplicate_locations() {
        let mut entry = app("fabrikam", "Fabrikam Viewer");
        entry.display_icon = Some(r"C:\Fabrikam\app.exe".to_string());
        entry.uninstall_string = Some(r"C:\Fabrikam\app.exe /uninstall".to_string());
        entry.install_location = Some(PathBuf::from(r"C:\Fabrikam\viewer.exe"));

        let candidates = app_icon_candidates_with(&entry, |_| None);
        assert_eq!(
            candidates,
            vec![
                IconLocation {
                    path: PathBuf::from(r"C:\Fabrikam\app.exe"),
                    index: 0,
                },
                IconLocation {
                    path: PathBuf::from(r"C:\Fabrikam\viewer.exe"),
                    index: 0,
                },
            ]
        );
    }

    struct FakeExtractor {
        icons: HashMap<PathBuf, IconImage>,
        calls: AtomicUsize,
    }

    impl IconExtractor for FakeExtractor {
        fn extract(&self, location: &IconLocation) -> Result<IconImage, PlatformError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.icons
                .get(&location.path)
                .cloned()
                .ok_or(PlatformError::IconNotFound)
        }
    }

    #[derive(Default)]
    struct MemoryCache {
        entries: Mutex<HashMap<PathBuf, IconImage>>,
    }

    impl IconCache for MemoryCache {
        fn load(&self, location: &IconLocation) -> Option<IconImage> {
            self.entries.lock().get(&location.path).cloned()
        }

        fn store(&self, location: &IconLocation, image: &IconImage) -> Result<(), PlatformError> {
            self.entries
                .lock()
                .insert(location.path.clone(), image.clone());
            Ok(())
        }
    }

    #[test]
    fn loads_icons_falls_back_and_skips_missing_ones() {
        let mut contoso = app("contoso", "Contoso Editor");
        contoso.display_icon = Some(r"C:\Contoso\missing.exe,0".to_string());
        contoso.uninstall_string = Some(r"C:\Contoso\unins000.exe".to_string());
        let mut fabrikam = app("fabrikam", "Fabrikam Viewer");
        fabrikam.display_icon = Some(r"C:\Fabrikam\app.exe".to_string());
        let missing = app("missing", "No Icon");
        let mut shared = app("shared", "Shared Icon");
        shared.display_icon = Some(r"C:\Fabrikam\app.exe".to_string());

        let extractor = FakeExtractor {
            icons: HashMap::from([
                (PathBuf::from(r"C:\Contoso\unins000.exe"), sample_icon(7)),
                (PathBuf::from(r"C:\Fabrikam\app.exe"), sample_icon(9)),
            ]),
            calls: AtomicUsize::new(0),
        };
        let cache = MemoryCache::default();
        let icons = load_app_icons_with(
            &[contoso, fabrikam, missing, shared],
            &extractor,
            Some(&cache),
        );

        assert_eq!(icons.len(), 3);
        assert_eq!(icons[0].app_id, "contoso");
        assert_eq!(icons[1].app_id, "fabrikam");
        assert_eq!(icons[2].app_id, "shared");
        assert_eq!(icons[2].rgba, sample_icon(9).rgba);
        // Missing display icon, Contoso fallback, Fabrikam icon; shared is cached.
        assert_eq!(extractor.calls.load(Ordering::Relaxed), 3);
        assert!(
            cache
                .entries
                .lock()
                .contains_key(&PathBuf::from(r"C:\Fabrikam\app.exe"))
        );
    }
}
