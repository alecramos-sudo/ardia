use super::hosted::{self, NextMethod};
use block2::RcBlock;
use objc2::{
    MainThreadMarker, class, ffi, msg_send,
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Imp, Sel},
    sel,
};
use objc2_app_kit::{NSView, NSWindow, NSWindowButton};
use parking_lot::Mutex;
use std::{collections::HashSet, mem};

static KEEPERS: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

type HasKeyAppearance = unsafe extern "C-unwind" fn(&AnyObject, Sel) -> Bool;

fn address(window: &AnyObject) -> usize {
    window as *const AnyObject as usize
}

fn keeps(window: usize) -> bool {
    KEEPERS
        .lock()
        .as_ref()
        .is_some_and(|keepers| keepers.contains(&window))
}

pub(super) fn forces(window: &NSWindow) -> bool {
    let object: &AnyObject = window.as_ref();
    MainThreadMarker::new().is_some() && keeps(address(object))
}

pub(super) fn set_keeps(window: &NSWindow, keeps: bool) {
    let object: &AnyObject = window.as_ref();
    let window_address = address(object);
    {
        let mut keepers = KEEPERS.lock();
        let keepers = keepers.get_or_insert_with(HashSet::new);
        if keeps {
            keepers.insert(window_address);
        } else {
            keepers.remove(&window_address);
        }
    }
    refresh(window);
}

pub(super) fn forget(window: &NSWindow) {
    let object: &AnyObject = window.as_ref();
    let window_address = address(object);
    if let Some(keepers) = KEEPERS.lock().as_mut() {
        keepers.remove(&window_address);
    }
}

fn refresh(window: &NSWindow) {
    for button in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = window.standardWindowButton(button) {
            let view: &NSView = &button;
            view.setNeedsDisplay(true);
        }
    }
    if let Some(frame) = window
        .contentView()
        .and_then(|view| unsafe { view.superview() })
    {
        frame.setNeedsDisplay(true);
    }
}

pub(super) unsafe fn add_window_methods(decl: &mut ClassBuilder, superclass: &AnyClass) {
    unsafe {
        if superclass == class!(NSPanel) {
            decl.add_method(
                sel!(hasKeyAppearance),
                panel_has_key_appearance as extern "C" fn(_, Sel) -> Bool,
            );
        } else {
            decl.add_method(
                sel!(hasKeyAppearance),
                window_has_key_appearance as extern "C" fn(_, Sel) -> Bool,
            );
        }
    }
}

fn as_window(object: &AnyObject) -> &NSWindow {
    unsafe { &*(object as *const AnyObject).cast::<NSWindow>() }
}

extern "C" fn window_has_key_appearance(this: &AnyObject, _: Sel) -> Bool {
    if forces(as_window(this)) {
        return Bool::YES;
    }
    unsafe { msg_send![super(this, class!(NSWindow)), hasKeyAppearance] }
}

extern "C" fn panel_has_key_appearance(this: &AnyObject, _: Sel) -> Bool {
    if forces(as_window(this)) {
        return Bool::YES;
    }
    unsafe { msg_send![super(this, class!(NSPanel)), hasKeyAppearance] }
}

pub(super) fn patch_hosted_class(window: &NSWindow) -> bool {
    unsafe { hosted::patch_method(window, sel!(hasKeyAppearance), hosted_imp) }
}

fn hosted_imp(next: NextMethod) -> Imp {
    let block = RcBlock::new(move |this: *mut AnyObject| -> Bool {
        let Some(this) = (unsafe { this.as_ref() }) else {
            return Bool::NO;
        };
        hosted_has_key_appearance(this, next)
    });
    unsafe { ffi::imp_implementationWithBlock(RcBlock::as_ptr(&block).cast()) }
}

fn hosted_has_key_appearance(this: &AnyObject, next: NextMethod) -> Bool {
    if forces(as_window(this)) {
        return Bool::YES;
    }
    match next {
        NextMethod::Own(original) => unsafe {
            mem::transmute::<Imp, HasKeyAppearance>(original)(this, sel!(hasKeyAppearance))
        },
        NextMethod::Superclass(superclass) => unsafe {
            msg_send![super(this, superclass), hasKeyAppearance]
        },
    }
}
