//! Stream settings edited from the home dock and stored in `stream.json`.
//! Bit rate, frame rate, and the GeForce NOW resolution are sent on the next
//! session. Render size, VSync, and the controller layout stay on the device.

use crate::core_client::{self as core};
use crate::gl::Painter;
use crate::text::Weight;
use crate::theme::{self, *};
use serde_json::{Value, json};
use std::path::PathBuf;

pub const ROWS: usize = 9;
pub const SERVER_ROW: usize = 7;
pub const SIGN_OUT_ROW: usize = 8;

const BITRATE_MIN: f64 = 5.0;
const BITRATE_MAX: f64 = 100.0;
const FRAME_RATES: [u64; 3] = [30, 60, 120];

#[derive(Clone)]
pub struct Profile {
    pub codec: String,
    pub color_quality: String,
    pub resolution: String,
    pub aspect_ratio: String,
    pub fps: u64,
    pub max_bitrate_mbps: f64,
    /// Size the decoded picture is color-converted to. `native` keeps the frame.
    pub render_resolution: String,
    /// Entitled GeForce NOW sizes, smallest first. Empty until the account is read.
    pub resolutions: Vec<String>,
    pub vsync: bool,
    /// Off uses the Nintendo face labels printed on most handhelds.
    pub xbox_layout: bool,
    /// On keeps a live session running with no controller or pointer input.
    pub anti_afk: bool,
    display: (u32, u32),
}

impl Profile {
    fn fallback_for_display(display: (u32, u32)) -> Self {
        Self {
            codec: "h264".into(),
            color_quality: "8bit_420".into(),
            resolution: String::new(),
            aspect_ratio: aspect_for_display(display),
            fps: 30,
            max_bitrate_mbps: 10.0,
            render_resolution: "native".into(),
            resolutions: Vec::new(),
            vsync: false,
            xbox_layout: false,
            anti_afk: false,
            display,
        }
    }

    pub fn label(&self) -> String {
        format!("{} @ {} fps", self.resolution.replace('x', "×"), self.fps)
    }

