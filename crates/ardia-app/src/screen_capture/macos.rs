use ardia_ui::media::share::{DisplaySource, SourceKind};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, msg_send};
use objc2_app_kit::NSScreen;
use objc2_core_graphics::{CGDataProvider, CGImage};
use objc2_foundation::{MainThreadMarker, NSArray, NSError, NSNumber, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

use crate::screen_capture::{
    DisplaySources, Listed, Shots, Thumb, screen_title, source_number, thumb_from_bgra, thumb_size,
};

const SCREEN_RECORDING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

const WINDOW_LIST_ON_SCREEN: u32 = (1 << 0) | (1 << 4);

unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut u32,
        display_count: *mut u32,
    ) -> i32;
    fn CGWindowListCopyWindowInfo(option: u32, window: u32) -> *const AnyObject;
    fn CFRelease(object: *const std::ffi::c_void);
}

fn screen_is_live(number: u32) -> bool {
    let mut count: u32 = 0;
    if unsafe { CGGetActiveDisplayList(0, std::ptr::null_mut(), &mut count) } != 0 || count == 0 {
        return false;
    }
    let mut displays = vec![0u32; count as usize];
    let mut actual: u32 = 0;
    if unsafe { CGGetActiveDisplayList(count, displays.as_mut_ptr(), &mut actual) } != 0 {
        return false;
    }
    displays[..(actual as usize).min(displays.len())].contains(&number)
}

fn number_for(entry: &AnyObject, key: &str) -> Option<i64> {
    let key = NSString::from_str(key);
    let value: Option<Retained<AnyObject>> = unsafe { msg_send![entry, objectForKey: &*key] };
    value
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .map(|value| value.longLongValue())
}

fn double_for(entry: &AnyObject, key: &str) -> Option<f64> {
    let key = NSString::from_str(key);
    let value: Option<Retained<AnyObject>> = unsafe { msg_send![entry, objectForKey: &*key] };
    value
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .map(|value| value.doubleValue())
}

fn window_is_live(number: u32) -> bool {
    let info = unsafe { CGWindowListCopyWindowInfo(WINDOW_LIST_ON_SCREEN, 0) };
    if info.is_null() {
        return false;
    }
    let found = unsafe {
        let count: usize = msg_send![info, count];
        let mut matched = false;
        for index in 0..count {
            let entry: Option<Retained<AnyObject>> = msg_send![info, objectAtIndex: index];
            let Some(entry) = entry else {
                continue;
            };
            if number_for(&entry, "kCGWindowNumber") != Some(i64::from(number)) {
                continue;
            }
            if number_for(&entry, "kCGWindowLayer") != Some(0) {
                continue;
            }
            if number_for(&entry, "kCGWindowIsOnscreen") == Some(0) {
                continue;
            }
            let bounds_key = NSString::from_str("kCGWindowBounds");
            let bounds: Option<Retained<AnyObject>> =
                msg_send![&*entry, objectForKey: &*bounds_key];
            let big_enough = bounds.is_some_and(|bounds| {
                double_for(&bounds, "Width").is_some_and(|width| width >= 50.0)
                    && double_for(&bounds, "Height").is_some_and(|height| height >= 50.0)
            });
            if big_enough {
                matched = true;
                break;
            }
        }
        matched
    };
    unsafe { CFRelease(info.cast()) };
    found
}

pub(crate) static SOURCES: ScreenCaptureKit = ScreenCaptureKit;

pub(crate) struct ScreenCaptureKit;

impl DisplaySources for ScreenCaptureKit {
    fn permission(&self) -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    fn ask_permission(&self) -> bool {
        if unsafe { CGRequestScreenCaptureAccess() } {
            return true;
        }
        let _ = std::process::Command::new("/usr/bin/open")
            .arg(SCREEN_RECORDING_SETTINGS)
            .spawn();
        false
    }

    fn screens(&self) -> Vec<DisplaySource> {
        screens()
    }

    fn source_is_live(&self, kind: SourceKind, number: u32) -> Option<bool> {
        Some(match kind {
            SourceKind::Screen => screen_is_live(number),
            SourceKind::Window => window_is_live(number),
            SourceKind::Tab => false,
        })
    }

    fn listing(&self, listed: Listed) {
        with_content(move |content| {
            let windows = content
                .map(|c| {
                    unsafe { c.windows() }
                        .iter()
                        .filter_map(|w| window_source(&w))
                        .collect()
                })
                .unwrap_or_default();
            listed.deliver(windows);
        });
    }

