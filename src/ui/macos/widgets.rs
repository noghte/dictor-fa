use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSBezierPath, NSColor, NSDragOperation, NSDraggingDestination, NSDraggingInfo,
    NSEvent, NSFont, NSFontAttributeName, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSLineBreakMode, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSPasteboard, NSPasteboardTypeFileURL, NSStringDrawing,
    NSScrollView, NSTextAlignment, NSTextField, NSWritingDirection, NSTrackingArea, NSTrackingAreaOptions, NSURLNSPasteboardSupport,
    NSView, NSWindow,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSDictionary, NSObjectProtocol, NSRect, NSString, NSURL};

use crate::ui::theme::{Rgba, ThemeMode, ThemePalette};

pub type DropCallback = Box<dyn Fn(Result<PathBuf, String>)>;
pub type IndexCallback = Box<dyn Fn(usize)>;
pub type BoolCallback = Box<dyn Fn(bool)>;
pub type VoidCallback = Box<dyn Fn()>;
pub type SelectorCallback = Box<dyn Fn(&NSView, &NSEvent)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacButtonStyle {
    Primary,
    Secondary,
    Subtle,
    GhostDanger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacIconKind {
    Wave,
    Mic,
    ChevronDown,
    AudioFile,
    Copy,
    Save,
}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

/// Mirrors a left-to-right layout so that it reads right to left.
pub fn mirror_subviews(view: &NSView) {
    let width = view.bounds().size.width;
    for child in view.subviews() {
        let mut frame = child.frame();
        frame.origin.x = width - frame.origin.x - frame.size.width;
        child.setFrame(frame);
        if child.downcast_ref::<NSScrollView>().is_none() {
            mirror_subviews(&child);
        }
    }
}

pub fn ns_color(c: Rgba) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.r as f64, c.g as f64, c.b as f64, c.a as f64)
}

/// Определяет текущую светлую или тёмную тему macOS по `effectiveAppearance`.
pub fn detect_macos_theme(mtm: MainThreadMarker) -> ThemeMode {
    let app = NSApplication::sharedApplication(mtm);
    let appearance: Retained<AnyObject> = unsafe { msg_send![&*app, effectiveAppearance] };
    let name: Retained<NSString> = unsafe { msg_send![&*appearance, name] };
    if name.to_string().contains("Dark") {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    }
}

pub fn current_palette(mtm: MainThreadMarker) -> ThemePalette {
    ThemePalette::for_mode(detect_macos_theme(mtm))
}

pub fn style_window_chrome(window: &NSWindow, palette: &ThemePalette) {
    unsafe {
        let _: () = msg_send![window, setTitlebarAppearsTransparent: true];
    }
    window.setBackgroundColor(Some(&ns_color(palette.window_bg)));
}

fn mark_subtree_needs_display(view: &NSView) {
    view.setNeedsDisplay(true);
    let subviews = view.subviews();
    for sub in subviews {
        mark_subtree_needs_display(&sub);
    }
}

fn install_hover_tracking(view: &NSView) {
    let opts = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            CGRect::ZERO,
            opts,
            Some(view),
            None,
        )
    };
    view.addTrackingArea(&area);
}

fn clear_tracking_areas(view: &NSView) {
    let existing = view.trackingAreas();
    for area in existing {
        view.removeTrackingArea(&area);
    }
}

fn draw_aligned_text(
    text: &str,
    bounds: CGRect,
    font: &NSFont,
    color: &NSColor,
    align: NSTextAlignment,
    truncate: bool,
) {
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(align);
    para.setBaseWritingDirection(NSWritingDirection::RightToLeft);
    if truncate {
        para.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    }
    let keys = [
        unsafe { NSFontAttributeName },
        unsafe { NSForegroundColorAttributeName },
        unsafe { NSParagraphStyleAttributeName },
    ];
    let objs: [&AnyObject; 3] = [font, color, &*para];
    let attrs = NSDictionary::from_slices(&keys, &objs);
    let ns = NSString::from_str(text);
    let line_h = (font.pointSize() + 4.5).min(bounds.size.height);
    let text_rect = CGRect::new(
        CGPoint::new(bounds.origin.x + 2.0, bounds.origin.y + (bounds.size.height - line_h) * 0.5),
        CGSize::new((bounds.size.width - 4.0).max(4.0), line_h + 2.0),
    );
    unsafe {
        ns.drawInRect_withAttributes(text_rect, Some(&attrs));
    }
}

