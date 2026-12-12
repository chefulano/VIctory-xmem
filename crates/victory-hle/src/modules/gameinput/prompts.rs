//! Redraws the Series title's shared button-prompt movie with generated vectors.
//!
//! The title uses the same movie for all input devices. The style is chosen at
//! launch, independently of controller effects.

use std::collections::{HashMap, HashSet};

use victory_core::pad::{
    PadControl, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
    fallback_key,
};
use victory_formats::gfx::{
    self, Change, Contour, Depth, Edge, Movie, Placement, Point, ShapeBody, Sprite,
};

#[cfg(windows)]
mod font;
mod playstation;

/// Which keyboard binding layout [`Style::KeyCaps`] labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyLayout {
    /// Context-aware native KB/M (`VICTORY_NATIVE_INPUT=1`, default).
    Native,
    /// Static PC controller layout (`VICTORY_NATIVE_INPUT=0` + `VICTORY_KBM_PC=1` / `VICTORY_PC_CONTROLS=1`).
    PcPad,
    /// Minimal stock stand-in gamepad (`VICTORY_NATIVE_INPUT=0`).
    Fallback,
}

impl KeyLayout {
    #[cfg(windows)]
    fn active() -> Self {
        if super::mouse::native_input() {
            Self::Native
        } else if super::mouse::enabled() || super::pc_kbm() {
            Self::PcPad
        } else {
            Self::Fallback
        }
    }

    fn key(self, control: PadControl) -> Option<u8> {
        use PadControl as C;
        match self {
            Self::Fallback => Some(fallback_key(control)),
            Self::Native => Some(match control {
                C::Menu => VK_ESCAPE,
                C::View => b'V',
                C::A => 0x20,          // Space
                C::B => VK_BACK,       // Bksp
                C::X => b'R',          // R
                C::Y => b'F',          // F
                C::Up => VK_UP,
                C::Down => VK_DOWN,
                C::Left => VK_LEFT,
                C::Right => VK_RIGHT,
                C::LeftShoulder => VK_TAB,
                C::RightShoulder => b'Q',
                C::LeftTrigger => 0x02,  // RMB
                C::RightTrigger => 0x01, // LMB
                C::LeftStick => 0x11,    // Ctrl
                C::RightStick => b'C',
                C::LeftStickUp => b'W',
                C::LeftStickDown => b'S',
                C::LeftStickLeft => b'A',
                C::LeftStickRight => b'D',
                // Mouse drives the camera directly; keep the title's stick picture.
                C::RightStickUp | C::RightStickDown | C::RightStickLeft | C::RightStickRight => {
                    return None;
                }
            }),
            Self::PcPad => Some(match control {
                C::Menu => VK_ESCAPE,
                C::View => b'V',
                C::A => 0x10,          // Shift
                C::B => b'R',          // R
                C::X => 0x20,          // Space
                C::Y => b'F',          // F
                C::Up => VK_UP,
                C::Down => VK_DOWN,
                C::Left => VK_LEFT,
                C::Right => VK_RIGHT,
                C::LeftShoulder => VK_TAB,
                C::RightShoulder => b'Q',
                C::LeftTrigger => 0x02,  // RMB
                C::RightTrigger => 0x01, // LMB
                C::LeftStick => 0x11,    // Ctrl
                C::RightStick => b'C',
                C::LeftStickUp => b'W',
                C::LeftStickDown => b'S',
                C::LeftStickLeft => b'A',
                C::LeftStickRight => b'D',
                C::RightStickUp | C::RightStickDown | C::RightStickLeft | C::RightStickRight => {
                    return None;
                }
            }),
        }
    }
}

/// What the icon movie's button pictures become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    /// Key caps for the active keyboard layout.
    KeyCaps(KeyLayout),
    /// A PlayStation pad's symbols, in the title's own button frames.
    PlayStation,
}

impl Style {
    #[cfg(test)]
    fn parse(value: &str) -> Option<Self> {
        Self::parse_for(value, KeyLayout::Fallback)
    }

    fn parse_for(value: &str, layout: KeyLayout) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "keyboard" | "keys" | "kbm" => Some(Self::KeyCaps(layout)),
            "playstation" | "ps" | "ps4" | "ps5" => Some(Self::PlayStation),
            _ => None,
        }
    }

    /// `movie` redrawn in this style, its lettering from `glyph`.
    fn redraw(
        self,
        movie: &[u8],
        glyph: &dyn Fn(char) -> Option<Glyph>,
    ) -> Result<Vec<u8>, Refusal> {
        match self {
            Self::KeyCaps(layout) => key_caps_for(layout, movie, glyph),
            Self::PlayStation => playstation::playstation(movie, glyph),
        }
    }
}

fn resolve_configured_style(
    value: &str,
    layout: KeyLayout,
    sony_env: bool,
    hid_pad: super::hid::DetectedHidPad,
    xinput_pad: bool,
    mouse_enabled: bool,
) -> Result<Option<Style>, ()> {
    use super::hid::DetectedHidPad;
    let trimmed = value.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "" | "auto" => {
            if sony_env || hid_pad == DetectedHidPad::Sony {
                Ok(Some(Style::PlayStation))
            } else if xinput_pad || hid_pad == DetectedHidPad::Other {
                Ok(None)
            } else if mouse_enabled {
                Ok(Some(Style::KeyCaps(layout)))
            } else {
                Ok(None)
            }
        }
        "xbox" => Ok(None),
        _ => Style::parse_for(&trimmed, layout).map(Some).ok_or(()),
    }
}

#[cfg(windows)]
fn configured_style() -> Option<Style> {
    static STYLE: std::sync::OnceLock<Option<Style>> = std::sync::OnceLock::new();
    *STYLE.get_or_init(|| {
        let value = std::env::var("VICTORY_PROMPTS").unwrap_or_default();
        let layout = KeyLayout::active();
        let sony_env = std::env::var("VICTORY_DUALSENSE")
            .is_ok_and(|v| super::parse_env_flag(&v))
            || std::env::var("VICTORY_DUALSHOCK").is_ok_and(|v| super::parse_env_flag(&v));
        let trimmed = value.trim().to_ascii_lowercase();
        let is_auto = matches!(trimmed.as_str(), "" | "auto");
        let (hid_pad, xinput_pad, mouse_enabled) = if is_auto {
            let hid = super::hid::detect_connected_pad();
            let xinput =
                hid != super::hid::DetectedHidPad::Sony && !sony_env && super::any_xinput_pad();
            (hid, xinput, super::mouse::enabled())
        } else {
            (super::hid::DetectedHidPad::None, false, false)
        };
        match resolve_configured_style(&value, layout, sony_env, hid_pad, xinput_pad, mouse_enabled)
        {
            Ok(style) => {
                if is_auto {
                    tracing::info!(
                        ?style,
                        ?hid_pad,
                        xinput_pad,
                        sony_env,
                        mouse_enabled,
                        "prompts: auto selected button prompt style"
                    );
                }
                style
            }
            Err(()) => {
                tracing::warn!(
                    %value,
                    "VICTORY_PROMPTS expects auto, xbox, keyboard, or playstation"
                );
                None
            }
        }
    })
}

