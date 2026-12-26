//! Native macOS `CAMetalLayer` host for zero-copy `libmpv` (`vo=gpu-next` + MoltenVK + `libplacebo`
//! + `videotoolbox-pl` + native EDR HDR `target-colorspace-hint=yes`) embedded inside GPUI windows.

use amc_core::CropRect;
use gpui_kit::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_retain(obj: *mut c_void) -> *mut c_void;
    fn objc_release(obj: *mut c_void);
    fn objc_allocateClassPair(
        superclass: *mut c_void,
        name: *const c_char,
        extra_bytes: usize,
    ) -> *mut c_void;
    fn class_addMethod(
        cls: *mut c_void,
        name: *mut c_void,
        imp: *const c_void,
        types: *const c_char,
    ) -> i8;
    fn objc_registerClassPair(cls: *mut c_void);
    fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
}

/// Sets the macOS Dock & Cmd+Tab application icon (`NSApplication.sharedApplication.applicationIconImage`)
/// from embedded full-bleed PNG bytes, applying Apple's macOS HIG icon grid padding (`824 / 1024`)
/// so `cargo run` matches the scale of native macOS apps in the Dock.
pub(crate) fn set_macos_application_icon(png_bytes: &[u8]) {
    if png_bytes.is_empty() {
        return;
    }
    unsafe {
        let ns_data_cls = cls(c"NSData");
        let ns_image_cls = cls(c"NSImage");
        let ns_app_cls = cls(c"NSApplication");
        if ns_data_cls.is_null() || ns_image_cls.is_null() || ns_app_cls.is_null() {
            return;
        }
        let data_with_bytes: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *const c_void,
            usize,
        ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let data = data_with_bytes(
            ns_data_cls,
            sel(c"dataWithBytes:length:"),
            png_bytes.as_ptr() as *const c_void,
            png_bytes.len(),
        );
        if data.is_null() {
            return;
        }
        let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const c_void);
        let msg_void: unsafe extern "C" fn(*mut c_void, *mut c_void) =
            std::mem::transmute(objc_msgSend as *const c_void);
        let init_with_data: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
        ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let init_with_size: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            CGSize,
        ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let draw_in_rect: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            CGRect,
            CGRect,
            usize,
            f64,
        ) = std::mem::transmute(objc_msgSend as *const c_void);

        let src_alloc = msg_ptr(ns_image_cls, sel(c"alloc"));
        if src_alloc.is_null() {
            return;
        }
        let src_img = init_with_data(src_alloc, sel(c"initWithData:"), data);
        if src_img.is_null() {
            return;
        }

        // Apple macOS HIG grid: 824x824 artwork centered on a 1024x1024 canvas (100px padding/side).
        let canvas_size = 512.0;
        let inset = canvas_size * (100.0 / 1024.0);
        let art_size = canvas_size - inset * 2.0;

        let padded_alloc = msg_ptr(ns_image_cls, sel(c"alloc"));
        let final_img = if !padded_alloc.is_null() {
            let padded = init_with_size(
                padded_alloc,
                sel(c"initWithSize:"),
                CGSize {
                    width: canvas_size,
                    height: canvas_size,
                },
            );
            if !padded.is_null() {
                msg_void(padded, sel(c"lockFocus"));
                draw_in_rect(
                    src_img,
                    sel(c"drawInRect:fromRect:operation:fraction:"),
                    CGRect {
                        origin: CGPoint { x: inset, y: inset },
                        size: CGSize {
                            width: art_size,
                            height: art_size,
                        },
                    },
                    CGRect::default(),
                    2, // NSCompositingOperationSourceOver
                    1.0,
                );
                msg_void(padded, sel(c"unlockFocus"));
                padded
            } else {
                ptr::null_mut()
            }
        } else {
            ptr::null_mut()
        };

        let shared_app = msg_ptr(ns_app_cls, sel(c"sharedApplication"));
        if !shared_app.is_null() {
            let set_icon: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const c_void);
            let target = if !final_img.is_null() {
                final_img
            } else {
                src_img
            };
            set_icon(shared_app, sel(c"setApplicationIconImage:"), target);
        }

        if !final_img.is_null() {
            objc_release(final_img);
        }
        objc_release(src_img);
    }
}

unsafe extern "C" fn passthrough_hit_test(
    _this: *mut c_void,
    _cmd: *mut c_void,
    _point: CGPoint,
) -> *mut c_void {
    ptr::null_mut()
}

/// Returns a runtime-registered `NSView` subclass whose `hitTest:` always returns `nil`,
/// so 100% of mouse clicks, hovers, drags, and scroll events pass straight through to GPUI.
fn passthrough_nsview_class() -> *mut c_void {
    static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let ptr = *CLASS.get_or_init(|| unsafe {
        let name = c"AmcPassthroughMetalHostView";
        let existing = objc_getClass(name.as_ptr());
        if !existing.is_null() {
            return existing as usize;
        }
        let super_cls = cls(c"NSView");
        let new_cls = objc_allocateClassPair(super_cls, name.as_ptr(), 0);
        if new_cls.is_null() {
            return super_cls as usize;
        }
        let _ = class_addMethod(
            new_cls,
            sel(c"hitTest:"),
            passthrough_hit_test as *const c_void,
            c"@@:{CGPoint=dd}".as_ptr(),
        );
        objc_registerClassPair(new_cls);
        new_cls as usize
    });
    ptr as *mut c_void
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> *mut c_void;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorCreateGenericRGB(r: f64, g: f64, b: f64, a: f64) -> *mut c_void;
    fn CGColorRelease(color: *mut c_void);
    fn CGColorSpaceGetName(space: *mut c_void) -> *mut c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringGetCString(
        the_string: *mut c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> i8;
}

#[inline]
unsafe fn cls(name: &CStr) -> *mut c_void {
    unsafe { objc_getClass(name.as_ptr()) }
}

#[inline]
unsafe fn sel(name: &CStr) -> *mut c_void {
    unsafe { sel_registerName(name.as_ptr()) }
}

#[inline]
unsafe fn msg_ptr(obj: *mut c_void, s: *mut c_void) -> *mut c_void {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s) }
}

#[inline]
unsafe fn msg_void(obj: *mut c_void, s: *mut c_void) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s) }
}