pub fn draw_mac_icon(kind: MacIconKind, cx: f64, cy: f64, size: f64, color: Rgba) {
    let s = size * 0.5;
    let col = ns_color(color);
    col.setFill();
    col.setStroke();
    match kind {
        MacIconKind::Wave => {
            for (dx, hh) in [(-4.5_f64, 4.0_f64), (-1.5, 7.5), (1.5, 5.5), (4.5, 3.5)] {
                let r = rect(cx + dx - 1.0, cy - hh, 2.0, hh * 2.0);
                let p = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 1.0, 1.0);
                p.fill();
            }
        }
        MacIconKind::Mic => {
            let cap = rect(cx - s * 0.34, cy - s * 0.80, s * 0.68, s * 1.05);
            let p = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(cap, s * 0.34, s * 0.34);
            p.setLineWidth(1.4);
            p.stroke();
            let stem = rect(cx - 0.7, cy + s * 0.36, 1.4, s * 0.48);
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(stem, 0.7, 0.7).fill();
            let base = rect(cx - s * 0.46, cy + s * 0.76, s * 0.92, 1.5);
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(base, 0.75, 0.75).fill();
        }
        MacIconKind::ChevronDown => {
            let path = NSBezierPath::bezierPath();
            path.moveToPoint(CGPoint::new(cx - s * 0.68, cy - s * 0.24));
            path.lineToPoint(CGPoint::new(cx, cy + s * 0.34));
            path.lineToPoint(CGPoint::new(cx + s * 0.68, cy - s * 0.24));
            path.setLineWidth(1.5);
            path.stroke();
        }
        MacIconKind::AudioFile => {
            let r = rect(cx - s * 0.68, cy - s * 0.82, s * 1.36, s * 1.64);
            let box_p = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 2.0, 2.0);
            box_p.setLineWidth(1.3);
            box_p.stroke();
            for (dx, hh) in [(-2.6_f64, 2.5_f64), (0.0, 4.2), (2.6, 2.5)] {
                let bar = rect(cx + dx - 0.75, cy - hh, 1.5, hh * 2.0);
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bar, 0.75, 0.75).fill();
            }
        }
        MacIconKind::Copy => {
            let back = rect(cx - s * 0.65, cy - s * 0.65, s * 0.9, s * 1.0);
            let front = rect(cx - s * 0.25, cy - s * 0.25, s * 0.9, s * 1.0);
            let p1 = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(back, 1.5, 1.5);
            p1.setLineWidth(1.3);
            p1.stroke();
            let p2 = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(front, 1.5, 1.5);
            p2.setLineWidth(1.3);
            p2.stroke();
        }
        MacIconKind::Save => {
            let arrow = NSBezierPath::bezierPath();
            arrow.moveToPoint(CGPoint::new(cx, cy - s * 0.75));
            arrow.lineToPoint(CGPoint::new(cx, cy + s * 0.35));
            arrow.moveToPoint(CGPoint::new(cx - s * 0.45, cy - s * 0.05));
            arrow.lineToPoint(CGPoint::new(cx, cy + s * 0.40));
            arrow.lineToPoint(CGPoint::new(cx + s * 0.45, cy - s * 0.05));
            arrow.moveToPoint(CGPoint::new(cx - s * 0.68, cy + s * 0.76));
            arrow.lineToPoint(CGPoint::new(cx + s * 0.68, cy + s * 0.76));
            arrow.setLineWidth(1.45);
            arrow.stroke();
        }
    }
}

