//! Explorer draws two kinds of text. The XAML chrome at the top of the window (the tabs, the
//! address row and the command bar) is antialiased in grayscale, while the classic panes below
//! it (the navigation pane, the file list and the status bar) keep ClearType. gpui reads one
//! rendering mode for the whole app when it paints each run of glyphs, so a wrapper switches
//! the mode while its own subtree paints and puts the previous one back afterwards.

use crate::locale::{COUNT, Text, english, tr};
use std::sync::OnceLock;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, TextRenderingMode, Window,
};

pub(crate) struct GrayscaleText(AnyElement);

/// Caption metrics for command buttons and their keyboard hints.
pub(crate) const CAPTION_SIZE: f32 = 12.;

/// XAML controls kern their pairs and draw small text at the optical size meant for it.
/// Leave file names and values on their native list-view metrics.
pub(crate) fn control_font() -> gpui::Font {
    static FONT: std::sync::LazyLock<gpui::Font> = std::sync::LazyLock::new(|| {
        let mut font = gpui::font("Segoe UI Variable Text");
        font.features = gpui::FontFeatures(std::sync::Arc::new(vec![
            ("kern".into(), 1),
            ("opsz".into(), 1),
        ]));
        font
    });
    FONT.clone()
}

/// The font of a title or a heading, which are semibold. DirectWrite gives the Chinese, Japanese
/// and Korean words among Segoe UI Variable a regular face at any weight, and those among Segoe UI
/// the bold one that Windows' own pages have in their headings.
pub(crate) fn heading_font(words: &str, large: bool) -> gpui::Font {
    const EAST_ASIAN: std::ops::RangeFrom<char> = '\u{1100}'..;
    let mut font = if words.contains(|c| EAST_ASIAN.contains(&c)) {
        gpui::font("Segoe UI")
    } else if large {
        gpui::font("Segoe UI Variable Display")
    } else {
        control_font()
    };
    font.weight = gpui::FontWeight::SEMIBOLD;
    font
}

/// XAML's text boxes don't follow the size with the optical size as its labels do. Theirs is
/// always the one for small text, a little wider.
pub(crate) fn editor_font() -> gpui::Font {
    static FONT: std::sync::LazyLock<gpui::Font> = std::sync::LazyLock::new(|| {
        let mut font = gpui::font("Segoe UI Variable Small");
        font.features = gpui::FontFeatures(std::sync::Arc::new(vec![("kern".into(), 1)]));
        font
    });
    FONT.clone()
}

/// Explorer's buttons were measured with English words. This is how much wider the word is in
/// the display language, or narrower if negative, so a button keeps its margins around it.
pub(crate) fn growth(text: Text, cx: &App) -> f32 {
    static GROWTH: [OnceLock<f32>; COUNT] = [const { OnceLock::new() }; COUNT];
    let (words, english) = (tr(text), english(text));
    if words == english {
        return 0.;
    }
    *GROWTH[text as usize].get_or_init(|| {
        let system = gpui::WindowTextSystem::new(cx.text_system().clone());
        let width = |words: &'static str| {
            let run = gpui::TextRun {
                len: words.len(),
                font: control_font(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let words = gpui::SharedString::from(words);
            f32::from(
                system
                    .layout_line(words, gpui::px(CAPTION_SIZE), &[run], None)
                    .width,
            )
        };
        (width(words) - width(english)).ceil()
    })
}

/// XAML puts what falls between two pixels on the further one, and GPUI on the nearer. This is
/// too little to be seen and enough to settle it. It has to be a share of the parent: a length
/// is rounded to whole pixels before anything is laid out.
pub(crate) fn half_up() -> gpui::DefiniteLength {
    gpui::relative(0.0002)
}

/// A control's words as wide as XAML lays them out: whole device pixels, and never fewer than
/// the words need.
pub(crate) fn control_width(words: &str, size: f32, window: &Window) -> f32 {
    let mut run = window.text_style().to_run(words.len());
    run.font = control_font();
    let line = window.text_system().layout_line(
        gpui::SharedString::from(words.to_owned()),
        gpui::px(size),
        &[run],
        None,
    );
    whole_pixels(line.width.into(), window.scale_factor())
}

pub(crate) fn whole_pixels(width: f32, scale: f32) -> f32 {
    // A width that is a whole number of pixels already must not gain one from its last bits.
    (width * scale - 0.01).ceil() / scale
}

/// A length as it is laid out: whole device pixels, half of one rounded up. What decides whether
/// things fit has to add these, or it is a pixel off from what is shown at 125, 150 and 175%.
pub(crate) fn laid_out(length: f32, scale: f32) -> f32 {
    (length * scale).round() / scale
}

/// The same for lengths that follow one another, each of which is rounded by itself.
pub(crate) fn laid_sum(lengths: &[f32], scale: f32) -> f32 {
    lengths.iter().map(|length| laid_out(*length, scale)).sum()
}

/// Something in the middle of a control, on the further pixel where the middle is between two.
pub(crate) fn centred(child: impl IntoElement) -> gpui::Div {
    use gpui::{ParentElement, Styled};
    gpui::div()
        .flex_none()
        .relative()
        .left(half_up())
        .top(half_up())
        .child(child)
}

/// Paints `child` with grayscale antialiasing, as Explorer's XAML chrome draws its text.
pub(crate) fn grayscale_text(child: impl IntoElement) -> GrayscaleText {
    GrayscaleText(child.into_any_element())
}

impl Element for GrayscaleText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // The child's own layout node stands in for the wrapper, so the parent lays the
        // child out exactly as it would without it.
        (self.0.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.0.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let previous = cx.text_rendering_mode();
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
        self.0.paint(window, cx);
        cx.set_text_rendering_mode(previous);
    }
}