#[inline]
unsafe fn msg_void_ptr(obj: *mut c_void, s: *mut c_void, arg: *mut c_void) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, arg) }
}

#[inline]
unsafe fn msg_void_bool(obj: *mut c_void, s: *mut c_void, arg: bool) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, i8) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, if arg { 1 } else { 0 }) }
}

#[inline]
unsafe fn msg_bool(obj: *mut c_void, s: *mut c_void) -> bool {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i8 =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s) != 0 }
}

#[inline]
unsafe fn msg_bool_ptr(obj: *mut c_void, s: *mut c_void, arg: *mut c_void) -> bool {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i8 =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, arg) != 0 }
}

#[inline]
unsafe fn msg_usize(obj: *mut c_void, s: *mut c_void) -> usize {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s) }
}

#[inline]
unsafe fn msg_f64(obj: *mut c_void, s: *mut c_void) -> f64 {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> f64 =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s) }
}

#[inline]
unsafe fn msg_void_f64(obj: *mut c_void, s: *mut c_void, arg: f64) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, f64) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, arg) }
}

#[inline]
unsafe fn msg_void_usize(obj: *mut c_void, s: *mut c_void, arg: usize) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, arg) }
}

#[inline]
unsafe fn msg_void_cgsize(obj: *mut c_void, s: *mut c_void, arg: CGSize) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, CGSize) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, arg) }
}

#[inline]
unsafe fn msg_void_cgrect(obj: *mut c_void, s: *mut c_void, arg: CGRect) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, CGRect) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, arg) }
}

#[inline]
unsafe fn msg_ptr_cgrect(obj: *mut c_void, s: *mut c_void, arg: CGRect) -> *mut c_void {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, CGRect) -> *mut c_void =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { f(obj, s, arg) }
}

#[inline]
unsafe fn msg_cgrect(obj: *mut c_void, s: *mut c_void) -> CGRect {
    #[cfg(target_arch = "aarch64")]
    {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> CGRect =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
        unsafe { f(obj, s) }
    }
    #[cfg(target_arch = "x86_64")]
    {
        let mut out = CGRect::default();
        let f: unsafe extern "C" fn(*mut CGRect, *mut c_void, *mut c_void) =
            unsafe { std::mem::transmute(objc_msgSend_stret as *const c_void) };
        unsafe { f(&mut out, obj, s) };
        out
    }
}

#[inline]
unsafe fn msg_add_subview_positioned(
    parent: *mut c_void,
    subview: *mut c_void,
    ordering: isize,
    relative_to: *mut c_void,
) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, isize, *mut c_void) =
        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe {
        f(
            parent,
            sel(c"addSubview:positioned:relativeTo:"),
            subview,
            ordering,
            relative_to,
        )
    };
}

unsafe fn set_layer_bg_rgba(layer: *mut c_void, r: f64, g: f64, b: f64, a: f64) {
    let color = unsafe { CGColorCreateGenericRGB(r, g, b, a) };
    if !color.is_null() {
        unsafe {
            msg_void_ptr(layer, sel(c"setBackgroundColor:"), color);
            CGColorRelease(color);
        }
    }
}

unsafe fn set_layer_border_rgba(layer: *mut c_void, width: f64, r: f64, g: f64, b: f64, a: f64) {
    let color = unsafe { CGColorCreateGenericRGB(r, g, b, a) };
    if !color.is_null() {
        unsafe {
            msg_void_f64(layer, sel(c"setBorderWidth:"), width);
            msg_void_ptr(layer, sel(c"setBorderColor:"), color);
            CGColorRelease(color);
        }
    }
}

unsafe fn create_retained_calayer() -> *mut c_void {
    let ca_layer_cls = unsafe { cls(c"CALayer") };
    let layer = unsafe { msg_ptr(ca_layer_cls, sel(c"layer")) };
    if !layer.is_null() {
        unsafe { objc_retain(layer) };
    }
    layer
}

const RTLD_DEFAULT: *mut c_void = (-2isize) as *mut c_void;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

unsafe fn lookup_nsstring_const(name: &CStr) -> *mut c_void {
    let sym = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
    if sym.is_null() {
        return ptr::null_mut();
    }
    unsafe { *(sym as *const *mut c_void) }
}

unsafe fn nsstring_to_rust(ns_str: *mut c_void) -> String {
    if ns_str.is_null() {
        return "null".to_string();
    }
    let utf8 = unsafe { msg_ptr(ns_str, sel(c"UTF8String")) as *const c_char };
    if utf8.is_null() {
        "nsstr".to_string()
    } else {
        unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() }
    }
}

unsafe fn apply_high_dynamic_range(layer: *mut c_void) {
    if layer.is_null() {
        return;
    }
    let edr_sel = unsafe { sel(c"setWantsExtendedDynamicRangeContent:") };
    if unsafe { msg_bool_ptr(layer, sel(c"respondsToSelector:"), edr_sel) } {
        unsafe { msg_void_bool(layer, edr_sel, true) };
    }
    // macOS 26+: `preferredDynamicRange` defaults to `CADynamicRangeStandard` (clamping/tonemapping
    // to 1.0 SDR unless explicitly raised to `CADynamicRangeHigh`).
    let pref_sel = unsafe { sel(c"setPreferredDynamicRange:") };
    if unsafe { msg_bool_ptr(layer, sel(c"respondsToSelector:"), pref_sel) } {
        let high = unsafe { lookup_nsstring_const(c"CADynamicRangeHigh") };
        if !high.is_null() {
            unsafe { msg_void_ptr(layer, pref_sel, high) };
        }
    }
}

unsafe fn with_disabled_ca_actions(f: impl FnOnce()) {
    let ca_tx = unsafe { cls(c"CATransaction") };
    unsafe {
        msg_void(ca_tx, sel(c"begin"));
        msg_void_bool(ca_tx, sel(c"setDisableActions:"), true);
    }
    f();
    unsafe {
        msg_void(ca_tx, sel(c"commit"));
    }
}

/// Keeps the underlying `CAMetalLayer` retained inside `MpvPlayer` until strictly AFTER
/// `mpv_terminate_destroy` finishes tearing down MoltenVK's `VkSurfaceKHR`.
/// Always dispatches `objc_release` onto the main dispatch queue so `-[CAMetalLayer dealloc]`
/// runs on the AppKit main thread inside the main runloop's autorelease pool even when
/// `MpvPlayer` is dropped from a background thread.
pub struct MetalLayerKeepalive {
    layer: *mut c_void,
}

