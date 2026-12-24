//! Read installed MSI products from the Windows Installer API.

use unis_core::InstallScope;

use crate::PlatformError;

/// Metadata for one installed MSI product instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsiProduct {
    pub product_code: String,
    pub display_name: String,
    pub version: Option<String>,
    pub publisher: Option<String>,
    pub install_location: Option<String>,
    pub display_icon: Option<String>,
    pub install_date: Option<String>,
    pub install_scope: InstallScope,
}

/// Source of installed MSI product metadata.
///
/// Tests inject an in-memory implementation; production code uses
/// [`WindowsMsiProducts`].
pub trait MsiProductSource {
    /// Read installed products visible to the current user.
    fn read_msi_products(&self) -> Result<Vec<MsiProduct>, PlatformError>;
}

/// The real Windows Installer product database.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsMsiProducts;

#[cfg(windows)]
mod system {
    use unis_core::{InstallScope, is_product_code};
    use windows::Win32::Foundation::{
        ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, ERROR_UNKNOWN_PRODUCT,
        ERROR_UNKNOWN_PROPERTY,
    };
    use windows::Win32::System::ApplicationInstallationAndServicing::{
        INSTALLPROPERTY_INSTALLDATE, INSTALLPROPERTY_INSTALLEDPRODUCTNAME,
        INSTALLPROPERTY_INSTALLLOCATION, INSTALLPROPERTY_PRODUCTICON, INSTALLPROPERTY_PRODUCTSTATE,
        INSTALLPROPERTY_PUBLISHER, INSTALLPROPERTY_VERSIONSTRING, MSIINSTALLCONTEXT,
        MSIINSTALLCONTEXT_ALL, MSIINSTALLCONTEXT_MACHINE, MSIINSTALLCONTEXT_USERMANAGED,
        MSIINSTALLCONTEXT_USERUNMANAGED, MsiEnumProductsExW, MsiGetProductInfoExW,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{MsiProduct, MsiProductSource, WindowsMsiProducts};
    use crate::PlatformError;

    const MAX_PRODUCTS: u32 = 100_000;
    const MAX_PROPERTY_CHARS: usize = 1024 * 1024;
    const INSTALLED_STATE: &str = "5";

    fn msi_error(operation: &'static str, code: u32) -> PlatformError {
        PlatformError::Msi { operation, code }
    }

    fn product_code_from_buffer(buffer: &[u16; 39]) -> Option<String> {
        let length = buffer.iter().position(|&unit| unit == 0)?;
        let code = String::from_utf16_lossy(&buffer[..length]);
        is_product_code(&code).then_some(code)
    }

    fn install_scope(raw_context: i32) -> Option<InstallScope> {
        if raw_context == MSIINSTALLCONTEXT_MACHINE.0 {
            Some(InstallScope::Machine)
        } else if raw_context == MSIINSTALLCONTEXT_USERMANAGED.0
            || raw_context == MSIINSTALLCONTEXT_USERUNMANAGED.0
        {
            Some(InstallScope::CurrentUser)
        } else {
            None
        }
    }

    fn query_property(
        product_code: PCWSTR,
        context: MSIINSTALLCONTEXT,
        property: PCWSTR,
        property_name: &'static str,
    ) -> Result<Option<String>, PlatformError> {
        let mut length = 0u32;
        // SAFETY: the product and property strings are NUL-terminated, the
        // user SID is null for the current user, and length is a valid out
        // pointer for the size query.
        let code = unsafe {
            MsiGetProductInfoExW(
                product_code,
                PCWSTR::null(),
                context,
                property,
                None,
                Some(&raw mut length),
            )
        };
        if code == ERROR_SUCCESS.0 && length == 0 {
            return Ok(Some(String::new()));
        }
        if code != ERROR_SUCCESS.0 && code != ERROR_MORE_DATA.0 {
            return if code == ERROR_UNKNOWN_PRODUCT.0 || code == ERROR_UNKNOWN_PROPERTY.0 {
                Ok(None)
            } else {
                Err(msi_error("MsiGetProductInfoExW", code))
            };
        }

        let mut capacity = length as usize + 1;
        loop {
            if capacity > MAX_PROPERTY_CHARS {
                return Err(PlatformError::MsiPropertyTooLarge {
                    property: property_name,
                });
            }
            let mut buffer = vec![0u16; capacity];
            let mut actual = capacity as u32;
            // SAFETY: buffer is writable for `capacity` UTF-16 code units and
            // actual is a valid in/out length for that buffer.
            let code = unsafe {
                MsiGetProductInfoExW(
                    product_code,
                    PCWSTR::null(),
                    context,
                    property,
                    Some(PWSTR(buffer.as_mut_ptr())),
                    Some(&raw mut actual),
                )
            };
            if code == ERROR_SUCCESS.0 {
                let actual = (actual as usize).min(buffer.len());
                return Ok(Some(String::from_utf16_lossy(&buffer[..actual])));
            }
            if code != ERROR_MORE_DATA.0 {
                return if code == ERROR_UNKNOWN_PRODUCT.0 || code == ERROR_UNKNOWN_PROPERTY.0 {
                    Ok(None)
                } else {
                    Err(msi_error("MsiGetProductInfoExW", code))
                };
            }
            let next_capacity = (actual as usize).saturating_add(1);
            if next_capacity <= capacity {
                return Err(msi_error("MsiGetProductInfoExW", code));
            }
            capacity = next_capacity;
        }
    }

    impl MsiProductSource for WindowsMsiProducts {
        fn read_msi_products(&self) -> Result<Vec<MsiProduct>, PlatformError> {
            let mut products = Vec::new();
            let mut index = 0u32;
            loop {
                if index >= MAX_PRODUCTS {
                    return Err(msi_error("MsiEnumProductsExW", ERROR_MORE_DATA.0));
                }
                let mut code_buffer = [0u16; 39];
                let mut context = MSIINSTALLCONTEXT::default();
                // SAFETY: all strings are null to enumerate the current user's
                // visible contexts; both output pointers are valid for writes.
                let code = unsafe {
                    MsiEnumProductsExW(
                        PCWSTR::null(),
                        PCWSTR::null(),
                        MSIINSTALLCONTEXT_ALL.0 as u32,
                        index,
                        Some(&mut code_buffer),
                        Some(&raw mut context),
                        None,
                        None,
                    )
                };
                if code == ERROR_NO_MORE_ITEMS.0 {
                    break;
                }
                if code != ERROR_SUCCESS.0 {
                    return Err(msi_error("MsiEnumProductsExW", code));
                }
                index += 1;

                let Some(product_code) = product_code_from_buffer(&code_buffer) else {
                    continue;
                };
                let Some(install_scope) = install_scope(context.0) else {
                    continue;
                };
                let wide_code: Vec<u16> = product_code
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let product_code = PCWSTR(wide_code.as_ptr());

                let Some(state) =
                    query_property(product_code, context, INSTALLPROPERTY_PRODUCTSTATE, "State")?
                else {
                    continue;
                };
                if state != INSTALLED_STATE {
                    continue;
                }
                let Some(display_name) = query_property(
                    product_code,
                    context,
                    INSTALLPROPERTY_INSTALLEDPRODUCTNAME,
                    "InstalledProductName",
                )?
                else {
                    continue;
                };
                if display_name.trim().is_empty() {
                    continue;
                }

                let product_code_string =
                    String::from_utf16_lossy(&wide_code[..wide_code.len() - 1]);
                products.push(MsiProduct {
                    product_code: product_code_string,
                    display_name,
                    version: query_property(
                        product_code,
                        context,
                        INSTALLPROPERTY_VERSIONSTRING,
                        "VersionString",
                    )?,
                    publisher: query_property(
                        product_code,
                        context,
                        INSTALLPROPERTY_PUBLISHER,
                        "Publisher",
                    )?,
                    install_location: query_property(
                        product_code,
                        context,
                        INSTALLPROPERTY_INSTALLLOCATION,
                        "InstallLocation",
                    )?,
                    display_icon: query_property(
                        product_code,
                        context,
                        INSTALLPROPERTY_PRODUCTICON,
                        "ProductIcon",
                    )?,
                    install_date: query_property(
                        product_code,
                        context,
                        INSTALLPROPERTY_INSTALLDATE,
                        "InstallDate",
                    )?,
                    install_scope,
                });
            }
            Ok(products)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn maps_install_contexts_to_scopes() {
            assert_eq!(
                install_scope(MSIINSTALLCONTEXT_MACHINE.0),
                Some(InstallScope::Machine)
            );
            assert_eq!(
                install_scope(MSIINSTALLCONTEXT_USERMANAGED.0),
                Some(InstallScope::CurrentUser)
            );
            assert_eq!(
                install_scope(MSIINSTALLCONTEXT_USERUNMANAGED.0),
                Some(InstallScope::CurrentUser)
            );
            assert_eq!(install_scope(MSIINSTALLCONTEXT_ALL.0), None);
        }

        #[test]
        fn accepts_only_nul_terminated_product_codes() {
            let mut buffer = [0u16; 39];
            let code = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
            for (slot, unit) in buffer.iter_mut().zip(code.encode_utf16()) {
                *slot = unit;
            }
            assert_eq!(product_code_from_buffer(&buffer).as_deref(), Some(code));

            let unterminated = [b'A' as u16; 39];
            assert_eq!(product_code_from_buffer(&unterminated), None);
        }

        #[test]
        #[ignore = "reads installed MSI products from the real system"]
        fn enumerates_real_msi_products() {
            let products = WindowsMsiProducts
                .read_msi_products()
                .expect("MSI products");
            for product in products {
                assert!(is_product_code(&product.product_code));
                assert!(!product.display_name.trim().is_empty());
            }
        }
    }
}

#[cfg(not(windows))]
impl MsiProductSource for WindowsMsiProducts {
    fn read_msi_products(&self) -> Result<Vec<MsiProduct>, PlatformError> {
        Err(PlatformError::Unsupported)
    }
}