pub struct DropViewIvars {
    on_drop: Option<DropCallback>,
    on_drag_hover: Option<Box<dyn Fn(bool)>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DropViewIvars]
    pub struct DictorDropView;

    unsafe impl NSObjectProtocol for DictorDropView {}

    unsafe impl NSDraggingDestination for DictorDropView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(
            &self,
            sender: &ProtocolObject<dyn NSDraggingInfo>,
        ) -> NSDragOperation {
            let pb = sender.draggingPasteboard();
            if extract_dropped_paths(&pb).is_empty() {
                NSDragOperation::None
            } else {
                if let Some(cb) = &self.ivars().on_drag_hover {
                    cb(true);
                }
                NSDragOperation::Copy
            }
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _sender: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            if let Some(cb) = &self.ivars().on_drag_hover {
                cb(false);
            }
        }

        #[unsafe(method(prepareForDragOperation:))]
        fn prepare_for_drag_operation(
            &self,
            _sender: &ProtocolObject<dyn NSDraggingInfo>,
        ) -> bool {
            true
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_for_drag_operation(
            &self,
            sender: &ProtocolObject<dyn NSDraggingInfo>,
        ) -> bool {
            if let Some(cb) = &self.ivars().on_drag_hover {
                cb(false);
            }
            if let Some(cb) = &self.ivars().on_drop {
                let pb = sender.draggingPasteboard();
                let paths = extract_dropped_paths(&pb);
                if paths.len() == 1 {
                    cb(Ok(paths.into_iter().next().unwrap()));
                    true
                } else {
                    cb(Err("فقط یک فایل صوتی بکشید.".into()));
                    false
                }
            } else {
                false
            }
        }
    }

    impl DictorDropView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidChangeEffectiveAppearance];
            }
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            if let Some(win) = self.window() {
                style_window_chrome(&win, &palette);
            }
            mark_subtree_needs_display(self);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            ns_color(palette.window_bg).setFill();
            NSBezierPath::fillRect(self.bounds());
        }
    }
);

impl DictorDropView {
    pub fn new(
        frame: CGRect,
        on_drop: Option<DropCallback>,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        Self::new_with_hover(frame, on_drop, None, mtm)
    }

    pub fn new_with_hover(
        frame: CGRect,
        on_drop: Option<DropCallback>,
        on_drag_hover: Option<Box<dyn Fn(bool)>>,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DropViewIvars {
            on_drop,
            on_drag_hover,
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        let types = NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]);
        view.registerForDraggedTypes(&types);
        view
    }
}

pub struct DropZoneViewIvars {
    drag_hover: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DropZoneViewIvars]
    pub struct DictorDropZoneView;

    unsafe impl NSObjectProtocol for DictorDropZoneView {}

    impl DictorDropZoneView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let hover = self.ivars().drag_hover.get();
            let b = self.bounds();
            let zone = rect(1.0, 1.0, (b.size.width - 2.0).max(1.0), (b.size.height - 2.0).max(1.0));
            let fill = if hover {
                ns_color(palette.accent_soft)
            } else {
                ns_color(palette.subtle_bg.with_alpha(0.5))
            };
            let stroke = if hover {
                ns_color(palette.accent)
            } else {
                ns_color(palette.border_strong)
            };
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(zone, 10.0, 10.0);
            fill.setFill();
            path.fill();
            let pattern: [CGFloat; 2] = [4.0, 4.0];
            unsafe { path.setLineDash_count_phase(pattern.as_ptr(), 2, 0.0) };
            path.setLineWidth(if hover { 1.6 } else { 1.2 });
            stroke.setStroke();
            path.stroke();

            draw_mac_icon(MacIconKind::AudioFile, b.size.width - 26.0, b.size.height * 0.5, 20.0, palette.accent);
        }
    }
);

impl DictorDropZoneView {
    pub fn new(frame: CGRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DropZoneViewIvars {
            drag_hover: Cell::new(false),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub fn set_drag_hover(&self, hover: bool) {
        self.ivars().drag_hover.set(hover);
        self.setNeedsDisplay(true);
    }
}

pub struct CardViewIvars {
    radius: f64,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CardViewIvars]
    pub struct DictorCardView;

    unsafe impl NSObjectProtocol for DictorCardView {}

    impl DictorCardView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let r = self.ivars().radius;
            let card_rect = rect(0.5, 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0));
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(card_rect, r, r);
            ns_color(palette.card_bg).setFill();
            path.fill();
            ns_color(palette.border).setStroke();
            path.setLineWidth(1.0);
            path.stroke();
        }
    }
);

impl DictorCardView {
    pub fn new(frame: CGRect, radius: f64, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(CardViewIvars { radius });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ()]
    pub struct DictorBadgeView;

    unsafe impl NSObjectProtocol for DictorBadgeView {}

    impl DictorBadgeView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, 9.0, 9.0);
            ns_color(palette.accent_soft).setFill();
            path.fill();
            draw_mac_icon(
                MacIconKind::Wave,
                b.size.width * 0.5,
                b.size.height * 0.5,
                16.0,
                palette.accent,
            );
        }
    }
);