    /// Values the core understands. Local display settings stay out of this list.
    pub fn settings(&self) -> [(&'static str, Value); 6] {
        [
            ("codec", json!(self.codec)),
            ("colorQuality", json!(self.color_quality)),
            ("resolution", json!(self.resolution)),
            ("aspectRatio", json!(self.aspect_ratio)),
            ("fps", json!(self.fps)),
            ("maxBitrateMbps", bitrate_json(self.max_bitrate_mbps)),
        ]
    }

    /// 640×480, the detected display size, and Native stay available.
    /// The account's GeForce NOW sizes are added between them.
    fn render_choices(&self) -> Vec<String> {
        let mut choices = vec!["640x480".to_owned()];
        let display_size = format!("{}x{}", self.display.0, self.display.1);
        if resolution_ok(&display_size)
            && !choices
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&display_size))
        {
            choices.push(display_size);
        }
        for size in &self.resolutions {
            if !choices
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(size))
            {
                choices.push(size.clone());
            }
        }
        choices.push("native".to_owned());
        choices
    }

    pub fn nudge(&mut self, row: usize, delta: i32) {
        match row {
            0 => self.max_bitrate_mbps = step_bitrate(self.max_bitrate_mbps, delta),
            1 => self.fps = step_u64(&FRAME_RATES, self.fps, delta),
            2 => {
                let choices: Vec<&str> = self.resolutions.iter().map(String::as_str).collect();
                if choices.is_empty() {
                    return;
                }
                self.resolution = step_str(&choices, &self.resolution, delta).to_owned();
                self.aspect_ratio = aspect_for(&self.resolution);
            }
            3 => {
                let choices = self.render_choices();
                let choices: Vec<&str> = choices.iter().map(String::as_str).collect();
                self.render_resolution =
                    step_str(&choices, &self.render_resolution, delta).to_owned();
            }
            4 => self.vsync = !self.vsync,
            5 => self.xbox_layout = !self.xbox_layout,
            6 => self.anti_afk = !self.anti_afk,
            _ => {}
        }
    }

    fn row_value(&self, row: usize) -> String {
        match row {
            0 => format!("{} Mbps", bitrate_text(self.max_bitrate_mbps)),
            1 => format!("{} FPS", self.fps),
            2 => {
                if self.resolution.is_empty() {
                    "Loading…".into()
                } else {
                    format!(
                        "{} · {}",
                        pretty_size(&self.resolution),
                        aspect_for(&self.resolution)
                    )
                }
            }
            3 => {
                if self.render_resolution.eq_ignore_ascii_case("native") {
                    "Native".into()
                } else {
                    format!(
                        "{} · {}",
                        pretty_size(&self.render_resolution),
                        aspect_for(&self.render_resolution)
                    )
                }
            }
            4 => {
                if self.vsync {
                    "On".into()
                } else {
                    "Off".into()
                }
            }
            5 => {
                if self.xbox_layout {
                    "Xbox".into()
                } else {
                    "Nintendo".into()
                }
            }
            6 => {
                if self.anti_afk {
                    "On".into()
                } else {
                    "Off".into()
                }
            }
            _ => String::new(),
        }
    }

    fn document(&self) -> String {
        serde_json::to_string_pretty(&json!({
            "codec": self.codec,
            "colorQuality": self.color_quality,
            "resolution": self.resolution,
            "aspectRatio": self.aspect_ratio,
            "fps": self.fps,
            "maxBitrateMbps": bitrate_json(self.max_bitrate_mbps),
            "renderResolution": self.render_resolution,
            "vsync": self.vsync,
            "xboxLayout": self.xbox_layout,
            "antiAfk": self.anti_afk,
        }))
        .unwrap_or_else(|_| "{}".into())
    }

    pub fn apply_resolutions(&mut self, resolutions: Vec<String>) {
        self.resolutions = resolutions;
        if self
            .resolutions
            .iter()
            .any(|item| item.eq_ignore_ascii_case(&self.resolution))
        {
            return;
        }
        let Some(chosen) = choose_default_resolution(&self.resolutions, self.display) else {
            return;
        };
        eprintln!(
            "settings: resolution {} is not on this account, using {chosen}",
            if self.resolution.is_empty() {
                "unset"
            } else {
                self.resolution.as_str()
            }
        );
        self.resolution = chosen;
        self.aspect_ratio = aspect_for(&self.resolution);
        self.save();
    }

    pub fn save(&self) {
        let path = config_path();
        match std::fs::write(&path, self.document()) {
            Ok(()) => eprintln!("settings: wrote {}", path.display()),
            Err(error) => eprintln!("settings: could not write {}: {error}", path.display()),
        }
    }
}

pub fn load(display: (u32, u32)) -> Profile {
    let path = config_path();
    let fallback = Profile::fallback_for_display(display);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => return fallback,
    };
    let Some((profile, should_save)) = load_from_str(&text, display) else {
        eprintln!(
            "settings: {} is not JSON, using the defaults",
            path.display()
        );
        return fallback;
    };
    eprintln!(
        "settings: {} · {} at {} fps, {} Mbps, render {}, vsync {}, {}, anti-afk {}",
        profile.resolution,
        profile.codec,
        profile.fps,
        bitrate_text(profile.max_bitrate_mbps),
        if profile.render_resolution.eq_ignore_ascii_case("native") {
            "native".to_owned()
        } else {
            profile.render_resolution.clone()
        },
        if profile.vsync { "on" } else { "off" },
        if profile.xbox_layout {
            "xbox layout"
        } else {
            "nintendo layout"
        },
        if profile.anti_afk { "on" } else { "off" }
    );
    if should_save {
        profile.save();
    }
    profile
}

