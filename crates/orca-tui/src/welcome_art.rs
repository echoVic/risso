use std::collections::HashSet;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

use ratatui::style::{Color, Style};
use ratatui::text::Span;

const LARGE_SPRITE: [&str; 38] = [
    ".......................BBBBB......",
    ".....................BBBBBBB......",
    "...................BBBBBBBB.......",
    "..................BBBBBBBB........",
    ".........BBBBBBB.BBBBBBBB.........",
    "......BBBBBBBBBBBBBBBBBBB.........",
    ".....BBBBBBBBBBBBBBBBBBBB.........",
    "....BBBBBBBBBBBBBBBBBBBBB.........",
    "...BBBBBBBBBBBBBBBBBBBBBB.........",
    "...BBBBBBBBBBBBBBBBBBBBBBB........",
    "..BBBBBBBBBBBBBBBBBBBBBBBB........",
    "..BBBBBBBBBBBBBBBBBBBBBBBBB.......",
    "..BBBBBBBBBBBBDDDBBBBBBBBBBB......",
    "..BBBBBBBBBBBBDDDDBBBBBBBBBBB.....",
    "..BBBWWBBBBBBBDDDBBBBBBBBBBBBB....",
    "..BWWWWWWWWWWWWWWBBBBBBBBBBBBB....",
    "..BWWDDWWWDDWWWWWWBBBBBBBBBBBBB...",
    "...WWWDDDDDWWWWWWWWBBBBBBBBBBBB...",
    "...BWWWWWWWWWWWWWWWBBBBBBBBBBBBB..",
    "....BWWWWWWWWWWWWWWBBBBBBBBBBBBB..",
    "...BBBWWWWWWWWWWWWBBBBBBBBBBBBBB..",
    "..BBBBBBWWWWWWWWWWBBBBBBBBBBBBBB..",
    ".BBBBBBBBWWWWWWWWWBBBBBBBBBBBBBB..",
    ".BBBBBB..BBWWWWWWWWBBBBBBBBBBBBBB.",
    "BBBBBB.....BBBBBWBBBBBBBBBBBBBBBB.",
    "BBBBB...........BB..BBBBBBBBBBBB..",
    "BBBB.................BBBBBBBBBBB..",
    "BB....................BBBBBBBBBB..",
    ".......................BBBBBBBBB..",
    "..........................BBBBB...",
    ".........................BBBBBB...",
    ".......................BBBBBBBBB..",
    "......................BBBBBBBBBBB.",
    ".....................BBBBBBBBBBBBB",
    ".....................BB......BBBBB",
    "...............................BBB",
    "................................BB",
    ".................................B",
];
const HEAD_SPRITE: [&str; 22] = [
    ".................BBB.....",
    "................BBBBB....",
    ".......BBBBBBB.BBBBBBB...",
    "....BBBBBBBBBBBBBBBBBBB..",
    "...BBBBBBBBBBBBBBBBBBBB..",
    "..BBBBBBBBBBBBBBBBBBBBB..",
    ".BBBBBBBBBBBBBBBBBBBBBB..",
    ".BBBBBBBBBBBBBBBBBBBBBBB.",
    "BBBBBBBBBBBBBBBBBBBBBBBB.",
    "BBBBBBBBBBBBBBBBBBBBBBBB.",
    "BBBBBBBBBBBBDDDBBBBBBBBB.",
    "BBBBBBBBBBBBDDDDBBBBBBBB.",
    "BBBWWBBBBBBBDDDBBBBBBBBB.",
    "BWWWWWWWWWWWWWWBBBBBBBBB.",
    "BWWDDWWWDDWWWWWWBBBBBBB..",
    ".WWWDDDDDWWWWWWWWBBBBBB..",
    ".BWWWWWWWWWWWWWWWBBBBB...",
    "..BWWWWWWWWWWWWWWBBBB....",
    "..BBWWWWWWWWWWWWBBBB.....",
    "....BBWWWWWWWWWWBB.......",
    ".....BBWWWWWWWWWBB.......",
    ".......BBBBBBBBBB........",
];