    fn thumbnails(&self, ids: Vec<String>, width: f64, shots: Shots) {
        capture(ids, width, shots);
    }
}

fn screens() -> Vec<DisplaySource> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let key = NSString::from_str("NSScreenNumber");
    NSScreen::screens(mtm)
        .iter()
        .enumerate()
        .filter_map(|(index, screen)| {
            let number = screen
                .deviceDescription()
                .objectForKey(&key)
                .and_then(|value| value.downcast::<NSNumber>().ok())?
                .unsignedIntValue();
            let frame = screen.frame();
            Some(DisplaySource {
                id: format!("screen:{number}:0"),
                kind: SourceKind::Screen,
                name: screen_title(&screen.localizedName().to_string(), index),
                app: String::new(),
                pid: None,
                width: frame.size.width,
                height: frame.size.height,
            })
        })
        .collect()
}

fn window_source(window: &SCWindow) -> Option<DisplaySource> {
    unsafe {
        if window.windowLayer() != 0 || !window.isOnScreen() {
            return None;
        }
        let frame = window.frame();
        if frame.size.width < 50.0 || frame.size.height < 50.0 {
            return None;
        }
        let owner = window.owningApplication();
        let app = owner
            .as_ref()
            .map(|a| a.applicationName().to_string())
            .unwrap_or_default();
        let title = window.title().map(|t| t.to_string()).unwrap_or_default();
        Some(DisplaySource {
            id: format!("window:{}:0", window.windowID()),
            kind: SourceKind::Window,
            name: if title.is_empty() { app.clone() } else { title },
            app,
            pid: owner.map(|a| a.processID()),
            width: frame.size.width,
            height: frame.size.height,
        })
    }
}

fn with_content(done: impl FnOnce(Option<&SCShareableContent>) + 'static) {
    let carried = crate::counted::carried();
    let done = std::cell::Cell::new(Some(done));
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, _error: *mut NSError| {
            let _counting = carried.enter();
            if let Some(done) = done.take() {
                done(unsafe { content.as_ref() });
            }
        },
    );
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &block,
        );
    }
}

fn filter_for(source: &str, content: &SCShareableContent) -> Option<Retained<SCContentFilter>> {
    let (kind, number) = source_number(source)?;
    unsafe {
        match kind {
            SourceKind::Window => content
                .windows()
                .iter()
                .find(|w| w.windowID() == number)
                .map(|w| {
                    SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &w)
                }),
            SourceKind::Screen => content
                .displays()
                .iter()
                .find(|d| d.displayID() == number)
                .map(|d| {
                    SCContentFilter::initWithDisplay_excludingWindows(
                        SCContentFilter::alloc(),
                        &d,
                        &NSArray::new(),
                    )
                }),
            SourceKind::Tab => None,
        }
    }
}

fn encode(image: &CGImage) -> Option<Thumb> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    let row = CGImage::bytes_per_row(Some(image));
    let provider = CGImage::data_provider(Some(image))?;
    let data = CGDataProvider::data(Some(&provider))?.to_vec();
    thumb_from_bgra(width, height, row, &data)
}

fn capture(ids: Vec<String>, width: f64, shots: Shots) {
    with_content(move |content| {
        let Some(content) = content else {
            shots.fail();
            return;
        };
        for id in &ids {
            let Some(filter) = filter_for(id, content) else {
                shots.arrive(id, None);
                continue;
            };
            let config = unsafe { SCStreamConfiguration::new() };
            let rect = unsafe { filter.contentRect() };
            let (wide, high) = thumb_size(width, rect.size.width, rect.size.height);
            unsafe {
                config.setWidth(wide);
                config.setHeight(high);
                config.setShowsCursor(false);
            }
            let id = id.clone();
            let shots = shots.clone();
            let carried = crate::counted::carried();
            let shot = std::cell::Cell::new(Some((id, shots)));
            let block = RcBlock::new(move |image: *mut CGImage, _error: *mut NSError| {
                let _counting = carried.enter();
                if let Some((id, shots)) = shot.take() {
                    let thumb = unsafe { image.as_ref() }.and_then(encode);
                    shots.arrive(&id, thumb);
                }
            });
            unsafe {
                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &filter,
                    &config,
                    Some(&block),
                );
            }
        }
    });
}
