//! The settings window.
//!
//! The window only exists while it is open. Closing it frees everything here;
//! the sync engine lives in [`Backend`] and keeps running.

mod fields;
mod preview;
mod reveal;
mod segmented;

use crate::backend::{Backend, update_settings};
use fields::Field;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, AnyWindowHandle, App, AppContext as _, Bounds,
    Context, Div, Entity, Global, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions, div, ease_out_quint,
    point, px, radians, rgb, rgba, size,
};
use gpui_base::Spring;
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_component::input::{InputEvent, InputState, NumberInput, NumberStep};
use gpui_component::searchable_list::SearchableListItem;
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, IndexPath, Root, Sizable as _,
    StyledExt as _, Theme, ThemeMode, WindowExt as _, h_flex, v_flex,
};
use openglow_capture::{MonitorInfo, WrongScreen};
use openglow_core::Settings;
use openglow_core::config::{ColorOrder, Mode};
use openglow_core::engine::{Blackout, Status};
use openglow_core::layout::{Edge, Side};
use openglow_core::protocol::Rgb;
use reveal::{Reveal, fold, openness};
use segmented::Segmented;
use std::cell::Cell;
use std::f32::consts::PI;
use std::rc::Rc;
use std::time::Duration;

/// How often the preview follows the strip while the window is visible.
const REFRESH: Duration = Duration::from_millis(33);
/// The purple of the logo, muted so that the LED colours stand out.
const ACCENT: u32 = 0x7666d8;
const ACCENT_HOVER: u32 = 0x6a5acb;
const BACKGROUND: u32 = 0x0f0f13;
/// Cards and lines are translucent, so the glow behind them shines through.
const CARD: u32 = 0xffffff0b;
const LINE: u32 = 0xffffff12;
const TRACK: u32 = 0xffffff12;
const SELECTED: u32 = 0xffffff33;
const LABEL_WIDTH: f32 = 150.;
const MAX_LEDS_PER_SIDE: u16 = 200;

/// Space left above the Advanced card once it has moved to the top.
const ADVANCED_MARGIN: Pixels = px(16.);

/// The groups of settings under Advanced.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Picture,
    WhiteBalance,
    Strip,
    Layout,
}

/// The way the page scrolls while Advanced opens and closes.
#[derive(Clone, Copy, Default)]
struct Follow {
    /// Where the page was, and returns to.
    from: Pixels,
    /// Where it was when Advanced started to close.
    until: Option<Pixels>,
}

/// The open window, if any.
struct MainWindow(AnyWindowHandle);

impl Global for MainWindow {}

pub fn init(cx: &mut App) {
    gpui_component::init(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        let accent = rgb(ACCENT).into();
        theme.primary = accent;
        theme.primary_hover = rgb(ACCENT_HOVER).into();
        theme.primary_active = rgb(ACCENT_HOVER).into();
        theme.primary_foreground = rgb(0xffffff).into();
        theme.button_primary = accent;
        theme.button_primary_hover = rgb(ACCENT_HOVER).into();
        theme.button_primary_active = rgb(ACCENT_HOVER).into();
        theme.button_primary_foreground = rgb(0xffffff).into();
        theme.slider_bar = accent;
        theme.slider_thumb = rgb(0xffffff).into();
        theme.switch_thumb = rgb(0xffffff).into();
        theme.ring = accent;
        theme.background = rgb(BACKGROUND).into();
        theme.border = rgba(LINE).into();
        // Switches ease into place with a hint of spring.
        theme.motion.spring_move = Spring::new(Duration::from_millis(340))
            .with_damping(0.72)
            .with_epsilon(0.1);
    });
}

/// Brings the window to the front, opening it if needed.
pub fn show_window(cx: &mut App) {
    if let Some(handle) = cx.try_global::<MainWindow>().map(|w| w.0)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(600.), px(670.)),
            cx,
        ))),
        window_min_size: Some(size(px(520.), px(480.))),
        titlebar: Some(TitlebarOptions {
            title: Some("OpenGlow".into()),
            ..Default::default()
        }),
        app_id: Some("openglow".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        cx.set_global(MainWindow(window.window_handle()));
        let view = cx.new(|cx| MainView::new(window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| match opened.await {
        Ok(_) => cx.update(|cx| cx.activate(true)),
        Err(e) => log::error!("could not open the window: {e}"),
    })
    .detach();
}

/// An entry of a dropdown.
#[derive(Clone)]
struct Choice<T> {
    title: SharedString,
    value: T,
}

impl<T: Clone + PartialEq> SearchableListItem for Choice<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &T {
        &self.value
    }
}

