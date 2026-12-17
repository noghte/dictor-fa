use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSEvent, NSFont, NSFontWeightMedium,
    NSFontWeightRegular, NSForegroundColorAttributeName, NSFontAttributeName, NSPanel,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSTextAlignment, NSWritingDirection, NSScreen, NSStringDrawing, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSDictionary, NSObjectProtocol, NSRect, NSString};

use crate::ui::theme::OverlayWaveState;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayPhase {
    Hidden,
    Starting,
    Listening,
    Finalizing,
    Notice(String),
    Error(String),
}

#[derive(Clone, Debug)]
pub struct OverlayModel {
    pub phase: OverlayPhase,
    pub level_rms: f32,
    pub live_text: String,
    pub show_live_text: bool,
    pub lang_tag: String,
    pub elapsed: Duration,
    pub eco: bool,
    pub shown_at: Option<Instant>,
}

impl Default for OverlayModel {
    fn default() -> Self {
        Self {
            phase: OverlayPhase::Hidden,
            level_rms: 0.0,
            live_text: String::new(),
            show_live_text: true,
            lang_tag: "فا".to_string(),
            elapsed: Duration::ZERO,
            eco: false,
            shown_at: None,
        }
    }
}

#[derive(Clone, Default)]
struct OverlayRenderState {
    model: OverlayModel,
    wave: OverlayWaveState,
}

struct PillViewIvars {
    state: Rc<RefCell<OverlayRenderState>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PillViewIvars]
    struct OverlayPillView;

    unsafe impl NSObjectProtocol for OverlayPillView {}

    impl OverlayPillView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            let w = bounds.size.width;
            let h = bounds.size.height;
            let st = self.ivars().state.borrow();
            if st.model.phase == OverlayPhase::Hidden {
                return;
            }

            let bg_color = match &st.model.phase {
                OverlayPhase::Error(_) => NSColor::colorWithSRGBRed_green_blue_alpha(0.24, 0.08, 0.09, 0.94),
                _ => NSColor::colorWithSRGBRed_green_blue_alpha(0.09, 0.10, 0.13, 0.94),
            };
            let border_color = match &st.model.phase {
                OverlayPhase::Listening => NSColor::colorWithSRGBRed_green_blue_alpha(0.20, 0.78, 0.62, 0.78),
                OverlayPhase::Starting | OverlayPhase::Finalizing | OverlayPhase::Notice(_) => {
                    NSColor::colorWithSRGBRed_green_blue_alpha(0.40, 0.65, 0.98, 0.78)
                }
                OverlayPhase::Error(_) => NSColor::colorWithSRGBRed_green_blue_alpha(0.90, 0.35, 0.35, 0.88),
                OverlayPhase::Hidden => bg_color.clone(),
            };
            let bar_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.25, 0.86, 0.68, 0.95);
            let text_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.95, 0.96, 0.98, 1.0);
            let hint_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.66, 0.70, 0.78, 0.95);

            let radius = h * 0.45;
            let pill_rect = CGRect::new(CGPoint::new(1.5, 1.5), CGSize::new(w - 3.0, h - 3.0));
            let pill = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(pill_rect, radius, radius);
            bg_color.setFill();
            pill.fill();

            let inner_rect = CGRect::new(CGPoint::new(2.7, 2.7), CGSize::new(w - 5.4, h - 5.4));
            let inner_r = (radius - 1.2).max(4.0);
            let inner_pill =
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inner_rect, inner_r, inner_r);
            NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.08).setStroke();
            inner_pill.setLineWidth(1.0);
            inner_pill.stroke();

            border_color.setStroke();
            pill.setLineWidth(1.3);
            pill.stroke();

            // Плавная волна микрофона слева (7 вертикальных столбиков)
            let wave_x0: CGFloat = 20.0;
            let wave_cy: CGFloat = h / 2.0;
            let max_bar_h: CGFloat = h - 24.0;
            bar_color.setFill();
            for (idx, &lvl) in st.wave.bars.iter().enumerate() {
                let bh = (5.0 + max_bar_h * (lvl as CGFloat)).clamp(5.0, max_bar_h);
                let bx = w - wave_x0 - 4.0 - (idx as CGFloat) * 7.0;
                let bar_rect = CGRect::new(CGPoint::new(bx, wave_cy - bh / 2.0), CGSize::new(4.0, bh));
                let bar = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bar_rect, 2.0, 2.0);
                bar.fill();
            }

            // Текстовая область справа
            let status_message = matches!(
                st.model.phase,
                OverlayPhase::Notice(_) | OverlayPhase::Error(_)
            );
            let display = match &st.model.phase {
                OverlayPhase::Error(msg) | OverlayPhase::Notice(msg) => tail_chars(msg, 120),
                OverlayPhase::Starting => "در حال باز کردن میکروفون…".to_string(),
                OverlayPhase::Finalizing
                    if !st.model.show_live_text || st.model.live_text.trim().is_empty() =>
                {
                    "در حال نوشتن…".to_string()
                }
                OverlayPhase::Listening if !st.model.show_live_text => {
                    "در حال شنیدن…".to_string()
                }
                _ if st.model.live_text.trim().is_empty() => {
                    "در حال شنیدن… (لغو: Esc)".to_string()
                }
                _ => tail_chars(&st.model.live_text, 125),
            };

            let is_hint = st.model.live_text.trim().is_empty() && !status_message;
            let font = if is_hint {
                unsafe { NSFont::systemFontOfSize_weight(12.5, NSFontWeightMedium) }
            } else {
                unsafe { NSFont::systemFontOfSize_weight(13.5, NSFontWeightRegular) }
            };
            let fg = if is_hint { &hint_color } else { &text_color };
            let para = NSMutableParagraphStyle::new();
            para.setAlignment(NSTextAlignment::Right);
            para.setBaseWritingDirection(NSWritingDirection::RightToLeft);

            let keys = [
                unsafe { NSFontAttributeName },
                unsafe { NSForegroundColorAttributeName },
                unsafe { NSParagraphStyleAttributeName },
            ];
            let objs: [&objc2::runtime::AnyObject; 3] = [&*font, fg, &*para];
            let attrs = NSDictionary::from_slices(&keys, &objs);

            let ns_text = NSString::from_str(&display);
            let text_y = if display.chars().count() > 48 { 14.0 } else { (h - 20.0) / 2.0 };
            let text_rect = CGRect::new(
                CGPoint::new(20.0, text_y),
                CGSize::new((w - 104.0).max(40.0), h - text_y - 8.0),
            );
            unsafe {
                ns_text.drawInRect_withAttributes(text_rect, Some(&attrs));
            }
        }
    }
);

