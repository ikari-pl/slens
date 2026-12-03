//! Display mode and colour handling on macOS.

use crate::weave::PANEL;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, kCFBooleanTrue};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayCopyAllDisplayModes, CGDisplayCopyDisplayMode, CGDisplayMode,
    CGDisplayModelNumber, CGDisplaySetDisplayMode, CGDisplayVendorNumber, CGError,
    CGGetOnlineDisplayList, kCGDisplayShowDuplicateLowResolutionModes,
};

/// EDID vendor `ACR`; models 0 to 3 are SpatialLabs panels.
const ACER: u32 = 0x0472;
/// `kDisplayModeNativeFlag`: no scaling between this mode and the panel.
const NATIVE: u32 = 0x0200_0000;

pub(crate) fn find_panel() -> Option<CGDirectDisplayID> {
    let mut ids = [0; 16];
    let mut count = 0;
    let status = unsafe { CGGetOnlineDisplayList(16, ids.as_mut_ptr(), &mut count) };
    (status == CGError::Success)
        .then(|| &ids[..count as usize])?
        .iter()
        .copied()
        .find(|&d| CGDisplayVendorNumber(d) == ACER && CGDisplayModelNumber(d) <= 3)
}

/// Keeps the panel in a mode where every drawn pixel is one panel pixel. The old mode comes
/// back on drop, and by itself if the process dies.
pub(crate) struct NativeMode {
    display: CGDirectDisplayID,
    previous: Option<CFRetained<CGDisplayMode>>,
}

impl NativeMode {
    pub fn enter(display: CGDirectDisplayID) -> Option<Self> {
        let current = CGDisplayCopyDisplayMode(display)?;
        if is_native(&current) {
            return Some(Self {
                display,
                previous: None,
            });
        }
        let rate = CGDisplayMode::refresh_rate(Some(&current));
        let target = modes(display)
            .into_iter()
            .filter(|m| is_native(m))
            // Same refresh rate if possible, and the sharp 2x variant so the rest of the
            // desktop stays readable.
            .min_by_key(|m| {
                let other_rate = (CGDisplayMode::refresh_rate(Some(m)) - rate).abs() > 0.5;
                (other_rate, CGDisplayMode::width(Some(m)))
            })?;
        let status = unsafe { CGDisplaySetDisplayMode(display, Some(&target), None) };
        if status != CGError::Success {
            return None;
        }
        // The window server and the panel need a moment.
        std::thread::sleep(std::time::Duration::from_secs(3));
        Some(Self {
            display,
            previous: Some(current),
        })
    }

    pub fn refresh_rate(&self) -> f64 {
        CGDisplayCopyDisplayMode(self.display)
            .map_or(60.0, |m| CGDisplayMode::refresh_rate(Some(&m)))
    }
}

impl Drop for NativeMode {
    fn drop(&mut self) {
        if let Some(mode) = &self.previous {
            unsafe { CGDisplaySetDisplayMode(self.display, Some(mode), None) };
        }
    }
}

pub(crate) fn in_native_mode(display: CGDirectDisplayID) -> bool {
    CGDisplayCopyDisplayMode(display).is_some_and(|m| is_native(&m))
}

fn is_native(mode: &CGDisplayMode) -> bool {
    (
        CGDisplayMode::pixel_width(Some(mode)),
        CGDisplayMode::pixel_height(Some(mode)),
    ) == (PANEL.0 as usize, PANEL.1 as usize)
        && CGDisplayMode::io_flags(Some(mode)) & NATIVE != 0
}

fn modes(display: CGDirectDisplayID) -> Vec<CFRetained<CGDisplayMode>> {
    let options = CFDictionary::<CFString, CFBoolean>::from_slices(
        &[unsafe { kCGDisplayShowDuplicateLowResolutionModes }],
        &[unsafe { kCFBooleanTrue }.expect("kCFBooleanTrue")],
    );
    let Some(all) = (unsafe { CGDisplayCopyAllDisplayModes(display, Some(options.as_opaque())) })
    else {
        return Vec::new();
    };
    // Documented to contain display modes only.
    unsafe { all.cast_unchecked::<CGDisplayMode>() }
        .iter()
        .collect()
}

/// Whether the display is in HDR mode, where macOS tone-maps everything. Main thread only;
/// `None` if that cannot be told.
pub(crate) fn hdr_is_on(display: CGDirectDisplayID) -> Option<bool> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSNumber, ns_string};
    let screens = NSScreen::screens(MainThreadMarker::new()?);
    let screen = screens.iter().find(|s| {
        s.deviceDescription()
            .objectForKey(ns_string!("NSScreenNumber"))
            .and_then(|n| n.downcast::<NSNumber>().ok())
            .is_some_and(|n| n.unsignedIntValue() == display)
    })?;
    Some(screen.maximumPotentialExtendedDynamicRangeColorComponentValue() > 1.0)
}

/// wgpu labels its layer sRGB, and macOS then converts colours, which mixes the channels
/// and with them the two views. Needed after every `configure`.
pub(crate) fn disable_colour_matching(surface: &wgpu::Surface) {
    if let Some(hal) = unsafe { surface.as_hal::<wgpu::hal::api::Metal>() } {
        hal.render_layer().lock().setColorspace(None);
    }
}