type ChoiceState<T> = Entity<SelectState<Vec<Choice<T>>>>;

/// Why the strip is off or not following the screen.
#[derive(Clone)]
struct Notice {
    text: String,
    color: Hsla,
    /// Set if the user shared another screen than the chosen one.
    wrong_screen: Option<WrongScreen>,
}

struct MainView {
    status: Status,
    monitors: Vec<MonitorInfo>,
    autostart: bool,
    advanced: bool,
    tab: Tab,
    /// Side the contents of the tab come in from: 1 is right, -1 is left.
    tab_direction: f32,
    scroll: ScrollHandle,
    /// Where the Advanced card starts on the page.
    advanced_top: Rc<Cell<Pixels>>,
    /// Set while the page moves along with the Advanced card. Scrolling by hand
    /// ends that.
    follow: Option<Follow>,
    /// Kept while the notice folds away.
    last_notice: Option<Notice>,
    sliders: Vec<(Field, Entity<SliderState>)>,
    display: ChoiceState<Option<String>>,
    color_order: ChoiceState<ColorOrder>,
    color: Entity<ColorPickerState>,
    /// One LED count input per edge of the layout.
    counts: Vec<Entity<InputState>>,
    count_subscriptions: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
    _refresh: Task<()>,
}

impl MainView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let monitors = openglow_capture::list_monitors();
        let mut view = Self {
            status: cx.global::<Backend>().status(),
            autostart: cx.global::<Backend>().autostart.is_enabled(),
            advanced: false,
            tab: Tab::Picture,
            tab_direction: 1.,
            scroll: ScrollHandle::new(),
            advanced_top: Rc::default(),
            follow: None,
            last_notice: None,
            sliders: Vec::new(),
            display: cx.new(|cx| SelectState::new(Vec::new(), None, window, cx)),
            color_order: cx.new(|cx| SelectState::new(Vec::new(), None, window, cx)),
            color: cx.new(|cx| ColorPickerState::new(window, cx)),
            counts: Vec::new(),
            count_subscriptions: Vec::new(),
            _subscriptions: Vec::new(),
            _refresh: Self::refresh(window, cx),
            monitors,
        };
        view.build_controls(window, cx);
        view
    }

    fn settings(cx: &App) -> &Settings {
        cx.global::<Backend>().settings()
    }

    fn change(cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        update_settings(cx, change);
        cx.notify();
    }

    /// Creates every control from the current settings (at start and after a reset).
    fn build_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = Self::settings(cx).clone();
        let mut subscriptions = Vec::new();

        self.sliders = Field::ALL
            .into_iter()
            .map(|field| {
                let (min, max, step) = field.range();
                let state = cx.new(|_| {
                    SliderState::new()
                        .min(min)
                        .max(max)
                        .step(step)
                        .default_value(field.get(&settings).clamp(min, max))
                });
                subscriptions.push(cx.subscribe(&state, move |_, _, event: &SliderEvent, cx| {
                    if let SliderEvent::Change(SliderValue::Single(value)) = event {
                        let value = *value;
                        Self::change(cx, |s| field.set(s, value));
                    }
                }));
                (field, state)
            })
            .collect();

        self.display = select(
            display_choices(&self.monitors, settings.monitor.as_deref()),
            &settings.monitor,
            window,
            cx,
        );
        subscriptions.push(cx.subscribe(
            &self.display,
            |_, _, event: &SelectEvent<Vec<Choice<Option<String>>>>, cx| {
                if let SelectEvent::Confirm(Some(monitor)) = event {
                    let monitor = monitor.clone();
                    Self::change(cx, |s| s.monitor = monitor);
                }
            },
        ));

        self.color_order = select(color_order_choices(), &settings.color_order, window, cx);
        subscriptions.push(cx.subscribe(
            &self.color_order,
            |_, _, event: &SelectEvent<Vec<Choice<ColorOrder>>>, cx| {
                if let SelectEvent::Confirm(Some(order)) = event {
                    let order = *order;
                    Self::change(cx, |s| s.color_order = order);
                }
            },
        ));

        self.color = cx.new(|cx| {
            ColorPickerState::new(window, cx).default_value(preview::to_rgba(settings.static_color))
        });
        subscriptions.push(
            cx.subscribe(&self.color, |_, _, event: &ColorPickerEvent, cx| {
                if let ColorPickerEvent::Change(Some(color)) = event {
                    let color = from_rgba(color.to_rgb());
                    Self::change(cx, |s| s.static_color = color);
                }
            }),
        );

        self._subscriptions = subscriptions;
        self.build_counts(window, cx);
    }

    /// Creates the LED count inputs; needed whenever edges are added, moved or removed.
    fn build_counts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.count_subscriptions.clear();
        self.counts.clear();
        for (index, edge) in Self::settings(cx)
            .layout
            .edges
            .clone()
            .into_iter()
            .enumerate()
        {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(edge.count.to_string())
                    .step(NumberStep::Fixed(1.))
                    .min(1.)
                    .max(MAX_LEDS_PER_SIDE as f64)
            });
            self.count_subscriptions.push(cx.subscribe_in(
                &state,
                window,
                move |_, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(count) = parse_count(&state.read(cx).value()) {
                            Self::change(cx, |s| {
                                if let Some(edge) = s.layout.edges.get_mut(index) {
                                    edge.count = count;
                                }
                            });
                        }
                    }
                    // Leave no half-typed value behind.
                    InputEvent::Blur => {
                        if let Some(count) =
                            Self::settings(cx).layout.edges.get(index).map(|e| e.count)
                        {
                            state.update(cx, |state, cx| {
                                state.set_value(count.to_string(), window, cx)
                            });
                        }
                    }
                    _ => {}
                },
            ));
            self.counts.push(state);
        }
    }

    fn change_edges(
        &mut self,
        change: impl FnOnce(&mut Vec<Edge>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Self::change(cx, |s| change(&mut s.layout.edges));
        self.build_counts(window, cx);
    }

    /// Follows the engine while the window is visible; only changes are redrawn.
    fn refresh(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                let alive = this.update_in(cx, |view, window, cx| {
                    if !window.is_visible() {
                        return;
                    }
                    let status = cx.global::<Backend>().status();
                    let changed = status.colors != view.status.colors
                        || status.connected != view.status.connected
                        || status.error != view.status.error
                        || status.blackout != view.status.blackout
                        || (view.advanced && stats(&status) != stats(&view.status));
                    if changed {
                        view.status = status;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("Reset all settings?")
                .description("This also resets the LED layout.")
                .ok_text("Reset")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    view.update(cx, |view, cx| {
                        Self::change(cx, |s| *s = Settings::default());
                        view.build_controls(window, cx);
                    });
                    true
                })
        });
    }

    // ---- Rendering -----------------------------------------------------------

    fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        let (color, text) = match (&self.status.connected, &self.status.device) {
            (true, Some(device)) => (
                cx.theme().success,
                format!("Connected · {} LEDs", device.led_count),
            ),
            (true, None) => (cx.theme().success, "Connected".to_string()),
            (false, _) => (cx.theme().muted_foreground, "No strip found".to_string()),
        };
        h_flex()
            .justify_between()
            .child(div().text_lg().font_semibold().child("OpenGlow"))
            .child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(rgba(TRACK))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().size_1p5().rounded_full().bg(color))
                    .child(text),
            )
    }

    fn preview(&self, settings: &Settings) -> impl IntoElement {
        let monitor = self
            .monitors
            .iter()
            .find(|m| Some(&m.name) == settings.monitor.as_ref())
            .or_else(|| self.monitors.iter().find(|m| m.primary));
        let aspect = monitor
            .filter(|m| m.width > 0 && m.height > 0)
            .map_or(16. / 9., |m| m.width as f32 / m.height as f32);
        div().h(px(220.)).flex_none().child(preview::preview(
            &settings.layout,
            self.status.colors.clone(),
            aspect,
        ))
    }

    /// Why the strip is off or not following the screen, if that is the case.
    fn notice(&self, cx: &App) -> Option<Notice> {
        let settings = Self::settings(cx);
        if settings.mode == Mode::Screen
            && self.status.error.is_some()
            && let Some(wrong) = cx.global::<Backend>().wrong_screen()
        {
            return Some(Notice {
                text: wrong_screen_text(&wrong, settings.monitor.is_none()),
                color: cx.theme().foreground,
                wrong_screen: Some(wrong),
            });
        }
        let (text, color) = if let Some(error) = &self.status.error {
            (error.clone(), cx.theme().danger)
        } else if !self.status.blackout.is_empty() {
            let reasons: Vec<_> = self
                .status
                .blackout
                .iter()
                .map(|b| blackout_reason(*b))
                .collect();
            (
                format!("LEDs off: {}", reasons.join(", ")),
                cx.theme().muted_foreground,
            )
        } else {
            return None;
        };
        Some(Notice {
            text,
            color,
            wrong_screen: None,
        })
    }

    /// Follows the screen the user shared instead of the one in the settings.
    fn use_screen(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        Self::change(cx, |s| s.monitor = Some(name.to_string()));
        self.monitors = openglow_capture::list_monitors();
        self.build_controls(window, cx); // shows the new choice under Display
    }

    fn wrong_screen_buttons(&self, wrong: &WrongScreen, cx: &mut Context<Self>) -> Div {
        let picked = wrong.picked.clone();
        h_flex()
            .pt_3()
            .gap_2()
            .justify_center()
            .child(
                Button::new("use-shared-screen")
                    .label(format!("Use {}", display_name(&wrong.picked)))
                    .primary()
                    .small()
                    .on_click(
                        cx.listener(move |view, _, window, cx| {
                            view.use_screen(&picked, window, cx)
                        }),
                    ),
            )
            .child(
                Button::new("choose-screen-again")
                    .label("Choose again")
                    .small()
                    .on_click(|_, _, cx| cx.global::<Backend>().reselect_screen()),
            )
    }

    fn mode(&self, settings: &Settings, cx: &mut Context<Self>) -> impl IntoElement {
        const MODES: [(Mode, &str, &str); 3] = [
            (Mode::Screen, "Screen", "icons/monitor.svg"),
            (Mode::Static, "Colour", "icons/palette.svg"),
            (Mode::Off, "Off", "icons/power.svg"),
        ];
        MODES.into_iter().fold(
            Segmented::new("mode", rgb(ACCENT)),
            |modes, (mode, label, icon)| {
                modes.segment(label, settings.mode == mode, |button| {
                    button.icon(Icon::empty().path(icon)).on_click(cx.listener(
                        move |_, _, _, cx| {
                            Self::change(cx, |s| s.mode = mode);
                        },
                    ))
                })
            },
        )
    }

    fn style(&self, settings: &Settings, cx: &mut Context<Self>) -> impl IntoElement {
        let styles = [
            (
                "Game",
                "Instant, low latency",
                false,
                settings.smoothing_ms <= 80.,
            ),
            (
                "Movie",
                "Calm and smooth",
                true,
                settings.smoothing_ms >= 200.,
            ),
        ];
        styles.into_iter().fold(
            Segmented::new("style", rgba(SELECTED)).segment_width(64.),
            |control, (label, tooltip, movie, selected)| {
                control.segment(label, selected, |button| {
                    button.small().tooltip(tooltip).on_click(cx.listener(
                        move |view, _, window, cx| {
                            Self::change(cx, |s| {
                                s.smoothing_ms = if movie { 500. } else { 40. };
                                s.letterbox |= movie;
                            });
                            view.sync_slider(Field::Smoothing, window, cx);
                        },
                    ))
                })
            },
        )
    }

    fn display(&self) -> Div {
        row("Display")
            .child(
                div()
                    .flex_1()
                    .child(Select::new(&self.display).accessibility_label("Display")),
            )
            .when(cfg!(target_os = "linux"), |row| {
                row.child(
                    Button::new("reselect")
                        .label("Choose again")
                        .tooltip("Show the system's screen picker again")
                        .ghost()
                        .small()
                        .on_click(|_, _, cx| cx.global::<Backend>().reselect_screen()),
                )
            })
    }

    fn autostart(&self, cx: &mut Context<Self>) -> Div {
        toggle(
            "Start at login",
            "autostart",
            self.autostart,
            cx,
            |view, on, cx| {
                let autostart = &cx.global::<Backend>().autostart;
                autostart.set_enabled(on);
                view.autostart = autostart.is_enabled();
                cx.notify();
            },
        )
    }

    fn advanced_header(&self, openness: f32, cx: &mut Context<Self>) -> Div {
        let header = h_flex()
            .id("advanced-row")
            .min_h(px(32.))
            .justify_between()
            .cursor_pointer()
            .on_click(cx.listener(|view, _, _, cx| view.toggle_advanced(cx)))
            .child(div().text_sm().child("Advanced"))
            .child(
                Button::new("advanced")
                    .icon(Icon::new(IconName::ChevronDown).rotate(radians(PI * openness)))
                    .accessibility_label("Advanced")
                    .aria_expanded(self.advanced)
                    .ghost()
                    .small()
                    .on_click(cx.listener(|view, _, _, cx| {
                        // The row reacts to clicks as well.
                        cx.stop_propagation();
                        view.toggle_advanced(cx);
                    })),
            );
        div().child(header)
    }

    fn toggle_advanced(&mut self, cx: &mut Context<Self>) {
        self.advanced = !self.advanced;
        let scrolled = -self.scroll.offset().y;
        let follow = self.follow.get_or_insert(Follow {
            // The closed page is short: after scrolling by hand, go to its start.
            from: if self.advanced { scrolled } else { px(0.) },
            until: None,
        });
        follow.until = None;
        cx.notify();
    }

    /// Moves the page along with the Advanced card, so that it is in view, and
    /// returns the height the page needs to stay where it is.
    fn follow_advanced(&mut self, openness: f32) -> Pixels {
        let mut scrolled = -self.scroll.offset().y;
        if let Some(follow) = &mut self.follow {
            let from = follow.from;
            let until = if self.advanced {
                self.advanced_top.get() - ADVANCED_MARGIN
            } else {
                *follow
                    .until
                    .get_or_insert(from + (scrolled - from) / openness.max(0.01))
            };
            let top = from + (until - from) * openness;
            // The page itself limits this to how far it can scroll.
            self.scroll.set_offset(point(px(0.), -top));
            if !self.advanced {
                scrolled = top;
                if openness == 0. {
                    self.follow = None;
                }
            }
        }
        // Without this the tabs would move away from the pointer when a short
        // one is opened.
        if openness > 0. {
            self.scroll.bounds().size.height + scrolled
        } else {
            px(0.)
        }
    }

    fn sync_slider(&self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let value = field.get(Self::settings(cx));
        if let Some((_, state)) = self.sliders.iter().find(|(f, _)| *f == field) {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    fn slider(&self, field: Field, settings: &Settings, cx: &Context<Self>) -> Div {
        let state = self
            .sliders
            .iter()
            .find(|(f, _)| *f == field)
            .map(|(_, state)| state);
        row(field.label())
            .children(state.map(|state| {
                div()
                    .flex_1()
                    .child(Slider::new(state).accessibility_label(field.label()))
            }))
            .child(
                div()
                    .w(px(52.))
                    .text_sm()
                    .text_right()
                    .text_color(cx.theme().muted_foreground)
                    .child(field.format(field.get(settings))),
            )
    }

    fn advanced(&self, settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let rows = match self.tab {
            Tab::Picture => self.picture(settings, cx),
            Tab::WhiteBalance => self.white_balance(settings, cx),
            Tab::Strip => self.strip(settings, cx),
            Tab::Layout => self.layout(settings, cx),
        };
        let direction = self.tab_direction;
        let contents = v_flex()
            .children(rows.into_iter().map(divided))
            .with_animation(
                ("tab", self.tab as usize),
                Animation::new(Duration::from_millis(320)).with_easing(ease_out_quint()),
                move |contents, progress| {
                    contents
                        .relative()
                        .left(px(28. * direction * (1. - progress)))
                        .opacity(progress)
                },
            );
        v_flex()
            .child(div().px_4().pb_3().child(self.tabs(cx)))
            .child(Reveal::resizing("tab-contents", contents))
            .child(divided(self.footer(cx)))
            .into_any_element()
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const TABS: [(Tab, &str); 4] = [
            (Tab::Picture, "Picture"),
            (Tab::WhiteBalance, "White balance"),
            (Tab::Strip, "Strip"),
            (Tab::Layout, "LED layout"),
        ];
        TABS.into_iter().fold(
            Segmented::new("tabs", rgba(SELECTED)),
            |tabs, (tab, label)| {
                tabs.segment(label, self.tab == tab, |button| {
                    button.small().on_click(cx.listener(move |view, _, _, cx| {
                        if view.tab != tab {
                            let forward = tab as usize > view.tab as usize;
                            view.tab_direction = if forward { 1. } else { -1. };
                            view.tab = tab;
                            cx.notify();
                        }
                    }))
                })
            },
        )
    }

    fn picture(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<Div> {
        vec![
            self.slider(Field::Smoothing, settings, cx),
            with_hint(
                self.slider(Field::Vividness, settings, cx),
                "Brings out the colours in the picture and brightens dim scenes.",
                cx,
            ),
            with_hint(
                self.slider(Field::Ambience, settings, cx),
                "Adds light from the whole picture, so dark edges glow along with the scene.",
                cx,
            ),
            self.slider(Field::Saturation, settings, cx),
            self.slider(Field::Gamma, settings, cx),
            self.slider(Field::BlackLevel, settings, cx),
            self.slider(Field::Fps, settings, cx),
            toggle(
                "Ignore black bars",
                "letterbox",
                settings.letterbox,
                cx,
                |_, on, cx| Self::change(cx, |s| s.letterbox = on),
            ),
        ]
    }

    fn white_balance(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<Div> {
        vec![
            self.slider(Field::Red, settings, cx),
            self.slider(Field::Green, settings, cx),
            with_hint(
                self.slider(Field::Blue, settings, cx),
                "Show a white screen. If the strip looks yellow, lower red and green a little.",
                cx,
            ),
        ]
    }

    fn strip(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<Div> {
        vec![
            with_hint(
                self.slider(Field::PowerLimit, settings, cx),
                "Higher is brighter, but asks more of your USB port. 33 % is a safe value.",
                cx,
            ),
            row("Colour order").justify_between().child(
                div()
                    .w(px(120.))
                    .child(Select::new(&self.color_order).accessibility_label("Colour order")),
            ),
        ]
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(stats(&self.status)),
            )
            .child(
                Button::new("reset")
                    .label("Reset to defaults")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|view, _, window, cx| view.confirm_reset(window, cx))),
            )
    }

    fn layout(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<Div> {
        let total = settings.layout.led_count();
        let reported = self
            .status
            .device
            .as_ref()
            .map(|d| d.led_count as usize)
            .filter(|n| *n > 0 && *n != total);
        let (summary, color) = match reported {
            Some(reported) => (
                format!("{total} LEDs, but the strip reports {reported}"),
                cx.theme().warning,
            ),
            None => (format!("{total} LEDs"), cx.theme().muted_foreground),
        };
        let mut first = 1;
        let edges: Vec<_> = settings
            .layout
            .edges
            .iter()
            .zip(&self.counts)
            .enumerate()
            .map(|(index, (edge, count))| {
                let range = format!("{first}–{}", first + edge.count as usize - 1);
                first += edge.count as usize;
                self.edge(index, *edge, range, count, cx)
            })
            .collect();
        let buttons = h_flex()
            .min_h(px(32.))
            .gap_2()
            .child(
                Button::new("add-edge")
                    .label("Add side")
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.change_edges(
                            |edges| {
                                edges.push(Edge {
                                    side: Side::Bottom,
                                    count: 10,
                                })
                            },
                            window,
                            cx,
                        );
                    })),
            )
            .child(
                Button::new("test-pattern")
                    .label("Test pattern")
                    .tooltip("Left red, top green, right blue, bottom white")
                    .outline()
                    .small()
                    .on_click(|_, _, cx| cx.global::<Backend>().test_pattern()),
            )
            .child(div().flex_1())
            .child(div().text_sm().text_color(color).child(summary));
        let mut rows = edges;
        rows.push(with_hint(
            buttons,
            "Sides in the order the strip runs, starting at LED 1.",
            cx,
        ));
        rows.push(toggle(
            "Clockwise, seen from your seat",
            "clockwise",
            settings.layout.clockwise,
            cx,
            |_, on, cx| Self::change(cx, |s| s.layout.clockwise = on),
        ));
        rows.push(self.slider(Field::Depth, settings, cx));
        rows
    }

    fn edge(
        &self,
        index: usize,
        edge: Edge,
        range: String,
        count: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> Div {
        const SIDES: [(Side, &str); 4] = [
            (Side::Left, "Left"),
            (Side::Top, "Top"),
            (Side::Right, "Right"),
            (Side::Bottom, "Bottom"),
        ];
        h_flex()
            .gap_2()
            .child(
                div()
                    .w(px(56.))
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(range),
            )
            .child(SIDES.into_iter().fold(
                Segmented::new(("side", index), rgba(SELECTED)).segment_width(50.),
                |sides, (side, label)| {
                    sides.segment(label, edge.side == side, |button| {
                        button.xsmall().on_click(cx.listener(move |_, _, _, cx| {
                            Self::change(cx, |s| {
                                if let Some(edge) = s.layout.edges.get_mut(index) {
                                    edge.side = side;
                                }
                            });
                        }))
                    })
                },
            ))
            .child(
                div().w(px(96.)).child(
                    NumberInput::new(count)
                        .small()
                        .accessibility_label("Number of LEDs"),
                ),
            )
            .child(div().flex_1())
            .child(
                Button::new(("up", index))
                    .icon(IconName::ChevronUp)
                    .tooltip("Move up")
                    .ghost()
                    .small()
                    .disabled(index == 0)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.change_edges(|edges| edges.swap(index - 1, index), window, cx);
                    })),
            )
            .child(
                Button::new(("remove", index))
                    .icon(IconName::Close)
                    .tooltip("Remove")
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.change_edges(
                            |edges| {
                                edges.remove(index);
                            },
                            window,
                            cx,
                        );
                    })),
            )
    }
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Self::settings(cx).clone();
        let screen = fold("screen", settings.mode == Mode::Screen, window, cx, |cx| {
            let style = row("Style")
                .justify_between()
                .child(self.style(&settings, cx));
            v_flex()
                .child(divided(style))
                .child(divided(self.display()))
                .into_any_element()
        });
        let color = fold("colour", settings.mode == Mode::Static, window, cx, |_| {
            let picker = ColorPicker::new(&self.color).accessibility_label("Colour");
            divided(row("Colour").justify_between().child(picker)).into_any_element()
        });

        let notice = self.notice(cx);
        let has_notice = notice.is_some();
        self.last_notice = notice.or(self.last_notice.take());
        let notice = fold("notice", has_notice, window, cx, |cx| {
            div()
                .pt_4()
                .text_sm()
                .text_center()
                .children(self.last_notice.clone().map(|notice| {
                    v_flex()
                        .child(div().text_color(notice.color).child(notice.text))
                        .children(
                            notice
                                .wrong_screen
                                .map(|wrong| self.wrong_screen_buttons(&wrong, cx)),
                        )
                }))
                .into_any_element()
        });

        let openness = openness("advanced-arrow", self.advanced, window, cx);
        let page_height = self.follow_advanced(openness);
        let advanced = (openness > 0.)
            .then(|| Reveal::new("advanced-contents", openness, self.advanced(&settings, cx)));
        let (scroll, top) = (self.scroll.clone(), self.advanced_top.clone());
        let advanced = div()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(card) = bounds.first() {
                    top.set(card.top() - scroll.offset().y - scroll.bounds().top());
                }
            })
            .child(
                card()
                    .child(padded(self.advanced_header(openness, cx)))
                    .children(advanced),
            );

        let page = v_flex()
            .relative()
            .w_full()
            .max_w(px(680.))
            .mx_auto()
            .p_5()
            .gap_4()
            .child(self.header(cx))
            .child(v_flex().child(self.preview(&settings)).children(notice))
            .child(self.mode(&settings, cx))
            .child(
                card()
                    .child(padded(self.slider(Field::Brightness, &settings, cx)))
                    .children(screen)
                    .children(color),
            )
            .child(card().child(padded(self.autostart(cx))))
            .child(advanced);
        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .id("page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(cx.listener(|view, _, _, _| view.follow = None))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .min_h(page_height)
                            .child(preview::aura(&settings.layout, &self.status.colors))
                            .child(page),
                    ),
            )
    }
}

