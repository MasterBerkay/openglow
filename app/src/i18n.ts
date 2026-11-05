export type Lang = "nl" | "en";

const nl = {
  mode_screen: "Scherm",
  mode_static: "Kleur",
  mode_off: "Uit",
  preset_game: "Game",
  preset_game_hint: "Direct, weinig vertraging",
  preset_movie: "Film",
  preset_movie_hint: "Rustig en vloeiend",
  static_color: "Kleur",
  tab_picture: "Beeld",
  tab_strip: "Strip",
  tab_layout: "Indeling",
  brightness: "Helderheid",
  smoothing_ms: "Vloeiendheid",
  ambience: "Sfeer",
  ambience_hint: "Mengt de kleur van het hele beeld bij elke LED. 0 % = puur de rand van het beeld, hoger = de kamer neemt de sfeer van de scène over.",
  saturation: "Verzadiging",
  gamma: "Contrast (gamma)",
  black_level: "Zwartniveau",
  fps: "Updates per seconde",
  letterbox: "Zwarte balken negeren",
  letterbox_hint: "Bij films en 4:3 de rand van het echte beeld gebruiken",
  monitor: "Scherm",
  monitor_primary: "hoofdscherm",
  power_limit: "Stroomlimiet",
  power_hint: "Maximaal totaal vermogen van de strip. 33 % is even veilig als DX Light, maar wit blijft wit. Hoger = feller, vraagt meer van je USB-poort.",
  wb_r: "Witbalans rood",
  wb_g: "Witbalans groen",
  wb_b: "Witbalans blauw",
  color_order: "Kleurvolgorde",
  layout_hint: "Zijkanten in de volgorde waarin de strip loopt, vanaf LED 1.",
  side_left: "Links",
  side_top: "Boven",
  side_right: "Rechts",
  side_bottom: "Onder",
  add_edge: "+ Zijkant",
  test_pattern: "Testpatroon",
  clockwise: "Met de klok mee",
  clockwise_hint: "Gezien vanaf je stoel",
  depth: "Randdiepte",
  led_total: "Totaal {n} LEDs",
  led_mismatch: "Totaal {n} LEDs, maar de strip meldt {m}.",
  reset: "Standaardinstellingen",
  reset_confirm: "Alle instellingen terugzetten?",
  connected: "Verbonden",
  leds: "LEDs",
  firmware: "firmware",
  not_connected: "Geen strip gevonden",
  stats: "{sent} updates/s · {cap} schermbeelden/s · {ms} ms CPU",
  bars_tb: "zwarte balken boven/onder {v} % genegeerd",
  bars_lr: "zwarte balken links/rechts {v} % genegeerd",
  paused: "LEDs uit: {why}",
  why_shutdown: "pc wordt afgesloten",
  why_sleep: "slaapstand",
  why_display_off: "scherm staat uit",
  why_locked: "pc is vergrendeld",
  why_screensaver: "screensaver actief",
};

const en: typeof nl = {
  mode_screen: "Screen",
  mode_static: "Colour",
  mode_off: "Off",
  preset_game: "Game",
  preset_game_hint: "Instant, low latency",
  preset_movie: "Movie",
  preset_movie_hint: "Calm and smooth",
  static_color: "Colour",
  tab_picture: "Picture",
  tab_strip: "Strip",
  tab_layout: "Layout",
  brightness: "Brightness",
  smoothing_ms: "Smoothing",
  ambience: "Ambience",
  ambience_hint: "Mixes the colour of the whole picture into every LED. 0 % = pure edge colour, higher = the room takes on the mood of the scene.",
  saturation: "Saturation",
  gamma: "Contrast (gamma)",
  black_level: "Black level",
  fps: "Updates per second",
  letterbox: "Ignore black bars",
  letterbox_hint: "Use the edge of the real picture for films and 4:3 content",
  monitor: "Display",
  monitor_primary: "primary",
  power_limit: "Power limit",
  power_hint: "Maximum total output of the strip. 33 % is as safe as DX Light, but white stays white. Higher = brighter and asks more of your USB port.",
  wb_r: "White balance red",
  wb_g: "White balance green",
  wb_b: "White balance blue",
  color_order: "Colour order",
  layout_hint: "Sides in the order the strip runs, starting at LED 1.",
  side_left: "Left",
  side_top: "Top",
  side_right: "Right",
  side_bottom: "Bottom",
  add_edge: "+ Side",
  test_pattern: "Test pattern",
  clockwise: "Clockwise",
  clockwise_hint: "Seen from your seat",
  depth: "Edge depth",
  led_total: "{n} LEDs in total",
  led_mismatch: "{n} LEDs in total, but the strip reports {m}.",
  reset: "Reset to defaults",
  reset_confirm: "Reset all settings?",
  connected: "Connected",
  leds: "LEDs",
  firmware: "firmware",
  not_connected: "No strip found",
  stats: "{sent} updates/s · {cap} frames/s · {ms} ms CPU",
  bars_tb: "ignoring black bars top/bottom {v} %",
  bars_lr: "ignoring black bars left/right {v} %",
  paused: "LEDs off: {why}",
  why_shutdown: "shutting down",
  why_sleep: "sleep",
  why_display_off: "display is off",
  why_locked: "PC is locked",
  why_screensaver: "screensaver running",
};

export type Key = keyof typeof nl;
const dicts: Record<Lang, typeof nl> = { nl, en };

let lang: Lang =
  (localStorage.getItem("lang") as Lang | null) ??
  (navigator.language.toLowerCase().startsWith("nl") ? "nl" : "en");

export const getLang = () => lang;
export function setLang(l: Lang) {
  lang = l;
  localStorage.setItem("lang", l);
  document.documentElement.lang = l;
}

export function t(key: Key, vars: Record<string, string | number> = {}): string {
  let s = dicts[lang][key] ?? key;
  for (const [k, v] of Object.entries(vars)) s = s.replace(`{${k}}`, String(v));
  return s;
}
