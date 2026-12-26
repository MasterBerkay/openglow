//! A row of choices with a highlight that slides to the selected one.

use super::TRACK;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    RenderOnce, Rgba, Styled as _, Window, div, px, relative, rgba,
};
use gpui_base::{Spring, spring};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, h_flex};
use std::time::Duration;

/// The highlight sits between two points that follow the selection at their own
/// pace, so it stretches a little on the way. They hardly overshoot.
const LEADING: Spring = Spring::new(Duration::from_millis(340)).with_damping(0.9);
const TRAILING: Spring = Spring::new(Duration::from_millis(420)).with_damping(0.95);

#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    segments: Vec<Button>,
    selected: Option<usize>,
    highlight: Hsla,
    segment_width: Option<Pixels>,
}

impl Segmented {
    /// Fills the available width, unless [`segment_width`](Self::segment_width) is set.
    pub fn new(id: impl Into<ElementId>, highlight: impl Into<Hsla>) -> Self {
        Self {
            id: id.into(),
            segments: Vec::new(),
            selected: None,
            highlight: highlight.into(),
            segment_width: None,
        }
    }

    pub fn segment_width(mut self, width: f32) -> Self {
        self.segment_width = Some(px(width));
        self
    }

    /// Adds a choice; `button` can be changed further, for example to react to clicks.
    pub fn segment(
        mut self,
        label: &'static str,
        selected: bool,
        button: impl FnOnce(Button) -> Button,
    ) -> Self {
        let index = self.segments.len();
        if selected {
            self.selected = Some(index);
        }
        self.segments.push(button(
            Button::new((self.id.clone(), label))
                .label(label)
                .toggled(selected)
                .w_full(),
        ));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.segments.len() as f32;
        let edges = self.selected.map(|selected| {
            let mut follow = |name: &'static str, policy| {
                spring((self.id.clone(), name), selected as f32, policy, window, cx)
            };
            highlight_edges(
                follow("leading", LEADING),
                follow("trailing", TRAILING),
                count,
            )
        });
        let highlight = edges.map(|(left, right)| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(left / count))
                .w(relative((right - left) / count))
                .rounded_md()
                .bg(self.highlight)
        });
        div()
            .id(self.id)
            .p_1()
            .rounded_lg()
            .bg(rgba(TRACK))
            .when_some(self.segment_width, |track, width| {
                track.flex_none().w(width * count + px(8.))
            })
            .child(
                h_flex().relative().w_full().children(highlight).children(
                    self.segments
                        .into_iter()
                        .enumerate()
                        .map(|(index, button)| {
                            let lit = edges.map_or(0., |edges| coverage(edges, index));
                            let selected = self.selected == Some(index);
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(button.custom(segment_style(lit, selected, cx)))
                        }),
                ),
            )
    }
}

/// The highlight is drawn behind the buttons, so these have no fill themselves.
/// Their text lights up as far as the highlight covers them.
fn segment_style(lit: f32, selected: bool, cx: &App) -> ButtonCustomVariant {
    let hover = rgba(if selected { 0 } else { TRACK }).into();
    let (from, to) = (
        cx.theme().muted_foreground.to_rgb(),
        cx.theme().foreground.to_rgb(),
    );
    let mix = |from: f32, to: f32| from + (to - from) * lit;
    let text = Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: mix(from.a, to.a),
    };
    ButtonCustomVariant::new(cx)
        .color(gpui::transparent_black())
        .hover(hover)
        .active(hover)
        .foreground(text.into())
}

/// How much of a segment is covered by the highlight, 0..1.
fn coverage((left, right): (f32, f32), index: usize) -> f32 {
    let start = index as f32;
    (right.min(start + 1.) - left.max(start)).clamp(0., 1.)
}

/// Left and right edge of the highlight, in segments. It spans both points and
/// is squashed against the ends of the track instead of leaving it.
fn highlight_edges(a: f32, b: f32, count: f32) -> (f32, f32) {
    (a.min(b).max(0.), (a.max(b) + 1.).min(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highlight_covers_the_selected_segment_at_rest() {
        assert_eq!(highlight_edges(0., 0., 3.), (0., 1.));
        assert_eq!(highlight_edges(2., 2., 3.), (2., 3.));
    }

    #[test]
    fn the_highlight_stretches_on_the_way() {
        assert_eq!(highlight_edges(1.5, 0.5, 3.), (0.5, 2.5));
        assert_eq!(highlight_edges(0.5, 1.5, 3.), (0.5, 2.5));
    }

    #[test]
    fn text_lights_up_as_far_as_it_is_covered() {
        assert_eq!(coverage((0., 1.), 0), 1.);
        assert_eq!(coverage((0., 1.), 1), 0.);
        assert_eq!(coverage((0.5, 1.75), 0), 0.5);
        assert_eq!(coverage((0.5, 1.75), 1), 0.75);
    }

    #[test]
    fn overshoot_squashes_the_highlight_against_the_ends() {
        let (left, right) = highlight_edges(2.1, 2.05, 3.);
        assert!(left > 2. && right == 3.);
        let (left, right) = highlight_edges(-0.1, -0.05, 3.);
        assert!(left == 0. && right < 1. && right > left);
    }
}