/// A rounded surface for rows.
fn card() -> Div {
    v_flex()
        .rounded_xl()
        .border_1()
        .border_color(rgba(LINE))
        .bg(rgba(CARD))
}

/// A row in a card.
fn padded(row: Div) -> Div {
    div().px_4().py_2().child(row)
}

/// A row in a card with a line above it.
fn divided(row: Div) -> Div {
    padded(row).border_t_1().border_color(rgba(LINE))
}

fn row(label: &'static str) -> Div {
    h_flex()
        .gap_4()
        .min_h(px(32.))
        .child(div().w(px(LABEL_WIDTH)).flex_none().text_sm().child(label))
}

fn with_hint(row: Div, hint: &'static str, cx: &App) -> Div {
    v_flex().child(row).child(
        div()
            .pb_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(hint),
    )
}

fn toggle(
    label: &'static str,
    id: &'static str,
    on: bool,
    cx: &mut Context<MainView>,
    change: impl Fn(&mut MainView, bool, &mut Context<MainView>) + 'static,
) -> Div {
    h_flex()
        .min_h(px(32.))
        .justify_between()
        .child(div().text_sm().child(label))
        .child(
            Switch::new(id)
                .checked(on)
                .accessibility_label(label)
                .on_change(cx.listener(move |view, on: &bool, _, cx| change(view, *on, cx))),
        )
}