/// Redraw the prompt movie within its decompressed DirectStorage payload.
#[cfg(windows)]
pub(crate) fn rewrite(payload: &mut [u8]) {
    // The Series movie is about 28 KiB. Avoid parsing unrelated streams or
    // latching auto-detected controllers before the prompt movie loads.
    if payload.len() > 512 * 1024
        || !payload.starts_with(b"GFX*")
        || !payload
            .windows(ICON_PREFIX.len())
            .any(|name| name == ICON_PREFIX)
    {
        return;
    }
    let Some(style) = configured_style() else {
        return;
    };
    let fonts = std::cell::OnceCell::new();
    let glyph = |character| fonts.get_or_init(font::Fonts::open).glyph(character);
    match style.redraw(payload, &glyph) {
        Ok(movie) => {
            if install(payload, &movie) {
                tracing::info!(
                    ?style,
                    bytes = movie.len(),
                    "dstorage: redrew button prompts"
                );
            } else {
                tracing::warn!(
                    ?style,
                    bytes = movie.len(),
                    capacity = payload.len(),
                    "dstorage: redrawn button prompts exceed the original payload"
                );
            }
        }
        Err(Refusal::NotIconMovie) => {}
        Err(reason) => tracing::warn!(?style, ?reason, "dstorage: could not redraw button prompts"),
    }
}

fn install(payload: &mut [u8], movie: &[u8]) -> bool {
    let Some((movie_out, tail)) = payload.split_at_mut_checked(movie.len()) else {
        return false;
    };
    movie_out.copy_from_slice(movie);
    // The title reads the new size from the movie header. The caller still
    // publishes the complete original DirectStorage write.
    tail.fill(0);
    true
}

const ICONS: &[(u32, &[PadControl])] = {
    use PadControl as C;
    const LEFT: &[PadControl] = &[
        C::LeftStickUp,
        C::LeftStickLeft,
        C::LeftStickDown,
        C::LeftStickRight,
    ];
    const RIGHT: &[PadControl] = &[
        C::RightStickUp,
        C::RightStickLeft,
        C::RightStickDown,
        C::RightStickRight,
    ];
    const PAD: &[PadControl] = &[C::Up, C::Down, C::Left, C::Right];
    &[
        (4, &[C::Up]),
        (5, &[C::Down]),
        (6, &[C::Left]),
        (7, &[C::Right]),
        (8, PAD),
        (9, PAD),
        (10, &[C::Up, C::Down]),
        (11, &[C::Left, C::Right]),
        (12, &[C::LeftStickUp]),
        (13, &[C::LeftStickDown]),
        (14, &[C::LeftStickLeft]),
        (15, &[C::LeftStickRight]),
        (16, &[C::LeftStick]),
        (17, LEFT),
        (18, &[C::LeftStickUp, C::LeftStickDown]),
        (19, &[C::LeftStickLeft, C::LeftStickRight]),
        (20, LEFT),
        (21, &[C::RightStickUp]),
        (22, &[C::RightStickDown]),
        (23, &[C::RightStickLeft]),
        (24, &[C::RightStickRight]),
        (25, &[C::RightStick]),
        (26, RIGHT),
        (27, &[C::RightStickUp, C::RightStickDown]),
        (28, &[C::RightStickLeft, C::RightStickRight]),
        (29, RIGHT),
        (30, &[C::A]),
        (31, &[C::B]),
        (32, &[C::X]),
        (33, &[C::Y]),
        (34, &[C::LeftShoulder]),
        (35, &[C::LeftTrigger]),
        (36, &[C::RightShoulder]),
        (37, &[C::RightTrigger]),
        (38, &[C::Menu]),
        (39, &[C::View]),
        (58, LEFT),
        (59, RIGHT),
    ]
};

/// A movie with fewer icons than this is not the icon movie.
const FEWEST_ICONS: usize = 20;
/// Controls whose icons the icon movie has besides.
const FACE_BUTTONS: [PadControl; 4] = [PadControl::A, PadControl::B, PadControl::X, PadControl::Y];

/// One icon cell: 64 pixels of 20 twips, the size of the title's own icon
/// pictures (Series 1.0.2.1).
const CELL_TWIPS: i32 = 1280;
/// The cap's distance from the cell's edge and its corner radius.
const CAP_MARGIN_TWIPS: i32 = 50;
const CAP_RADIUS_TWIPS: i32 = 220;
/// The label's distance from the cell's edge.
const LABEL_MARGIN_TWIPS: i32 = 250;
/// The tallest a row of a label is drawn: half the cell, so that a letter
/// and a sign of one key are drawn the same height.
const TALLEST_ROW_TWIPS: f64 = 640.0;
/// The distance between a label's two rows, in ems.
const ROW_EMS: f64 = 1.05;

const WHITE: [u8; 4] = [0xFF; 4];
const BLACK: [u8; 4] = [0, 0, 0, 0xFF];

/// A position in ems, x right; y up from the baseline in a glyph, down from
/// the first row's baseline once placed in a label.
pub(crate) type EmPoint = [f64; 2];

/// A character's outline, outer contours clockwise, and how far the pen
/// moves after it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Glyph {
    pub(crate) contours: Vec<Contour<EmPoint>>,
    pub(crate) advance_ems: f64,
}

/// Label of a virtual key (including mouse buttons and modifiers for PC/native layouts).
fn key_label(key: u8) -> Option<&'static str> {
    const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const DIGITS: &str = "0123456789";
    Some(match key {
        0x01 => "LMB",
        0x02 => "RMB",
        0x04 => "MMB",
        0x05 => "M4",
        0x06 => "M5",
        VK_BACK => "Bksp",
        VK_TAB => "Tab",
        VK_RETURN => "Enter",
        0x10 | 0xA0 | 0xA1 => "Shift",
        0x11 | 0xA2 | 0xA3 => "Ctrl",
        0x12 | 0xA4 | 0xA5 => "Alt",
        0x14 => "Caps",
        VK_ESCAPE => "Esc",
        0x20 => "Space",
        VK_LEFT => "\u{2190}",
        VK_UP => "\u{2191}",
        VK_RIGHT => "\u{2192}",
        VK_DOWN => "\u{2193}",
        b'0'..=b'9' => {
            let at = usize::from(key - b'0');
            DIGITS.get(at..=at)?
        }
        b'A'..=b'Z' => {
            let at = usize::from(key - b'A');
            LETTERS.get(at..=at)?
        }
        _ => return None,
    })
}