const BODY: Color = Color::Rgb(91, 124, 255);
const BELLY: Color = Color::Rgb(236, 240, 255);
const DARK: Color = Color::Rgb(40, 52, 140);
const DROP: Color = Color::Rgb(150, 175, 255);
const BOTTOM_MARGIN: usize = 2;

pub(crate) const WELCOME_ART_FRAMES: u32 = 48;
pub(crate) const WELCOME_ART_FRAME_INTERVAL: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WelcomeArt {
    Large,
    Head,
}

impl WelcomeArt {
    // The large dolphin's pixel mass sits about one column right of its box centre.
    const LARGE_LEFT_CORRECTION: usize = 1;

    pub(crate) const fn left_centre_correction(self) -> usize {
        match self {
            Self::Large => Self::LARGE_LEFT_CORRECTION,
            Self::Head => 0,
        }
    }

    pub(crate) const fn columns(self) -> usize {
        self.sprite()[0].len()
    }

    pub(crate) const fn rows(self) -> usize {
        (self.top_margin() + self.sprite().len() + BOTTOM_MARGIN) / 2
    }

    const fn sprite(self) -> &'static [&'static str] {
        match self {
            Self::Large => &LARGE_SPRITE,
            Self::Head => &HEAD_SPRITE,
        }
    }

    const fn top_margin(self) -> usize {
        match self {
            Self::Large => 2,
            Self::Head => 4,
        }
    }

    fn blowhole(self) -> (usize, usize) {
        let front_width = self.columns() / 2;
        for (y, row) in self.sprite().iter().enumerate() {
            if let Some(x) = row
                .bytes()
                .take(front_width)
                .position(|pixel| pixel != b'.')
            {
                return (x, y);
            }
        }
        unreachable!("welcome sprites have pixels in their front half")
    }

    fn eye_pixels(self) -> HashSet<(usize, usize)> {
        let sprite = self.sprite();
        let mut eye = HashSet::new();
        // Row order chooses the topmost dark pixel, with ties going to the left.
        let Some(seed) = sprite
            .iter()
            .enumerate()
            .find_map(|(y, row)| row.bytes().position(|pixel| pixel == b'D').map(|x| (x, y)))
        else {
            return eye;
        };
        let mut pending = vec![seed];
        eye.insert(seed);
        while let Some((x, y)) = pending.pop() {
            for (ny, row) in sprite
                .iter()
                .enumerate()
                .take(y + 2)
                .skip(y.saturating_sub(1))
            {
                for (nx, pixel) in row
                    .bytes()
                    .enumerate()
                    .take(x + 2)
                    .skip(x.saturating_sub(1))
                {
                    if pixel == b'D' && eye.insert((nx, ny)) {
                        pending.push((nx, ny));
                    }
                }
            }
        }
        eye
    }

    /// Renders a frame as half-block spans, with each row exactly `columns()` cells wide.
    pub(crate) fn lines(self, frame: Option<u32>) -> Vec<Vec<Span<'static>>> {
        let width = self.columns();
        let height = self.rows() * 2;
        let mut canvas = vec![None; width * height];
        let mut paint = |x: isize, y: isize, color| {
            if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y))
                && x < width
                && y < height
            {
                canvas[y * width + x] = Some(color);
            }
        };

        let sprite = self.sprite();
        let bob = frame.map_or(0.0, |t| {
            (TAU * f64::from(t) / f64::from(WELCOME_ART_FRAMES))
                .sin()
                .round()
        });
        let sprite_top = self.top_margin() as isize + bob as isize;
        let blinking_eye = matches!(frame, Some(34 | 35)).then(|| self.eye_pixels());
        for (y, row) in sprite.iter().enumerate() {
            for (x, pixel) in row.bytes().enumerate() {
                let color = match pixel {
                    b'B' => BODY,
                    b'W' => BELLY,
                    b'D' if blinking_eye
                        .as_ref()
                        .is_some_and(|eye| eye.contains(&(x, y))) =>
                    {
                        BODY
                    }
                    b'D' => DARK,
                    _ => continue,
                };
                paint(x as isize, sprite_top + y as isize, color);
            }
        }
        if let Some(t) = frame.filter(|&t| t < 12) {
            let (bx, by) = self.blowhole();
            let radius = 1.0 + f64::from(t) * 0.45;
            for angle in [-0.6_f64, 0.0, 0.6] {
                let x = (bx as f64 + angle.sin() * radius).round();
                let y = (by as f64 + sprite_top as f64 - 1.0 - angle.cos() * radius).round();
                paint(x as isize, y as isize, DROP);
            }
        }

        canvas
            .chunks_exact(2 * width)
            .map(|pair| {
                let (top, bottom) = pair.split_at(width);
                let mut spans: Vec<Span<'static>> = Vec::new();
                for (&top, &bottom) in top.iter().zip(bottom) {
                    let style = Style::default();
                    let (glyph, style) = match (top, bottom) {
                        (Some(top), Some(bottom)) => ('▀', style.fg(top).bg(bottom)),
                        (Some(top), None) => ('▀', style.fg(top)),
                        (None, Some(bottom)) => ('▄', style.fg(bottom)),
                        (None, None) => (' ', style),
                    };
                    if let Some(last) = spans.last_mut()
                        && last.style == style
                        && last.content.starts_with(glyph)
                    {
                        last.content.to_mut().push(glyph);
                    } else {
                        spans.push(Span::styled(glyph.to_string(), style));
                    }
                }
                spans
            })
            .collect()
    }
}

