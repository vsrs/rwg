//! Windows dark/light app-theme detection (ADR-0058's `type=system` theme
//! preference: `Auto` reads this, `Light`/`Dark` override it).
//!
//! Ported and trimmed from a separate, unrelated prior project of the
//! user's own (its `rw_immersive` crate) - that crate's fuller Windows-11-
//! theming surface (accent-color extraction via undocumented `uxtheme.dll`
//! ordinals, high contrast) isn't ported here, only the two registry-backed
//! booleans `rwg` actually needs today; a real path dependency across the
//! two repos was tried first and worked, but a copied-and-adapted crate
//! inside this workspace doesn't depend on a sibling checkout existing on
//! disk at a specific relative location.

// Windows-only: empty on other hosts, so the workspace builds there
// (ADR-0237)
#![cfg(windows)]
// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![warn(clippy::undocumented_unsafe_blocks)]

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegOpenKeyExA, RegQueryValueExA,
};
use windows::core::{Owned, PCSTR, s};

/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\
/// AppsUseLightTheme == 0` - the same registry value Windows' own Settings
/// app (and every other "does this app want a dark title bar" checker)
/// reads; there's no public, documented API for it. `false` (light) on any
/// registry-access failure - an app whose theme can't be determined should
/// default to the more common, safer choice, not silently claim dark.
pub fn apps_use_dark_theme() -> bool {
    check_registry(s!("AppsUseLightTheme"))
}

/// As [`apps_use_dark_theme`], but the *system* (shell chrome / taskbar)
/// theme rather than the per-app one - these can differ (many people run
/// light apps on a dark taskbar, or vice versa). Not consumed by `rwg` yet;
/// kept alongside its sibling since it's the same one-line registry read.
pub fn system_uses_dark_theme() -> bool {
    check_registry(s!("SystemUsesLightTheme"))
}

fn check_registry(value_name: PCSTR) -> bool {
    let mut hkey = HKEY::default();
    // SAFETY: the key path is a static NUL-terminated string and `hkey` a live out-parameter
    let err = unsafe {
        RegOpenKeyExA(
            HKEY_CURRENT_USER,
            s!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            None,
            KEY_READ,
            &mut hkey,
        )
    };
    // SAFETY: `hkey` is either the key just opened (owned from here on, closed on drop) or the
    // null default on failure, which `Owned` doesn't close
    let _owned = unsafe { Owned::new(hkey) };
    if err.is_err() {
        return false;
    }

    let mut data = 0_u32;
    let mut size = 4_u32;
    let mut reg_type = REG_DWORD;
    // SAFETY: `hkey` is open (checked above); `data` / `size` describe a 4-byte buffer that lives
    // across the call, matching REG_DWORD
    let res = unsafe {
        RegQueryValueExA(
            hkey,
            value_name,
            None,
            Some(&mut reg_type),
            Some(&mut data as *mut _ as _),
            Some(&mut size),
        )
    };
    if res.is_err() {
        return false;
    }

    data == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not asserting a specific value (this machine's actual theme isn't
    /// this test's business) - just that a real registry round-trip
    /// completes and returns a plain bool, never panics.
    #[test]
    fn apps_use_dark_theme_reads_without_panicking() {
        let _ = apps_use_dark_theme();
        let _ = system_uses_dark_theme();
    }
}