/// Compact keycap labels for active PC/native layouts so multi-character keys
/// (`SPC`, `BSP`, `CTL`, `SHF`) stay crisp inside a 64x64 cell and keep the
/// redrawn GFx icon movie comfortably below the 28,148-byte DirectStorage cap.
fn compact_key_label(key: u8) -> Option<&'static str> {
    Some(match key {
        VK_BACK => "BSP",
        0x10 | 0xA0 | 0xA1 => "SHF",
        0x11 | 0xA2 | 0xA3 => "CTL",
        0x20 => "SPC",
        _ => return key_label(key),
    })
}

fn input_labels_for(layout: KeyLayout, controls: &[PadControl]) -> Option<Vec<&'static str>> {
    controls
        .iter()
        .map(|&control| {
            let vk = layout.key(control)?;
            match layout {
                KeyLayout::Fallback => key_label(vk),
                KeyLayout::Native | KeyLayout::PcPad => compact_key_label(vk),
            }
        })
        .collect()
}

#[cfg(test)]
fn input_labels(controls: &[PadControl]) -> Option<Vec<&'static str>> {
    input_labels_for(KeyLayout::Fallback, controls)
}

/// The key cap: a rounded square, clockwise.
fn cap() -> Contour {
    let (low, high) = (CAP_MARGIN_TWIPS, CELL_TWIPS - CAP_MARGIN_TWIPS);
    let (near, far) = (low + CAP_RADIUS_TWIPS, high - CAP_RADIUS_TWIPS);
    let point = |x, y| Point { x, y };
    let corner = |cx, cy, x, y| Edge::Curve {
        control: point(cx, cy),
        to: point(x, y),
    };
    Contour {
        start: point(near, low),
        edges: vec![
            Edge::Line(point(far, low)),
            corner(high, low, high, near),
            Edge::Line(point(high, far)),
            corner(high, high, far, high),
            Edge::Line(point(near, high)),
            corner(low, high, low, far),
            Edge::Line(point(low, near)),
            corner(low, low, near, low),
        ],
    }
}

/// The labels of `keys` placed in the cell, from `glyphs`: in one row, or
/// in two rows of two keys for four. `None` when a character has no glyph.
fn label(keys: &[&str], glyphs: &HashMap<char, Glyph>) -> Option<Vec<Contour>> {
    let rows: Vec<String> = if keys.len() == 4 {
        keys.chunks(2).map(<[&str]>::concat).collect()
    } else {
        vec![keys.concat()]
    };
    // Each row's contours, x from the row's start, y down from the first
    // row's baseline.
    let mut placed: Vec<Vec<Contour<EmPoint>>> = Vec::new();
    let mut down = 0.0;
    for row in rows {
        let mut contours = Vec::new();
        let mut pen = 0.0;
        for character in row.chars() {
            let glyph = glyphs.get(&character)?;
            let place = |[x, y]: EmPoint| [x + pen, down - y];
            contours.extend(glyph.contours.iter().map(|contour| contour.map(place)));
            pen += glyph.advance_ems;
        }
        placed.push(contours);
        down += ROW_EMS;
    }
    let extent = |contours: &[Contour<EmPoint>], axis: usize| {
        contours
            .iter()
            .flat_map(Contour::points)
            .fold((f64::MAX, f64::MIN), |(low, high), point| {
                (low.min(point[axis]), high.max(point[axis]))
            })
    };
    let widths: Vec<(f64, f64)> = placed.iter().map(|row| extent(row, 0)).collect();
    let heights: Vec<(f64, f64)> = placed.iter().map(|row| extent(row, 1)).collect();
    let widest = widths
        .iter()
        .map(|(low, high)| high - low)
        .fold(0.0, f64::max);
    let tallest_row = heights
        .iter()
        .map(|(low, high)| high - low)
        .fold(0.0, f64::max);
    let (top, bottom) = heights
        .iter()
        .fold((f64::MAX, f64::MIN), |(low, high), &(a, b)| {
            (low.min(a), high.max(b))
        });
    if !(widest > 0.0 && tallest_row > 0.0) {
        return None;
    }
    let room = f64::from(CELL_TWIPS - 2 * LABEL_MARGIN_TWIPS);
    let scale = (room / widest)
        .min(room / (bottom - top))
        .min(TALLEST_ROW_TWIPS / tallest_row);
    let middle = f64::from(CELL_TWIPS) / 2.0;
    let mut contours = Vec::new();
    for (row, (low, high)) in placed.iter().zip(&widths) {
        // Inside the cell by construction, so the conversion keeps the value.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a position inside one icon cell"
        )]
        let twips = |[x, y]: EmPoint| Point {
            x: (middle + (x - (low + high) / 2.0) * scale).round() as i32,
            y: (middle + (y - (top + bottom) / 2.0) * scale).round() as i32,
        };
        contours.extend(row.iter().map(|contour| contour.map(twips)));
    }
    Some(contours)
}

/// The icon number a class name ends in, after its last `_`.
const ICON_PREFIX: &[u8] = b"platform_xbsx.input_icons.Main_Button_";

fn icon_number(name: &[u8]) -> Option<u32> {
    let digits = name.strip_prefix(ICON_PREFIX)?;
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// The shapes a sprite places, back to front, when it is one still frame of
/// placements; `None` when it changes over time or masks.
fn still_shapes(sprite: &Sprite) -> Option<Vec<u16>> {
    let mut placed: Vec<(Depth, u16)> = sprite
        .placements
        .iter()
        .map(|placement| match placement.change {
            Change::Place(character) if placement.frame == 0 => Some((placement.depth, character)),
            Change::Place(_)
            | Change::Mask(_)
            | Change::Replace(_)
            | Change::Modify
            | Change::Remove
            | Change::Unread => None,
        })
        .collect::<Option<_>>()?;
    placed.sort_unstable();
    if placed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return None;
    }
    Some(placed.into_iter().map(|(_, shape)| shape).collect())
}

