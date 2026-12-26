//! Content that folds open and closed, or glides along when its height changes.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Context, Element, ElementId,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, ParentElement as _, Pixels, Style,
    Styled as _, Window, div, px, relative, size,
};
use gpui_base::{Spring, TransitionId, spring};
use std::time::Duration;

/// Folding never overshoots: that would show a gap below the content.
const FOLD: Spring = Spring::new(Duration::from_millis(380))
    .with_damping(1.)
    .with_epsilon(0.002);
const RESIZE: Spring = Spring::new(Duration::from_millis(340))
    .with_damping(1.)
    .with_epsilon(0.2);

/// How far something is open, 0..1, on its way to `open`.
pub fn openness(id: impl Into<TransitionId>, open: bool, window: &mut Window, cx: &mut App) -> f32 {
    spring(id, if open { 1. } else { 0. }, FOLD, window, cx).clamp(0., 1.)
}

/// Folds `content` open or closed. Once closed it is not built at all.
pub fn fold<V>(
    id: &'static str,
    open: bool,
    window: &mut Window,
    cx: &mut Context<V>,
    content: impl FnOnce(&mut Context<V>) -> AnyElement,
) -> Option<Reveal> {
    let progress = openness(id, open, window, cx);
    (progress > 0.).then(|| Reveal::new(id, progress, content(cx)))
}

/// Shows the top part of its child, as far as `progress` says.
pub struct Reveal {
    id: ElementId,
    progress: f32,
    smooth: bool,
    child: AnyElement,
}

impl Reveal {
    pub fn new(id: impl Into<ElementId>, progress: f32, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            progress,
            smooth: false,
            child: div()
                .w_full()
                .opacity(progress)
                .child(child)
                .into_any_element(),
        }
    }

    /// Always open, but glides to a new height when the content changes.
    pub fn resizing(id: impl Into<ElementId>, child: impl IntoElement) -> Self {
        Self {
            smooth: true,
            ..Self::new(id, 1., child)
        }
    }
}

impl Element for Reveal {
    /// Whether the child takes part in the normal layout.
    type RequestLayoutState = bool;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, bool) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.flex_shrink = 0.;
        let known = id.and_then(|id| {
            window.with_element_state(id, |height: Option<Option<Pixels>>, _| {
                let height = height.flatten();
                (height, height)
            })
        });
        // Fully open and not measured yet: show it as is instead of an empty frame.
        if known.is_none() && self.progress >= 1. {
            let child = self.child.request_layout(window, cx);
            return (window.request_layout(style, [child], cx), true);
        }
        let mut height = known.unwrap_or_default();
        if self.smooth && known.is_some() {
            height = spring("height", height, RESIZE, window, cx);
        }
        style.size.height = (height * self.progress).into();
        (window.request_layout(style, None, cx), false)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        in_layout: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let height = if *in_layout {
            bounds.size.height
        } else {
            let available = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::MinContent,
            );
            self.child.layout_as_root(available, window, cx).height
        };
        let changed = id.is_some_and(|id| {
            window.with_element_state(id, |known: Option<Option<Pixels>>, _| {
                let same = known
                    .flatten()
                    .is_some_and(|known| (known - height).abs() < px(0.5));
                (!same, Some(height))
            })
        });
        if changed {
            window.request_animation_frame();
        }
        if *in_layout {
            self.child.prepaint(window, cx);
        } else {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                self.child.prepaint_at(bounds.origin, window, cx);
            });
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        in_layout: &mut bool,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = (!*in_layout).then_some(ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}
