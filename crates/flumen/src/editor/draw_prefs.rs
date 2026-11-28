//! The drawing settings every note shares, kept in `drawing.json` beside the
//! database: what each tool draws with, the custom colours used lately, and
//! whether note pages take Vim's keys.
//! They are preferences, not note content, so a lost file costs only them.

use std::path::PathBuf;

use flumen_model::{Dash, Fill, InkColor, InkWidth, LineStyle, Look, Rough};
use gpui::{App, Global};
use serde_json::{Value, json};

use super::ink::{DrawStyle, PenStyle};

/// How many custom colours the picker keeps.
pub const RECENT_MOST: usize = 8;

/// The saved settings and where they live.
pub struct DrawPrefs {
    pub style: DrawStyle,
    pub recent: Vec<[u8; 3]>,
    /// Whether note spaces show the dot grid, as they do until it is
    /// turned off.
    pub dots: bool,
    /// Whether what moves on a note space snaps to the grid's spacing,
    /// which is off until it is turned on.
    pub snap: bool,
    /// Whether note pages take Vim's keys, which is off until it is
    /// turned on.
    pub vim: bool,
    path: Option<PathBuf>,
}

impl Global for DrawPrefs {}

/// Reads the settings saved in `path`, or the first-run ones.
pub fn load(path: PathBuf, cx: &mut App) {
    let saved = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let (style, recent) = saved.as_ref().map_or_else(
        || (DrawStyle::default(), vec![]),
        |value| (style_from(value), recent_from(value)),
    );
    let (dots, snap) = saved.as_ref().map_or((true, false), grid_from);
    let vim = saved
        .as_ref()
        .and_then(|value| value.get("vim"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    cx.set_global(DrawPrefs {
        style,
        recent,
        dots,
        snap,
        vim,
        path: Some(path),
    });
}

/// Whether the dots show and whether moves snap, from a saved file. A file
/// from before the two were apart says `grid`, which meant both: whoever
/// had it on keeps snapping, and everyone gets the dots.
fn grid_from(value: &Value) -> (bool, bool) {
    let flag = |key: &str| value.get(key).and_then(Value::as_bool);
    let dots = flag("dots").unwrap_or(true);
    let snap = flag("snap").or_else(|| flag("grid")).unwrap_or(false);
    (dots, snap)
}

/// The saved style, or the first-run one where none was loaded.
pub fn style(cx: &App) -> DrawStyle {
    cx.try_global::<DrawPrefs>()
        .map_or_else(DrawStyle::default, |prefs| prefs.style)
}

/// The custom colours used lately, newest first.
pub fn recent(cx: &App) -> Vec<[u8; 3]> {
    cx.try_global::<DrawPrefs>()
        .map_or_else(Vec::new, |prefs| prefs.recent.clone())
}

/// Saves `style` for every note and the next launch.
pub fn save_style(style: DrawStyle, cx: &mut App) {
    if let Some(prefs) = cx.try_global::<DrawPrefs>()
        && prefs.style == style
    {
        return;
    }
    update(cx, |prefs| prefs.style = style);
}

/// Whether note spaces show the dot grid: yes until it is turned off, and
/// before the settings are loaded.
pub fn dots(cx: &App) -> bool {
    cx.try_global::<DrawPrefs>().is_none_or(|prefs| prefs.dots)
}

/// Shows or hides the dot grid on every note space, for the next launch
/// too.
pub fn set_dots(on: bool, cx: &mut App) {
    update(cx, |prefs| prefs.dots = on);
}

/// Whether what moves on a note space snaps to the grid.
pub fn snap(cx: &App) -> bool {
    cx.try_global::<DrawPrefs>().is_some_and(|prefs| prefs.snap)
}

/// Turns snapping to the grid on or off on every note space, for the next
/// launch too.
pub fn set_snap(on: bool, cx: &mut App) {
    update(cx, |prefs| prefs.snap = on);
}

/// Whether note pages take Vim's keys.
pub fn vim(cx: &App) -> bool {
    cx.try_global::<DrawPrefs>().is_some_and(|prefs| prefs.vim)
}

/// Turns Vim mode on or off on every note page, for the next launch too.
pub fn set_vim(on: bool, cx: &mut App) {
    update(cx, |prefs| prefs.vim = on);
}

/// Puts `rgb` first among the custom colours.
pub fn remember_color(rgb: [u8; 3], cx: &mut App) {
    update(cx, |prefs| {
        prefs.recent.retain(|kept| *kept != rgb);
        prefs.recent.insert(0, rgb);
        prefs.recent.truncate(RECENT_MOST);
    });
}

fn update(cx: &mut App, change: impl FnOnce(&mut DrawPrefs)) {
    if !cx.has_global::<DrawPrefs>() {
        return;
    }
    let prefs = cx.global_mut::<DrawPrefs>();
    change(prefs);
    if let Some(path) = &prefs.path {
        let text = to_json(prefs).to_string();
        // A failed save costs the preference and nothing else.
        let _ = std::fs::write(path, text);
    }
}

fn pen_json(pen: &PenStyle) -> Value {
    json!({
        "width": pen.width.key(),
        "color": pen.color.key(),
        "opacity": pen.opacity,
    })
}

fn to_json(prefs: &DrawPrefs) -> Value {
    let style = &prefs.style;
    let look = &style.look;
    json!({
        "pen": pen_json(&style.pen),
        "highlighter": pen_json(&style.highlighter),
        "eraser": style.eraser.key(),
        "speed": style.speed,
        "line": style.line.key(),
        "look": {
            "stroke": look.stroke.key(),
            "fill": look.fill.key(),
            "fill_color": look.fill_color.key(),
            "width": look.width.key(),
            "dash": look.dash.key(),
            "rough": look.rough.key(),
            "round": look.round,
            "opacity": look.opacity,
        },
        "recent": prefs.recent.iter().map(|rgb| flumen_model::hex(*rgb)).collect::<Vec<_>>(),
        "dots": prefs.dots,
        "snap": prefs.snap,
        "vim": prefs.vim,
    })
}

fn pen_from(value: &Value, base: PenStyle) -> PenStyle {
    PenStyle {
        width: word(value, "width")
            .and_then(InkWidth::from_key)
            .unwrap_or(base.width),
        color: word(value, "color")
            .and_then(InkColor::from_key)
            .unwrap_or(base.color),
        opacity: opacity(value).unwrap_or(base.opacity),
    }
}

fn word<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn opacity(value: &Value) -> Option<u8> {
    let percent = value.get("opacity")?.as_u64()?;
    u8::try_from(percent)
        .ok()
        .filter(|percent| flumen_model::OPACITY.contains(percent))
}

fn style_from(value: &Value) -> DrawStyle {
    let first = DrawStyle::default();
    let look = value.get("look").unwrap_or(&Value::Null);
    DrawStyle {
        pen: value
            .get("pen")
            .map_or(first.pen, |pen| pen_from(pen, first.pen)),
        highlighter: value
            .get("highlighter")
            .map_or(first.highlighter, |pen| pen_from(pen, first.highlighter)),
        eraser: word(value, "eraser")
            .and_then(InkWidth::from_key)
            .unwrap_or(first.eraser),
        speed: value
            .get("speed")
            .and_then(Value::as_bool)
            .unwrap_or(first.speed),
        line: word(value, "line")
            .and_then(LineStyle::from_key)
            .unwrap_or(first.line),
        look: Look {
            stroke: word(look, "stroke")
                .and_then(InkColor::from_key)
                .unwrap_or(first.look.stroke),
            fill: word(look, "fill")
                .and_then(Fill::from_key)
                .unwrap_or(first.look.fill),
            fill_color: word(look, "fill_color")
                .and_then(InkColor::from_key)
                .unwrap_or(first.look.fill_color),
            width: word(look, "width")
                .and_then(InkWidth::from_key)
                .unwrap_or(first.look.width),
            dash: word(look, "dash")
                .and_then(Dash::from_key)
                .unwrap_or(first.look.dash),
            rough: word(look, "rough")
                .and_then(Rough::from_key)
                .unwrap_or(first.look.rough),
            round: look
                .get("round")
                .and_then(Value::as_bool)
                .unwrap_or(first.look.round),
            opacity: opacity(look).unwrap_or(first.look.opacity),
            gradient: None,
        },
    }
}

fn recent_from(value: &Value) -> Vec<[u8; 3]> {
    value
        .get("recent")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter_map(flumen_model::parse_hex)
                .take(RECENT_MOST)
                .collect()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flumen_model::{TagColor, Tint};

    fn prefs(style: DrawStyle, recent: Vec<[u8; 3]>) -> DrawPrefs {
        DrawPrefs {
            style,
            recent,
            dots: false,
            snap: true,
            vim: false,
            path: None,
        }
    }

    #[test]
    fn the_dots_show_and_snapping_is_off_until_changed() {
        assert_eq!(grid_from(&json!({})), (true, false), "a first run");
        assert_eq!(
            grid_from(&json!({ "grid": false })),
            (true, false),
            "a file from before the switch was apart gets the dots"
        );
        assert_eq!(
            grid_from(&json!({ "grid": true })),
            (true, true),
            "and whoever had the grid on keeps snapping"
        );
        let saved = to_json(&prefs(DrawStyle::default(), vec![]));
        assert_eq!(grid_from(&saved), (false, true), "both survive the file");
    }

    #[test]
    fn every_setting_survives_the_file() {
        let style = DrawStyle {
            pen: PenStyle {
                width: InkWidth::Bold,
                color: InkColor::Custom([1, 2, 3]),
                opacity: 70,
            },
            highlighter: PenStyle {
                width: InkWidth::Fine,
                color: InkColor::Tint(Tint::Tag(TagColor::Pink)),
                opacity: 30,
            },
            eraser: InkWidth::Bold,
            look: Look {
                stroke: InkColor::Red,
                fill: Fill::Cross,
                fill_color: InkColor::Custom([9, 8, 7]),
                width: InkWidth::Fine,
                dash: Dash::Dotted,
                rough: Rough::Full,
                round: true,
                opacity: 50,
                gradient: None,
            },
            line: LineStyle::Elbow,
            speed: false,
        };
        let recent = vec![[10, 20, 30], [40, 50, 60]];
        let value = to_json(&prefs(style, recent.clone()));
        assert_eq!(style_from(&value), style);
        assert_eq!(recent_from(&value), recent);
    }

    #[test]
    fn a_damaged_file_falls_back_a_setting_at_a_time() {
        let value = json!({
            "pen": { "width": "huge", "color": "red", "opacity": 3 },
            "look": { "dash": "dashed" },
            "recent": ["#112233", "not a colour"],
        });
        let style = style_from(&value);
        let first = DrawStyle::default();
        assert_eq!(style.pen.width, first.pen.width, "an unknown width");
        assert_eq!(style.pen.color, InkColor::Red);
        assert_eq!(style.pen.opacity, first.pen.opacity, "out of range");
        assert_eq!(style.look.dash, Dash::Dashed);
        assert_eq!(style.look.rough, first.look.rough, "missing");
        assert_eq!(recent_from(&value), vec![[0x11, 0x22, 0x33]]);
    }
}