fn select<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    current: &T,
    window: &mut Window,
    cx: &mut Context<MainView>,
) -> ChoiceState<T> {
    let selected = choices
        .iter()
        .position(|c| c.value == *current)
        .map(|row| IndexPath::default().row(row));
    cx.new(|cx| SelectState::new(choices, selected, window, cx))
}

/// The primary display, every connected one, and the saved one if it is gone.
fn wrong_screen_text(wrong: &WrongScreen, follows_primary: bool) -> String {
    format!(
        "You shared {}, but OpenGlow is set to {}{}.",
        display_name(&wrong.picked),
        display_name(&wrong.wanted),
        if follows_primary {
            ", your primary display"
        } else {
            ""
        },
    )
}

fn display_choices(monitors: &[MonitorInfo], saved: Option<&str>) -> Vec<Choice<Option<String>>> {
    let mut choices = vec![Choice {
        title: "Primary display".into(),
        value: None,
    }];
    choices.extend(monitors.iter().map(|m| Choice {
        title: format!("{} · {}×{}", display_name(&m.name), m.width, m.height).into(),
        value: Some(m.name.clone()),
    }));
    if let Some(saved) = saved.filter(|saved| !monitors.iter().any(|m| m.name == *saved)) {
        choices.push(Choice {
            title: format!("{} · not connected", display_name(saved)).into(),
            value: Some(saved.to_string()),
        });
    }
    choices
}