fn load_from_str(text: &str, display: (u32, u32)) -> Option<(Profile, bool)> {
    let fallback = Profile::fallback_for_display(display);
    let value = serde_json::from_str::<Value>(text).ok()?;
    let mut profile = Profile {
        codec: text_or(&value, "codec", &fallback.codec),
        color_quality: text_or(&value, "colorQuality", &fallback.color_quality),
        resolution: text_or(&value, "resolution", &fallback.resolution),
        // Left empty when missing so it is derived below from the saved
        // resolution first, and from the display only when none is valid.
        aspect_ratio: text_or(&value, "aspectRatio", ""),
        fps: value
            .get("fps")
            .and_then(|item| {
                item.as_u64()
                    .or_else(|| item.as_f64().map(|fps| fps.round() as u64))
            })
            .filter(|fps| (30..=360).contains(fps))
            .unwrap_or(fallback.fps),
        max_bitrate_mbps: value
            .get("maxBitrateMbps")
            .and_then(Value::as_f64)
            .filter(|bitrate| bitrate.is_finite() && (5.0..=100.0).contains(bitrate))
            .map(snap_bitrate)
            .unwrap_or(fallback.max_bitrate_mbps),
        render_resolution: text_or(&value, "renderResolution", &fallback.render_resolution),
        resolutions: Vec::new(),
        vsync: value
            .get("vsync")
            .and_then(Value::as_bool)
            .unwrap_or(fallback.vsync),
        xbox_layout: value
            .get("xboxLayout")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        anti_afk: value
            .get("antiAfk")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        display,
    };
    if !resolution_ok(&profile.resolution) {
        profile.resolution.clear();
    }
    if !matches!(
        profile.aspect_ratio.as_str(),
        "16:9" | "16:10" | "21:9" | "32:9" | "4:3"
    ) {
        profile.aspect_ratio = if profile.resolution.is_empty() {
            aspect_for_display(display)
        } else {
            aspect_for(&profile.resolution)
        };
    }
    if !render_ok(&profile.render_resolution) {
        profile.render_resolution = fallback.render_resolution.clone();
    }
    let replaced_render = profile.render_resolution.eq_ignore_ascii_case("640x480");
    if replaced_render {
        profile.render_resolution = "native".into();
    }
    let missing_local = value.get("renderResolution").is_none()
        || value.get("vsync").is_none()
        || value.get("xboxLayout").is_none()
        || value.get("antiAfk").is_none();
    Some((profile, missing_local || replaced_render))
}

#[derive(Clone, Copy)]
pub struct Playtime {
    pub remaining: f64,
    pub total: f64,
    pub unlimited: bool,
    pub session_limit_secs: Option<u64>,
}

pub fn playtime_from_subscription(value: &Value) -> Option<Playtime> {
    let subscription = value.get("subscription").filter(|item| item.is_object())?;
    Some(Playtime {
        remaining: subscription["remainingHours"]
            .as_f64()
            .unwrap_or(0.0)
            .max(0.0),
        total: subscription["totalHours"].as_f64().unwrap_or(0.0).max(0.0),
        unlimited: subscription["isUnlimited"].as_bool().unwrap_or(false),
        session_limit_secs: session_limit_secs(
            subscription["membershipTier"].as_str().unwrap_or(""),
        ),
    })
}

pub fn session_limit_secs(tier: &str) -> Option<u64> {
    match tier.to_ascii_uppercase().as_str() {
        "FREE" | "BASIC" => Some(60 * 60),
        "PERFORMANCE" | "PRIORITY" | "FOUNDERS" => Some(6 * 60 * 60),
        "ULTIMATE" => Some(8 * 60 * 60),
        _ => None,
    }
}

