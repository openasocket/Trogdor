//! AppKit-owned popover. Only navigation is queued; this module never reads providers.
use super::{Action, Dashboard, Entry};
use crate::{appearance, icon};
use iced::Color;
use objc2::{
    ClassType, msg_send, msg_send_id,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel},
    sel,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSBezierPath,
    NSBitmapImageFileType, NSButton, NSColor, NSFont, NSGraphicsContext, NSImage, NSImageScaling,
    NSImageView, NSLineBreakMode, NSPopover, NSPopoverBehavior, NSScreen, NSScrollView,
    NSStatusBar, NSStatusItem, NSTextField, NSView, NSViewController,
};
use objc2_foundation::{
    MainThreadMarker, NSData, NSDictionary, NSObject, NSPoint, NSRect, NSRectEdge, NSSize, NSString,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::OnceLock,
};
const WIDTH: f64 = 480.;
const PAGE_SIZE: usize = 8;
const MAX_QUEUED_ACTIONS: usize = 16;
thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
    static ACTION: RefCell<VecDeque<Action>> = const { RefCell::new(VecDeque::new()) };
    static PAINT: RefCell<BTreeMap<usize, Paint>> = const { RefCell::new(BTreeMap::new()) };
}

fn push_action(action: Action) {
    ACTION.with(|a| {
        if let Ok(mut queue) = a.try_borrow_mut()
            && queue.len() < MAX_QUEUED_ACTIONS
        {
            queue.push_back(action);
        }
    });
}
#[derive(Clone)]
enum Paint {
    Surface(Color, f64),
    Card {
        fill: Color,
        border: Color,
        radius: f64,
        rail: Option<Color>,
    },
    Bars {
        ink: Color,
        line: Color,
        values: Vec<f64>,
        known: bool,
    },
    Gauge {
        ink: Color,
        line: Color,
        percent: Option<f64>,
    },
    StackedBar {
        segments: Vec<(Color, f64)>,
        track: Color,
        line: Color,
    },
    RankBar {
        ink: Color,
        track: Color,
        line: Color,
        ratio: Option<f64>,
    },
}
#[derive(Clone)]
enum Focus {
    Button(isize),
    Account(String),
}
struct Panel {
    item: Retained<NSStatusItem>,
    target: Retained<AnyObject>,
    popover: Retained<NSPopover>,
    controller: Retained<NSViewController>,
    root: Retained<NSView>,
    scroll: Retained<NSScrollView>,
    buttons: Vec<Retained<NSButton>>,
    button_keys: BTreeMap<isize, String>,
    model: Dashboard,
    active_view: trogdor::model::StatusBarView,
    last_default_view: trogdor::model::StatusBarView,
    page: usize,
    height: f64,
    pending_focus: Option<Focus>,
}
impl Drop for Panel {
    fn drop(&mut self) {
        // The entire owner is thread-local, created and dropped on AppKit's main thread.
        unsafe {
            self.popover.close();
            self.item
                .button(MainThreadMarker::new().unwrap())
                .inspect(|b| {
                    b.setTarget(None);
                    b.setAction(None);
                });
            NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
        }
        // PAINT may already be destroyed during main-thread TLS teardown.
        let _ = PAINT.try_with(|p| p.borrow_mut().clear());
    }
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            (!c.is_control() || *c == '\n')
                && !matches!(
                    *c,
                    '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
                )
        })
        .take(1024)
        .collect()
}
unsafe fn color(c: Color) -> Retained<NSColor> {
    unsafe {
        NSColor::colorWithSRGBRed_green_blue_alpha(c.r as f64, c.g as f64, c.b as f64, c.a as f64)
    }
}
unsafe fn fill(r: NSRect, c: Color, radius: f64) {
    unsafe {
        color(c).setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius).fill();
    }
}
extern "C" fn cancel(_: *mut AnyObject, _: Sel, _: *mut AnyObject) {
    let _ = PANEL.try_with(|state| {
        if let Ok(state) = state.try_borrow()
            && let Some(panel) = state.as_ref()
        {
            unsafe {
                panel.popover.close();
            }
        }
    });
}
extern "C" fn flipped(_: *mut AnyObject, _: Sel) -> Bool {
    Bool::YES
}
struct GraphicsStateGuard;
impl GraphicsStateGuard {
    unsafe fn save() -> Option<Self> {
        unsafe {
            NSGraphicsContext::currentContext()?;
            NSGraphicsContext::saveGraphicsState_class();
            Some(Self)
        }
    }
}
impl Drop for GraphicsStateGuard {
    fn drop(&mut self) {
        unsafe {
            NSGraphicsContext::restoreGraphicsState_class();
        }
    }
}
extern "C" fn draw(view: *mut AnyObject, _: Sel, _: NSRect) {
    // Objective-C must never see a Rust unwind; all callbacks use non-panicking borrows.
    let address = view as usize;
    let _ = std::panic::catch_unwind(|| {
        let _ = PAINT.try_with(|paints| {
            let Ok(paints) = paints.try_borrow() else {
                return;
            };
            let Some(paint) = paints.get(&address) else {
                return;
            };
            // Registered only on our NSView subclass, with the exact drawRect: ABI.
            unsafe {
                let bounds = (&*(address as *const NSView)).bounds();
                let w = bounds.size.width;
                let h = bounds.size.height;
                if !bounds.origin.x.is_finite()
                    || !bounds.origin.y.is_finite()
                    || !w.is_finite()
                    || !h.is_finite()
                    || w <= 0.
                    || h <= 0.
                {
                    return;
                }
                match paint {
                    Paint::Surface(c, radius) => fill(bounds, *c, *radius),
                    Paint::Card {
                        fill: bg,
                        border,
                        radius,
                        rail,
                    } => {
                        fill(bounds, *bg, *radius);
                        if let Some(rc) = rail
                            && let Some(_guard) = GraphicsStateGuard::save()
                        {
                            let clip = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                                bounds, *radius, *radius,
                            );
                            clip.addClip();
                            fill(rect(0., 0., 3.5, h), *rc, 0.);
                        }
                        let inset = rect(0.5, 0.5, (w - 1.).max(0.), (h - 1.).max(0.));
                        color(*border).setStroke();
                        let stroke = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                            inset,
                            (*radius - 0.5).max(0.),
                            (*radius - 0.5).max(0.),
                        );
                        stroke.setLineWidth(1.0);
                        stroke.stroke();
                    }
                    Paint::Gauge { ink, line, percent } => {
                        fill(bounds, *line, 4.);
                        if let Some(p) = percent {
                            if *p > 0. {
                                fill(rect(0., 0., (w * p / 100.).min(w), h), *ink, 4.);
                            }
                        } else {
                            // Unknown is a dashed track, never a numeric zero/full gauge.
                            for x in (0..w as usize).step_by(12) {
                                fill(rect(x as f64, h / 2. - 1., 6., 2.), *ink, 0.);
                            }
                        }
                    }
                    Paint::StackedBar {
                        segments,
                        track,
                        line,
                    } => {
                        fill(bounds, *track, h / 2.);
                        let valid: Vec<(Color, f64)> = segments
                            .iter()
                            .copied()
                            .filter(|(_, s)| s.is_finite() && *s > 0.)
                            .collect();
                        let max_s = valid.iter().map(|(_, s)| *s).fold(0., f64::max);
                        let scaled_sum: f64 = if max_s > 0. {
                            valid.iter().map(|(_, s)| *s / max_s).sum()
                        } else {
                            0.
                        };
                        if !scaled_sum.is_finite() || scaled_sum <= 0. {
                            for x in (4..w as usize).step_by(12) {
                                fill(rect(x as f64, h / 2. - 1., 6., 2.), *line, 0.);
                            }
                        } else {
                            let gap = if valid.len() > 1 { 2. } else { 0. };
                            let usable = (w - gap * (valid.len().saturating_sub(1)) as f64).max(1.);
                            let mut x = 0.;
                            for (i, (col, share)) in valid.iter().enumerate() {
                                let ratio = (*share / max_s) / scaled_sum;
                                let seg_w = if i + 1 == valid.len() {
                                    (w - x).max(0.)
                                } else {
                                    (usable * ratio).max(6.).min((w - x).max(0.))
                                };
                                if seg_w > 0. {
                                    fill(rect(x, 0., seg_w, h), *col, (h * 0.4).min(seg_w / 2.));
                                    x += seg_w + gap;
                                }
                            }
                        }
                    }
                    Paint::RankBar {
                        ink,
                        track,
                        line,
                        ratio,
                    } => {
                        fill(bounds, *track, h / 2.);
                        if let Some(r) = ratio.filter(|v| v.is_finite() && *v >= 0.) {
                            let fw = (w * r.clamp(0., 1.))
                                .max(if r > 0. { 4. } else { 0. })
                                .min(w);
                            if fw > 0. {
                                fill(rect(0., 0., fw, h), *ink, (h / 2.).min(fw / 2.));
                            }
                        } else {
                            for x in (4..w as usize).step_by(12) {
                                fill(rect(x as f64, h / 2. - 1., 6., 2.), *line, 0.);
                            }
                        }
                    }
                    Paint::Bars {
                        ink,
                        line,
                        values,
                        known,
                    } => {
                        fill(rect(0., h - 1., w, 1.), *line, 0.);
                        if *known && !values.is_empty() {
                            let max = values.iter().copied().fold(0., f64::max).max(1.);
                            let step = w / values.len() as f64;
                            for (i, n) in values.iter().enumerate() {
                                let bh = n / max * (h - 2.);
                                if bh > 0. {
                                    fill(
                                        rect(i as f64 * step, h - bh - 1., (step - 2.).max(1.), bh),
                                        *ink,
                                        1.,
                                    );
                                }
                            }
                        } else {
                            for x in (0..w as usize).step_by(16) {
                                fill(rect(x as f64, h / 2., 8., 1.), *line, 0.);
                            }
                        }
                    }
                }
            }
        });
    });
}
extern "C" fn dealloc_visual_view(this: *mut AnyObject, _: Sel) {
    let address = this as usize;
    let _ = std::panic::catch_unwind(|| {
        let _ = PAINT.try_with(|paints| {
            if let Ok(mut paints) = paints.try_borrow_mut() {
                paints.remove(&address);
            }
        });
    });
    if !this.is_null() {
        unsafe {
            let _: () = msg_send![super(&*this, NSView::class()), dealloc];
        }
    }
}