impl DictorBadgeView {
    pub fn new(frame: CGRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ()]
    pub struct DictorTextBoxBgView;

    unsafe impl NSObjectProtocol for DictorTextBoxBgView {}

    impl DictorTextBoxBgView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let r = rect(0.5, 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0));
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 8.0, 8.0);
            ns_color(palette.subtle_bg).setFill();
            path.fill();
            ns_color(palette.border).setStroke();
            path.setLineWidth(1.0);
            path.stroke();
        }
    }
);

impl DictorTextBoxBgView {
    pub fn new(frame: CGRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

pub struct ButtonViewIvars {
    title: RefCell<String>,
    style: Cell<MacButtonStyle>,
    icon: Cell<Option<MacIconKind>>,
    enabled: Cell<bool>,
    hovered: Cell<bool>,
    pressed: Cell<bool>,
    on_click: VoidCallback,
    on_hold: RefCell<Option<BoolCallback>>,
    holding: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ButtonViewIvars]
    pub struct DictorButtonView;

    unsafe impl NSObjectProtocol for DictorButtonView {}

    impl DictorButtonView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            clear_tracking_areas(self);
            install_hover_tracking(self);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.ivars().pressed.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if !self.ivars().enabled.get() {
                return;
            }
            self.ivars().pressed.set(true);
            self.setNeedsDisplay(true);
            if let Some(on_hold) = self.ivars().on_hold.borrow().as_ref() {
                self.ivars().holding.set(true);
                on_hold(true);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let was_pressed = self.ivars().pressed.replace(false);
            self.setNeedsDisplay(true);
            // Releasing ends a hold even if the pointer has left the button.
            if self.ivars().holding.replace(false) {
                if let Some(on_hold) = self.ivars().on_hold.borrow().as_ref() {
                    on_hold(false);
                }
                return;
            }
            if !was_pressed || !self.ivars().enabled.get() {
                return;
            }
            let pt = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            if pt.x >= 0.0 && pt.x <= b.size.width && pt.y >= 0.0 && pt.y <= b.size.height {
                (self.ivars().on_click)();
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let disabled = !self.ivars().enabled.get();
            let hovered = self.ivars().hovered.get();
            let pressed = self.ivars().pressed.get();
            let style = self.ivars().style.get();

            let (bg, border_col, fg) = if disabled {
                (
                    palette.subtle_bg.with_alpha(0.55),
                    palette.border.with_alpha(0.5),
                    palette.text_muted,
                )
            } else {
                match style {
                    MacButtonStyle::Primary => (
                        if hovered || pressed {
                            palette.accent_hover
                        } else {
                            palette.accent
                        },
                        palette.accent,
                        palette.accent_fg,
                    ),
                    MacButtonStyle::Secondary => (
                        if hovered || pressed {
                            palette.subtle_hover_bg
                        } else {
                            palette.subtle_bg
                        },
                        if hovered || pressed {
                            palette.border_strong
                        } else {
                            palette.border
                        },
                        palette.text_primary,
                    ),
                    MacButtonStyle::Subtle => (
                        if hovered || pressed {
                            palette.subtle_bg
                        } else {
                            palette.card_bg
                        },
                        if hovered || pressed {
                            palette.border_strong
                        } else {
                            palette.border
                        },
                        palette.text_secondary,
                    ),
                    MacButtonStyle::GhostDanger => (
                        if hovered || pressed {
                            palette.danger_soft
                        } else {
                            palette.subtle_bg.with_alpha(0.65)
                        },
                        if hovered || pressed {
                            palette.danger.with_alpha(0.45)
                        } else {
                            palette.border
                        },
                        if hovered || pressed {
                            palette.danger
                        } else {
                            palette.text_secondary
                        },
                    ),
                }
            };

            let r = rect(0.5, 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0));
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 8.0, 8.0);
            ns_color(bg).setFill();
            path.fill();
            ns_color(border_col).setStroke();
            path.setLineWidth(1.0);
            path.stroke();

            let font = unsafe { NSFont::systemFontOfSize_weight(12.5, NSFontWeightMedium) };
            let fg_ns = ns_color(fg);
            let title = self.ivars().title.borrow();
            if let Some(icon) = self.ivars().icon.get() {
                draw_mac_icon(icon, b.size.width - 16.0, b.size.height * 0.5, 13.0, fg);
                let tr = rect(6.0, 0.0, (b.size.width - 30.0).max(20.0), b.size.height);
                draw_aligned_text(&title, tr, &font, &fg_ns, NSTextAlignment::Center, true);
            } else {
                draw_aligned_text(&title, b, &font, &fg_ns, NSTextAlignment::Center, true);
            }
        }
    }
);