/// The controls an icon number pictures.
fn controls(number: u32) -> Option<&'static [PadControl]> {
    ICONS
        .iter()
        .find(|(known, _)| *known == number)
        .map(|(_, controls)| *controls)
}

/// How many times each character is placed, anywhere in a movie. `None`
/// when a placement does not say what it places.
fn uses(sprites: &[Sprite], timeline: &[Placement]) -> Option<HashMap<u16, u32>> {
    let mut uses = HashMap::new();
    let placements = sprites
        .iter()
        .flat_map(|sprite| &sprite.placements)
        .chain(timeline);
    for placement in placements {
        match placement.change {
            Change::Place(character) | Change::Mask(character) | Change::Replace(character) => {
                *uses.entry(character).or_insert(0) += 1;
            }
            Change::Modify | Change::Remove => {}
            Change::Unread => return None,
        }
    }
    Some(uses)
}

/// Why a movie was not redrawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// It is not the icon movie.
    NotIconMovie,
    /// It is the icon movie, but it places something this module cannot read.
    Unreadable,
    /// It is the icon movie, but no icon of it could be drawn: a glyph is
    /// missing, or a shape is drawn elsewhere too.
    NothingDrawn,
}

/// The icon movie, read: the movie, and each icon that may be drawn anew,
/// as its number and its shapes back to front. An icon is left out when a
/// shape of it is drawn elsewhere too, or is not one shape this module
/// writes.
struct Icons<'a> {
    movie: Movie<'a>,
    icons: Vec<(u32, Vec<u16>)>,
}

/// Reads `movie` as the icon movie.
fn read_icons(movie: &[u8]) -> Result<Icons<'_>, Refusal> {
    let movie = Movie::parse(movie).ok_or(Refusal::NotIconMovie)?;
    // The class table first: it alone tells most movies apart. The first
    // class of each known number names that icon's sprite.
    let mut numbers = HashSet::new();
    let mut wanted: HashMap<u16, u32> = HashMap::new();
    for (sprite, name) in movie.classes().ok_or(Refusal::NotIconMovie)? {
        let Some(number) = icon_number(name).filter(|&n| controls(n).is_some()) else {
            continue;
        };
        if numbers.insert(number) {
            wanted.entry(sprite).or_insert(number);
        }
    }
    let has_icon = |button: PadControl| {
        ICONS
            .iter()
            .any(|&(number, controls)| controls == [button] && numbers.contains(&number))
    };
    if numbers.len() < FEWEST_ICONS || !FACE_BUTTONS.into_iter().all(has_icon) {
        return Err(Refusal::NotIconMovie);
    }
    if movie.defines_buttons() {
        return Err(Refusal::Unreadable);
    }
    let sprites = movie.sprites().ok_or(Refusal::Unreadable)?;
    let timeline = movie.timeline().ok_or(Refusal::Unreadable)?;
    let uses = uses(&sprites, &timeline).ok_or(Refusal::Unreadable)?;
    let mut icons: Vec<(u32, Vec<u16>)> = sprites
        .iter()
        .filter_map(|sprite| Some((wanted.remove(&sprite.id)?, still_shapes(sprite)?)))
        .collect();
    if icons.iter().filter(|(_, shapes)| shapes.len() >= 2).count() < FEWEST_ICONS {
        return Err(Refusal::NotIconMovie);
    }
    let definitions = movie.shape_counts();
    icons.retain(|(_, shapes)| {
        shapes
            .iter()
            .all(|shape| uses.get(shape) == Some(&1) && definitions.get(shape) == Some(&1))
    });
    Ok(Icons { movie, icons })
}

