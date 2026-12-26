//! Live preview: the screen with the LEDs around it, in their current colours.

use gpui::{
    App, Bounds, BoxShadow, IntoElement, Pixels, Point, Rgba, Styled, Window, canvas, point, px,
    quad, rgb, rgba, size,
};
use openglow_core::layout::{Layout, Rect, Side};
use openglow_core::protocol::Rgb;

/// Space around the screen for the LEDs and their glow.
const MARGIN: f32 = 40.0;
/// Distance between the screen edge and the LEDs.
const LED_GAP: f32 = 14.0;
const LED_SIZE: f32 = 6.0;

pub fn preview(layout: &Layout, colors: Vec<Rgb>, aspect: f32) -> impl IntoElement + use<> {
    let sides: Vec<Side> = layout
        .edges
        .iter()
        .flat_map(|edge| std::iter::repeat_n(edge.side, edge.count as usize))
        .collect();
    let regions = layout.regions();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let screen = screen_bounds(bounds, aspect);
            let leds: Vec<_> = sides
                .iter()
                .zip(&regions)
                .enumerate()
                .map(|(i, (side, region))| {
                    (
                        led_position(*side, region, screen),
                        colors.get(i).copied().unwrap_or(Rgb::BLACK),
                    )
                })
                .collect();
            paint(screen, &leds, window, cx);
        },
    )
    .size_full()
}

fn paint(
    screen: Bounds<Pixels>,
    leds: &[(Point<Pixels>, Rgb)],
    window: &mut Window,
    _cx: &mut App,
) {
    let dot = |center| Bounds::centered_at(center, size(px(LED_SIZE), px(LED_SIZE)));
    for (center, color) in leds {
        let strength = brightness(*color);
        if strength > 0.02 {
            let glow = BoxShadow {
                color: Rgba {
                    a: 0.75 * (strength * 1.5).min(1.0),
                    ..to_rgba(*color)
                }
                .into(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(18.),
                spread_radius: px(5.),
                inset: false,
            };
            window.paint_drop_shadows(dot(*center), px(LED_SIZE / 2.).into(), &[glow]);
        }
    }
    for (center, color) in leds {
        let fill = if brightness(*color) > 0.02 {
            to_rgba(*color)
        } else {
            rgba(0xffffff24)
        };
        window.paint_quad(gpui::fill(dot(*center), fill).corner_radii(px(LED_SIZE / 2.)));
    }
    window.paint_quad(quad(
        screen,
        px(8.),
        rgb(0x0b0d12),
        px(1.),
        rgba(0xffffff1f),
        Default::default(),
    ));
}

pub fn to_rgba(c: Rgb) -> Rgba {
    Rgba {
        r: c.r as f32 / 255.,
        g: c.g as f32 / 255.,
        b: c.b as f32 / 255.,
        a: 1.,
    }
}

/// Strongest channel, 0..1.
fn brightness(c: Rgb) -> f32 {
    c.r.max(c.g).max(c.b) as f32 / 255.
}

/// The largest screen with this aspect ratio that leaves room for the LEDs.
fn screen_bounds(area: Bounds<Pixels>, aspect: f32) -> Bounds<Pixels> {
    let width = (f32::from(area.size.width) - 2. * MARGIN).max(1.);
    let height = (f32::from(area.size.height) - 2. * MARGIN).max(1.);
    let width = width.min(height * aspect);
    Bounds::centered_at(area.center(), size(px(width), px(width / aspect)))
}

/// Centre of an LED: next to the middle of the screen area it samples.
fn led_position(side: Side, region: &Rect, screen: Bounds<Pixels>) -> Point<Pixels> {
    let along_x = screen.left() + screen.size.width * ((region.x0 + region.x1) / 2.);
    let along_y = screen.top() + screen.size.height * ((region.y0 + region.y1) / 2.);
    match side {
        Side::Left => point(screen.left() - px(LED_GAP), along_y),
        Side::Right => point(screen.right() + px(LED_GAP), along_y),
        Side::Top => point(along_x, screen.top() - px(LED_GAP)),
        Side::Bottom => point(along_x, screen.bottom() + px(LED_GAP)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(width), px(height)),
        }
    }

    #[test]
    fn screen_keeps_its_aspect_ratio_and_margin() {
        for (width, height) in [(600., 260.), (300., 600.)] {
            let screen = screen_bounds(area(width, height), 16. / 9.);
            assert!((screen.size.width / screen.size.height - 16. / 9.).abs() < 0.01);
            assert!(screen.left() >= px(MARGIN - 0.1) && screen.top() >= px(MARGIN - 0.1));
        }
    }

    #[test]
    fn leds_sit_outside_the_screen_on_their_own_side() {
        let screen = screen_bounds(area(600., 260.), 16. / 9.);
        let layout = Layout::default();
        let regions = layout.regions();
        let first = led_position(Side::Left, &regions[0], screen);
        assert!(
            first.x < screen.left() && first.y > screen.center().y,
            "LED 1 is bottom left"
        );
        let top = led_position(Side::Top, &regions[17], screen);
        assert!(
            top.y < screen.top() && top.x < screen.center().x,
            "LED 18 is top left"
        );
        let last = led_position(Side::Right, &regions[62], screen);
        assert!(
            last.x > screen.right() && last.y > screen.center().y,
            "LED 63 is bottom right"
        );
    }
}
