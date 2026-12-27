//! macOS: the browser underlay gives the pointer back to the app's UI view
//! when the page that owns it stops taking input.
//!
//! Real AppKit views and WebKit's own pointer areas: one window that is
//! never shown, a UI webview and a browser page below it. The moves are
//! event objects handed to the view, so the machine's pointer, keyboard and
//! front app stay as they are. "The UI view has the pointer" is read off
//! its tracking areas: WebKit's are on the view, or lifted by the gate.
//!
//! macOS only, on the main thread (its own main).
//! Run with: cargo test -p k2 --test underlay_hover

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("underlay_hover: the macOS browser underlay only; nothing to run on this OS");
}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::ptr::NonNull;

    use objc2::rc::Retained;
    use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType,
        NSView, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
    use wry::underlay::{self, PageSpec, Shape, WindowSpec};
    use wry::{Rect, WebView, WebViewBuilder, WebViewExtMacOS};

    const W: f64 = 800.0;
    const H: f64 = 600.0;
    /// The page, top-left UI px: the sidebar's 200 px stay free on the left.
    const PAGE: (f64, f64, f64, f64) = (200.0, 0.0, 600.0, 600.0);

    struct Content(Retained<NSView>);

    impl HasWindowHandle for Content {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = NonNull::from(&*self.0).cast::<c_void>();
            // SAFETY: the view lives as long as self.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))) })
        }
    }

    fn view_of(w: &WebView) -> Retained<NSView> {
        // SAFETY: WryWebView -> WKWebView -> NSView.
        unsafe { Retained::cast_unchecked(w.webview()) }
    }

    struct Rig {
        window: Retained<NSWindow>,
        ui: Retained<NSView>,
        page: Retained<NSView>,
        _webviews: (WebView, WebView),
    }

    impl Rig {
        fn new(mtm: MainThreadMarker) -> Rig {
            // SAFETY: plain AppKit construction on the main thread; not
            // released on close, so the Retained stays the owner.
            let window = unsafe {
                let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(mtm),
                    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(W, H)),
                    NSWindowStyleMask::Borderless,
                    NSBackingStoreType::Buffered,
                    false,
                );
                w.setReleasedWhenClosed(false);
                w
            };
            let content = || Content(window.contentView().expect("the window has a content view"));
            let ui_web = WebViewBuilder::new().with_html("<p>ui</p>").build(&content()).expect("the UI webview");
            let page_web = WebViewBuilder::new()
                .with_html("<p>page</p>")
                .with_bounds(Rect {
                    position: LogicalPosition::new(PAGE.0, PAGE.1).into(),
                    size: LogicalSize::new(PAGE.2, PAGE.3).into(),
                })
                .build_as_child(&content())
                .expect("the page webview");
            let (ui, page) = (view_of(&ui_web), view_of(&page_web));
            underlay::order(&ui, std::slice::from_ref(&page), true).expect("the page goes below the UI view");
            Rig { window, ui, page, _webviews: (ui_web, page_web) }
        }

        /// The set K5 sends: the page live, still, or not in it.
        fn set(&self, live: Option<bool>) {
            let corners = Shape::new(PAGE.0, PAGE.1, PAGE.2, PAGE.3, [0.0; 4], [0.0; 4]).expect("the page has an area");
            underlay::set_window(WindowSpec {
                ui: self.ui.clone(),
                pages: live
                    .map(|live| PageSpec { view: self.page.clone(), corners, minus: Vec::new(), live })
                    .into_iter()
                    .collect(),
                claims: Vec::new(),
                swallow_page_clicks: false,
            })
            .expect("the set applies");
        }

        fn moved(&self, x: f64) -> Retained<NSEvent> {
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                NSEventType::MouseMoved,
                NSPoint::new(x, H / 2.0),
                NSEventModifierFlags::empty(),
                0.0,
                self.window.windowNumber(),
                None,
                0,
                0,
                0.0,
            )
            .expect("a mouse-moved event")
        }

        /// The page is live and shown, and the pointer moved onto it.
        fn pointer_on_page(&self) {
            self.page.setHidden(false);
            self.set(Some(true));
            let ev = self.moved(PAGE.0 + 100.0);
            // SAFETY: mouseMoved: takes one NSEvent.
            let _: () = unsafe { msg_send![&*self.ui, mouseMoved: &*ev] };
            assert_eq!((pointer_areas(&self.ui), pointer_areas(&self.page) > 0), (0, true), "the page owns the pointer");
        }

        fn ui_has_the_pointer(&self, why: &str) {
            assert!(pointer_areas(&self.ui) > 0, "{why}: the UI view must have WebKit's pointer areas back");
        }
    }

    /// WebKit's own pointer areas (moves, enter and exit) on the view now.
    fn pointer_areas(v: &NSView) -> usize {
        let areas = v.trackingAreas();
        (0..areas.count())
            .map(|i| areas.objectAtIndex(i))
            .filter(|a| {
                let Some(owner) = a.owner() else { return false };
                let is_view = Retained::as_ptr(&owner).cast::<c_void>() == (v as *const NSView).cast::<c_void>();
                let webkit = owner.class().name().to_string_lossy().starts_with("WK");
                underlay::logic::gateable(&owner.class().name().to_string_lossy(), is_view, a.options().0)
                    && (webkit || is_view)
            })
            .count()
    }

    pub fn main() {
        let mtm = MainThreadMarker::new().expect("main() is the main thread");
        // No Dock icon, never frontmost: building a webview asks to activate.
        NSApplication::sharedApplication(mtm).setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
        let r = Rig::new(mtm);
        assert!(pointer_areas(&r.ui) > 0, "WebKit has pointer areas on the UI view to begin with");

        type Case = (&'static str, fn(&Rig));
        let cases: [Case; 7] = [
            ("a live page keeps the pointer over a new set", |r| {
                r.set(Some(true));
                assert_eq!(pointer_areas(&r.ui), 0, "nothing changed: still the page's");
            }),
            ("still", |r| {
                r.set(Some(false));
                r.ui_has_the_pointer("still");
            }),
            ("still, then hidden", |r| {
                r.set(Some(false));
                r.page.setHidden(true);
                r.ui_has_the_pointer("still, then hidden");
            }),
            ("hidden, then still", |r| {
                r.page.setHidden(true);
                r.ui_has_the_pointer("hidden");
                r.set(Some(false));
                r.ui_has_the_pointer("hidden, then still");
            }),
            ("hidden while the set still says live", |r| {
                r.page.setHidden(true);
                r.set(Some(true));
                r.ui_has_the_pointer("hidden, set live");
            }),
            ("out of the set", |r| {
                r.set(None);
                r.ui_has_the_pointer("gone");
                assert!(pointer_areas(&r.page) > 0, "a page out of the set has its own areas back");
            }),
            ("live again: a move onto the page gives it the pointer", |r| {
                r.set(Some(false));
                r.page.setHidden(true);
                r.pointer_on_page();
            }),
        ];
        // Every case runs, so one run shows all that fail.
        let mut failed = 0;
        for (name, case) in cases {
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                r.pointer_on_page();
                case(&r);
            }))
            .is_ok();
            println!("underlay_hover: {} {name}", if ok { "ok    " } else { "FAILED" });
            failed += usize::from(!ok);
        }
        underlay::clear_window(&r.ui);
        println!("underlay_hover: {} passed; {failed} failed", cases.len() - failed);
        std::process::exit(i32::from(failed > 0));
    }
}