impl DictorButtonView {
    pub fn new(
        frame: CGRect,
        title: &str,
        style: MacButtonStyle,
        icon: Option<MacIconKind>,
        on_click: VoidCallback,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ButtonViewIvars {
            title: RefCell::new(title.to_string()),
            style: Cell::new(style),
            icon: Cell::new(icon),
            enabled: Cell::new(true),
            hovered: Cell::new(false),
            pressed: Cell::new(false),
            on_click,
            on_hold: RefCell::new(None),
            holding: Cell::new(false),
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        install_hover_tracking(&view);
        view
    }

    pub fn set_hold_handler(&self, on_hold: Box<dyn Fn(bool)>) {
        *self.ivars().on_hold.borrow_mut() = Some(on_hold);
    }

    pub fn set_title(&self, title: &str) {
        *self.ivars().title.borrow_mut() = title.to_string();
        self.setNeedsDisplay(true);
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.ivars().enabled.set(enabled);
        if !enabled {
            self.ivars().pressed.set(false);
        }
        self.setNeedsDisplay(true);
    }

    pub fn set_style(&self, style: MacButtonStyle) {
        self.ivars().style.set(style);
        self.setNeedsDisplay(true);
    }
}

pub struct SelectorViewIvars {
    title: RefCell<String>,
    hovered: Cell<bool>,
    on_press: SelectorCallback,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SelectorViewIvars]
    pub struct DictorSelectorView;

    unsafe impl NSObjectProtocol for DictorSelectorView {}

    impl DictorSelectorView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            clear_tracking_areas(self);
            install_hover_tracking(self);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            (self.ivars().on_press)(self, event);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let hovered = self.ivars().hovered.get();

            let bg = if hovered { palette.subtle_hover_bg } else { palette.subtle_bg };
            let border = if hovered { palette.border_strong } else { palette.border };
            let r = rect(0.5, 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0));
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 8.0, 8.0);
            ns_color(bg).setFill();
            path.fill();
            ns_color(border).setStroke();
            path.setLineWidth(1.0);
            path.stroke();

            let cy = b.size.height * 0.5;
            draw_mac_icon(MacIconKind::Mic, b.size.width - 16.0, cy, 13.0, palette.accent);

            let font = unsafe { NSFont::systemFontOfSize_weight(13.0, NSFontWeightRegular) };
            let tr = rect(28.0, 0.0, (b.size.width - 54.0).max(40.0), b.size.height);
            let title = self.ivars().title.borrow();
            draw_aligned_text(&title, tr, &font, &ns_color(palette.text_primary), NSTextAlignment::Right, true);

            draw_mac_icon(MacIconKind::ChevronDown, 15.0, cy, 10.0, palette.text_secondary);
        }
    }
);

impl DictorSelectorView {
    pub fn new(
        frame: CGRect,
        title: &str,
        on_press: SelectorCallback,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SelectorViewIvars {
            title: RefCell::new(title.to_string()),
            hovered: Cell::new(false),
            on_press,
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        install_hover_tracking(&view);
        view
    }

    pub fn set_title(&self, title: &str) {
        *self.ivars().title.borrow_mut() = title.to_string();
        self.setNeedsDisplay(true);
    }
}

pub struct KeycapsViewIvars {
    caps: RefCell<Vec<String>>,
    capturing: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = KeycapsViewIvars]
    pub struct DictorKeycapsView;

    unsafe impl NSObjectProtocol for DictorKeycapsView {}

    impl DictorKeycapsView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let font = unsafe { NSFont::systemFontOfSize_weight(11.5, NSFontWeightSemibold) };