/// `\\.\DISPLAY1` → `DISPLAY1`.
fn display_name(name: &str) -> &str {
    name.strip_prefix(r"\\.\").unwrap_or(name)
}

fn color_order_choices() -> Vec<Choice<ColorOrder>> {
    [
        ("RGB", ColorOrder::Rgb),
        ("RBG", ColorOrder::Rbg),
        ("GRB", ColorOrder::Grb),
        ("GBR", ColorOrder::Gbr),
        ("BRG", ColorOrder::Brg),
        ("BGR", ColorOrder::Bgr),
    ]
    .map(|(title, value)| Choice {
        title: title.into(),
        value,
    })
    .into()
}

fn parse_count(text: &str) -> Option<u16> {
    text.trim()
        .parse()
        .ok()
        .filter(|count| (1..=MAX_LEDS_PER_SIDE).contains(count))
}

fn from_rgba(color: gpui::Rgba) -> Rgb {
    let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    Rgb::new(channel(color.r), channel(color.g), channel(color.b))
}

fn blackout_reason(blackout: Blackout) -> &'static str {
    match blackout {
        Blackout::Shutdown => "shutting down",
        Blackout::Sleep => "sleeping",
        Blackout::DisplayOff => "display is off",
        Blackout::Locked => "screen is locked",
        Blackout::Screensaver => "screensaver is on",
    }
}