/// Plays one welcome animation per visit when motion is enabled.
#[derive(Default)]
pub(crate) struct WelcomeArtAnimation {
    enabled: bool,
    started_at: Option<Instant>,
    frame: Option<u32>,
}

impl WelcomeArtAnimation {
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.restart();
        }
    }

    pub(crate) fn restart(&mut self) {
        self.started_at = None;
        self.frame = None;
    }

    /// Keeps the start time after the last frame so a visible welcome plays only once.
    /// Returns whether the frame to draw has changed.
    pub(crate) fn sync(&mut self, now: Instant, welcome_visible: bool) -> bool {
        let next = if self.enabled && welcome_visible {
            let started_at = *self.started_at.get_or_insert(now);
            let elapsed = now.duration_since(started_at);
            let frame = elapsed.as_millis() / WELCOME_ART_FRAME_INTERVAL.as_millis();
            u32::try_from(frame)
                .ok()
                .filter(|&frame| frame < WELCOME_ART_FRAMES)
        } else {
            self.started_at = None;
            None
        };
        std::mem::replace(&mut self.frame, next) != next
    }

    pub(crate) fn frame(&self) -> Option<u32> {
        self.frame
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.frame.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;
    const LARGE_STILL: [&str; 21] = [
        "                                  ",
        "                     ▄▄▀▀▀▀▀      ",
        "                  ▄▀▀▀▀▀▀▀▀       ",
        "      ▄▄▄▀▀▀▀▀▀▀▄▀▀▀▀▀▀▀▀         ",
        "    ▄▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀         ",
        "   ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▄        ",
        "  ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▄       ",
        "  ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▄     ",
        "  ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀    ",
        "  ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀   ",
        "   ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀  ",
        "  ▄▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀  ",
        " ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▄ ",
        "▀▀▀▀▀▀     ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀ ",
        "▀▀▀▀                 ▀▀▀▀▀▀▀▀▀▀▀  ",
        "                       ▀▀▀▀▀▀▀▀▀  ",
        "                       ▄▄▀▀▀▀▀▀▄  ",
        "                     ▄▀▀▀▀▀▀▀▀▀▀▀▄",
        "                     ▀▀      ▀▀▀▀▀",
        "                                ▀▀",
        "                                  ",
    ];

    const HEAD_STILL: [&str; 14] = [
        "                         ",
        "                         ",
        "                ▄▀▀▀▄    ",
        "    ▄▄▄▀▀▀▀▀▀▀▄▀▀▀▀▀▀▀▄  ",
        "  ▄▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀  ",
        " ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▄ ",
        "▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀ ",
        "▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀ ",
        "▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀ ",
        "▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀  ",
        " ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀   ",
        "  ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀     ",
        "     ▀▀▀▀▀▀▀▀▀▀▀▀▀       ",
        "                         ",
    ];

    #[test]
    fn sprites_have_the_approved_dimensions_and_palette() {
        for (art, width, height) in [(WelcomeArt::Large, 34, 38), (WelcomeArt::Head, 25, 22)] {
            let sprite = art.sprite();
            assert_eq!(sprite.len(), height);
            for row in sprite {
                assert_eq!(row.len(), width);
                assert!(
                    row.bytes()
                        .all(|pixel| matches!(pixel, b'.' | b'B' | b'W' | b'D'))
                );
            }
        }
    }

    #[test]
    fn blowhole_uses_the_highest_pixel_in_the_front_half() {
        assert_eq!(WelcomeArt::Large.blowhole(), (9, 4));
        assert_eq!(WelcomeArt::Head.blowhole(), (7, 2));
    }

    #[test]
    fn still_frames_match_the_approved_glyphs() {
        for (art, expected) in [
            (WelcomeArt::Large, &LARGE_STILL[..]),
            (WelcomeArt::Head, &HEAD_STILL),
        ] {
            let actual: Vec<String> = art
                .lines(None)
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|span| span.content.into_owned())
                        .collect()
                })
                .collect();
            assert_eq!(actual, expected, "{art:?}");
        }
    }

    #[test]
    fn every_frame_fills_the_canvas_and_only_the_first_twelve_spout() {
        for (art, columns, rows) in [(WelcomeArt::Large, 34, 21), (WelcomeArt::Head, 25, 14)] {
            for frame in (0..48).map(Some).chain([None]) {
                let lines = art.lines(frame);
                assert_eq!(lines.len(), rows, "{art:?} frame {frame:?}");
                for row in &lines {
                    assert_eq!(
                        row.iter().map(|span| span.content.width()).sum::<usize>(),
                        columns,
                        "{art:?} frame {frame:?}"
                    );
                }
                assert_eq!(
                    lines
                        .iter()
                        .flatten()
                        .any(|span| [span.style.fg, span.style.bg]
                            .contains(&Some(Color::Rgb(150, 175, 255)))),
                    frame.is_some_and(|frame| frame < 12),
                    "{art:?} frame {frame:?}"
                );
            }
        }
    }

    fn rendered_pixels(art: WelcomeArt, frame: Option<u32>) -> Vec<Vec<Option<Color>>> {
        let mut pixels = Vec::with_capacity(art.rows() * 2);
        for row in art.lines(frame) {
            let mut top = Vec::with_capacity(art.columns());
            let mut bottom = Vec::with_capacity(art.columns());
            for span in row {
                for glyph in span.content.chars() {
                    let (upper, lower) = match glyph {
                        '▀' => (span.style.fg, span.style.bg),
                        '▄' => (None, span.style.fg),
                        ' ' => (None, None),
                        _ => panic!("unexpected welcome glyph {glyph:?}"),
                    };
                    top.push(upper);
                    bottom.push(lower);
                }
            }
            pixels.extend([top, bottom]);
        }
        pixels
    }

    #[test]
    fn blink_recolors_the_entire_eye_and_preserves_the_smile() {
        let dark = Some(Color::Rgb(40, 52, 140));
        let body = Some(Color::Rgb(91, 124, 255));
        let dark_pixels = |pixels: &[Vec<Option<Color>>]| {
            let mut positions = Vec::new();
            for (y, row) in pixels.iter().enumerate() {
                for (x, &color) in row.iter().enumerate() {
                    if color == dark {
                        positions.push((x, y));
                    }
                }
            }
            positions
        };

        for (art, (eye_x, eye_y), (smile_x, smile_y)) in [
            (WelcomeArt::Large, (14, 12), (5, 16)),
            (WelcomeArt::Head, (12, 10), (3, 14)),
        ] {
            let eye = [
                (0, 0),
                (1, 0),
                (2, 0),
                (0, 1),
                (1, 1),
                (2, 1),
                (3, 1),
                (0, 2),
                (1, 2),
                (2, 2),
            ]
            .map(|(x, y)| (eye_x + x, eye_y + y));
            let smile = [
                (0, 0),
                (1, 0),
                (5, 0),
                (6, 0),
                (1, 1),
                (2, 1),
                (3, 1),
                (4, 1),
                (5, 1),
            ]
            .map(|(x, y)| (smile_x + x, smile_y + y));
            assert_eq!(art.eye_pixels(), HashSet::from(eye), "{art:?} eye pixels");

            let sprite_top = art.top_margin();
            let still_dark = dark_pixels(&rendered_pixels(art, None));
            assert_eq!(still_dark.len(), 19, "{art:?} still frame");
            let expected_still_dark: Vec<_> = eye
                .iter()
                .chain(&smile)
                .map(|&(x, y)| (x, y + sprite_top))
                .collect();
            assert_eq!(still_dark, expected_still_dark, "{art:?} still frame");

            // Both blink frames bob up by one pixel.
            let blink_top = sprite_top - 1;
            for frame in [34, 35] {
                let pixels = rendered_pixels(art, Some(frame));
                assert_eq!(
                    dark_pixels(&pixels),
                    smile.map(|(x, y)| (x, y + blink_top)),
                    "{art:?} frame {frame} dark pixels"
                );
                for (x, y) in eye {
                    assert_eq!(
                        pixels[y + blink_top][x],
                        body,
                        "{art:?} frame {frame} eye at ({x}, {y})"
                    );
                }
            }
        }
    }

    #[test]
    fn animation_plays_once_per_visit_using_elapsed_time() {
        let now = Instant::now();
        let mut animation = WelcomeArtAnimation::default();
        assert!(!animation.sync(now, true));
        assert_eq!(animation.frame(), None);
        assert!(!animation.is_playing());

        animation.set_enabled(true);
        assert!(animation.sync(now, true));
        assert_eq!(animation.frame(), Some(0));
        assert!(animation.is_playing());
        assert!(!animation.sync(now + Duration::from_millis(79), true));
        assert!(animation.sync(now + Duration::from_millis(400), true));
        assert_eq!(animation.frame(), Some(5));
        assert!(animation.sync(now + Duration::from_millis(3839), true));
        assert_eq!(animation.frame(), Some(47));
        assert!(animation.sync(now + Duration::from_millis(3840), true));
        assert_eq!(animation.frame(), None);
        assert!(!animation.is_playing());
        assert!(!animation.sync(now + Duration::from_secs(5), true));
        assert_eq!(animation.frame(), None);

        assert!(!animation.sync(now + Duration::from_secs(6), false));
        assert!(animation.sync(now + Duration::from_secs(7), true));
        assert_eq!(animation.frame(), Some(0));
        assert!(animation.sync(now + Duration::from_secs(8), false));
        assert!(!animation.is_playing());
        assert!(animation.sync(now + Duration::from_secs(9), true));
        assert_eq!(animation.frame(), Some(0));

        // A fresh conversation can replace an empty one between renderer iterations.
        animation.restart();
        assert!(animation.sync(now + Duration::from_secs(10), true));
        assert_eq!(animation.frame(), Some(0));
    }
}