/// `movie` with each known icon drawn as a key cap for the fallback pad,
/// labelled with `glyph`'s outlines.
#[cfg(test)]
pub(crate) fn key_caps(
    movie: &[u8],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<Vec<u8>, Refusal> {
    key_caps_for(KeyLayout::Fallback, movie, glyph)
}

/// `movie` with each icon mapped by `layout` drawn as a key cap, labelled
/// with `glyph`'s outlines. Controls that `layout` leaves unmapped (such as
/// right-stick camera directions under mouse look) keep their original icon.
fn key_caps_for(
    layout: KeyLayout,
    movie: &[u8],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<Vec<u8>, Refusal> {
    let Icons { movie, icons } = read_icons(movie)?;
    // The font is asked for each character once.
    let mut asked = HashSet::new();
    let mut glyphs: HashMap<char, Glyph> = HashMap::new();
    for character in icons
        .iter()
        .filter_map(|&(number, _)| input_labels_for(layout, controls(number)?))
        .flatten()
        .flat_map(str::chars)
    {
        if asked.insert(character)
            && let Some(found) = glyph(character)
        {
            glyphs.insert(character, found);
        }
    }
    let mut bodies: Vec<ShapeBody> = Vec::new();
    for (number, shapes) in &icons {
        // The back shape becomes the cap, the next one the label, and any
        // further ones nothing.
        let [back, front, rest @ ..] = shapes.as_slice() else {
            continue;
        };
        let Some(keys) = controls(*number).and_then(|c| input_labels_for(layout, c)) else {
            continue;
        };
        let Some(label) = label(&keys, &glyphs).and_then(|label| gfx::shape(*front, BLACK, &label))
        else {
            continue;
        };
        // Fill style 0, as the title's own shapes have it: with the cap's
        // colour as style 1, the first screen stayed black in one run.
        bodies.push(gfx::shape(*back, WHITE, &[cap()]).ok_or(Refusal::Unreadable)?);
        bodies.push(label);
        for &shape in rest {
            bodies.push(gfx::shape(shape, BLACK, &[]).ok_or(Refusal::Unreadable)?);
        }
    }
    if bodies.is_empty() {
        return Err(Refusal::NothingDrawn);
    }
    movie.replace_shapes(&bodies).ok_or(Refusal::Unreadable)
}

/// Hand-built movies for the prompt tests.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::ICONS;

    pub(crate) const END: u16 = 0;
    pub(crate) const SHOW_FRAME: u16 = 1;
    pub(crate) const PLACE_OBJECT_2: u16 = 26;
    pub(crate) const DEFINE_SHAPE_3: u16 = 32;
    pub(crate) const DEFINE_SPRITE: u16 = 39;
    pub(crate) const PLACE_OBJECT_3: u16 = 70;
    pub(crate) const SYMBOL_CLASS: u16 = 76;

    /// The first sprite id the fixtures give.
    pub(crate) const FIRST_SPRITE: u16 = 60_000;

    pub(crate) fn tag(code: u16, body: &[u8]) -> Vec<u8> {
        let mut bytes = ((code << 6) | 0x3F).to_le_bytes().to_vec();
        bytes.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
        bytes.extend(body);
        bytes
    }

    /// A placement of `shape` at `depth`, with a matrix.
    pub(crate) fn place(depth: u16, shape: u16) -> Vec<u8> {
        let mut body = vec![0b110];
        body.extend(depth.to_le_bytes());
        body.extend(shape.to_le_bytes());
        tag(PLACE_OBJECT_2, &body)
    }

    /// A placement of `shape` at `depth` as a mask over deeper ones.
    pub(crate) fn mask(depth: u16, shape: u16) -> Vec<u8> {
        let mut body = vec![0x46];
        body.extend(depth.to_le_bytes());
        body.extend(shape.to_le_bytes());
        tag(PLACE_OBJECT_2, &body)
    }

    /// The body a hand-built movie gives the shape `id`.
    pub(crate) fn picture(id: u16) -> Vec<u8> {
        [id.to_le_bytes(), [0xAB, 0xCD]].concat()
    }

    /// A movie of `shapes`, then sprites of their own tags, then a class
    /// table naming characters.
    pub(crate) fn movie(
        shapes: &[u16],
        sprites: &[(u16, Vec<Vec<u8>>)],
        classes: &[(u16, String)],
    ) -> Vec<u8> {
        let mut bytes = b"GFX\x0b\0\0\0\0\0\0\x1e\x01\0".to_vec();
        for &shape in shapes {
            bytes.extend(tag(DEFINE_SHAPE_3, &picture(shape)));
        }
        for (id, own) in sprites {
            let mut body = [id.to_le_bytes(), [0, 0]].concat();
            body.extend(own.concat());
            body.extend(tag(END, &[]));
            bytes.extend(tag(DEFINE_SPRITE, &body));
        }
        let mut table = u16::try_from(classes.len()).unwrap().to_le_bytes().to_vec();
        for (id, name) in classes {
            table.extend(id.to_le_bytes());
            table.extend(name.bytes());
            table.push(0);
        }
        bytes.extend(tag(SYMBOL_CLASS, &table));
        bytes.extend(tag(END, &[]));
        let len = u32::try_from(bytes.len()).unwrap().to_le_bytes();
        bytes[4..8].copy_from_slice(&len);
        bytes
    }

    /// Every known icon with three shapes of its own, placed back to
    /// front: 100 times its number, and the two after it.
    pub(crate) fn known_icons() -> Vec<(u32, Vec<u16>)> {
        ICONS
            .iter()
            .map(|&(number, _)| {
                let first = 100 * u16::try_from(number).unwrap();
                (number, vec![first, first + 1, first + 2])
            })
            .collect()
    }

    /// The parts of a movie, for a test to change before it is built.
    pub(crate) struct Parts {
        pub(crate) shapes: Vec<u16>,
        pub(crate) sprites: Vec<(u16, Vec<Vec<u8>>)>,
        pub(crate) classes: Vec<(u16, String)>,
    }

    impl Parts {
        pub(crate) fn movie(&self) -> Vec<u8> {
            movie(&self.shapes, &self.sprites, &self.classes)
        }
    }

    /// The parts of a movie of `icons`, each a sprite placing its shapes at
    /// depths 1, 2 and so on, with a class named for its number.
    pub(crate) fn parts(icons: &[(u32, Vec<u16>)]) -> Parts {
        let mut shapes: Vec<u16> = icons
            .iter()
            .flat_map(|(_, shapes)| shapes.clone())
            .collect();
        shapes.sort_unstable();
        shapes.dedup();
        let sprite = |index: usize| FIRST_SPRITE + u16::try_from(index).unwrap();
        let sprites = icons
            .iter()
            .enumerate()
            .map(|(index, (_, shapes))| {
                let placed = (1..).zip(shapes).map(|(depth, &shape)| place(depth, shape));
                (sprite(index), placed.collect())
            })
            .collect();
        let classes = icons
            .iter()
            .enumerate()
            .map(|(index, (number, _))| {
                (
                    sprite(index),
                    format!("platform_xbsx.input_icons.Main_Button_{number}"),
                )
            })
            .collect();
        Parts {
            shapes,
            sprites,
            classes,
        }
    }

    pub(crate) fn icon_movie(icons: &[(u32, Vec<u16>)]) -> Vec<u8> {
        parts(icons).movie()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use victory_core::pad::{PadControl, fallback_key};
    use victory_formats::gfx::{Contour, Edge, Point};

    use super::fixtures::{
        DEFINE_SHAPE_3, PLACE_OBJECT_3, SHOW_FRAME, icon_movie, known_icons, mask, parts, picture,
        place, tag,
    };
    use super::{
        Glyph, ICONS, Refusal, controls, icon_number, input_labels, key_caps, key_label, label,
    };

    #[test]
    fn explicit_prompts_style_is_independent_of_pad_effects() {
        use super::{KeyLayout, Style};

        assert_eq!(Style::parse("playstation"), Some(Style::PlayStation));
        assert_eq!(Style::parse("ps5"), Some(Style::PlayStation));
        assert_eq!(
            Style::parse("keyboard"),
            Some(Style::KeyCaps(KeyLayout::Fallback))
        );
        assert_eq!(
            Style::parse_for("kbm", KeyLayout::Native),
            Some(Style::KeyCaps(KeyLayout::Native))
        );
        assert_eq!(Style::parse("xbox"), None);
        assert_eq!(Style::parse(""), None);
        assert!(Style::PlayStation.redraw(b"GFX", &square).is_err());
    }

    #[test]
    fn auto_is_default_and_detects_sony_xbox_and_keyboard() {
        use super::super::hid::DetectedHidPad;
        use super::{KeyLayout, Style, resolve_configured_style};

        for raw in ["", "auto", " AUTO "] {
            // Keyboard & mouse with no controller -> PC keycaps.
            assert_eq!(
                resolve_configured_style(
                    raw,
                    KeyLayout::Native,
                    false,
                    DetectedHidPad::None,
                    false,
                    true,
                ),
                Ok(Some(Style::KeyCaps(KeyLayout::Native)))
            );
            // XInput controller (Xbox / generic) -> stock Xbox icons.
            assert_eq!(
                resolve_configured_style(
                    raw,
                    KeyLayout::Native,
                    false,
                    DetectedHidPad::None,
                    true,
                    true,
                ),
                Ok(None)
            );
            // Non-Sony HID controller -> stock Xbox icons.
            assert_eq!(
                resolve_configured_style(
                    raw,
                    KeyLayout::Native,
                    false,
                    DetectedHidPad::Other,
                    false,
                    true,
                ),
                Ok(None)
            );
            // DualSense / DualShock 4 detected via HID -> PlayStation even if XInput also sees it.
            assert_eq!(
                resolve_configured_style(
                    raw,
                    KeyLayout::Native,
                    false,
                    DetectedHidPad::Sony,
                    true,
                    true,
                ),
                Ok(Some(Style::PlayStation))
            );
            // Explicit Sony env flag -> PlayStation.
            assert_eq!(
                resolve_configured_style(
                    raw,
                    KeyLayout::Native,
                    true,
                    DetectedHidPad::None,
                    true,
                    true,
                ),
                Ok(Some(Style::PlayStation))
            );
            // Headless / mouse disabled with no pad -> stock Xbox icons.
            assert_eq!(
                resolve_configured_style(
                    raw,
                    KeyLayout::Fallback,
                    false,
                    DetectedHidPad::None,
                    false,
                    false,
                ),
                Ok(None)
            );
        }

        // Explicit overrides always win over autodetected hardware.
        assert_eq!(
            resolve_configured_style(
                "xbox",
                KeyLayout::Native,
                true,
                DetectedHidPad::Sony,
                false,
                true,
            ),
            Ok(None)
        );
        assert_eq!(
            resolve_configured_style(
                "keyboard",
                KeyLayout::Native,
                true,
                DetectedHidPad::Sony,
                true,
                true,
            ),
            Ok(Some(Style::KeyCaps(KeyLayout::Native)))
        );
        assert_eq!(
            resolve_configured_style(
                "playstation",
                KeyLayout::Native,
                false,
                DetectedHidPad::None,
                true,
                true,
            ),
            Ok(Some(Style::PlayStation))
        );
        assert_eq!(
            resolve_configured_style(
                "bogus",
                KeyLayout::Native,
                false,
                DetectedHidPad::None,
                false,
                true,
            ),
            Err(())
        );
    }

    #[test]
    fn native_and_pc_pad_layouts_redraw_keys_and_keep_right_stick_icons() {
        use super::{KeyLayout, input_labels_for, key_caps_for};

        assert_eq!(
            controls(30).and_then(|c| input_labels_for(KeyLayout::Native, c)),
            Some(vec!["SPC"])
        );
        assert_eq!(
            controls(31).and_then(|c| input_labels_for(KeyLayout::Native, c)),
            Some(vec!["BSP"])
        );
        assert_eq!(
            controls(35).and_then(|c| input_labels_for(KeyLayout::Native, c)),
            Some(vec!["RMB"])
        );
        assert_eq!(
            controls(37).and_then(|c| input_labels_for(KeyLayout::Native, c)),
            Some(vec!["LMB"])
        );
        assert_eq!(
            controls(16).and_then(|c| input_labels_for(KeyLayout::Native, c)),
            Some(vec!["CTL"])
        );
        assert_eq!(
            controls(30).and_then(|c| input_labels_for(KeyLayout::PcPad, c)),
            Some(vec!["SHF"])
        );
        // Right stick directions are left unmapped under mouse look (icons 21..=24, 26..=29, 59),
        // while right stick click (icon 25 -> C) IS redrawn.
        for layout in [KeyLayout::Native, KeyLayout::PcPad] {
            let redrawn = key_caps_for(layout, &icon_movie(&known_icons()), &square).unwrap();
            redrawn_only(&redrawn, |id| {
                !matches!(id / 100, 21..=24 | 26..=29 | 59)
            });
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_and_pc_pad_keycaps_stay_smaller_than_fallback_with_host_fonts() {
        use super::{KeyLayout, key_caps_for};

        let fonts = super::font::Fonts::open();
        let glyph = |c| fonts.glyph(c);
        let original = icon_movie(&known_icons());
        let fallback = key_caps_for(KeyLayout::Fallback, &original, &glyph).unwrap();
        let native = key_caps_for(KeyLayout::Native, &original, &glyph).unwrap();
        let pc_pad = key_caps_for(KeyLayout::PcPad, &original, &glyph).unwrap();
        assert!(
            native.len() < fallback.len(),
            "native keycaps ({}) must stay smaller than fallback ({}) to fit the 28,148 B Series payload",
            native.len(),
            fallback.len()
        );
        assert!(
            pc_pad.len() < fallback.len(),
            "pc_pad keycaps ({}) must stay smaller than fallback ({}) to fit the 28,148 B Series payload",
            pc_pad.len(),
            fallback.len()
        );
    }

    #[test]
    fn replacement_fits_the_original_payload_or_leaves_it_intact() {
        let mut payload = [9; 6];
        assert!(!super::install(&mut payload, &[1; 7]));
        assert_eq!(payload, [9; 6]);
        assert!(super::install(&mut payload, &[1, 2, 3]));
        assert_eq!(payload, [1, 2, 3, 0, 0, 0]);
    }

    #[test]
    fn look_prompts_match_the_stock_controls() {
        use PadControl as C;
        let move_right_stick = [C::RightStickUp, C::RightStickLeft];
        assert_eq!(input_labels(&move_right_stick), Some(vec!["I", "J"]));
        assert_eq!(input_labels(&[C::RightStick]), Some(vec!["H"]));
    }

    /// A square half an em wide on the baseline, clockwise with y up.
    fn square(_: char) -> Option<Glyph> {
        Some(Glyph {
            contours: vec![Contour {
                start: [0.0, 0.0],
                edges: [[0.0, 0.5], [0.5, 0.5], [0.5, 0.0], [0.0, 0.0]]
                    .map(Edge::Line)
                    .to_vec(),
            }],
            advance_ems: 0.6,
        })
    }

    /// A square glyph for each character of `text`.
    fn squares(text: &str) -> HashMap<char, Glyph> {
        text.chars()
            .filter_map(|character| Some((character, square(character)?)))
            .collect()
    }

    /// `movie` with `tag` as its first tag, after its 13-byte header.
    fn with_first_tag(movie: &[u8], tag: &[u8]) -> Vec<u8> {
        let mut bytes = [&movie[..13], tag, &movie[13..]].concat();
        let len = u32::try_from(bytes.len()).unwrap().to_le_bytes();
        bytes[4..8].copy_from_slice(&len);
        bytes
    }

    /// The tags of a fixture movie (all with long headers) after its
    /// 13-byte header: code and body.
    fn fixture_tags(movie: &[u8]) -> Vec<(u16, &[u8])> {
        let mut found = Vec::new();
        let mut at = 13;
        while at < movie.len() {
            let code = u16::from_le_bytes([movie[at], movie[at + 1]]) >> 6;
            let len = u32::from_le_bytes(movie[at + 2..at + 6].try_into().unwrap());
            let end = at + 6 + usize::try_from(len).unwrap();
            found.push((code, &movie[at + 6..end]));
            at = end;
        }
        found
    }

    /// The body of each shape tag of a fixture movie, by the shape's id.
    fn shape_bodies(movie: &[u8]) -> Vec<(u16, &[u8])> {
        fixture_tags(movie)
            .into_iter()
            .filter(|&(code, _)| code == DEFINE_SHAPE_3)
            .map(|(_, body)| (u16::from_le_bytes([body[0], body[1]]), body))
            .collect()
    }

    /// The fill a written shape has, after its id and 7 bytes of bounds.
    fn fill(body: &[u8]) -> &[u8] {
        &body[9..17]
    }

    const WHITE_FILL: [u8; 8] = [1, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0x10];
    const BLACK_FILL: [u8; 8] = [1, 0, 0, 0, 0, 0xFF, 0, 0x10];

    /// Checks that the shapes `redrawn` names were drawn anew and every
    /// other shape kept the fixtures' picture.
    fn redrawn_only(movie: &[u8], redrawn: impl Fn(u16) -> bool) {
        for (id, body) in shape_bodies(movie) {
            assert_eq!(body != picture(id), redrawn(id), "{id}");
        }
    }

    #[test]
    fn every_known_icon_becomes_a_white_cap_under_a_black_label() {
        let mut icons = known_icons();
        // An icon whose number is not a gamepad control keeps its picture.
        icons.push((3, vec![1, 2]));
        let original = icon_movie(&icons);

        let redrawn = key_caps(&original, &square).unwrap();

        let bodies = shape_bodies(&redrawn);
        assert_eq!(bodies.len(), 3 * ICONS.len() + 2);
        for (id, body) in bodies {
            let empty = [
                &id.to_le_bytes()[..],
                &[0x08, 0x00, 1, 0, 0, 0, 0, 0xFF, 0, 0x10, 0x00],
            ]
            .concat();
            match (id < 100, id % 100) {
                (true, _) => assert_eq!(body, picture(id), "{id}"),
                (false, 0) => assert_eq!(fill(body), WHITE_FILL, "{id}"),
                (false, 1) => assert_eq!(fill(body), BLACK_FILL, "{id}"),
                (false, _) => assert_eq!(body, empty, "{id}"),
            }
        }
        assert_eq!(
            redrawn[4..8],
            u32::try_from(redrawn.len()).unwrap().to_le_bytes()
        );
        // Sprites, classes and the end tag are as they were.
        let others = |movie| {
            fixture_tags(movie)
                .into_iter()
                .filter(|&(code, _)| code != DEFINE_SHAPE_3)
                .map(|(code, body)| (code, body.to_vec()))
                .collect::<Vec<_>>()
        };
        assert_eq!(others(&redrawn), others(&original));
    }

    #[test]
    fn a_movie_with_few_known_icons_is_not_the_icon_movie() {
        // 19 known numbers, the face buttons among them.
        let mut icons = known_icons();
        icons.retain(|&(number, _)| number >= 21);
        icons.truncate(19);
        icons.push((3, vec![1, 2]));

        assert_eq!(
            key_caps(&icon_movie(&icons), &square),
            Err(Refusal::NotIconMovie)
        );
        assert_eq!(key_caps(b"GFX", &square), Err(Refusal::NotIconMovie));
    }

    #[test]
    fn a_movie_with_few_icons_of_two_shapes_is_not_the_icon_movie() {
        // Every number is known, but each icon is a single shape.
        let icons: Vec<(u32, Vec<u16>)> = known_icons()
            .into_iter()
            .map(|(number, shapes)| (number, shapes[..1].to_vec()))
            .collect();

        assert_eq!(
            key_caps(&icon_movie(&icons), &square),
            Err(Refusal::NotIconMovie)
        );
    }

    #[test]
    fn a_movie_with_a_button_leaves_its_icons_alone() {
        // A button's records name characters too.
        let button = tag(34, &[1, 0, 0, 0, 0, 0]);
        let movie = with_first_tag(&icon_movie(&known_icons()), &button);

        assert_eq!(key_caps(&movie, &square), Err(Refusal::Unreadable));
    }

    #[test]
    fn a_movie_without_the_face_buttons_is_not_the_icon_movie() {
        let mut icons = known_icons();
        icons.retain(|&(number, _)| number != 33);

        assert_eq!(
            key_caps(&icon_movie(&icons), &square),
            Err(Refusal::NotIconMovie)
        );
    }

    #[test]
    fn a_movie_where_no_icon_can_be_drawn_is_left_alone() {
        assert_eq!(
            key_caps(&icon_movie(&known_icons()), &|_| None),
            Err(Refusal::NothingDrawn)
        );
    }

    #[test]
    fn many_classes_and_sprites_are_looked_up_once_each() {
        // Classes that each named every sprite would take minutes here.
        let mut parts = parts(&known_icons());
        for id in 1..=59_999u16 {
            parts.classes.push((id, "extra_4".to_owned()));
            parts.sprites.push((id, Vec::new()));
        }

        let movie = parts.movie();

        let started = Instant::now();
        let redrawn = key_caps(&movie, &square);

        assert!(redrawn.is_ok());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn an_icon_that_shares_a_shape_with_any_sprite_keeps_its_picture() {
        let mut parts = parts(&known_icons());
        // A sprite with no class draws icon 4's back shape too.
        parts.sprites.push((100, vec![place(1, 400)]));

        let redrawn = key_caps(&parts.movie(), &square).unwrap();

        redrawn_only(&redrawn, |id| id / 100 != 4);
    }

    #[test]
    fn an_icon_placing_something_other_than_a_shape_keeps_its_picture() {
        let mut parts = parts(&known_icons());
        // Icon 4's label is no shape of the movie.
        parts.shapes.retain(|&shape| shape != 401);

        let redrawn = key_caps(&parts.movie(), &square).unwrap();

        redrawn_only(&redrawn, |id| id / 100 != 4);
    }

    #[test]
    fn an_icon_whose_shape_is_defined_twice_keeps_its_picture() {
        let mut parts = parts(&known_icons());
        parts.shapes.push(400);

        let redrawn = key_caps(&parts.movie(), &square).unwrap();

        redrawn_only(&redrawn, |id| id / 100 != 4);
    }

    #[test]
    fn an_icon_with_a_mask_keeps_its_picture() {
        let mut parts = parts(&known_icons());
        parts.sprites[0].1[2] = mask(3, 402);

        let redrawn = key_caps(&parts.movie(), &square).unwrap();

        redrawn_only(&redrawn, |id| id / 100 != 4);
    }

    #[test]
    fn the_back_shape_is_found_by_depth_not_by_tag_order_or_id() {
        let icons = known_icons();
        let mut parts = parts(&icons);
        // Every icon places its shapes in id order, at depths 3, 2 and 1.
        for ((_, own), (_, shapes)) in parts.sprites.iter_mut().zip(&icons) {
            *own = (1..=3)
                .rev()
                .zip(shapes)
                .map(|(depth, &shape)| place(depth, shape))
                .collect();
        }

        let redrawn = key_caps(&parts.movie(), &square).unwrap();

        for (id, body) in shape_bodies(&redrawn) {
            match id % 100 {
                2 => assert_eq!(fill(body), WHITE_FILL, "{id}"),
                1 => assert_eq!(fill(body), BLACK_FILL, "{id}"),
                _ => assert_eq!(body.len(), 13, "{id}"),
            }
        }
    }

    #[test]
    fn an_icon_that_changes_over_frames_keeps_its_picture() {
        let mut parts = parts(&known_icons());
        // Icon 4 places its last shape in a second frame.
        parts.sprites[0].1.insert(2, tag(SHOW_FRAME, &[]));

        let redrawn = key_caps(&parts.movie(), &square).unwrap();

        redrawn_only(&redrawn, |id| id / 100 != 4);
    }

    #[test]
    fn a_placement_that_cannot_be_read_leaves_the_movie_alone() {
        let mut parts = parts(&known_icons());
        parts
            .sprites
            .push((100, vec![tag(PLACE_OBJECT_3, &[0, 0, 1, 0])]));

        assert_eq!(key_caps(&parts.movie(), &square), Err(Refusal::Unreadable));
    }

    #[test]
    fn a_second_icon_with_a_number_keeps_its_picture() {
        let mut icons = known_icons();
        icons.push((30, vec![1, 2]));

        let redrawn = key_caps(&icon_movie(&icons), &square).unwrap();

        redrawn_only(&redrawn, |id| id >= 100);
    }

    #[test]
    fn an_icon_whose_key_has_no_glyph_keeps_its_picture() {
        let no_arrows = |character: char| {
            if ('\u{2190}'..='\u{2193}').contains(&character) {
                None
            } else {
                square(character)
            }
        };

        let redrawn = key_caps(&icon_movie(&known_icons()), &no_arrows).unwrap();

        // Icons 4 to 11 are the direction pad's, on the arrow keys.
        redrawn_only(&redrawn, |id| !(4..=11).contains(&(id / 100)));
    }

    #[test]
    fn the_enter_key_labels_the_a_button_and_backspace_the_b_button() {
        assert_eq!(controls(30).and_then(input_labels), Some(vec!["Enter"]));
        assert_eq!(controls(31).and_then(input_labels), Some(vec!["Bksp"]));
    }

    #[test]
    fn each_character_is_asked_for_once() {
        let asked = Cell::new(0);
        let counting = |character| {
            asked.set(asked.get() + 1);
            square(character)
        };

        key_caps(&icon_movie(&known_icons()), &counting).unwrap();

        let unique: std::collections::HashSet<_> = ICONS
            .iter()
            .filter_map(|&(_, controls)| input_labels(controls))
            .flatten()
            .flat_map(str::chars)
            .collect();
        assert_eq!(asked.get(), unique.len());
    }

    #[test]
    fn every_key_of_the_stand_in_pad_has_a_label() {
        for control in ICONS.iter().flat_map(|(_, controls)| controls.iter()) {
            assert!(key_label(fallback_key(*control)).is_some(), "{control:?}");
        }
        assert_eq!(key_label(0x1B), Some("Esc"));
        assert_eq!(key_label(b'Q'), Some("Q"));
        assert_eq!(key_label(0x70), None);
    }

    fn line(x: i32, y: i32) -> Edge {
        Edge::Line(Point { x, y })
    }

    #[test]
    fn one_character_is_centred_at_the_tallest_size() {
        // Half an em drawn 640 twips tall, around the middle of a 1280-twip
        // cell.
        assert_eq!(
            label(&["A"], &squares("A")),
            Some(vec![Contour {
                start: Point { x: 320, y: 960 },
                edges: vec![
                    line(320, 320),
                    line(960, 320),
                    line(960, 960),
                    line(320, 960)
                ],
            }])
        );
    }

    #[test]
    fn four_keys_are_set_in_two_rows_inside_the_margin() {
        let contours = label(&["A", "B", "C", "D"], &squares("ABCD")).unwrap();

        // 1.55 ems of height fill the 780 twips between the margins.
        let starts: Vec<Point> = contours.iter().map(|contour| contour.start).collect();
        assert_eq!(
            starts,
            [
                Point { x: 363, y: 502 },
                Point { x: 665, y: 502 },
                Point { x: 363, y: 1030 },
                Point { x: 665, y: 1030 },
            ]
        );
        assert_eq!(
            contours[0].edges,
            [
                line(363, 250),
                line(615, 250),
                line(615, 502),
                line(363, 502)
            ]
        );
    }

    #[test]
    fn two_keys_of_four_characters_stay_in_one_row() {
        let contours = label(&["Esc", "\u{21B5}"], &squares("Esc\u{21B5}")).unwrap();

        assert_eq!(contours.len(), 4);
        assert!(
            contours
                .iter()
                .all(|contour| contour.start.y == contours[0].start.y)
        );
    }

    #[test]
    fn a_label_with_a_character_without_a_glyph_is_not_drawn() {
        assert_eq!(label(&["A", "B"], &squares("A")), None);
        assert_eq!(label(&[], &squares("A")), None);
    }

    #[test]
    fn only_the_series_icon_class_is_recognized() {
        assert_eq!(
            icon_number(b"platform_xbsx.input_icons.Main_Button_30"),
            Some(30)
        );
        assert_eq!(icon_number(b"other.input_icons.Main_Button_30"), None);
        assert_eq!(icon_number(b"platform_xbsx.input_icons.Main_Button_"), None);
        assert_eq!(
            icon_number(b"platform_xbsx.input_icons.Main_Button_1a"),
            None
        );
        assert_eq!(
            icon_number(b"platform_xbsx.input_icons.Main_Button_99999999999"),
            None
        );
    }
}