fn stats(status: &Status) -> String {
    let mut parts = vec![
        format!("{:.0} updates/s", status.fps),
        format!("{:.0} frames/s", status.capture_fps),
        format!("{:.1} ms CPU", status.frame_ms),
    ];
    if let Some(device) = &status.device {
        parts.push(format!("firmware {}", device.firmware));
    }
    if status.crop.top > 0. || status.crop.left > 0. {
        parts.push("ignoring black bars".into());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str) -> MonitorInfo {
        MonitorInfo {
            name: name.into(),
            width: 2560,
            height: 1440,
            primary: true,
            hdr: false,
        }
    }

    #[test]
    fn a_disconnected_display_stays_selectable() {
        let choices = display_choices(&[monitor("DP-1")], Some("DP-2"));
        assert_eq!(choices.len(), 3);
        assert_eq!(choices[2].value.as_deref(), Some("DP-2"));
        assert!(choices[2].title.contains("not connected"));
        assert_eq!(display_choices(&[monitor("DP-1")], Some("DP-1")).len(), 2);
    }

    #[test]
    fn a_wrong_screen_is_explained() {
        let wrong = WrongScreen {
            picked: "DP-2".into(),
            wanted: "DP-1".into(),
        };
        assert_eq!(
            wrong_screen_text(&wrong, true),
            "You shared DP-2, but OpenGlow is set to DP-1, your primary display."
        );
        assert_eq!(
            wrong_screen_text(&wrong, false),
            "You shared DP-2, but OpenGlow is set to DP-1."
        );
    }

    #[test]
    fn windows_display_names_are_shortened() {
        assert_eq!(
            display_choices(&[monitor(r"\\.\DISPLAY1")], None)[1].title,
            "DISPLAY1 · 2560×1440"
        );
    }

    #[test]
    fn led_counts_outside_the_range_are_ignored() {
        assert_eq!(parse_count(" 29 "), Some(29));
        for text in ["", "0", "201", "-1", "abc"] {
            assert_eq!(parse_count(text), None, "{text}");
        }
    }

    #[test]
    fn colours_survive_the_colour_picker() {
        for color in [
            Rgb::new(255, 140, 60),
            Rgb::new(0, 0, 0),
            Rgb::new(1, 254, 127),
        ] {
            let hsla: gpui::Hsla = preview::to_rgba(color).into();
            assert_eq!(from_rgba(hsla.to_rgb()), color);
        }
    }
}
