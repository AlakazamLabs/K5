//! macOS: the browser underlay gives the pointer back to the app's UI view
//! when the page that owns it stops taking input.
//!
//! Real AppKit views and WebKit's own pointer areas: one window that is
//! never shown, a UI webview and a browser page below it. The moves are
//! event objects handed to the view or to the app's own dispatch, so the machine's pointer, keyboard and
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
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::ptr::NonNull;

    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType,
        NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
    use wry::underlay::logic::Front;
    use wry::underlay::{self, PageSpec, Shape, WindowSpec};
    use wry::{Rect, WebView, WebViewBuilder, WebViewExtMacOS};

    const W: f64 = 800.0;
    const H: f64 = 600.0;
    /// The page, top-left UI px: the sidebar's 200 px stay free on the left.
    const PAGE: (f64, f64, f64, f64) = (200.0, 0.0, 600.0, 600.0);

    const IN_FRONT: Front = Front { visible: true, active: true, topmost: true };

    struct Content(Retained<NSView>);

    impl HasWindowHandle for Content {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = NonNull::from(&*self.0).cast::<c_void>();
            // SAFETY: the view lives as long as self.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))) })
        }
    }

    define_class!(
        /// Counts the pointer exits its area's view is sent. Not one of
        /// WebKit's, so the gate leaves its area alone.
        #[unsafe(super(NSObject))]
        #[name = "UnderlayHoverTestExits"]
        #[ivars = Cell<usize>]
        struct Exits;

        impl Exits {
            #[unsafe(method(mouseExited:))]
            fn mouse_exited(&self, _event: &NSEvent) {
                self.ivars().set(self.ivars().get() + 1);
            }
        }
    );

    impl Exits {
        fn watch(view: &NSView) -> Retained<Exits> {
            let this = Exits::alloc().set_ivars(Cell::new(0));
            // SAFETY: NSObject's init; the area doesn't retain its owner,
            // which the rig keeps as long as the view.
            unsafe {
                let this: Retained<Exits> = msg_send![super(this), init];
                let area = NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    view.bounds(),
                    NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow,
                    Some(&this),
                    None,
                );
                view.addTrackingArea(&area);
                this
            }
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
        page_exits: Retained<Exits>,
        _webviews: (WebView, WebView),
    }

    impl Rig {
        fn new(mtm: MainThreadMarker) -> Rig {
            Rig::with(mtm, WebViewBuilder::new().with_html("<p>ui</p>"), WebViewBuilder::new().with_html("<p>page</p>"))
        }

        /// Views only, nothing loaded in them.
        fn bare(mtm: MainThreadMarker) -> Rig {
            Rig::with(mtm, WebViewBuilder::new(), WebViewBuilder::new())
        }

        fn with(mtm: MainThreadMarker, ui: WebViewBuilder<'_>, page: WebViewBuilder<'_>) -> Rig {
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
            let ui_web = ui.build(&content()).expect("the UI webview");
            let page_web = page
                .with_bounds(Rect {
                    position: LogicalPosition::new(PAGE.0, PAGE.1).into(),
                    size: LogicalSize::new(PAGE.2, PAGE.3).into(),
                })
                .build_as_child(&content())
                .expect("the page webview");
            let (ui, page) = (view_of(&ui_web), view_of(&page_web));
            underlay::order(&ui, std::slice::from_ref(&page), true).expect("the page goes below the UI view");
            let page_exits = Exits::watch(&page);
            Rig { window, ui, page, page_exits, _webviews: (ui_web, page_web) }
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

        /// Put the (never shown) window so that the machine's pointer, where
        /// it rests, is over this x of it.
        fn rest_at(&self, x: f64) {
            let p = NSEvent::mouseLocation();
            self.window.setFrameOrigin(NSPoint::new(p.x - x, p.y - H / 2.0));
            let at = self.window.mouseLocationOutsideOfEventStream();
            assert!((at.x - x).abs() < 1.0 && (at.y - H / 2.0).abs() < 1.0, "the pointer rests at {at:?}, not at x {x}");
        }

        /// The page gets exactly one exit out of `f`.
        fn one_exit(&self, why: &str, f: impl FnOnce()) {
            self.pointer_on_page();
            let before = self.page_exits.ivars().get();
            f();
            assert_eq!(self.page_exits.ivars().get() - before, 1, "{why}: one exit to the page that lost the pointer");
        }

        /// A move as AppKit hands it out: through the app and the window,
        /// so only the first responder's view hears of it.
        fn app_moved(&self, x: f64) {
            NSApplication::sharedApplication(self.window.mtm()).sendEvent(&self.moved(x));
        }

        fn first_responder(&self) -> String {
            self.window.firstResponder().map_or_else(|| "none".into(), |r| r.class().name().to_string_lossy().into_owned())
        }

        fn ui_has_the_pointer(&self, why: &str) {
            assert!(pointer_areas(&self.ui) > 0, "{why}: the UI view must have WebKit's pointer areas back");
        }
    }

    /// WebKit's own pointer areas (moves, enter and exit) on the view now.
    fn pointer_areas(v: &NSView) -> usize {
        pointer_options(v).len()
    }

    /// The same areas by their options, sorted: which ones they are.
    fn pointer_options(v: &NSView) -> Vec<usize> {
        let areas = v.trackingAreas();
        let mut options: Vec<usize> = (0..areas.count())
            .map(|i| areas.objectAtIndex(i))
            .filter(|a| {
                let Some(owner) = a.owner() else { return false };
                let is_view = Retained::as_ptr(&owner).cast::<c_void>() == (v as *const NSView).cast::<c_void>();
                let webkit = owner.class().name().to_string_lossy().starts_with("WK");
                underlay::logic::gateable(&owner.class().name().to_string_lossy(), is_view, a.options().0)
                    && (webkit || is_view)
            })
            .map(|a| a.options().0)
            .collect();
        options.sort_unstable();
        options
    }

    /// Windows for [`both_areas_come_back`]: a page and a UI view in each.
    const WINDOWS: usize = 40;

    /// WebKit has two areas on a view, in an order that differs from view to
    /// view: after the gate both are back, on every one of many views.
    fn both_areas_come_back(mtm: MainThreadMarker) -> bool {
        let (mut lost, mut moves_first) = (0, 0);
        for i in 0..WINDOWS {
            let r = Rig::bare(mtm);
            let (ui, page) = (pointer_options(&r.ui), pointer_options(&r.page));
            assert_eq!((ui.len(), page.len()), (2, 2), "WebKit's areas on window {i}: {ui:#x?} {page:#x?}");
            for v in [&r.ui, &r.page] {
                let areas = v.trackingAreas();
                let first = (0..areas.count()).map(|i| areas.objectAtIndex(i).options().0).find(|o| ui.contains(o));
                moves_first += usize::from(first.is_some_and(|o| o & underlay::logic::TA_MOVED != 0));
            }
            for _ in 0..3 {
                r.pointer_on_page();
                lost += usize::from(pointer_options(&r.page) != page);
                let ev = r.moved(PAGE.0 / 2.0);
                // SAFETY: mouseMoved: takes one NSEvent.
                let _: () = unsafe { msg_send![&*r.page, mouseMoved: &*ev] };
                lost += usize::from(pointer_options(&r.ui) != ui);
            }
            underlay::clear_window(&r.ui);
            lost += usize::from(pointer_options(&r.ui) != ui) + usize::from(pointer_options(&r.page) != page);
        }
        println!("underlay_hover: {} views, the moves area first on {moves_first}; an area missing {lost} times", 2 * WINDOWS);
        // Both orders were really there, so neither was tried by luck alone.
        assert!(moves_first > 0 && moves_first < 2 * WINDOWS, "only one order in {} views", 2 * WINDOWS);
        lost == 0
    }

    fn area_owners(v: &NSView) -> String {
        let areas = v.trackingAreas();
        let name = |i| areas.objectAtIndex(i).owner().map_or_else(|| "none".into(), |o| o.class().name().to_string_lossy().into_owned());
        (0..areas.count()).map(name).collect::<Vec<String>>().join(", ")
    }

    pub fn main() {
        let mtm = MainThreadMarker::new().expect("main() is the main thread");
        // No Dock icon, never frontmost: building a webview asks to activate.
        NSApplication::sharedApplication(mtm).setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
        let r = Rig::new(mtm);
        assert!(pointer_areas(&r.ui) > 0, "WebKit has pointer areas on the UI view to begin with");
        println!("underlay_hover: areas on the UI view report to {}", area_owners(&r.ui));

        type Case = (&'static str, fn(&Rig));
        let cases: [Case; 12] = [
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
            ("the pointer leaves a live page while no view has the keyboard, and comes back", |r| {
                assert!(r.window.makeFirstResponder(None), "the window takes the keyboard");
                r.app_moved(PAGE.0 / 2.0);
                r.ui_has_the_pointer("off the page");
                r.app_moved(PAGE.0 + 100.0);
                assert_eq!(pointer_areas(&r.ui), 0, "back on the page");
            }),
            ("the page with the keyboard hides, shows again, and the pointer comes and goes", |r| {
                assert!(r.window.makeFirstResponder(Some(&r.page)), "the page takes the keyboard");
                r.set(Some(false));
                r.page.setHidden(true);
                println!("underlay_hover: the focused page hid; the keyboard is with {}", r.first_responder());
                r.page.setHidden(false);
                r.set(Some(true));
                r.app_moved(PAGE.0 + 100.0);
                assert_eq!(pointer_areas(&r.ui), 0, "on the page again");
                r.app_moved(PAGE.0 / 2.0);
                r.ui_has_the_pointer("off the page");
            }),
            ("the page that loses the pointer hears of it once", |r| {
                r.one_exit("still, then hidden", || {
                    r.set(Some(false));
                    r.page.setHidden(true);
                });
                r.one_exit("hidden, then still", || {
                    r.page.setHidden(true);
                    r.set(Some(false));
                });
                r.one_exit("out of the set", || r.set(None));
            }),
            ("live again under a resting pointer, no view with the keyboard", |r| {
                assert!(r.window.makeFirstResponder(None), "the window takes the keyboard");
                r.rest_at(PAGE.0 + 100.0);
                underlay::set_front_for_tests(Some(IN_FRONT));
                r.set(Some(false));
                r.ui_has_the_pointer("still");
                r.set(Some(true));
                assert_eq!(pointer_areas(&r.ui), 0, "live again: the page's");
                r.set(Some(false));
                r.page.setHidden(true);
                r.set(Some(true));
                r.ui_has_the_pointer("live but hidden");
                r.page.setHidden(false);
                assert_eq!(pointer_areas(&r.ui), 0, "shown again: the page's");
            }),
            ("a window that isn't under the pointer keeps the app's hover over a new set", |r| {
                r.rest_at(PAGE.0 + 100.0);
                let behind = [
                    // AppKit's own answer: this window is never shown.
                    ("not shown", None),
                    ("not visible", Some(Front { visible: false, ..IN_FRONT })),
                    ("in a background app", Some(Front { active: false, ..IN_FRONT })),
                    ("behind another window", Some(Front { topmost: false, ..IN_FRONT })),
                ];
                for (why, front) in behind {
                    underlay::set_front_for_tests(front);
                    r.set(Some(false));
                    r.set(Some(true));
                    r.ui_has_the_pointer(why);
                    r.page.setHidden(true);
                    r.page.setHidden(false);
                    r.ui_has_the_pointer(why);
                }
            }),
        ];
        // Every case runs, so one run shows all that fail.
        let mut failed = 0;
        for (name, case) in cases {
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                underlay::set_front_for_tests(None);
                r.rest_at(PAGE.0 / 2.0);
                r.pointer_on_page();
                case(&r);
            }))
            .is_ok();
            println!("underlay_hover: {} {name}", if ok { "ok    " } else { "FAILED" });
            failed += usize::from(!ok);
        }
        underlay::clear_window(&r.ui);
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| both_areas_come_back(mtm))).unwrap_or(false);
        println!("underlay_hover: {} both of WebKit's areas come back, on many views", if ok { "ok    " } else { "FAILED" });
        failed += usize::from(!ok);
        println!("underlay_hover: {} passed; {failed} failed", cases.len() + 1 - failed);
        std::process::exit(i32::from(failed > 0));
    }
}