            if self.ivars().capturing.get() {
                let pill_rect = rect(0.5, 1.5, (b.size.width - 1.0).max(40.0), (b.size.height - 3.0).max(22.0));
                let pill = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(pill_rect, 6.0, 6.0);
                ns_color(palette.accent_soft).setFill();
                pill.fill();
                ns_color(palette.accent.with_alpha(0.75)).setStroke();
                pill.setLineWidth(1.0);
                pill.stroke();
                draw_aligned_text("کلیدها را بزنید…", pill_rect, &font, &ns_color(palette.accent), NSTextAlignment::Center, false);
                return;
            }

            let caps = self.ivars().caps.borrow();
            let mut x = 0.0_f64;
            let h = 25.0_f64;
            let y = ((b.size.height - h) * 0.5).max(0.0);
            for (idx, cap) in caps.iter().enumerate() {
                let cap_w = ((cap.chars().count() as f64) * 7.5 + 16.0).clamp(32.0, 108.0);
                if x + cap_w > b.size.width {
                    break;
                }
                let shadow_rect = rect(b.size.width - x - cap_w, y + 1.5, cap_w, h);
                let shadow = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(shadow_rect, 6.0, 6.0);
                ns_color(palette.border_strong.with_alpha(0.45)).setFill();
                shadow.fill();

                let cap_rect = rect(b.size.width - x - cap_w, y, cap_w, h);
                let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(cap_rect, 6.0, 6.0);
                ns_color(palette.subtle_bg).setFill();
                path.fill();
                ns_color(palette.border_strong).setStroke();
                path.setLineWidth(1.0);
                path.stroke();

                draw_aligned_text(cap, cap_rect, &font, &ns_color(palette.text_primary), NSTextAlignment::Center, false);
                x += cap_w;
                if idx + 1 < caps.len() && x + 12.0 < b.size.width {
                    let plus_rect = rect(b.size.width - x - 12.0, y, 12.0, h);
                    draw_aligned_text("+", plus_rect, &font, &ns_color(palette.text_muted), NSTextAlignment::Center, false);
                    x += 12.0;
                }
            }
        }
    }
);

impl DictorKeycapsView {
    pub fn new(frame: CGRect, caps: Vec<String>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(KeycapsViewIvars {
            caps: RefCell::new(caps),
            capturing: Cell::new(false),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub fn set_caps(&self, caps: Vec<String>, capturing: bool) {
        *self.ivars().caps.borrow_mut() = caps;
        self.ivars().capturing.set(capturing);
        self.setNeedsDisplay(true);
    }
}

pub struct SegmentedViewIvars {
    labels: Vec<String>,
    selected: Cell<usize>,
    disabled: Cell<bool>,
    hovered: Cell<Option<usize>>,
    on_change: IndexCallback,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SegmentedViewIvars]
    pub struct DictorSegmentedView;

    unsafe impl NSObjectProtocol for DictorSegmentedView {}

    impl DictorSegmentedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            clear_tracking_areas(self);
            install_hover_tracking(self);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if self.ivars().hovered.get().is_some() {
                self.ivars().hovered.set(None);
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if self.ivars().disabled.get() || self.ivars().labels.is_empty() {
                return;
            }
            let pt = self.convertPoint_fromView(event.locationInWindow(), None);
            let b = self.bounds();
            let count = self.ivars().labels.len();
            let seg_w = (b.size.width - 6.0).max(1.0) / count as f64;
            let visual = (((pt.x - 3.0) / seg_w).floor() as isize).clamp(0, count as isize - 1) as usize;
            let idx = count - 1 - visual;
            if idx != self.ivars().selected.get() {
                self.ivars().selected.set(idx);
                self.setNeedsDisplay(true);
                (self.ivars().on_change)(idx);
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let bg_rect = rect(0.5, 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0));
            let bg = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bg_rect, 8.0, 8.0);
            ns_color(palette.subtle_bg).setFill();
            bg.fill();
            ns_color(palette.border).setStroke();
            bg.setLineWidth(1.0);
            bg.stroke();

            let count = self.ivars().labels.len();
            if count == 0 {
                return;
            }
            let seg_w = (b.size.width - 6.0).max(1.0) / count as f64;
            let seg_h = (b.size.height - 6.0).max(1.0);
            let selected = self.ivars().selected.get();
            let disabled = self.ivars().disabled.get();
            let font = unsafe { NSFont::systemFontOfSize_weight(12.5, NSFontWeightMedium) };

            for (idx, label) in self.ivars().labels.iter().enumerate() {
                let seg_rect = rect(3.0 + (count - 1 - idx) as f64 * seg_w, 3.0, seg_w, seg_h);
                if idx == selected {
                    let pill = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(seg_rect, 6.0, 6.0);
                    let fill_col = if disabled {
                        palette.card_bg.with_alpha(0.6)
                    } else {
                        palette.card_bg
                    };
                    ns_color(fill_col).setFill();
                    pill.fill();
                    ns_color(palette.border).setStroke();
                    pill.setLineWidth(1.0);
                    pill.stroke();
                }
                let text_col = if disabled {
                    palette.text_muted
                } else if idx == selected {
                    palette.accent
                } else {
                    palette.text_secondary
                };
                draw_aligned_text(label, seg_rect, &font, &ns_color(text_col), NSTextAlignment::Center, true);
            }
        }
    }
);