pub fn draw(
    painter: &mut Painter,
    clock: &theme::Clock,
    profile: &Profile,
    selected: usize,
    server: &str,
    playtime: Option<Playtime>,
) {
    theme::draw_header(painter, clock);
    painter.text(EDGE, 68.0, 20.0, Weight::Black, "Settings", TEXT);
    let list_top = draw_playtime(painter, playtime);
    let row_height = 46.0;
    let row_fill = 42.0;
    let text_size = 17.0;
    let list_height = separator_y() - list_top;
    let visible = (list_height / row_height).floor().max(1.0) as usize;
    let start = list_start(selected, visible);
    painter.clip(0.0, list_top, canvas().0, list_height);
    for row in start..(start + visible).min(ROWS) {
        let y = list_top + (row - start) as f32 * row_height;
        if row == selected {
            painter.fill(EDGE, y, canvas().0 - EDGE * 2.0, row_fill, 8.0, BUTTON);
        }
        let color = if row == selected { TEXT } else { MUTED };
        let label_color = if row == SIGN_OUT_ROW { ERROR } else { color };
        painter.text(
            32.0,
            y + 11.0,
            text_size,
            Weight::SemiBold,
            row_label(row),
            label_color,
        );
        if row == SIGN_OUT_ROW {
            continue;
        }
        let value = if row == SERVER_ROW {
            server.to_owned()
        } else {
            profile.row_value(row)
        };
        let value_width = painter.measure(&value, text_size, Weight::Bold);
        let right = canvas().0 - 32.0;
        let gap = if row == selected { 18.0 } else { 0.0 };
        let available = 250.0;
        let shown = value_width.min(available);
        if row == selected {
            painter.text(right - 12.0, y + 11.0, text_size, Weight::Bold, ">", FOCUS);
            painter.text(
                right - shown - gap - 16.0,
                y + 11.0,
                text_size,
                Weight::Bold,
                "<",
                FOCUS,
            );
        }
        painter.text_fit(
            right - shown - gap,
            y + 11.0,
            text_size,
            Weight::Bold,
            &value,
            available,
            if row == selected { TEXT } else { MUTED },
        );
    }
    painter.clear_clip();
    if selected == SIGN_OUT_ROW {
        theme::draw_footer(
            painter,
            "Sign out of this GeForce NOW account",
            &[("A", "Sign out"), ("B", "Back")],
        );
    } else {
        theme::draw_footer(
            painter,
            "Server, bit rate, and picture size apply on the next game",
            &[("A", "Change"), ("B", "Back")],
        );
    }
}

fn draw_playtime(painter: &mut Painter, playtime: Option<Playtime>) -> f32 {
    let y = 96.0;
    let bar_y = y + 20.0;
    let width = canvas().0 - EDGE * 2.0;
    let (left, right) = match playtime {
        Some(playtime) if playtime.unlimited => ("Unlimited".into(), String::new()),
        Some(playtime) => (
            format!("{} playtime left", hours_label(playtime.remaining)),
            hours_label(playtime.total),
        ),
        None => ("Loading playtime…".into(), String::new()),
    };
    painter.text(EDGE, y, 14.0, Weight::Bold, &left, TEXT);
    if !right.is_empty() {
        let right_width = painter.measure(&right, 14.0, Weight::Bold);
        painter.text(
            EDGE + width - right_width,
            y,
            14.0,
            Weight::Bold,
            &right,
            MUTED,
        );
    }
    painter.fill(EDGE, bar_y, width, 6.0, 3.0, SEPARATOR);
    let fraction = match playtime {
        Some(playtime) if playtime.unlimited => 1.0,
        Some(playtime) if playtime.total > 0.0 => {
            (playtime.remaining / playtime.total).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };
    if fraction > 0.0 {
        painter.fill(
            EDGE,
            bar_y,
            (width * fraction as f32).max(6.0),
            6.0,
            3.0,
            FOCUS,
        );
    }
    bar_y + 16.0
}

fn hours_label(hours: f64) -> String {
    let minutes = (hours * 60.0).round().max(0.0) as u64;
    let whole = minutes / 60;
    let rest = minutes % 60;
    if rest == 0 {
        format!("{whole}h")
    } else {
        format!("{whole}h {rest}m")
    }
}

fn list_start(selected: usize, visible: usize) -> usize {
    if ROWS <= visible {
        return 0;
    }
    selected.saturating_sub(visible / 2).min(ROWS - visible)
}

fn row_label(row: usize) -> &'static str {
    match row {
        0 => "Bit rate",
        1 => "Frame rate",
        2 => "Resolution",
        3 => "Render",
        4 => "VSync",
        5 => "Layout",
        6 => "Anti-AFK",
        7 => "Server",
        _ => "Sign out",
    }
}

fn config_path() -> PathBuf {
    core::executable_dir().join("stream.json")
}

fn bitrate_json(value: f64) -> Value {
    if (value - value.round()).abs() < 1e-9 {
        json!(value.round() as i64)
    } else {
        json!(value)
    }
}