impl OverlayPillView {
    fn new(state: Rc<RefCell<OverlayRenderState>>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PillViewIvars { state });
        unsafe { msg_send![super(this), initWithFrame: CGRect::new(CGPoint::ZERO, CGSize::new(520.0, 74.0))] }
    }
}

/// Плавающая мини-панель поверх всех окон без перехвата фокуса клавиатуры (`NSPanel`).
pub struct OverlayWindow {
    panel: Retained<NSPanel>,
    view: Retained<OverlayPillView>,
    state: Rc<RefCell<OverlayRenderState>>,
    mtm: MainThreadMarker,
}

impl OverlayWindow {
    pub fn create(mtm: MainThreadMarker) -> Result<Self, String> {
        let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(520.0, 74.0));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setFloatingPanel(true);
        panel.setWorksWhenModal(true);
        panel.setHidesOnDeactivate(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setIgnoresMouseEvents(true);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setLevel(25); // NSStatusWindowLevel: поверх обычных и полноэкранных окон
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        unsafe { panel.setReleasedWhenClosed(false) };

        let state = Rc::new(RefCell::new(OverlayRenderState::default()));
        let view = OverlayPillView::new(state.clone(), mtm);
        panel.setContentView(Some(&view));

        Ok(Self {
            panel,
            view,
            state,
            mtm,
        })
    }

    pub fn update(&mut self, model: OverlayModel) {
        let phase_hidden = model.phase == OverlayPhase::Hidden;
        {
            let mut st = self.state.borrow_mut();
            st.wave.step(model.level_rms);
            st.model = model;
        }

        if phase_hidden {
            self.panel.orderOut(None);
            return;
        }

        self.position_and_show();
    }

    pub fn hide(&mut self) {
        {
            let mut st = self.state.borrow_mut();
            st.model.phase = OverlayPhase::Hidden;
            st.model.live_text.clear();
            st.model.level_rms = 0.0;
            st.wave.reset();
        }
        self.panel.orderOut(None);
    }

    fn position_and_show(&self) {
        let (dip_w, dip_h) = {
            let st = self.state.borrow();
            let status_message = matches!(
                st.model.phase,
                OverlayPhase::Notice(_) | OverlayPhase::Error(_)
            );
            let compact = !st.model.show_live_text && !status_message;
            if compact {
                (210.0_f64, 48.0_f64)
            } else {
                (520.0_f64, 74.0_f64)
            }
        };

        let screen = screen_for_mouse(self.mtm).or_else(|| NSScreen::mainScreen(self.mtm));
        let work = screen.map_or(
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1440.0, 900.0)),
            |s| s.visibleFrame(),
        );
        let x = work.origin.x + (work.size.width - dip_w) / 2.0;
        let y = work.origin.y + 22.0;

        let frame = CGRect::new(CGPoint::new(x, y), CGSize::new(dip_w, dip_h));
        self.panel.setFrame_display(frame, true);
        self.view
            .setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(dip_w, dip_h)));
        self.view.setNeedsDisplay(true);
        self.panel.orderFrontRegardless();
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        self.panel.orderOut(None);
    }
}

fn screen_for_mouse(mtm: MainThreadMarker) -> Option<Retained<NSScreen>> {
    let loc = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    for s in screens {
        let f = s.frame();
        if loc.x >= f.origin.x
            && loc.x <= f.origin.x + f.size.width
            && loc.y >= f.origin.y
            && loc.y <= f.origin.y + f.size.height
        {
            return Some(s);
        }
    }
    None
}

fn tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_string();
    }
    let skip = total.saturating_sub(max_chars.saturating_sub(3));
    let tail: String = s.chars().skip(skip).collect();
    if let Some(pos) = tail.find(' ')
        && pos < 16
    {
        return format!("...{}", tail[pos + 1..].trim_start());
    }
    format!("...{tail}")
}