impl DictorSegmentedView {
    pub fn new(
        frame: CGRect,
        labels: Vec<String>,
        selected: usize,
        on_change: IndexCallback,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SegmentedViewIvars {
            labels,
            selected: Cell::new(selected),
            disabled: Cell::new(false),
            hovered: Cell::new(None),
            on_change,
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        install_hover_tracking(&view);
        view
    }

    pub fn set_selected(&self, idx: usize) {
        self.ivars().selected.set(idx);
        self.setNeedsDisplay(true);
    }

    pub fn selected(&self) -> usize {
        self.ivars().selected.get()
    }

    pub fn set_disabled(&self, disabled: bool) {
        self.ivars().disabled.set(disabled);
        self.setNeedsDisplay(true);
    }
}

pub struct SwitchViewIvars {
    checked: Cell<bool>,
    hovered: Cell<bool>,
    on_toggle: BoolCallback,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SwitchViewIvars]
    pub struct DictorSwitchView;

    unsafe impl NSObjectProtocol for DictorSwitchView {}

    impl DictorSwitchView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            clear_tracking_areas(self);
            install_hover_tracking(self);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            let next = !self.ivars().checked.get();
            self.ivars().checked.set(next);
            self.setNeedsDisplay(true);
            (self.ivars().on_toggle)(next);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let on = self.ivars().checked.get();
            let hovered = self.ivars().hovered.get();
            let radius = b.size.height * 0.5;
            let track_rect = rect(0.5, 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0));
            let track = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(track_rect, radius, radius);
            let track_col = if on {
                if hovered { palette.accent_hover } else { palette.accent }
            } else if hovered {
                palette.subtle_hover_bg
            } else {
                palette.subtle_bg
            };
            let border_col = if on { track_col } else { palette.border_strong };
            ns_color(track_col).setFill();
            track.fill();
            ns_color(border_col).setStroke();
            track.setLineWidth(1.0);
            track.stroke();

            let knob_d = (b.size.height - 6.0).max(8.0);
            let kx = if on { 3.0 } else { b.size.width - 3.0 - knob_d };
            let knob_rect = rect(kx, 3.0, knob_d, knob_d);
            let knob = NSBezierPath::bezierPathWithOvalInRect(knob_rect);
            let knob_col = if on { palette.accent_fg } else { palette.card_bg };
            ns_color(knob_col).setFill();
            knob.fill();
        }
    }
);

impl DictorSwitchView {
    pub fn new(
        frame: CGRect,
        checked: bool,
        on_toggle: BoolCallback,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SwitchViewIvars {
            checked: Cell::new(checked),
            hovered: Cell::new(false),
            on_toggle,
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        install_hover_tracking(&view);
        view
    }

    pub fn set_checked(&self, checked: bool) {
        self.ivars().checked.set(checked);
        self.setNeedsDisplay(true);
    }
}

pub struct MeterViewIvars {
    level: Cell<f32>,
    active: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = MeterViewIvars]
    pub struct DictorMeterView;

    unsafe impl NSObjectProtocol for DictorMeterView {}

    impl DictorMeterView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let r = b.size.height * 0.5;
            let track_rect = rect(0.5, 0.5, (b.size.width - 1.0).max(1.0), (b.size.height - 1.0).max(1.0));
            let track = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(track_rect, r, r);
            ns_color(palette.subtle_bg).setFill();
            track.fill();
            ns_color(palette.border).setStroke();
            track.setLineWidth(1.0);
            track.stroke();