fn bitrate_text(value: f64) -> String {
    if (value - value.round()).abs() < 1e-9 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.2}")
    }
}

fn snap_bitrate(value: f64) -> f64 {
    value.round().clamp(BITRATE_MIN, BITRATE_MAX)
}

fn step_bitrate(current: f64, delta: i32) -> f64 {
    let next = snap_bitrate(current) + f64::from(delta);
    if next > BITRATE_MAX {
        BITRATE_MIN
    } else if next < BITRATE_MIN {
        BITRATE_MAX
    } else {
        next
    }
}

/// Unique entitled sizes from `account.subscription.get`, smallest first.
pub fn resolutions_from_subscription(value: &Value) -> Vec<String> {
    let mut sizes = Vec::new();
    for entry in value["subscription"]["entitledResolutions"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let width = entry["width"].as_u64().unwrap_or(0);
        let height = entry["height"].as_u64().unwrap_or(0);
        if width < 640 || height < 480 {
            continue;
        }
        let label = format!("{width}x{height}");
        if !sizes
            .iter()
            .any(|existing: &(u64, u64, String)| existing.2.eq_ignore_ascii_case(&label))
        {
            sizes.push((width, height, label));
        }
    }
    sizes.sort_by_key(|(width, height, _)| (*width * *height, *width));
    sizes.into_iter().map(|(_, _, label)| label).collect()
}

fn pretty_size(value: &str) -> String {
    value.replace('x', " × ")
}