unsafe impl Send for MetalLayerKeepalive {}

extern "C" fn release_metal_layer_on_main(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe { objc_release(ctx) };
    }
}

impl Drop for MetalLayerKeepalive {
    fn drop(&mut self) {
        if !self.layer.is_null() {
            let layer = self.layer;
            self.layer = ptr::null_mut();
            #[link(name = "System")]
            unsafe extern "C" {
                static _dispatch_main_q: c_void;
                fn dispatch_async_f(
                    queue: *const c_void,
                    context: *mut c_void,
                    work: extern "C" fn(*mut c_void),
                );
            }
            unsafe {
                dispatch_async_f(
                    std::ptr::addr_of!(_dispatch_main_q),
                    layer,
                    release_metal_layer_on_main,
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerPlacement {
    /// Sublayer of GPUI's `CAMetalLayer` (used inside modal sheets like Trim & Crop).
    Above,
    /// Layer-hosting `NSView` placed behind GPUI's transparent `NSView` (used by Fullscreen Player).
    Below,
}

/// CoreAnimation crop overlay sublayers rendered cleanly over `metal_layer` in `Above` mode
/// while GPUI's interactive hit targets underneath receive 100% of mouse events.
struct CropOverlayLayers {
    root: *mut c_void,
    scrim_top: *mut c_void,
    scrim_bottom: *mut c_void,
    scrim_left: *mut c_void,
    scrim_right: *mut c_void,
    crop_box: *mut c_void,
    thirds_v1: *mut c_void,
    thirds_v2: *mut c_void,
    thirds_h1: *mut c_void,
    thirds_h2: *mut c_void,
    handles: [*mut c_void; 8], // NW, NE, SW, SE, N, S, W, E
}

impl CropOverlayLayers {
    unsafe fn new(parent_layer: *mut c_void, corner_radius: f64) -> Option<Self> {
        let root = unsafe { create_retained_calayer() };
        if root.is_null() {
            return None;
        }
        unsafe {
            msg_void_bool(root, sel(c"setGeometryFlipped:"), true);
            msg_void_bool(root, sel(c"setMasksToBounds:"), true);
            msg_void_f64(root, sel(c"setCornerRadius:"), corner_radius);
            msg_void_bool(root, sel(c"setHidden:"), true);
            msg_void_ptr(parent_layer, sel(c"addSublayer:"), root);
        }

        let make_child = |r: f64, g: f64, b: f64, a: f64| -> *mut c_void {
            let l = unsafe { create_retained_calayer() };
            if !l.is_null() {
                unsafe {
                    if a > 0.0 {
                        set_layer_bg_rgba(l, r, g, b, a);
                    }
                    msg_void_ptr(root, sel(c"addSublayer:"), l);
                }
            }
            l
        };

        let scrim_top = make_child(0.0, 0.0, 0.0, 0.56);
        let scrim_bottom = make_child(0.0, 0.0, 0.0, 0.56);
        let scrim_left = make_child(0.0, 0.0, 0.0, 0.56);
        let scrim_right = make_child(0.0, 0.0, 0.0, 0.56);
        let crop_box = make_child(0.0, 0.0, 0.0, 0.0);
        let thirds_v1 = make_child(1.0, 1.0, 1.0, 0.24);
        let thirds_v2 = make_child(1.0, 1.0, 1.0, 0.24);
        let thirds_h1 = make_child(1.0, 1.0, 1.0, 0.24);
        let thirds_h2 = make_child(1.0, 1.0, 1.0, 0.24);
        let mut handles = [ptr::null_mut(); 8];
        for slot in &mut handles {
            let h = make_child(0.984, 0.749, 0.141, 1.0); // #fbbf24
            if !h.is_null() {
                unsafe {
                    set_layer_border_rgba(h, 1.0, 0.067, 0.071, 0.086, 1.0);
                    msg_void_f64(h, sel(c"setCornerRadius:"), 2.0);
                }
            }
            *slot = h;
        }

        Some(Self {
            root,
            scrim_top,
            scrim_bottom,
            scrim_left,
            scrim_right,
            crop_box,
            thirds_v1,
            thirds_v2,
            thirds_h1,
            thirds_h2,
            handles,
        })
    }

    unsafe fn set_frame(&self, rect: CGRect, scale: f64) {
        unsafe {
            msg_void_cgrect(self.root, sel(c"setFrame:"), rect);
            msg_void_f64(self.root, sel(c"setContentsScale:"), scale);
        }
    }

    unsafe fn set_hidden(&self, hidden: bool) {
        unsafe {
            msg_void_bool(self.root, sel(c"setHidden:"), hidden);
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn update(
        &self,
        vp_w: f64,
        vp_h: f64,
        pic_left: f64,
        pic_top: f64,
        pic_w: f64,
        pic_h: f64,
        crop: &CropRect,
        editing: bool,
    ) {
        let cx = pic_left + crop.x.clamp(0.0, 0.99) * pic_w;
        let cy = pic_top + crop.y.clamp(0.0, 0.99) * pic_h;
        let cw = (crop.width.clamp(0.01, 1.0) * pic_w).max(2.0);
        let ch = (crop.height.clamp(0.01, 1.0) * pic_h).max(2.0);
        let cr = (cx + cw).min(vp_w);
        let cb = (cy + ch).min(vp_h);

        let rect = |x: f64, y: f64, w: f64, h: f64| CGRect {
            origin: CGPoint { x, y },
            size: CGSize {
                width: w.max(0.0),
                height: h.max(0.0),
            },
        };

        unsafe {
            msg_void_bool(self.root, sel(c"setHidden:"), false);
            msg_void_cgrect(self.scrim_top, sel(c"setFrame:"), rect(0.0, 0.0, vp_w, cy));
            msg_void_cgrect(
                self.scrim_bottom,
                sel(c"setFrame:"),
                rect(0.0, cb, vp_w, vp_h - cb),
            );
            msg_void_cgrect(self.scrim_left, sel(c"setFrame:"), rect(0.0, cy, cx, ch));
            msg_void_cgrect(
                self.scrim_right,
                sel(c"setFrame:"),
                rect(cr, cy, vp_w - cr, ch),
            );

            msg_void_cgrect(self.crop_box, sel(c"setFrame:"), rect(cx, cy, cw, ch));
            if editing {
                set_layer_border_rgba(self.crop_box, 2.0, 0.984, 0.749, 0.141, 1.0); // amber #fbbf24
            } else {
                set_layer_border_rgba(self.crop_box, 2.0, 0.220, 0.741, 0.973, 0.95); // cyan #38bdf8
            }

            for guide in [self.thirds_v1, self.thirds_v2, self.thirds_h1, self.thirds_h2] {
                msg_void_bool(guide, sel(c"setHidden:"), !editing);
            }
            for h in self.handles {
                msg_void_bool(h, sel(c"setHidden:"), !editing);
            }

            if editing {
                msg_void_cgrect(
                    self.thirds_v1,
                    sel(c"setFrame:"),
                    rect(cx + cw / 3.0, cy, 1.0, ch),
                );
                msg_void_cgrect(
                    self.thirds_v2,
                    sel(c"setFrame:"),
                    rect(cx + cw * 2.0 / 3.0, cy, 1.0, ch),
                );
                msg_void_cgrect(
                    self.thirds_h1,
                    sel(c"setFrame:"),
                    rect(cx, cy + ch / 3.0, cw, 1.0),
                );
                msg_void_cgrect(
                    self.thirds_h2,
                    sel(c"setFrame:"),
                    rect(cx, cy + ch * 2.0 / 3.0, cw, 1.0),
                );

                // 4 corners (10x10)
                let cs = 10.0;
                msg_void_cgrect(self.handles[0], sel(c"setFrame:"), rect(cx - 5.0, cy - 5.0, cs, cs));
                msg_void_cgrect(self.handles[1], sel(c"setFrame:"), rect(cr - 5.0, cy - 5.0, cs, cs));
                msg_void_cgrect(self.handles[2], sel(c"setFrame:"), rect(cx - 5.0, cb - 5.0, cs, cs));
                msg_void_cgrect(self.handles[3], sel(c"setFrame:"), rect(cr - 5.0, cb - 5.0, cs, cs));
                // 4 edges (28x7 horizontal, 7x28 vertical)
                msg_void_cgrect(
                    self.handles[4],
                    sel(c"setFrame:"),
                    rect(cx + cw * 0.5 - 14.0, cy - 3.5, 28.0, 7.0),
                );
                msg_void_cgrect(
                    self.handles[5],
                    sel(c"setFrame:"),
                    rect(cx + cw * 0.5 - 14.0, cb - 3.5, 28.0, 7.0),
                );
                msg_void_cgrect(
                    self.handles[6],
                    sel(c"setFrame:"),
                    rect(cx - 3.5, cy + ch * 0.5 - 14.0, 7.0, 28.0),
                );
                msg_void_cgrect(
                    self.handles[7],
                    sel(c"setFrame:"),
                    rect(cr - 3.5, cy + ch * 0.5 - 14.0, 7.0, 28.0),
                );
            }
        }
    }

    unsafe fn detach_and_release(&mut self) {
        if !self.root.is_null() {
            unsafe {
                msg_void(self.root, sel(c"removeFromSuperlayer"));
            }
        }
        let all = [
            self.scrim_top,
            self.scrim_bottom,
            self.scrim_left,
            self.scrim_right,
            self.crop_box,
            self.thirds_v1,
            self.thirds_v2,
            self.thirds_h1,
            self.thirds_h2,
            self.handles[0],
            self.handles[1],
            self.handles[2],
            self.handles[3],
            self.handles[4],
            self.handles[5],
            self.handles[6],
            self.handles[7],
            self.root,
        ];
        for ptr in all {
            if !ptr.is_null() {
                unsafe { objc_release(ptr) };
            }
        }
        self.root = ptr::null_mut();
    }
}

/// Cached integer bounds/scale/visibility key used to skip redundant CoreAnimation geometry updates.
type MetalBoundsCacheKey = (i32, i32, i32, i32, i32, i32, i32, bool);

/// Sentinel cached state that forces the next visible `sync_bounds` call to recompute
/// `content_view.bounds` and apply `setFrame:` atomically.
const INVALID_METAL_STATE: MetalBoundsCacheKey = (-1, -1, -1, -1, -1, -1, -1, true);

/// Manages a macOS `CAMetalLayer` attached to a GPUI `Window` for direct MoltenVK/Metal presentation.
pub struct MacMetalVideoHost {
    placement: LayerPlacement,
    ns_view: *mut c_void,
    host_view: *mut c_void,
    crop_view: *mut c_void,
    metal_layer: *mut c_void,
    crop_overlay: Option<CropOverlayLayers>,
    last_state: Cell<MetalBoundsCacheKey>,
    is_hidden: Cell<bool>,
    last_drawable: Cell<(u32, u32)>,
}

impl MacMetalVideoHost {
    /// Attaches a new `CAMetalLayer` to `window`. Returns `None` if the native AppKit view cannot
    /// be retrieved or CoreAnimation setup fails.
    pub fn attach(
        window: &Window,
        placement: LayerPlacement,
        corner_radius: f64,
        initially_hidden: bool,
    ) -> Option<Self> {
        let ns_view = match HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()) {
            Some(RawWindowHandle::AppKit(handle)) => handle.ns_view.as_ptr(),
            _ => return None,
        };
        if ns_view.is_null() {
            return None;
        }

        let scale = window.scale_factor().max(1.0) as f64;
        let vp = window.viewport_size();
        let init_w = (f32::from(vp.width) as f64).max(320.0);
        let init_h = (f32::from(vp.height) as f64).max(180.0);

        unsafe {
            let mtl_device = MTLCreateSystemDefaultDevice();
            if mtl_device.is_null() {
                return None;
            }
            let ca_metal_cls = cls(c"CAMetalLayer");
            if ca_metal_cls.is_null() {
                objc_release(mtl_device);
                return None;
            }
            let metal_layer = msg_ptr(ca_metal_cls, sel(c"layer"));
            if metal_layer.is_null() {
                objc_release(mtl_device);
                return None;
            }
            objc_retain(metal_layer);
            msg_void_ptr(metal_layer, sel(c"setDevice:"), mtl_device);
            objc_release(mtl_device);

            let init_rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: init_w,
                    height: init_h,
                },
            };
            let init_drawable = CGSize {
                width: (init_w * scale).round().max(2.0),
                height: (init_h * scale).round().max(2.0),
            };

            with_disabled_ca_actions(|| {
                msg_void_bool(metal_layer, sel(c"setOpaque:"), true);
                set_layer_bg_rgba(metal_layer, 0.02, 0.024, 0.031, 1.0);
                msg_void_f64(metal_layer, sel(c"setContentsScale:"), scale);
                msg_void_cgrect(metal_layer, sel(c"setFrame:"), init_rect);
                msg_void_cgsize(metal_layer, sel(c"setDrawableSize:"), init_drawable);
                msg_void_bool(metal_layer, sel(c"setMasksToBounds:"), true);
                if corner_radius > 0.0 {
                    msg_void_f64(metal_layer, sel(c"setCornerRadius:"), corner_radius);
                }
                apply_high_dynamic_range(metal_layer);
                msg_void_bool(metal_layer, sel(c"setHidden:"), initially_hidden);
            });

            let content_view = msg_ptr(ns_view, sel(c"superview"));
            if content_view.is_null() {
                objc_release(metal_layer);
                return None;
            }
            let content_bounds = msg_cgrect(content_view, sel(c"bounds"));

            match placement {
                LayerPlacement::Above => {
                    // Use a real AppKit layer-hosting NSView whose hitTest: returns nil so
                    // WindowServer/CoreAnimation composites the Metal EDR swapchain natively
                    // while 100% of mouse events pass straight through to GPUI underneath.
                    let view_cls = passthrough_nsview_class();
                    let host_view = msg_ptr(view_cls, sel(c"alloc"));
                    let host_view = msg_ptr_cgrect(host_view, sel(c"initWithFrame:"), init_rect);
                    if host_view.is_null() {
                        objc_release(metal_layer);
                        return None;
                    }
                    msg_void_ptr(host_view, sel(c"setLayer:"), metal_layer);
                    msg_void_bool(host_view, sel(c"setWantsLayer:"), true);
                    msg_void_bool(host_view, sel(c"setHidden:"), initially_hidden);
                    // NSWindowOrderingMode::Above = 1
                    msg_add_subview_positioned(content_view, host_view, 1, ns_view);

                    let crop_view = msg_ptr(view_cls, sel(c"alloc"));
                    let crop_view = msg_ptr_cgrect(crop_view, sel(c"initWithFrame:"), init_rect);
                    let mut crop_overlay = None;
                    if !crop_view.is_null() {
                        let crop_root_layer = create_retained_calayer();
                        if !crop_root_layer.is_null() {
                            msg_void_ptr(crop_view, sel(c"setLayer:"), crop_root_layer);
                            msg_void_bool(crop_view, sel(c"setWantsLayer:"), true);
                            // Keep crop_view hidden unless a crop box is actively displayed so
                            // nothing sits over the EDR CAMetalLayer during normal playback.
                            msg_void_bool(crop_view, sel(c"setHidden:"), true);
                            msg_add_subview_positioned(content_view, crop_view, 1, host_view);
                            with_disabled_ca_actions(|| {
                                crop_overlay = CropOverlayLayers::new(crop_root_layer, corner_radius);
                            });
                            objc_release(crop_root_layer);
                        }
                    }

                    objc_retain(ns_view);
                    Some(Self {
                        placement,
                        ns_view,
                        host_view,
                        crop_view,
                        metal_layer,
                        crop_overlay,
                        last_state: Cell::new(INVALID_METAL_STATE),
                        is_hidden: Cell::new(initially_hidden),
                        last_drawable: Cell::new((
                            init_drawable.width as u32,
                            init_drawable.height as u32,
                        )),
                    })
                }
                LayerPlacement::Below => {
                    let ns_view_cls = cls(c"NSView");
                    let host_view = msg_ptr(ns_view_cls, sel(c"alloc"));
                    let host_view = msg_ptr_cgrect(host_view, sel(c"initWithFrame:"), content_bounds);
                    if host_view.is_null() {
                        objc_release(metal_layer);
                        return None;
                    }
                    // Setting setLayer: BEFORE setWantsLayer:YES creates an AppKit layer-hosting view.
                    msg_void_ptr(host_view, sel(c"setLayer:"), metal_layer);
                    msg_void_bool(host_view, sel(c"setWantsLayer:"), true);
                    // NSViewWidthSizable (2) | NSViewHeightSizable (16) = 18
                    msg_void_usize(host_view, sel(c"setAutoresizingMask:"), 2 | 16);
                    msg_void_bool(host_view, sel(c"setHidden:"), initially_hidden);
                    // NSWindowOrderingMode::Below = -1
                    msg_add_subview_positioned(content_view, host_view, -1, ns_view);

                    objc_retain(ns_view);
                    Some(Self {
                        placement,
                        ns_view,
                        host_view,
                        crop_view: ptr::null_mut(),
                        metal_layer,
                        crop_overlay: None,
                        last_state: Cell::new(INVALID_METAL_STATE),
                        is_hidden: Cell::new(initially_hidden),
                        last_drawable: Cell::new((
                            init_drawable.width as u32,
                            init_drawable.height as u32,
                        )),
                    })
                }
            }
        }
    }

    /// Returns the raw `CAMetalLayer*` pointer as a `usize` suitable for `libmpv`'s `wid` option.
    pub fn metal_layer_ptr(&self) -> usize {
        self.metal_layer as usize
    }

    /// Creates a retained keepalive handle to pass into `MpvPlayer::new_with_metal_layer`.
    pub fn create_keepalive(&self) -> MetalLayerKeepalive {
        if !self.metal_layer.is_null() {
            unsafe { objc_retain(self.metal_layer) };
        }
        MetalLayerKeepalive {
            layer: self.metal_layer,
        }
    }

    /// Forces the next `sync_bounds` call to recompute `content_view` bounds and re-apply
    /// `setFrame:` even if GPUI's viewport coordinates match a previous open.
    pub fn invalidate_bounds(&self) {
        self.last_state.set(INVALID_METAL_STATE);
    }

    /// Immediately hides or shows the native Metal layer (and any sibling crop overlay).
    /// Always invalidates cached geometry so the next visible `sync_bounds` repositions the view
    /// before/when showing it (preventing stale `(0, 0)` offsets after closing and re-opening).
    pub fn set_hidden(&self, hidden: bool) {
        if self.metal_layer.is_null() {
            return;
        }
        if hidden && self.is_hidden.get() {
            self.last_state.set(INVALID_METAL_STATE);
            return;
        }
        unsafe {
            with_disabled_ca_actions(|| {
                if !self.host_view.is_null() {
                    msg_void_bool(self.host_view, sel(c"setHidden:"), hidden);
                }
                // Only hide `crop_view` when hiding the host; never unhide it unconditionally
                // on `set_hidden(false)` so nothing sits over the EDR CAMetalLayer during normal
                // playback. `sync_crop_overlay()` controls `crop_view` visibility when active.
                if hidden && !self.crop_view.is_null() {
                    msg_void_bool(self.crop_view, sel(c"setHidden:"), true);
                }
                msg_void_bool(self.metal_layer, sel(c"setHidden:"), hidden);
                if hidden && let Some(crop) = &self.crop_overlay {
                    crop.set_hidden(true);
                }
            });
        }
        self.is_hidden.set(hidden);
        // Always invalidate cached frame state on hide/show transitions so `sync_bounds`
        // re-applies `setFrame:` using current `content_view.bounds` on the next paint pass.
        self.last_state.set(INVALID_METAL_STATE);
    }

    /// Synchronizes the `CAMetalLayer` frame, scale, visibility, and drawable size with GPUI's
    /// painted viewport bounds. Returns `Some((drawable_w, drawable_h))` if the backing pixel size
    /// changed so the caller can update `libmpv`'s `moltenvk-surface-size`.
    pub fn sync_bounds(
        &self,
        bounds: Bounds<Pixels>,
        scale_factor: f32,
        hidden: bool,
    ) -> Option<(u32, u32)> {
        if self.metal_layer.is_null() {
            return None;
        }
        let scale = scale_factor.max(1.0) as f64;
        let x = f32::from(bounds.origin.x) as f64;
        let top = f32::from(bounds.origin.y) as f64;
        let w = (f32::from(bounds.size.width) as f64).max(0.0);
        let h = (f32::from(bounds.size.height) as f64).max(0.0);
        let eff_hidden = hidden || w < 4.0 || h < 4.0;

        if eff_hidden {
            if self.is_hidden.get() {
                self.last_state.set(INVALID_METAL_STATE);
                return None;
            }
            unsafe {
                with_disabled_ca_actions(|| {
                    if !self.host_view.is_null() {
                        msg_void_bool(self.host_view, sel(c"setHidden:"), true);
                    }
                    if !self.crop_view.is_null() {
                        msg_void_bool(self.crop_view, sel(c"setHidden:"), true);
                    }
                    msg_void_bool(self.metal_layer, sel(c"setHidden:"), true);
                    if let Some(crop) = &self.crop_overlay {
                        crop.set_hidden(true);
                    }
                });
            }
            self.is_hidden.set(true);
            // Keep geometry invalidated while hidden so re-showing ALWAYS calls `setFrame:`.
            self.last_state.set(INVALID_METAL_STATE);
            return None;
        }

        let committed_state;
        let mut new_drawable = None;
        unsafe {
            if self.ns_view.is_null() {
                return None;
            }
            let content_view = msg_ptr(self.ns_view, sel(c"superview"));
            if content_view.is_null() {
                return None;
            }
            let content_bounds = msg_cgrect(content_view, sel(c"bounds"));
            let gpui_frame = msg_cgrect(self.ns_view, sel(c"frame"));
            let state_key = (
                (x * 2.0).round() as i32,
                (top * 2.0).round() as i32,
                (w * 2.0).round() as i32,
                (h * 2.0).round() as i32,
                (gpui_frame.size.width * 2.0).round() as i32,
                (gpui_frame.size.height * 2.0).round() as i32,
                (scale * 100.0).round() as i32,
                false,
            );
            if self.last_state.get() == state_key {
                return None;
            }

            with_disabled_ca_actions(|| {
                match self.placement {
                    LayerPlacement::Above => {
                        let flipped = msg_bool(content_view, sel(c"isFlipped"));
                        let vx = gpui_frame.origin.x + x;
                        let vy = if flipped {
                            gpui_frame.origin.y + top
                        } else {
                            gpui_frame.origin.y + gpui_frame.size.height - top - h
                        };
                        let view_frame = CGRect {
                            origin: CGPoint { x: vx, y: vy },
                            size: CGSize {
                                width: w,
                                height: h,
                            },
                        };
                        let local_bounds = CGRect {
                            origin: CGPoint { x: 0.0, y: 0.0 },
                            size: CGSize {
                                width: w,
                                height: h,
                            },
                        };
                        let dw = (w * scale).round().max(2.0) as u32;
                        let dh = (h * scale).round().max(2.0) as u32;
                        // `host_view` is a layer-hosting NSView whose backing layer is `metal_layer`
                        // (a direct sublayer of `content_view.layer`). Setting `host_view`'s frame
                        // positions `metal_layer` in `content_view.layer`; never overwrite
                        // `metal_layer.frame` with `(0, 0, w, h)` or it snaps to bottom-left!
                        msg_void_cgrect(self.host_view, sel(c"setFrame:"), view_frame);
                        msg_void_f64(self.metal_layer, sel(c"setContentsScale:"), scale);
                        msg_void_cgsize(
                            self.metal_layer,
                            sel(c"setDrawableSize:"),
                            CGSize {
                                width: dw as f64,
                                height: dh as f64,
                            },
                        );
                        if !self.crop_view.is_null() {
                            msg_void_cgrect(self.crop_view, sel(c"setFrame:"), view_frame);
                        }
                        if let Some(crop) = &self.crop_overlay {
                            crop.set_frame(local_bounds, scale);
                        }
                        if self.last_drawable.get() != (dw, dh) {
                            self.last_drawable.set((dw, dh));
                            new_drawable = Some((dw, dh));
                        }
                    }
                    LayerPlacement::Below => {
                        let cw = content_bounds.size.width.max(2.0);
                        let ch = content_bounds.size.height.max(2.0);
                        let dw = (cw * scale).round().max(2.0) as u32;
                        let dh = (ch * scale).round().max(2.0) as u32;
                        msg_void_cgrect(self.host_view, sel(c"setFrame:"), content_bounds);
                        msg_void_f64(self.metal_layer, sel(c"setContentsScale:"), scale);
                        msg_void_cgsize(
                            self.metal_layer,
                            sel(c"setDrawableSize:"),
                            CGSize {
                                width: dw as f64,
                                height: dh as f64,
                            },
                        );
                        if self.last_drawable.get() != (dw, dh) {
                            self.last_drawable.set((dw, dh));
                            new_drawable = Some((dw, dh));
                        }
                    }
                }
                // Position BEFORE unhiding inside the same CATransaction so the native layer
                // never flashes at a stale or (0, 0) origin.
                if !self.host_view.is_null() {
                    msg_void_bool(self.host_view, sel(c"setHidden:"), false);
                }
                msg_void_bool(self.metal_layer, sel(c"setHidden:"), false);
            });
            self.is_hidden.set(false);
            committed_state = Some(state_key);
        }
        if let Some(state_key) = committed_state {
            self.last_state.set(state_key);
        }

        new_drawable
    }

    /// Updates the native CoreAnimation crop overlay (`Above` mode only) so interactive crop boxes
    /// stay visible over the hardware Metal layer while GPUI handles all mouse dragging underneath.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_crop_overlay(
        &self,
        vp_w: f32,
        vp_h: f32,
        pic_left: f32,
        pic_top: f32,
        pic_w: f32,
        pic_h: f32,
        crop: Option<&CropRect>,
        editing: bool,
        layer_hidden: bool,
    ) {
        let Some(overlay) = &self.crop_overlay else {
            return;
        };
        unsafe {
            with_disabled_ca_actions(|| {
                if layer_hidden || vp_w < 4.0 || vp_h < 4.0 {
                    if !self.crop_view.is_null() {
                        msg_void_bool(self.crop_view, sel(c"setHidden:"), true);
                    }
                    overlay.set_hidden(true);
                    return;
                }
                let active_crop = if editing {
                    Some(crop.cloned().unwrap_or_else(CropRect::full_frame))
                } else {
                    crop.filter(|c| !c.is_full_frame()).cloned()
                };
                if let Some(c) = active_crop {
                    if !self.crop_view.is_null() {
                        msg_void_bool(self.crop_view, sel(c"setHidden:"), false);
                    }
                    overlay.update(
                        vp_w as f64,
                        vp_h as f64,
                        pic_left as f64,
                        pic_top as f64,
                        pic_w as f64,
                        pic_h as f64,
                        &c,
                        editing,
                    );
                } else {
                    if !self.crop_view.is_null() {
                        msg_void_bool(self.crop_view, sel(c"setHidden:"), true);
                    }
                    overlay.set_hidden(true);
                }
            });
        }
    }

    /// Re-commits EDR / `preferredDynamicRange = CADynamicRangeHigh` on the main thread after
    /// MoltenVK finishes reconfiguring the swapchain on mpv's background thread.
    pub fn refresh_edr_state(&self) {
        if self.metal_layer.is_null() {
            return;
        }
        unsafe {
            let ca_tx = cls(c"CATransaction");
            msg_void(ca_tx, sel(c"begin"));
            msg_void_bool(ca_tx, sel(c"setDisableActions:"), true);
            apply_high_dynamic_range(self.metal_layer);
            msg_void(ca_tx, sel(c"commit"));
            msg_void(ca_tx, sel(c"flush"));
        }
    }

    /// Returns a compact diagnostic summary of the backing `CAMetalLayer` pixel format,
    /// colorspace, EDR opt-in, EDR metadata, and host display EDR headroom.
    pub fn debug_layer_state(&self) -> String {
        if self.metal_layer.is_null() {
            return "layer=null".to_string();
        }
        unsafe {
            let pf = msg_usize(self.metal_layer, sel(c"pixelFormat"));
            let edr_sel = sel(c"wantsExtendedDynamicRangeContent");
            let wants_edr = if msg_bool_ptr(self.metal_layer, sel(c"respondsToSelector:"), edr_sel) {
                msg_bool(self.metal_layer, edr_sel)
            } else {
                false
            };
            let meta_sel = sel(c"EDRMetadata");
            let has_meta = if msg_bool_ptr(self.metal_layer, sel(c"respondsToSelector:"), meta_sel) {
                !msg_ptr(self.metal_layer, meta_sel).is_null()
            } else {
                false
            };
            let cs = msg_ptr(self.metal_layer, sel(c"colorspace"));
            let cs_name = if cs.is_null() {
                "null".to_string()
            } else {
                let cf_name = CGColorSpaceGetName(cs);
                if cf_name.is_null() {
                    "unnamed".to_string()
                } else {
                    let mut buf = [0i8; 128];
                    // kCFStringEncodingUTF8 = 0x0800_0100
                    if CFStringGetCString(cf_name, buf.as_mut_ptr(), buf.len() as isize, 0x0800_0100)
                        != 0
                    {
                        CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
                    } else {
                        "cfstr".to_string()
                    }
                }
            };
            let win = if !self.ns_view.is_null() {
                msg_ptr(self.ns_view, sel(c"window"))
            } else {
                ptr::null_mut()
            };
            let scr = if !win.is_null() {
                msg_ptr(win, sel(c"screen"))
            } else {
                ptr::null_mut()
            };
            let (cur_edr, pot_edr) = if !scr.is_null() {
                let cur_sel = sel(c"maximumExtendedDynamicRangeColorComponentValue");
                let pot_sel = sel(c"maximumPotentialExtendedDynamicRangeColorComponentValue");
                let c = if msg_bool_ptr(scr, sel(c"respondsToSelector:"), cur_sel) {
                    msg_f64(scr, cur_sel)
                } else {
                    0.0
                };
                let p = if msg_bool_ptr(scr, sel(c"respondsToSelector:"), pot_sel) {
                    msg_f64(scr, pot_sel)
                } else {
                    0.0
                };
                (c, p)
            } else {
                (0.0, 0.0)
            };
            let pref_sel = sel(c"preferredDynamicRange");
            let pref_dr = if msg_bool_ptr(self.metal_layer, sel(c"respondsToSelector:"), pref_sel) {
                nsstring_to_rust(msg_ptr(self.metal_layer, pref_sel))
            } else {
                "n/a".to_string()
            };
            let tm_sel = sel(c"toneMapMode");
            let tone_map = if msg_bool_ptr(self.metal_layer, sel(c"respondsToSelector:"), tm_sel) {
                nsstring_to_rust(msg_ptr(self.metal_layer, tm_sel))
            } else {
                "n/a".to_string()
            };
            format!(
                "pixelFormat={pf} colorspace={cs_name} wantsEDR={wants_edr} prefDR={pref_dr} toneMap={tone_map} hasEDRMeta={has_meta} screenEDR={cur_edr:.2}/{pot_edr:.2}"
            )
        }
    }

    /// Detaches the native layer/view from the GPUI window hierarchy and releases host references.
    pub fn detach(&mut self) {
        unsafe {
            with_disabled_ca_actions(|| {
                if let Some(mut crop) = self.crop_overlay.take() {
                    crop.detach_and_release();
                }
                if !self.crop_view.is_null() {
                    msg_void(self.crop_view, sel(c"removeFromSuperview"));
                    objc_release(self.crop_view);
                    self.crop_view = ptr::null_mut();
                }
                if !self.host_view.is_null() {
                    msg_void(self.host_view, sel(c"removeFromSuperview"));
                    objc_release(self.host_view);
                    self.host_view = ptr::null_mut();
                }
                if !self.metal_layer.is_null() {
                    msg_void_bool(self.metal_layer, sel(c"setHidden:"), true);
                    msg_void(self.metal_layer, sel(c"removeFromSuperlayer"));
                    objc_release(self.metal_layer);
                    self.metal_layer = ptr::null_mut();
                }
                if !self.ns_view.is_null() {
                    objc_release(self.ns_view);
                    self.ns_view = ptr::null_mut();
                }
            });
        }
    }
}

impl Drop for MacMetalVideoHost {
    fn drop(&mut self) {
        self.detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use amc_media::MpvPlayer;

    #[::core::prelude::v1::test]
    fn mpv_moltenvk_initializes_with_cametallayer() {
        let layer = unsafe {
            let ca_metal_cls = cls(c"CAMetalLayer");
            assert!(!ca_metal_cls.is_null(), "CAMetalLayer class must exist on macOS");
            let l = msg_ptr(ca_metal_cls, sel(c"layer"));
            assert!(!l.is_null(), "CAMetalLayer::layer must succeed");
            objc_retain(l);
            msg_void_cgrect(
                l,
                sel(c"setFrame:"),
                CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: 640.0,
                        height: 360.0,
                    },
                },
            );
            msg_void_f64(l, sel(c"setContentsScale:"), 2.0);
            msg_void_cgsize(
                l,
                sel(c"setDrawableSize:"),
                CGSize {
                    width: 1280.0,
                    height: 720.0,
                },
            );
            apply_high_dynamic_range(l);
            let pref_sel = sel(c"preferredDynamicRange");
            if msg_bool_ptr(l, sel(c"respondsToSelector:"), pref_sel) {
                let dr = nsstring_to_rust(msg_ptr(l, pref_sel));
                eprintln!("CAMetalLayer preferredDynamicRange={dr}");
                assert!(
                    dr.to_ascii_lowercase().contains("high"),
                    "expected CADynamicRangeHigh, got {dr}"
                );
            }
            l
        };

        let keepalive = MetalLayerKeepalive { layer };
        let mut player = match unsafe {
            MpvPlayer::new_with_metal_layer(layer as usize, Some(Box::new(keepalive)))
        } {
                Ok(p) => p,
                Err(amc_media::MpvError::LibraryNotFound(_)) => return,
                Err(err) => panic!("MpvPlayer::new_with_metal_layer failed: {err}"),
            };
        assert!(player.is_native_metal());
        assert!(player.is_gpu_accelerated());
        assert_eq!(
            player.get_property_string("vo").as_deref(),
            Some("gpu-next")
        );
        let gpu_ctx = player.get_property_string("gpu-context");
        if gpu_ctx.as_deref() == Some("") {
            // Headless / sandboxed test runners without IOSurfaceSharedEvent Mach access cannot
            // bring up MoltenVK; skip assertions rather than failing offline/sandboxed CI.
            return;
        }
        assert_eq!(gpu_ctx.as_deref(), Some("moltenvk"));
        assert_eq!(
            player.get_property_string("target-colorspace-hint").as_deref(),
            Some("yes")
        );
        assert_eq!(
            player
                .get_property_string("target-colorspace-hint-mode")
                .as_deref(),
            Some("source-dynamic")
        );
        assert_eq!(
            player
                .get_property_string("target-colorspace-hint-strict")
                .as_deref(),
            Some("no")
        );

        // Actually load a synthetic clip to trigger MoltenVK VkSurfaceKHR + libplacebo VO init
        // when a Metal GPU device is accessible in the current environment (e.g., outside headless sandboxes).
        let mtl_device = unsafe { MTLCreateSystemDefaultDevice() };
        let has_metal = !mtl_device.is_null();
        if has_metal {
            unsafe {
                msg_void_ptr(layer, sel(c"setDevice:"), mtl_device);
                objc_release(mtl_device);
            }
        }
        let bins = amc_media::MediaBinaries::discover();
        if has_metal && let Some(ffmpeg) = bins.ffmpeg {
            let src = std::env::temp_dir()
                .join(format!("amc-metal-test-{}.mp4", std::process::id()));
            let status = std::process::Command::new(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=320x180:rate=25:duration=1",
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                ])
                .arg(&src)
                .status()
                .unwrap();
            assert!(status.success());
            player.load_file(&src).unwrap();
            let mut active_vo = None;
            for _ in 0..80 {
                let st = player.state();
                if st.file_loaded {
                    active_vo = player.get_property_string("current-vo");
                    if active_vo.as_deref() == Some("gpu-next") {
                        break;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            let hwdec = player.hwdec_current();
            eprintln!("MoltenVK active_vo={active_vo:?} hwdec={hwdec:?}");
            let _ = std::fs::remove_file(&src);
            assert_eq!(
                active_vo.as_deref(),
                Some("gpu-next"),
                "libmpv should open vo=gpu-next on CAMetalLayer via MoltenVK"
            );
            player.set_native_surface_size(1280, 720);
        }
    }
}