            let lvl = self.ivars().level.get().clamp(0.0, 1.0);
            if self.ivars().active.get() && lvl > 0.01 {
                let inner_h = (b.size.height - 4.0).max(2.0);
                let max_w = (b.size.width - 4.0).max(inner_h);
                let fill_w = (max_w * (lvl as f64)).max(inner_h).min(max_w);
                let fill_rect = rect(b.size.width - 2.0 - fill_w, 2.0, fill_w, inner_h);
                let fill = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    fill_rect,
                    inner_h * 0.5,
                    inner_h * 0.5,
                );
                let col = if lvl > 0.85 { palette.warning } else { palette.accent };
                ns_color(col).setFill();
                fill.fill();
            }
        }
    }
);

impl DictorMeterView {
    pub fn new(frame: CGRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MeterViewIvars {
            level: Cell::new(0.0),
            active: Cell::new(false),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub fn set_level(&self, level: f32, active: bool) {
        self.ivars().level.set(level.clamp(0.0, 1.0));
        self.ivars().active.set(active);
        self.setNeedsDisplay(true);
    }
}

pub struct ProgressViewIvars {
    percent: Cell<u8>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ProgressViewIvars]
    pub struct DictorProgressView;

    unsafe impl NSObjectProtocol for DictorProgressView {}

    impl DictorProgressView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let mtm = MainThreadMarker::from(self);
            let palette = current_palette(mtm);
            let b = self.bounds();
            let r = b.size.height * 0.5;
            let track = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, r, r);
            ns_color(palette.subtle_bg).setFill();
            track.fill();

            let pct = (self.ivars().percent.get().min(100) as f64) / 100.0;
            if pct > 0.01 {
                let w = (b.size.width * pct).max(b.size.height).min(b.size.width);
                let fill_rect = rect(b.size.width - w, 0.0, w, b.size.height);
                let fill = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(fill_rect, r, r);
                ns_color(palette.accent).setFill();
                fill.fill();
            }
        }
    }
);

impl DictorProgressView {
    pub fn new(frame: CGRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ProgressViewIvars {
            percent: Cell::new(0),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub fn set_percent(&self, percent: u8) {
        self.ivars().percent.set(percent.min(100));
        self.setNeedsDisplay(true);
    }
}

fn extract_dropped_paths(pb: &NSPasteboard) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(items) = pb.pasteboardItems() {
        for item in items {
            if let Some(url_str) = item.stringForType(unsafe { NSPasteboardTypeFileURL })
                && let Some(url) = NSURL::URLWithString(&url_str)
                && let Some(path) = url.path()
            {
                out.push(PathBuf::from(path.to_string()));
            }
        }
    }
    if out.is_empty()
        && let Some(url) = NSURL::URLFromPasteboard(pb)
        && let Some(path) = url.path()
    {
        out.push(PathBuf::from(path.to_string()));
    }
    out
}

pub fn add_label(
    parent: &NSView,
    text: &str,
    frame: NSRect,
    wrapping: bool,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let ns = NSString::from_str(text);
    let field = if wrapping {
        NSTextField::wrappingLabelWithString(&ns, mtm)
    } else {
        NSTextField::labelWithString(&ns, mtm)
    };
    field.setFrame(frame);
    field.setFont(Some(&NSFont::systemFontOfSize(13.0)));
    field.setAlignment(NSTextAlignment::Right);
    field.setBaseWritingDirection(NSWritingDirection::RightToLeft);
    parent.addSubview(&field);
    field
}

#[allow(clippy::too_many_arguments)]
pub fn add_styled_label(
    parent: &NSView,
    text: &str,
    frame: NSRect,
    size: f64,
    semibold: bool,
    secondary: bool,
    wrapping: bool,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let field = add_label(parent, text, frame, wrapping, mtm);
    let weight = if semibold {
        unsafe { NSFontWeightSemibold }
    } else {
        unsafe { NSFontWeightRegular }
    };
    let font = NSFont::systemFontOfSize_weight(size, weight);
    field.setFont(Some(&font));
    if secondary {
        field.setTextColor(Some(&NSColor::secondaryLabelColor()));
    } else {
        field.setTextColor(Some(&NSColor::labelColor()));
    }
    field
}