fn text_or(value: &Value, key: &str, fallback: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

fn resolution_ok(value: &str) -> bool {
    let Some((width, height)) = dimensions(value) else {
        return false;
    };
    (640..=7680).contains(&width)
        && (480..=4320).contains(&height)
        && width % 2 == 0
        && height % 2 == 0
}

fn render_ok(value: &str) -> bool {
    value.eq_ignore_ascii_case("native") || resolution_ok(value)
}

fn aspect_for_dimensions(width: u32, height: u32) -> String {
    if width == 0 || height == 0 {
        return "16:9".into();
    }
    let ratio = width as f32 / height as f32;
    let choices = [
        (4.0 / 3.0, "4:3"),
        (16.0 / 10.0, "16:10"),
        (21.0 / 9.0, "21:9"),
        (32.0 / 9.0, "32:9"),
    ];
    choices
        .into_iter()
        .find(|(expected, _)| (ratio - expected).abs() < 0.04)
        .map(|(_, label)| label.to_owned())
        .unwrap_or_else(|| "16:9".into())
}

fn aspect_for_display(display: (u32, u32)) -> String {
    aspect_for_dimensions(display.0, display.1)
}

fn aspect_for(resolution: &str) -> String {
    let Some((width, height)) = dimensions(resolution) else {
        return "16:9".into();
    };
    aspect_for_dimensions(width, height)
}

fn choose_default_resolution(resolutions: &[String], display: (u32, u32)) -> Option<String> {
    let (display_w, display_h) = display;
    if display_w >= 640 && display_h >= 480 {
        let exact = format!("{display_w}x{display_h}");
        if let Some(found) = resolutions
            .iter()
            .find(|item| item.eq_ignore_ascii_case(&exact))
        {
            return Some(found.clone());
        }
        let target_aspect = aspect_for_display(display);
        let aspect_matched: Vec<&String> = resolutions
            .iter()
            .filter(|item| aspect_for(item) == target_aspect)
            .collect();
        if let Some(found) = aspect_matched.iter().find(|item| {
            dimensions(item)
                .is_some_and(|(width, height)| width >= display_w && height >= display_h)
        }) {
            return Some((*found).clone());
        }
        if let Some(found) = aspect_matched.last() {
            return Some((*found).clone());
        }
    }
    resolutions.first().cloned()
}

fn dimensions(value: &str) -> Option<(u32, u32)> {
    let (width, height) = value.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn step_str<'a>(choices: &'a [&'a str], current: &str, delta: i32) -> &'a str {
    let index = choices
        .iter()
        .position(|item| item.eq_ignore_ascii_case(current));
    choices[step_index(choices.len(), index, delta)]
}

fn step_u64(choices: &[u64], current: u64, delta: i32) -> u64 {
    let index = choices.iter().position(|item| *item == current);
    choices[step_index(choices.len(), index, delta)]
}

fn step_index(len: usize, current: Option<usize>, delta: i32) -> usize {
    match current {
        Some(index) => (index as i32 + delta).rem_euclid(len as i32) as usize,
        None if delta < 0 => len - 1,
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(resolutions: &[&str], display: (u32, u32)) -> (String, String) {
        let list: Vec<String> = resolutions.iter().map(|s| (*s).to_owned()).collect();
        let chosen = choose_default_resolution(&list, display).expect("resolution");
        let aspect = aspect_for(&chosen);
        (chosen, aspect)
    }

    #[test]
    fn r36s_4_3_display_keeps_4_3_default() {
        let list = ["1024x768", "1280x720", "1600x1200", "1920x1080"];
        assert_eq!(
            choose(&list, (640, 480)),
            ("1024x768".into(), "4:3".into())
        );
    }

    #[test]
    fn trimui_16_9_display_prefers_exact_720p() {
        let list = ["1024x768", "1280x720", "1600x1200", "1920x1080"];
        assert_eq!(
            choose(&list, (1280, 720)),
            ("1280x720".into(), "16:9".into())
        );
    }

    #[test]
    fn widescreen_without_720p_picks_aspect_matched_resolution() {
        let list = ["1024x768", "1600x1200", "1920x1080"];
        assert_eq!(
            choose(&list, (1280, 720)),
            ("1920x1080".into(), "16:9".into())
        );
    }

    #[test]
    fn display_16_10_prefers_16_10_resolution() {
        let list = ["1024x768", "1280x720", "1280x800", "1920x1200"];
        assert_eq!(
            choose(&list, (1280, 800)),
            ("1280x800".into(), "16:10".into())
        );
    }

    #[test]
    fn render_choices_include_640x480_display_and_entitled_without_dups() {
        let mut profile = Profile::fallback_for_display((1280, 720));
        profile.resolutions = vec![
            "1024x768".into(),
            "1280x720".into(),
            "1920x1080".into(),
        ];
        assert_eq!(
            profile.render_choices(),
            vec![
                "640x480".to_owned(),
                "1280x720".to_owned(),
                "1024x768".to_owned(),
                "1920x1080".to_owned(),
                "native".to_owned(),
            ]
        );
    }

    #[test]
    fn load_from_str_preserves_vsync_setting() {
        let off = r#"{"resolution":"1280x720","aspectRatio":"16:9","renderResolution":"native","vsync":false,"xboxLayout":false,"antiAfk":false}"#;
        let (profile_off, needs_save_off) = load_from_str(off, (1280, 720)).expect("valid json");
        assert!(!profile_off.vsync);
        assert!(!needs_save_off);

        let on = r#"{"resolution":"1280x720","aspectRatio":"16:9","renderResolution":"native","vsync":true,"xboxLayout":false,"antiAfk":false}"#;
        let (profile_on, needs_save_on) = load_from_str(on, (1280, 720)).expect("valid json");
        assert!(profile_on.vsync);
        assert!(!needs_save_on);
    }

    #[test]
    fn load_from_str_derives_missing_aspect_from_saved_resolution() {
        let (profile, _) =
            load_from_str(r#"{"resolution":"1280x720"}"#, (640, 480)).expect("valid json");
        assert_eq!(profile.aspect_ratio, "16:9");

        let (profile, _) =
            load_from_str(r#"{"resolution":"1280x720","aspectRatio":""}"#, (640, 480))
                .expect("valid json");
        assert_eq!(profile.aspect_ratio, "16:9");

        let (profile, _) = load_from_str(r#"{}"#, (640, 480)).expect("valid json");
        assert_eq!(profile.aspect_ratio, "4:3");

        let (profile, _) = load_from_str(
            r#"{"resolution":"1280x720","aspectRatio":"16:10"}"#,
            (640, 480),
        )
        .expect("valid json");
        assert_eq!(profile.aspect_ratio, "16:10");
    }
}