fn view_class() -> &'static AnyClass {
    static CLASS: OnceLock<&AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut c = ClassBuilder::new("TrogdorStatusVisualView", NSView::class())
            .expect("unique visual view class");
        unsafe {
            c.add_method(
                sel!(cancelOperation:),
                cancel as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
            c.add_method(
                sel!(isFlipped),
                flipped as extern "C" fn(*mut AnyObject, Sel) -> Bool,
            );
            c.add_method(
                sel!(drawRect:),
                draw as extern "C" fn(*mut AnyObject, Sel, NSRect),
            );
            c.add_method(
                sel!(dealloc),
                dealloc_visual_view as extern "C" fn(*mut AnyObject, Sel),
            );
        }
        c.register()
    })
}
fn view(frame: NSRect, paint: Option<Paint>, main: MainThreadMarker) -> Retained<NSView> {
    let _ = main;
    unsafe {
        let v: Retained<NSView> = msg_send_id![view_class(), new];
        v.setFrame(frame);
        let addr = &*v as *const NSView as usize;
        PAINT.with(|p| {
            let mut map = p.borrow_mut();
            match paint {
                Some(paint) => {
                    map.insert(addr, paint);
                }
                None => {
                    map.remove(&addr);
                }
            }
        });
        v
    }
}
fn make_label(
    parent: &NSView,
    text: &str,
    frame: NSRect,
    size: f64,
    bold: bool,
    ink: Color,
    main: MainThreadMarker,
) -> Retained<NSTextField> {
    unsafe {
        let text = NSString::from_str(&clean(text));
        let field = NSTextField::labelWithString(&text, main);
        field.setFrame(frame);
        let font = if bold {
            NSFont::boldSystemFontOfSize(size)
        } else {
            NSFont::systemFontOfSize(size)
        };
        field.setFont(Some(&font));
        field.setTextColor(Some(&color(ink)));
        field.setMaximumNumberOfLines(if frame.size.height > size * 2. { 0 } else { 1 });
        field.setLineBreakMode(if frame.size.height > size * 2. {
            NSLineBreakMode::NSLineBreakByWordWrapping
        } else {
            NSLineBreakMode::NSLineBreakByTruncatingTail
        });
        field.setToolTip(Some(&text));
        parent.addSubview(&field);
        field
    }
}
fn label(
    parent: &NSView,
    text: &str,
    frame: NSRect,
    size: f64,
    bold: bool,
    ink: Color,
    main: MainThreadMarker,
) {
    let _ = make_label(parent, text, frame, size, bold, ink, main);
}
// AppKit NSTextAlignmentRight matches TARGET_ABI_USES_IOS_VALUES: 2 on arm64, 1 on x86_64.
#[cfg(target_arch = "aarch64")]
const NS_TEXT_ALIGNMENT_RIGHT: isize = 2;
#[cfg(not(target_arch = "aarch64"))]
const NS_TEXT_ALIGNMENT_RIGHT: isize = 1;
fn label_right(
    parent: &NSView,
    text: &str,
    frame: NSRect,
    size: f64,
    bold: bool,
    ink: Color,
    main: MainThreadMarker,
) {
    let field = make_label(parent, text, frame, size, bold, ink, main);
    let _: () = unsafe { msg_send![&*field, setAlignment: NS_TEXT_ALIGNMENT_RIGHT] };
}
fn button(
    parent: &NSView,
    title: &str,
    frame: NSRect,
    tag: isize,
    target: &AnyObject,
    main: MainThreadMarker,
) -> Retained<NSButton> {
    unsafe {
        let b = NSButton::initWithFrame(main.alloc(), frame);
        b.setTitle(&NSString::from_str(title));
        b.setFont(Some(&NSFont::systemFontOfSize(12.)));
        b.setTag(tag);
        b.setTarget(Some(target));
        b.setAction(Some(sel!(trogdorSelect:)));
        b.setToolTip(Some(&NSString::from_str(title)));
        parent.addSubview(&b);
        b
    }
}
fn dragon() -> Retained<NSImage> {
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(icon::MARK))
        .expect("validated embedded dragon");
    unsafe {
        image.setSize(NSSize::new(22., 22.));
        image.setTemplate(false);
        image.setAccessibilityDescription(Some(&NSString::from_str("Trogdor dragon")));
    }
    image
}
fn art(parent: &NSView, frame: NSRect, main: MainThreadMarker) {
    unsafe {
        let v = NSImageView::initWithFrame(main.alloc(), frame);
        v.setImage(Some(&dragon()));
        v.setImageScaling(NSImageScaling::NSImageScaleProportionallyUpOrDown);
        parent.addSubview(&v);
    }
}
fn graphic(
    parent: &NSView,
    frame: NSRect,
    paint: Paint,
    description: &str,
    main: MainThreadMarker,
) {
    let v = view(frame, Some(paint), main);
    unsafe {
        let text = NSString::from_str(&clean(description));
        v.setToolTip(Some(&text));
        let _: () = msg_send![&*v,setAccessibilityElement: Bool::YES];
        let _: () = msg_send![&*v,setAccessibilityRole: &*NSString::from_str("AXImage")];
        let _: () = msg_send![&*v,setAccessibilityLabel: &*text];
        parent.addSubview(&v);
    }
}
fn section_lines(entry: &Entry, indent: usize, lines: &mut Vec<(String, bool)>) {
    lines.push((
        format!("{}{}", "  ".repeat(indent.min(2)), clean(&entry.title)),
        !entry.children.is_empty(),
    ));
    for e in &entry.children {
        section_lines(e, indent + 1, lines);
    }
}
fn focused_control(panel: &Panel) -> Option<Focus> {
    let responder = panel.root.window()?.firstResponder()?;
    unsafe {
        let button: Bool = msg_send![&*responder, isKindOfClass: NSButton::class()];
        if !button.as_bool() {
            return None;
        }
        let tag: isize = msg_send![&*responder, tag];
        if tag >= 100 {
            panel
                .button_keys
                .get(&tag)
                .cloned()
                .or_else(|| {
                    panel
                        .model
                        .accounts
                        .get((tag - 100) as usize)
                        .map(|a| a.key.clone())
                })
                .map(Focus::Account)
        } else {
            Some(Focus::Button(tag))
        }
    }
}
fn rebuild(panel: &mut Panel, main: MainThreadMarker, preserve: bool) {
    let focus = if unsafe { panel.popover.isShown() } {
        panel
            .pending_focus
            .take()
            .or_else(|| focused_control(panel))
    } else {
        panel.pending_focus = None;
        None
    };
    let old_scroll = unsafe { panel.scroll.contentView().bounds().origin.y };
    let c = appearance::colors(panel.model.theme);
    let page_count = panel.model.accounts.len().div_ceil(PAGE_SIZE).max(1);
    panel.page = panel.page.min(page_count - 1);
    let start = panel.page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(panel.model.accounts.len());
    let root = view(
        rect(0., 0., WIDTH, panel.height),
        Some(Paint::Surface(c.background, 0.)),
        main,
    );
    // Native controls inherit the app theme, not the OS's unrelated light/dark choice.
    unsafe {
        let name = if panel.model.theme == trogdor::model::DesktopTheme::Paper {
            NSAppearanceNameAqua
        } else {
            NSAppearanceNameDarkAqua
        };
        if let Some(appearance) = NSAppearance::appearanceNamed(name) {
            let _: () = msg_send![&*root, setAppearance: &*appearance];
            let _: () = msg_send![&*panel.popover, setAppearance: &*appearance];
        }
    }
    art(&root, rect(18., 14., 40., 40.), main);
    label(
        &root,
        "TROGDOR",
        rect(68., 8., 290., 26.),
        22.,
        true,
        c.ink,
        main,
    );
    label(
        &root,
        icon::TAGLINE,
        rect(68., 34., 390., 16.),
        12.,
        false,
        c.accent,
        main,
    );
    label(
        &root,
        &panel.model.heading,
        rect(68., 52., 390., 16.),
        11.,
        false,
        c.muted,
        main,
    );
    label(
        &root,
        &panel.model.summary,
        rect(20., 72., 440., 22.),
        14.,
        true,
        c.ink,
        main,
    );
    let mut buttons = vec![button(
        &root,
        "Refresh",
        rect(374., 15., 86., 30.),
        5,
        &panel.target,
        main,
    )];
    // 4-view display switcher + "Set default" / "Default ★" control.
    for (i, (view_kind, tag)) in [
        (trogdor::model::StatusBarView::TokenBurn, 20isize),
        (trogdor::model::StatusBarView::Resets, 21),
        (trogdor::model::StatusBarView::Maestro, 22),
        (trogdor::model::StatusBarView::Accounts, 23),
    ]
    .into_iter()
    .enumerate()
    {
        let is_selected = panel.active_view == view_kind;
        let is_default = panel.model.default_view == view_kind;
        let title = if is_default {
            format!("{} ★", view_kind.short_label())
        } else {
            view_kind.short_label().to_string()
        };
        let bx = 14. + i as f64 * 86.;
        buttons.push(button(
            &root,
            &title,
            rect(bx, 96., 82., 26.),
            tag,
            &panel.target,
            main,
        ));
        if is_selected {
            let underline = view(
                rect(bx + 6., 123., 70., 2.5),
                Some(Paint::Surface(c.accent, 1.25)),
                main,
            );
            unsafe {
                root.addSubview(&underline);
            }
        }
    }
    let is_current_default = panel.active_view == panel.model.default_view;
    let default_btn = button(
        &root,
        if is_current_default {
            "Default ★"
        } else {
            "Set default"
        },
        rect(362., 96., 104., 26.),
        24,
        &panel.target,
        main,
    );
    default_btn.setEnabled(!is_current_default);
    buttons.push(default_btn);

    let scroll_y = if panel.active_view == trogdor::model::StatusBarView::TokenBurn {
        label(
            &root,
            &panel.model.next_label,
            rect(20., 130., 440., 16.),
            10.,
            true,
            c.muted,
            main,
        );
        let next_lines = panel.model.next.lines().count().clamp(1, 3) as f64;
        let next_h = if next_lines <= 1. {
            18.
        } else if next_lines <= 2. {
            34.
        } else {
            50.
        };
        label(
            &root,
            &panel.model.next,
            rect(20., 147., 440., next_h),
            12.,
            false,
            c.ink,
            main,
        );
        147. + next_h + 6.
    } else {
        130.
    };
    let mut button_keys = BTreeMap::new();
    let paged = matches!(
        panel.active_view,
        trogdor::model::StatusBarView::TokenBurn | trogdor::model::StatusBarView::Accounts
    ) && panel.model.accounts.len() > PAGE_SIZE;
    let footer_h = if paged { 90. } else { 54. };
    let scroll_h = (panel.height - scroll_y - footer_h).max(40.);
    let scroll =
        unsafe { NSScrollView::initWithFrame(main.alloc(), rect(12., scroll_y, 456., scroll_h)) };
    unsafe {
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(false);
        scroll.setDrawsBackground(false);
    }
    let document = view(rect(0., 0., 438., 0.), None, main);
    let mut y = 6.;
    match panel.active_view {
        trogdor::model::StatusBarView::TokenBurn => {
            if panel.page == 0 && !panel.model.accounts.is_empty() {
                let burn = &panel.model.burn_breakdown;
                let acct_rows = burn.accounts.len().min(6);
                let burn_height = 108.
                    + if burn.providers.is_empty() { 0. } else { 22. }
                    + if acct_rows == 0 {
                        26.
                    } else {
                        20. + acct_rows as f64 * 24.
                    };
                let burn_card = view(
                    rect(6., y, 424., burn_height),
                    Some(Paint::Card {
                        fill: c.surface,
                        border: c.border_subtle,
                        radius: 10.,
                        rail: None,
                    }),
                    main,
                );
                label(
                    &burn_card,
                    "AGGREGATE TOKEN BURN",
                    rect(12., 10., 230., 15.),
                    10.,
                    true,
                    c.muted,
                    main,
                );
                label_right(
                    &burn_card,
                    &burn.status_pill,
                    rect(246., 10., 166., 15.),
                    10.,
                    true,
                    if burn.mode == crate::projections::BurnAttributionMode::LivePace {
                        c.accent
                    } else {
                        c.muted
                    },
                    main,
                );
                label(
                    &burn_card,
                    &burn.headline,
                    rect(12., 26., 400., 24.),
                    17.,
                    true,
                    c.ink,
                    main,
                );
                label(
                    &burn_card,
                    &burn.provider_heading,
                    rect(12., 54., 400., 15.),
                    10.,
                    true,
                    c.muted,
                    main,
                );
                let segs: Vec<(Color, f64)> = burn
                    .providers
                    .iter()
                    .map(|p| (appearance::provider_colors(&p.provider, c).accent, p.share))
                    .collect();
                let prov_desc = if burn.providers.is_empty() {
                    "No provider token burn observed".into()
                } else {
                    burn.providers
                        .iter()
                        .map(|p| format!("{} {:.0}%", p.label, p.share * 100.))
                        .collect::<Vec<_>>()
                        .join(" · ")
                };
                graphic(
                    &burn_card,
                    rect(12., 72., 400., 10.),
                    Paint::StackedBar {
                        segments: segs,
                        track: c.raised,
                        line: c.line,
                    },
                    &prov_desc,
                    main,
                );
                let mut by = 88.;
                if !burn.providers.is_empty() {
                    let shown = burn.providers.len().min(4);
                    let col_w = 400. / shown as f64;
                    for (i, p) in burn.providers.iter().take(shown).enumerate() {
                        let pc = appearance::provider_colors(&p.provider, c).accent;
                        let px = 12. + i as f64 * col_w;
                        let dot = view(
                            rect(px, by + 3., 8., 8.),
                            Some(Paint::Surface(pc, 2.5)),
                            main,
                        );
                        unsafe {
                            burn_card.addSubview(&dot);
                        }
                        label(
                            &burn_card,
                            &format!("{} {:.0}%", p.label, p.share * 100.),
                            rect(px + 12., by, (col_w - 14.).max(20.), 16.),
                            10.,
                            false,
                            c.ink,
                            main,
                        );
                    }
                    by += 22.;
                }
                label(
                    &burn_card,
                    &burn.account_heading,
                    rect(12., by, 400., 15.),
                    10.,
                    true,
                    c.muted,
                    main,
                );
                by += 18.;
                if burn.accounts.is_empty() {
                    label(
                        &burn_card,
                        "No token burn recorded across monitored accounts yet.",
                        rect(12., by, 400., 18.),
                        11.,
                        false,
                        c.muted,
                        main,
                    );
                } else {
                    for row in burn.accounts.iter().take(6) {
                        let pc = appearance::provider_colors(&row.provider, c).accent;
                        let dot = view(
                            rect(12., by + 6., 7., 7.),
                            Some(Paint::Surface(if row.live { pc } else { c.muted }, 3.5)),
                            main,
                        );
                        unsafe {
                            burn_card.addSubview(&dot);
                        }
                        label(
                            &burn_card,
                            &appearance::compact(&row.label, 18),
                            rect(24., by + 1., 122., 18.),
                            11.,
                            row.live,
                            c.ink,
                            main,
                        );
                        graphic(
                            &burn_card,
                            rect(150., by + 6., 162., 7.),
                            Paint::RankBar {
                                ink: pc,
                                track: c.raised,
                                line: c.line,
                                ratio: Some(row.bar_ratio),
                            },
                            &format!(
                                "{} ({}) · {} ({:.0}%)",
                                row.label,
                                appearance::provider_name(&row.provider),
                                row.rate_label,
                                row.share * 100.
                            ),
                            main,
                        );
                        label_right(
                            &burn_card,
                            &format!("{} · {:.0}%", row.rate_label, row.share * 100.),
                            rect(316., by + 1., 96., 18.),
                            10.,
                            row.live,
                            if row.live { c.ink } else { c.muted },
                            main,
                        );
                        by += 24.;
                    }
                }
                unsafe {
                    document.addSubview(&burn_card);
                }
                y += burn_height + 10.;
            }
            for (index, a) in panel
                .model
                .accounts
                .iter()
                .enumerate()
                .take(end)
                .skip(start)
            {
                let colors = appearance::provider_colors(&a.provider, c);
                let rows = a.gauges.len().min(4).div_ceil(2);
                let height = 196. + rows as f64 * 58.;
                let card = view(
                    rect(6., y, 424., height),
                    Some(Paint::Card {
                        fill: colors.surface,
                        border: colors.border_subtle,
                        radius: 10.,
                        rail: Some(colors.accent),
                    }),
                    main,
                );
                label(
                    &card,
                    &a.name,
                    rect(12., 10., 340., 23.),
                    15.,
                    true,
                    colors.ink,
                    main,
                );
                label(
                    &card,
                    &format!(
                        "{} · {}{}{}",
                        appearance::provider_name(&a.provider),
                        a.owner,
                        if a.burning {
                            format!(" · BURNING {}", a.live_rate)
                        } else if a.active {
                            " · ACTIVE".into()
                        } else {
                            String::new()
                        },
                        if a.shared_login {
                            " · SHARED LOGIN"
                        } else {
                            ""
                        }
                    ),
                    rect(12., 34., 400., 18.),
                    11.,
                    true,
                    colors.accent,
                    main,
                );
                label(
                    &card,
                    &a.headline,
                    rect(12., 56., 400., 25.),
                    18.,
                    true,
                    colors.ink,
                    main,
                );
                label(
                    &card,
                    &a.detail,
                    rect(12., 82., 400., 18.),
                    12.,
                    false,
                    colors.muted,
                    main,
                );
                let values: Vec<_> = a
                    .history
                    .iter()
                    .rev()
                    .take(60)
                    .copied()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .map(|n| if n.is_finite() && n >= 0. { n } else { 0. })
                    .collect();
                let peak = values.iter().copied().fold(0., f64::max);
                let description = if a.history_known {
                    format!("{} · peak {peak:.2}", a.history_label)
                } else {
                    format!("{} · no data to plot", a.history_label)
                };
                graphic(
                    &card,
                    rect(12., 106., 400., 28.),
                    Paint::Bars {
                        ink: colors.accent,
                        line: colors.line,
                        values,
                        known: a.history_known,
                    },
                    &description,
                    main,
                );
                label(
                    &card,
                    &description,
                    rect(12., 135., 400., 16.),
                    10.,
                    false,
                    colors.muted,
                    main,
                );
                for (i, g) in a.gauges.iter().take(4).enumerate() {
                    let x = 12. + (i % 2) as f64 * 204.;
                    let gy = 156. + (i / 2) as f64 * 58.;
                    label(
                        &card,
                        &g.label,
                        rect(x, gy, 196., 15.),
                        10.,
                        true,
                        colors.muted,
                        main,
                    );
                    label(
                        &card,
                        &g.value,
                        rect(x, gy + 16., 196., 19.),
                        13.,
                        true,
                        if g.fresh { colors.ink } else { colors.muted },
                        main,
                    );
                    let valid_pct = g.percent.and_then(super::valid_percent);
                    graphic(
                        &card,
                        rect(x, gy + 37., 196., 7.),
                        Paint::Gauge {
                            ink: match valid_pct {
                                Some(u) if g.fresh => appearance::semantic_quota_color(
                                    u as f32,
                                    colors.accent,
                                    colors,
                                ),
                                _ => colors.muted,
                            },
                            line: colors.line,
                            percent: valid_pct,
                        },
                        &format!("{}: {} · {}", g.label, g.value, g.note),
                        main,
                    );
                    // Always distinguish stale/unknown graph values without relying on hover or color.
                    label(
                        &card,
                        if g.percent.is_none() {
                            if g.value == "No key cap" {
                                if g.fresh {
                                    "Uncapped"
                                } else {
                                    "Last known · uncapped"
                                }
                            } else {
                                "No reported capacity"
                            }
                        } else if a.provider == "openrouter" {
                            if g.fresh {
                                "Spent share · current"
                            } else {
                                "Spent share · last known"
                            }
                        } else if g.fresh {
                            "Current"
                        } else {
                            "Last known · refresh needed"
                        },
                        rect(x, gy + 45., 196., 14.),
                        10.,
                        false,
                        colors.muted,
                        main,
                    );
                }
                let title = if a.gauges.len() > 4 {
                    format!("Open account · {} more limits", a.gauges.len() - 4)
                } else {
                    "Open account details".into()
                };
                let tag = 100 + index as isize;
                button_keys.insert(tag, a.key.clone());
                buttons.push(button(
                    &card,
                    &title,
                    rect(10., height - 33., 404., 25.),
                    tag,
                    &panel.target,
                    main,
                ));
                unsafe {
                    document.addSubview(&card);
                }
                y += height + 10.;
            }
            if panel.model.accounts.is_empty() {
                label(
                    &document,
                    "No monitored accounts yet. Open Accounts to connect one.",
                    rect(12., y, 410., 60.),
                    14.,
                    false,
                    c.muted,
                    main,
                );
                y += 76.;
            }
            for e in &panel.model.sections {
                let mut lines = vec![];
                section_lines(e, 0, &mut lines);
                for (line, bold) in lines {
                    label(
                        &document,
                        &line,
                        rect(12., y, 412., 36.),
                        12.,
                        bold,
                        if bold { c.accent } else { c.muted },
                        main,
                    );
                    y += 38.;
                }
                y += 8.;
            }
        }
        trogdor::model::StatusBarView::Resets => {
            let r = &panel.model.resets;
            let kpi_card = view(
                rect(6., y, 424., 74.),
                Some(Paint::Card {
                    fill: c.surface,
                    border: c.border_subtle,
                    radius: 10.,
                    rail: None,
                }),
                main,
            );
            label(
                &kpi_card,
                "RESET TRACKER & PREDICTOR",
                rect(12., 10., 260., 15.),
                10.,
                true,
                c.muted,
                main,
            );
            buttons.push(button(
                &kpi_card,
                "Open Resets →",
                rect(306., 6., 108., 24.),
                8,
                &panel.target,
                main,
            ));
            for (i, (lbl, val, col)) in [
                (
                    "Imminent <=12h",
                    r.imminent_count.to_string(),
                    if r.imminent_count > 0 {
                        c.warning
                    } else {
                        c.ink
                    },
                ),
                (
                    "Banked credits",
                    r.banked_credits.to_string(),
                    if r.banked_credits > 0 {
                        c.positive
                    } else {
                        c.ink
                    },
                ),
                (
                    "Harvest ready",
                    r.harvest_candidates.to_string(),
                    if r.harvest_candidates > 0 {
                        c.accent
                    } else {
                        c.ink
                    },
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let x = 12. + i as f64 * 136.;
                label(
                    &kpi_card,
                    &val,
                    rect(x, 30., 128., 22.),
                    16.,
                    true,
                    col,
                    main,
                );
                label(
                    &kpi_card,
                    lbl,
                    rect(x, 52., 128., 15.),
                    10.,
                    false,
                    c.muted,
                    main,
                );
            }
            unsafe {
                document.addSubview(&kpi_card);
            }
            y += 84.;

            if !r.global_waves.is_empty() {
                let wave_h = 34. + r.global_waves.len() as f64 * 34.;
                let wave_card = view(
                    rect(6., y, 424., wave_h),
                    Some(Paint::Card {
                        fill: c.surface,
                        border: c.border_subtle,
                        radius: 10.,
                        rail: None,
                    }),
                    main,
                );
                label(
                    &wave_card,
                    "GLOBAL PROVIDER RESET WAVES (24H / 48H)",
                    rect(12., 10., 400., 15.),
                    10.,
                    true,
                    c.muted,
                    main,
                );
                let mut wy = 30.;
                for w in &r.global_waves {
                    let pc = appearance::provider_colors(&w.provider, c).accent;
                    let dot = view(
                        rect(12., wy + 5., 7., 7.),
                        Some(Paint::Surface(pc, 3.5)),
                        main,
                    );
                    unsafe {
                        wave_card.addSubview(&dot);
                    }
                    label(
                        &wave_card,
                        &format!(
                            "{} · {}",
                            appearance::compact(&w.name, 14),
                            appearance::compact(&w.trend, 16)
                        ),
                        rect(24., wy, 150., 16.),
                        11.,
                        true,
                        c.ink,
                        main,
                    );
                    graphic(
                        &wave_card,
                        rect(178., wy + 5., 120., 7.),
                        Paint::RankBar {
                            ink: pc,
                            track: c.raised,
                            line: c.line,
                            ratio: Some((w.prob_48h / 100.0).clamp(0.0, 1.0)),
                        },
                        &format!(
                            "{}: {:.0}% 24h / {:.0}% 48h",
                            w.name, w.prob_24h, w.prob_48h
                        ),
                        main,
                    );
                    label_right(
                        &wave_card,
                        &format!("{:.0}% / {:.0}%", w.prob_24h, w.prob_48h),
                        rect(302., wy, 110., 16.),
                        10.,
                        true,
                        c.ink,
                        main,
                    );
                    label(
                        &wave_card,
                        &w.next_window,
                        rect(24., wy + 16., 388., 14.),
                        10.,
                        false,
                        c.muted,
                        main,
                    );
                    wy += 34.;
                }
                unsafe {
                    document.addSubview(&wave_card);
                }
                y += wave_h + 10.;
            }

            if r.personal.is_empty() {
                label(
                    &document,
                    "No connected accounts with quota reset windows yet.",
                    rect(12., y, 410., 40.),
                    13.,
                    false,
                    c.muted,
                    main,
                );
                y += 48.;
            } else {
                for (i, item) in r.personal.iter().enumerate() {
                    let pc = appearance::provider_colors(&item.provider, c);
                    let card_h = 104.;
                    let card = view(
                        rect(6., y, 424., card_h),
                        Some(Paint::Card {
                            fill: pc.surface,
                            border: pc.border_subtle,
                            radius: 10.,
                            rail: Some(pc.accent),
                        }),
                        main,
                    );
                    label(
                        &card,
                        &appearance::compact(&item.label, 28),
                        rect(12., 10., 264., 19.),
                        13.,
                        true,
                        pc.ink,
                        main,
                    );
                    label_right(
                        &card,
                        &item.countdown,
                        rect(280., 10., 132., 18.),
                        12.,
                        true,
                        pc.accent,
                        main,
                    );
                    let mut tags = vec![appearance::provider_name(&item.provider).to_string()];
                    if item.is_active_default {
                        tags.push("Active default".into());
                    }
                    if let Some(h) = &item.harvest_tag {
                        tags.push(h.clone());
                    }
                    if item.banked_credits > 0 {
                        tags.push(format!("{} banked", item.banked_credits));
                    }
                    label(
                        &card,
                        &tags.join(" · "),
                        rect(12., 30., 400., 15.),
                        10.,
                        true,
                        pc.muted,
                        main,
                    );
                    let valid_used = item.primary_used_pct.and_then(super::valid_percent);
                    let rem_pct = valid_used.map(|u| (100.0 - u).clamp(0.0, 100.0));
                    graphic(
                        &card,
                        rect(12., 50., 400., 8.),
                        Paint::Gauge {
                            ink: match valid_used {
                                Some(u) if item.fresh => {
                                    appearance::semantic_quota_color(u as f32, pc.accent, pc)
                                }
                                _ => pc.muted,
                            },
                            line: pc.line,
                            percent: rem_pct,
                        },
                        &item.reset_detail,
                        main,
                    );
                    label(
                        &card,
                        &item.reset_detail,
                        rect(12., 62., 300., 15.),
                        10.,
                        false,
                        pc.muted,
                        main,
                    );
                    let tag = 10_000 + i as isize;
                    button_keys.insert(tag, item.key.clone());
                    buttons.push(button(
                        &card,
                        "Inspect",
                        rect(334., 74., 78., 23.),
                        tag,
                        &panel.target,
                        main,
                    ));
                    unsafe {
                        document.addSubview(&card);
                    }
                    y += card_h + 8.;
                }
            }
        }
        trogdor::model::StatusBarView::Maestro => {
            let m = &panel.model.maestro;
            let kpi_card = view(
                rect(6., y, 424., 90.),
                Some(Paint::Card {
                    fill: c.surface,
                    border: c.border_subtle,
                    radius: 10.,
                    rail: Some(if m.connected { c.positive } else { c.warning }),
                }),
                main,
            );
            label(
                &kpi_card,
                &format!(
                    "MAESTRO FLEET · {} · Auto-switch {}",
                    m.connection_label,
                    if m.auto_switch { "On" } else { "Off" }
                ),
                rect(12., 10., 290., 15.),
                10.,
                true,
                if m.connected { c.positive } else { c.warning },
                main,
            );
            buttons.push(button(
                &kpi_card,
                "Open Maestro →",
                rect(304., 6., 110., 24.),
                9,
                &panel.target,
                main,
            ));
            for (i, (lbl, val, col)) in [
                ("Configured", m.total_configured.to_string(), c.ink),
                (
                    "Running",
                    m.running_count.to_string(),
                    if m.running_count > 0 {
                        c.positive
                    } else {
                        c.ink
                    },
                ),
                (
                    "Near limit",
                    m.near_limit_count.to_string(),
                    if m.near_limit_count > 0 {
                        c.warning
                    } else {
                        c.ink
                    },
                ),
                (
                    "Queued / Done",
                    format!("{} / {}", m.queued_switches, m.completed_switches),
                    if m.queued_switches > 0 {
                        c.accent
                    } else {
                        c.ink
                    },
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let x = 12. + i as f64 * 101.;
                label(
                    &kpi_card,
                    &val,
                    rect(x, 38., 96., 22.),
                    15.,
                    true,
                    col,
                    main,
                );
                label(
                    &kpi_card,
                    lbl,
                    rect(x, 62., 96., 15.),
                    10.,
                    false,
                    c.muted,
                    main,
                );
            }
            unsafe {
                document.addSubview(&kpi_card);
            }
            y += 100.;

            if m.agents.is_empty() {
                label(
                    &document,
                    "No Maestro agents discovered yet. Open Maestro to connect shims or refresh.",
                    rect(12., y, 410., 46.),
                    12.,
                    false,
                    c.muted,
                    main,
                );
                y += 54.;
            } else {
                for agent in &m.agents {
                    let pc = appearance::provider_colors(&agent.provider, c);
                    let has_queue = agent.queued_summary.is_some();
                    let card_h = if has_queue { 114. } else { 96. };
                    let status_col = if has_queue {
                        c.warning
                    } else if agent.running {
                        c.positive
                    } else {
                        pc.muted
                    };
                    let card = view(
                        rect(6., y, 424., card_h),
                        Some(Paint::Card {
                            fill: pc.surface,
                            border: pc.border_subtle,
                            radius: 10.,
                            rail: Some(pc.accent),
                        }),
                        main,
                    );
                    let name_line = match &agent.group {
                        Some(g) => format!(
                            "{} · {}",
                            appearance::compact(&agent.name, 24),
                            appearance::compact(g, 14)
                        ),
                        None => appearance::compact(&agent.name, 34),
                    };
                    label(
                        &card,
                        &name_line,
                        rect(12., 10., 296., 19.),
                        13.,
                        true,
                        pc.ink,
                        main,
                    );
                    label_right(
                        &card,
                        &agent.status_label,
                        rect(310., 11., 102., 16.),
                        10.,
                        true,
                        status_col,
                        main,
                    );
                    label(
                        &card,
                        &format!(
                            "{} → {}{}",
                            appearance::provider_name(&agent.provider),
                            appearance::compact(&agent.bound_account, 24),
                            if agent.shared_login {
                                " · Shared login"
                            } else {
                                ""
                            }
                        ),
                        rect(12., 30., 400., 16.),
                        11.,
                        true,
                        pc.accent,
                        main,
                    );
                    let valid_used = agent.quota_pct.and_then(super::valid_percent);
                    let rem_pct = valid_used.map(|u| (100.0 - u).clamp(0.0, 100.0));
                    graphic(
                        &card,
                        rect(12., 50., 250., 8.),
                        Paint::Gauge {
                            ink: match valid_used {
                                Some(u) if agent.quota_fresh => {
                                    appearance::semantic_quota_color(u as f32, pc.accent, pc)
                                }
                                _ => pc.muted,
                            },
                            line: pc.line,
                            percent: rem_pct,
                        },
                        &agent.quota_label,
                        main,
                    );
                    label_right(
                        &card,
                        &appearance::compact(&agent.quota_label, 24),
                        rect(266., 46., 146., 16.),
                        10.,
                        agent.quota_fresh,
                        if agent.quota_fresh { pc.ink } else { pc.muted },
                        main,
                    );
                    label(
                        &card,
                        &agent.turns_summary,
                        rect(12., 66., 400., 16.),
                        10.,
                        false,
                        pc.muted,
                        main,
                    );
                    if let Some(q) = &agent.queued_summary {
                        label(
                            &card,
                            q,
                            rect(12., 86., 400., 16.),
                            10.,
                            true,
                            c.warning,
                            main,
                        );
                    }
                    unsafe {
                        document.addSubview(&card);
                    }
                    y += card_h + 8.;
                }
            }
        }
        trogdor::model::StatusBarView::Accounts => {
            for (index, a) in panel
                .model
                .accounts
                .iter()
                .enumerate()
                .take(end)
                .skip(start)
            {
                let colors = appearance::provider_colors(&a.provider, c);
                let card_h = 108.;
                let card = view(
                    rect(6., y, 424., card_h),
                    Some(Paint::Card {
                        fill: colors.surface,
                        border: colors.border_subtle,
                        radius: 10.,
                        rail: Some(colors.accent),
                    }),
                    main,
                );
                label(
                    &card,
                    &appearance::compact(&a.name, 28),
                    rect(12., 10., 280., 19.),
                    13.,
                    true,
                    colors.ink,
                    main,
                );
                let role_lbl = if a.burning {
                    format!("BURNING {}", a.live_rate)
                } else if a.active {
                    "ACTIVE".into()
                } else {
                    "STANDBY".into()
                };
                label_right(
                    &card,
                    &role_lbl,
                    rect(296., 11., 116., 16.),
                    10.,
                    true,
                    if a.burning || a.active {
                        c.positive
                    } else {
                        colors.muted
                    },
                    main,
                );
                label(
                    &card,
                    &format!(
                        "{} · {}{}",
                        appearance::provider_name(&a.provider),
                        a.owner,
                        if a.shared_login {
                            " · Shared login"
                        } else {
                            ""
                        }
                    ),
                    rect(12., 30., 400., 15.),
                    10.,
                    true,
                    if a.shared_login {
                        c.warning
                    } else {
                        colors.accent
                    },
                    main,
                );
                label(
                    &card,
                    &appearance::compact(&a.quota_summary, 42),
                    rect(12., 48., 280., 17.),
                    12.,
                    true,
                    if a.quota_fresh {
                        colors.ink
                    } else {
                        colors.muted
                    },
                    main,
                );
                let valid_used = a.primary_used_pct.and_then(super::valid_percent);
                let rem_pct = valid_used.map(|u| (100.0 - u).clamp(0.0, 100.0));
                graphic(
                    &card,
                    rect(12., 68., 294., 8.),
                    Paint::Gauge {
                        ink: match valid_used {
                            Some(u) if a.quota_fresh => {
                                appearance::semantic_quota_color(u as f32, colors.accent, colors)
                            }
                            _ => colors.muted,
                        },
                        line: colors.line,
                        percent: rem_pct,
                    },
                    &a.quota_summary,
                    main,
                );
                label(
                    &card,
                    &appearance::compact(&a.reset_summary, 42),
                    rect(12., 81., 294., 15.),
                    10.,
                    false,
                    colors.muted,
                    main,
                );
                let tag = 100 + index as isize;
                button_keys.insert(tag, a.key.clone());
                buttons.push(button(
                    &card,
                    "Details",
                    rect(322., 72., 90., 25.),
                    tag,
                    &panel.target,
                    main,
                ));
                unsafe {
                    document.addSubview(&card);
                }
                y += card_h + 8.;
            }
            if panel.model.accounts.is_empty() {
                label(
                    &document,
                    "No monitored accounts yet. Open Accounts to connect one.",
                    rect(12., y, 410., 60.),
                    14.,
                    false,
                    c.muted,
                    main,
                );
                y += 76.;
            }
        }
    }
    unsafe {
        document.setFrameSize(NSSize::new(438., y.max(1.)));
        scroll.setDocumentView(Some(&document));
        root.addSubview(&scroll);
        let clip = scroll.contentView();
        clip.scrollToPoint(NSPoint::new(
            0.,
            if preserve {
                old_scroll.min((y - clip.bounds().size.height).max(0.))
            } else {
                0.
            },
        ));
        scroll.reflectScrolledClipView(&clip);
    }
    if paged {
        let previous = button(
            &root,
            "Previous",
            rect(16., panel.height - 84., 90., 30.),
            6,
            &panel.target,
            main,
        );
        let next = button(
            &root,
            "Next",
            rect(374., panel.height - 84., 90., 30.),
            7,
            &panel.target,
            main,
        );
        previous.setEnabled(panel.page > 0);
        next.setEnabled(end < panel.model.accounts.len());
        buttons.extend([previous, next]);
        label(
            &root,
            &format!(
                "Accounts {}–{} of {}",
                if end == 0 { 0 } else { start + 1 },
                end,
                panel.model.accounts.len()
            ),
            rect(130., panel.height - 78., 240., 22.),
            12.,
            false,
            c.muted,
            main,
        );
    }
    for (i, (title, tag)) in [
        ("Accounts", 1),
        ("Resets", 8),
        ("Maestro", 9),
        ("Policies", 2),
        ("Settings", 4),
    ]
    .into_iter()
    .enumerate()
    {
        buttons.push(button(
            &root,
            title,
            rect(14. + i as f64 * 91., panel.height - 44., 87., 30.),
            tag,
            &panel.target,
            main,
        ));
    }
    unsafe {
        panel.controller.setView(&root);
        panel
            .popover
            .setContentSize(NSSize::new(WIDTH, panel.height));
    }
    if let Some(focus) = focus {
        let tag = match focus {
            Focus::Button(tag) => Some(tag),
            Focus::Account(key) => button_keys
                .iter()
                .find_map(|(&t, k)| (*k == key).then_some(t))
                .or_else(|| {
                    panel
                        .model
                        .accounts
                        .iter()
                        .position(|a| a.key == key)
                        .map(|i| 100 + i as isize)
                }),
        };
        if let Some(b) = buttons.iter().find(|b| Some(unsafe { b.tag() }) == tag)
            && let Some(window) = root.window()
        {
            window.makeFirstResponder(Some(b));
        }
    }
    let old_root = std::mem::replace(&mut panel.root, root);
    let old_scroll = std::mem::replace(&mut panel.scroll, scroll);
    let old_buttons = std::mem::replace(&mut panel.buttons, buttons);
    panel.button_keys = button_keys;
    drop(old_buttons);
    drop(old_scroll);
    drop(old_root);
}
extern "C" fn clicked(_: *mut AnyObject, _: Sel, sender: *mut AnyObject) {
    if sender.is_null() {
        return;
    }
    let address = sender as usize;
    let _ = std::panic::catch_unwind(|| {
        let sender = address as *mut AnyObject;
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let tag: isize = unsafe { msg_send![sender, tag] };
        PANEL.with(|state| {
            let Ok(mut state) = state.try_borrow_mut() else {
                return;
            };
            let Some(panel) = state.as_mut() else {
                return;
            };
            if tag == 0 {
                // The status button itself toggles the anchored popover.
                unsafe {
                    if panel.popover.isShown() {
                        panel.popover.close();
                    } else if let Some(b) = panel.item.button(main) {
                        panel.active_view = panel.model.default_view;
                        panel.page = 0;
                        panel.height = b
                            .window()
                            .and_then(|w| w.screen())
                            .or_else(|| NSScreen::mainScreen(main))
                            .map_or(720., |s| {
                                (s.visibleFrame().size.height - 60.).clamp(360., 720.)
                            });
                        rebuild(panel, main, false);
                        panel.popover.showRelativeToRect_ofView_preferredEdge(
                            b.bounds(),
                            &b,
                            NSRectEdge::MinY,
                        );
                    }
                }
                return;
            }
            if (20..=23).contains(&tag) {
                panel.active_view = match tag {
                    21 => trogdor::model::StatusBarView::Resets,
                    22 => trogdor::model::StatusBarView::Maestro,
                    23 => trogdor::model::StatusBarView::Accounts,
                    _ => trogdor::model::StatusBarView::TokenBurn,
                };
                panel.page = 0;
                rebuild(panel, main, false);
                return;
            }
            if tag == 24 {
                let chosen = panel.active_view;
                panel.model.default_view = chosen;
                panel.last_default_view = chosen;
                rebuild(panel, main, true);
                push_action(Action::SetStatusBarDefault(chosen));
                return;
            }
            if tag == 6 || tag == 7 {
                if tag == 6 {
                    panel.page = panel.page.saturating_sub(1);
                } else {
                    panel.page += 1;
                }
                rebuild(panel, main, false);
                return;
            }
            let action = match tag {
                1 => Some(Action::Accounts),
                2 => Some(Action::Routing),
                3 => Some(Action::Handoffs),
                4 => Some(Action::Settings),
                5 => Some(Action::Refresh),
                8 => Some(Action::Resets),
                9 => Some(Action::Maestro),
                n if n >= 100 => panel
                    .button_keys
                    .get(&n)
                    .cloned()
                    .or_else(|| {
                        panel
                            .model
                            .accounts
                            .get((n - 100) as usize)
                            .map(|a| a.key.clone())
                    })
                    .map(Action::Account),
                _ => None,
            };
            if let Some(action) = action {
                if !matches!(action, Action::Refresh | Action::SetStatusBarDefault(_)) {
                    unsafe {
                        panel.popover.close();
                    }
                }
                push_action(action);
            }
        });
    });
}
fn target() -> Retained<AnyObject> {
    static CLASS: OnceLock<&AnyClass> = OnceLock::new();
    let class = CLASS.get_or_init(|| {
        let mut c = ClassBuilder::new("TrogdorStatusPanelActions", NSObject::class())
            .expect("unique status action class");
        unsafe {
            c.add_method(
                sel!(trogdorSelect:),
                clicked as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
        }
        c.register()
    });
    unsafe { msg_send_id![*class, new] }
}
pub(super) fn disable() {
    if MainThreadMarker::new().is_some() {
        PANEL.with(|state| {
            state.borrow_mut().take();
        });
    }
}
pub(super) fn update(enabled: bool, model: &Dashboard, hidden: bool) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    PANEL.with(|state| {
        let mut state = state.borrow_mut();
        if !enabled {
            state.take();
            return;
        }
        if let Some(panel) = state.as_mut() {
            if panel.model != *model {
                // Keep page 0 pinned so live burn sorting never hides the Aggregate Burn card.
                let anchor = (panel.page > 0)
                    .then(|| {
                        panel
                            .model
                            .accounts
                            .get(panel.page * PAGE_SIZE)
                            .map(|a| a.key.clone())
                    })
                    .flatten();
                panel.pending_focus = focused_control(panel);
                let default_changed = panel.last_default_view != model.default_view;
                panel.model = model.clone();
                if default_changed {
                    panel.active_view = model.default_view;
                    panel.last_default_view = model.default_view;
                    panel.page = 0;
                } else if let Some(i) =
                    anchor.and_then(|k| model.accounts.iter().position(|a| a.key == k))
                {
                    panel.page = i / PAGE_SIZE;
                }
                if unsafe { panel.popover.isShown() } {
                    rebuild(panel, main, !default_changed);
                }
            }
            return;
        }
        unsafe {
            let target = target();
            let item = NSStatusBar::systemStatusBar().statusItemWithLength(28.);
            item.setVisible(!hidden);
            if let Some(b) = item.button(main) {
                b.setImage(Some(&dragon()));
                b.setTitle(&NSString::from_str(""));
                b.setToolTip(Some(&NSString::from_str(
                    "Trogdor · account graphs and routing status",
                )));
                b.setTag(0);
                b.setTarget(Some(&target));
                b.setAction(Some(sel!(trogdorSelect:)));
            }
            let popover = NSPopover::new(main);
            popover.setBehavior(NSPopoverBehavior::Transient);
            popover.setAnimates(false);
            let controller = NSViewController::new(main);
            popover.setContentViewController(Some(&controller));
            let height = NSScreen::mainScreen(main).map_or(720., |s| {
                (s.visibleFrame().size.height - 60.).clamp(360., 720.)
            });
            let mut panel = Panel {
                item,
                target,
                popover,
                controller,
                root: view(rect(0., 0., WIDTH, height), None, main),
                scroll: NSScrollView::new(main),
                buttons: vec![],
                button_keys: BTreeMap::new(),
                model: model.clone(),
                active_view: model.default_view,
                last_default_view: model.default_view,
                page: 0,
                height,
                pending_focus: None,
            };
            rebuild(&mut panel, main, false);
            *state = Some(panel);
        }
    });
}
pub(super) fn take_action() -> Option<Action> {
    ACTION.with(|a| a.borrow_mut().pop_front())
}
pub(super) fn activate() {
    if let Some(main) = MainThreadMarker::new() {
        unsafe {
            NSApplication::sharedApplication(main).activate();
        }
    }
}
fn capture(view: &NSView, path: &Path) {
    unsafe {
        view.layoutSubtreeIfNeeded();
        let bitmap = view
            .bitmapImageRepForCachingDisplayInRect(view.bounds())
            .expect("AppKit bitmap");
        view.cacheDisplayInRect_toBitmapImageRep(view.bounds(), &bitmap);
        let data = bitmap
            .representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
            .expect("PNG encoding");
        std::fs::write(path, data.bytes()).expect("capture path writable");
    }
}
pub(crate) fn verify(model: &Dashboard, path: &Path) {
    update(true, model, true);
    let main = MainThreadMarker::new().unwrap();
    let (root, settings, account) = PANEL.with(|state| {
        let state = state.borrow();
        let p = state.as_ref().unwrap();
        assert_eq!(
            unsafe { p.popover.behavior() },
            NSPopoverBehavior::Transient
        );
        let b = unsafe { p.item.button(main).unwrap() };
        assert!(unsafe { b.image().is_some() });
        assert!(unsafe { b.title().is_empty() });
        capture(&b, &path.with_extension("status-icon.png"));
        (
            p.root.clone(),
            p.buttons
                .iter()
                .find(|b| unsafe { b.tag() == 4 })
                .unwrap()
                .clone(),
            p.buttons
                .iter()
                .find(|b| unsafe { b.tag() >= 100 })
                .cloned(),
        )
    });
    capture(&root, &path.with_extension("menu.png"));
    if let Some(account) = account {
        let index = unsafe { account.tag() } as usize - 100;
        unsafe {
            account.performClick(None);
        }
        let mut reordered = model.clone();
        reordered.accounts.reverse();
        update(true, &reordered, true);
        assert_eq!(
            take_action(),
            Some(Action::Account(model.accounts[index].key.clone()))
        );
        update(true, model, true);
    }
    unsafe {
        settings.performClick(None);
    }
    assert_eq!(take_action(), Some(Action::Settings));
    // Exercise 4-tab view switching and "Set default" in the real AppKit popover.
    for (tab_tag, expected_view, suffix) in [
        (
            21isize,
            trogdor::model::StatusBarView::Resets,
            "menu-resets.png",
        ),
        (
            22isize,
            trogdor::model::StatusBarView::Maestro,
            "menu-maestro.png",
        ),
        (
            23isize,
            trogdor::model::StatusBarView::Accounts,
            "menu-accounts.png",
        ),
    ] {
        let tab_btn = PANEL.with(|state| {
            let state = state.borrow();
            let p = state.as_ref().unwrap();
            p.buttons
                .iter()
                .find(|b| unsafe { b.tag() == tab_tag })
                .unwrap()
                .clone()
        });
        unsafe {
            tab_btn.performClick(None);
        }
        PANEL.with(|state| {
            let state = state.borrow();
            let p = state.as_ref().unwrap();
            assert_eq!(p.active_view, expected_view);
            capture(&p.root, &path.with_extension(suffix));
        });
    }
    let set_default_btn = PANEL.with(|state| {
        let state = state.borrow();
        let p = state.as_ref().unwrap();
        p.buttons
            .iter()
            .find(|b| unsafe { b.tag() == 24 })
            .unwrap()
            .clone()
    });
    unsafe {
        set_default_btn.performClick(None);
    }
    assert_eq!(
        take_action(),
        Some(Action::SetStatusBarDefault(
            trogdor::model::StatusBarView::Accounts
        ))
    );
    // Switch back to TokenBurn for subsequent pagination & compact checks.
    let burn_btn = PANEL.with(|state| {
        let state = state.borrow();
        let p = state.as_ref().unwrap();
        p.buttons
            .iter()
            .find(|b| unsafe { b.tag() == 20 })
            .unwrap()
            .clone()
    });
    unsafe {
        burn_btn.performClick(None);
    }
    PANEL.with(|state| {
        let mut state = state.borrow_mut();
        let p = state.as_mut().unwrap();
        if model.accounts.len() > PAGE_SIZE {
            p.page = 1;
            rebuild(p, main, false);
            capture(&p.root, &path.with_extension("menu-page2.png"));
            assert!(
                p.buttons
                    .iter()
                    .any(|b| unsafe { b.tag() == 100 + PAGE_SIZE as isize })
            );
        }
        // Exercise native scroll retention through a live content rebuild.
        unsafe {
            p.scroll.contentView().scrollToPoint(NSPoint::new(0., 100.));
        }
        rebuild(p, main, true);
        assert!(unsafe { p.scroll.contentView().bounds().origin.y } > 0.);
    });
    PANEL.with(|state| {
        let mut state = state.borrow_mut();
        let p = state.as_mut().unwrap();
        // Real AppKit handling of unknown/hostile chart data, long labels and small screens.
        p.model = model.clone();
        p.page = 0;
        p.height = 360.;
        if let Some(a) = p.model.accounts.first_mut() {
            a.name = "Long account <script> $(not-a-command) ".repeat(40);
            a.history = vec![f64::NAN, f64::INFINITY, -3., 20.];
            a.gauges.iter_mut().for_each(|g| {
                g.percent = Some(f64::NAN);
                g.fresh = false;
            });
        }
        rebuild(p, main, false);
        capture(&p.root, &path.with_extension("menu-compact.png"));
        for child in unsafe { p.root.subviews() }.iter() {
            let frame = child.frame();
            assert!(
                frame.origin.x >= 0.
                    && frame.origin.y >= 0.
                    && frame.origin.x + frame.size.width <= WIDTH
                    && frame.origin.y + frame.size.height <= p.height
            );
        }
        p.model.accounts.clear();
        p.model.sections.clear();
        p.model.burn_breakdown.providers.clear();
        p.model.burn_breakdown.accounts.clear();
        p.model.summary = "No accounts connected".into();
        p.model.next = "Open Accounts to connect a provider.".into();
        p.height = 560.;
        rebuild(p, main, false);
        capture(&p.root, &path.with_extension("menu-empty.png"));
        assert!(p.buttons.iter().all(|b| unsafe { b.tag() < 100 }));
    });
    update(false, model, true);
    PANEL.with(|s| assert!(s.borrow().is_none()));
    PAINT.with(|s| assert!(s.borrow().is_empty()));
    println!(
        "Native visual menu: {} accounts; branded image; actual AppKit charts captured; account/Settings actions delivered; paging, stable identities, live-scroll retention and hostile/empty/compact states checked; popover/status item removed",
        model.accounts.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_queue_preserves_fifo_bursts_up_to_cap_without_dropping_set_default_or_refresh() {
        while take_action().is_some() {}
        push_action(Action::SetStatusBarDefault(
            trogdor::model::StatusBarView::Resets,
        ));
        push_action(Action::Refresh);
        push_action(Action::Settings);
        assert_eq!(
            take_action(),
            Some(Action::SetStatusBarDefault(
                trogdor::model::StatusBarView::Resets
            ))
        );
        assert_eq!(take_action(), Some(Action::Refresh));
        assert_eq!(take_action(), Some(Action::Settings));
        assert_eq!(take_action(), None);

        // Cap 16 bounds hostile click storms cleanly in FIFO order.
        for i in 0..24 {
            push_action(Action::Account(format!("acc-{i}")));
        }
        let mut drained = Vec::new();
        while let Some(a) = take_action() {
            drained.push(a);
        }
        assert_eq!(drained.len(), MAX_QUEUED_ACTIONS);
        assert_eq!(drained[0], Action::Account("acc-0".into()));
        assert_eq!(drained[15], Action::Account("acc-15".into()));
    }
}
