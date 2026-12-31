//! The Glass layout's panels. The software renderer has no blur, no shadows and no
//! rounded clip, so each panel is one picture made here: the background picture as it
//! shows through frosted glass, just where the panel lies over it, with the panel's
//! corners, the light on its edge and its shadow. It is made anew when the panel's
//! size or what is behind it changes, and otherwise only copied.

use drift_radio::backdrop::Frost;
use slint::{Rgba8Pixel, SharedPixelBuffer};

/// How much of the theme's background lies over the picture under a panel at least, whatever the Dimming setting:
/// a panel is there to be read.
const LEAST_DIM: f32 = 0.5;
/// How bright a panel is at most in a dark theme, 0 to 255, so that its white text reads over a white cover too.
const BRIGHTEST: f32 = 96.0;
/// The pixels from which a panel is worth drawing on several threads.
const LARGE: usize = 1 << 18;
/// How far down a panel's shadow falls, and how much of it there is, in a dark and in a light theme.
const SHADOW_DROP: f32 = 5.0;
const SHADOW: (f32, f32) = (0.34, 0.14);

/// A panel, in the window's pixels.
#[derive(Debug, Clone, Copy)]
pub struct Pane {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// The window's size, which the picture fills.
    pub window: (f32, f32),
    pub radius: f32,
    /// Room round the panel for its shadow; none without one.
    pub margin: f32,
    /// The screen's pixels in one of the window's.
    pub scale: f32,
}

/// What a panel is tinted with.
#[derive(Debug, Clone, Copy)]
pub struct Tint {
    pub background: [f32; 3],
    /// How much of it lies over the picture, 0 to 1.
    pub dim: f32,
    pub light: bool,
}

/// How far a point is from the edge of a rounded rectangle round 0, 0: less than 0 inside.
fn from_edge(x: f32, y: f32, half: (f32, f32), radius: f32) -> f32 {
    let (x, y) = (x.abs() - half.0 + radius, y.abs() - half.1 + radius);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The light on the panel's edge at `t` of the way from its upper left: a colour and how much of it.
fn rim(t: f32, light: bool) -> ([f32; 3], f32) {
    let stops: &[(f32, f32)] = if light {
        &[(0.0, 1.0), (0.4, 0.5), (1.0, 0.22)]
    } else {
        &[(0.0, 0.42), (0.32, 0.1), (0.66, 0.06), (1.0, 0.34)]
    };
    let t = t.clamp(0.0, 1.0);
    let after = stops.iter().position(|s| s.0 >= t).unwrap_or(stops.len() - 1).max(1);
    let (from, to) = (stops[after - 1], stops[after]);
    let amount = mix(from.1, to.1, (t - from.0) / (to.0 - from.0));
    // A white edge can't be seen on a light page, so there it turns grey on the way down.
    let grey = if light { ((t - 0.4) / 0.6).max(0.0) } else { 0.0 };
    ([mix(255.0, 120.0, grey), mix(255.0, 120.0, grey), mix(255.0, 150.0, grey)], amount)
}

/// For each of `count` pixels from `start`, between which two of the frost's rows or columns it lies, and how far.
fn places(start: f32, count: usize, scale: f32, window: f32, shown: f32, len: usize) -> Vec<(usize, usize, f32)> {
    (0..count)
        .map(|i| {
            let at = start + (i as f32 + 0.5) / scale;
            // The picture fills the window and is cut evenly on both sides, as the one behind the page.
            let at = ((at + (shown - window) / 2.0) / shown * len as f32 - 0.5).clamp(0.0, (len - 1) as f32);
            let first = at as usize;
            (first, (first + 1).min(len - 1), at.fract())
        })
        .collect()
}

/// The panel's picture, `margin` larger than it on each side.
pub fn picture(frost: Option<&Frost>, pane: Pane, tint: Tint) -> SharedPixelBuffer<Rgba8Pixel> {
    let Pane { scale, margin, .. } = pane;
    let pixels = |v: f32| ((v * scale).round().clamp(1.0, 16384.0)) as usize;
    let (columns, rows) = (pixels(pane.width + 2.0 * margin), pixels(pane.height + 2.0 * margin));
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(columns as u32, rows as u32);

    // Nothing behind the page but the theme's colour is glass too, of one colour.
    let bare = [tint.background[0], tint.background[1], tint.background[2], 255.0];
    let plain = Frost { width: 1, height: 1, rgba: vec![bare] };
    let frost = frost.unwrap_or(&plain);
    let (across, down) = (frost.width as f32, frost.height as f32);
    let fill = (pane.window.0 / across).max(pane.window.1 / down);
    let xs = places(pane.x - margin, columns, scale, pane.window.0, across * fill, frost.width);
    let ys = places(pane.y - margin, rows, scale, pane.window.1, down * fill, frost.height);

    let half = (pane.width / 2.0, pane.height / 2.0);
    let radius = pane.radius.min(half.0).min(half.1);
    let dim = tint.dim.clamp(LEAST_DIM, 1.0);
    let sheen = if tint.light { (0.76, 0.56) } else { (0.14, 0.06) };
    let shade = if tint.light { SHADOW.1 } else { SHADOW.0 };
    // The edge's light goes from the upper left to the lower right, at 150 degrees.
    let (right, below) = (0.5, 0.866);
    let length = pane.width * right + pane.height * below;
    // From here on inside, a row has neither corners nor an edge.
    let whole = (radius + 2.0 / scale).max(2.0);

    let grey = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let most = if tint.light { 255.0 } else { grey(tint.background).max(BRIGHTEST) };

    let draw = |first_row: usize, out: &mut [Rgba8Pixel]| {
        let mut line = vec![[0.0f32; 3]; frost.width];
        for (row, (out, &(upper, lower, between))) in out.chunks_exact_mut(columns).zip(&ys[first_row..]).enumerate() {
            let y = ((first_row + row) as f32 + 0.5) / scale - margin - half.1;
            let lit = mix(sheen.0, sheen.1, ((y + half.1) / pane.height).clamp(0.0, 1.0));
            for (column, colour) in line.iter_mut().enumerate() {
                let (a, b) = (frost.rgba[upper * frost.width + column], frost.rgba[lower * frost.width + column]);
                // A see-through picture shows the theme's colour.
                let there = mix(a[3], b[3], between) / 255.0 * (1.0 - dim);
                for (i, value) in colour.iter_mut().enumerate() {
                    *value = mix(mix(tint.background[i], mix(a[i], b[i], between), there), 255.0, lit);
                }
                let darker = most / grey(*colour).max(most);
                *colour = colour.map(|value| value * darker);
            }
            for (column, (pixel, &(first, second, between))) in out.iter_mut().zip(&xs).enumerate() {
                let x = (column as f32 + 0.5) / scale - margin - half.0;
                let mut colour: [f32; 3] = std::array::from_fn(|i| mix(line[first][i], line[second][i], between));
                let mut cover = 1.0;
                if x.abs() > half.0 - whole || y.abs() > half.1 - whole {
                    let edge = from_edge(x, y, half, radius);
                    cover = (0.5 - edge * scale).clamp(0.0, 1.0);
                    let on_rim = (edge * scale + scale.max(1.0) + 0.5).clamp(0.0, 1.0);
                    if cover > 0.0 && on_rim > 0.0 {
                        let (light, amount) = rim(((x + half.0) * right + (y + half.1) * below) / length, tint.light);
                        colour = std::array::from_fn(|i| mix(colour[i], light[i], amount * on_rim));
                    }
                }
                let mut alpha = cover;
                if cover < 1.0 && margin > 0.0 {
                    let drop = from_edge(x, y - SHADOW_DROP, half, radius);
                    let fade = (1.0 - (drop + SHADOW_DROP) / margin).clamp(0.0, 1.0);
                    alpha += (1.0 - cover) * shade * fade * fade;
                }
                let byte = |v: f32| (v + 0.5) as u8;
                // Premultiplied, and the shadow is black.
                *pixel = Rgba8Pixel::new(
                    byte(colour[0] * cover),
                    byte(colour[1] * cover),
                    byte(colour[2] * cover),
                    byte(alpha * 255.0),
                );
            }
        }
    };
    let threads =
        if columns * rows < LARGE { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) };
    let part = rows.div_ceil(threads);
    std::thread::scope(|scope| {
        for (i, out) in buffer.make_mut_slice().chunks_mut(part * columns).enumerate() {
            let draw = &draw;
            if threads == 1 {
                draw(0, out);
            } else {
                scope.spawn(move || draw(i * part, out));
            }
        }
    });
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    const DARK: Tint = Tint { background: [14.0, 14.0, 16.0], dim: 0.6, light: false };

    fn pane(x: f32, width: f32) -> Pane {
        Pane { x, y: 20.0, width, height: 60.0, window: (400.0, 200.0), radius: 20.0, margin: 0.0, scale: 1.0 }
    }

    fn at(buffer: &SharedPixelBuffer<Rgba8Pixel>, x: u32, y: u32) -> Rgba8Pixel {
        buffer.as_slice()[(y * buffer.width() + x) as usize]
    }

    #[test]
    fn a_panel_shows_what_is_behind_it() {
        // Red on the left, blue on the right; the picture is wider than the window, so its ends are cut off.
        let rgba = (0..8 * 2).map(|i| if i % 8 < 4 { [255.0, 0.0, 0.0, 255.0] } else { [0.0, 0.0, 255.0, 255.0] });
        let frost = Frost { width: 8, height: 2, rgba: rgba.collect() };
        let left = at(&picture(Some(&frost), pane(10.0, 80.0), DARK), 40, 30);
        let right = at(&picture(Some(&frost), pane(310.0, 80.0), DARK), 40, 30);
        assert!(left.r > left.b + 50 && right.b > right.r + 50, "{left:?} {right:?}");
        // However little the background is dimmed, a panel is dark enough for white text.
        let sharp = at(&picture(Some(&frost), pane(10.0, 80.0), Tint { dim: 0.0, ..DARK }), 40, 30);
        assert!(sharp.r < 160, "{sharp:?}");
        // A picture that is see-through, or none, leaves the theme's colour.
        let clear = Frost { width: 1, height: 1, rgba: vec![[255.0, 0.0, 0.0, 0.0]] };
        let none = at(&picture(None, pane(10.0, 80.0), DARK), 40, 30);
        assert_eq!(at(&picture(Some(&clear), pane(10.0, 80.0), DARK), 40, 30), none);
        assert!(none.r.abs_diff(none.g) <= 1 && none.r > 14, "{none:?}");
    }

    #[test]
    fn a_panel_has_corners_and_a_shadow() {
        let flat = picture(None, pane(10.0, 80.0), DARK);
        assert_eq!((flat.width(), flat.height()), (80, 60));
        assert_eq!((at(&flat, 0, 0).a, at(&flat, 40, 30).a, at(&flat, 40, 0).a), (0, 255, 255));

        // On a screen of twice the pixels, with room for the shadow.
        let shaded = picture(None, Pane { margin: 20.0, scale: 2.0, ..pane(10.0, 80.0) }, DARK);
        assert_eq!((shaded.width(), shaded.height()), (240, 200));
        let under = at(&shaded, 120, 164);
        assert!(under.r == 0 && (20..120).contains(&under.a), "{under:?}");
        assert_eq!((at(&shaded, 0, 100).a, at(&shaded, 120, 199).a, at(&shaded, 120, 100).a), (0, 0, 255));
        // Premultiplied: no colour is more than its alpha.
        assert!(shaded.as_slice().iter().all(|p| p.r.max(p.g).max(p.b) <= p.a));
    }

    #[test]
    fn white_text_reads_on_a_panel_over_a_white_cover() {
        let white = Frost { width: 1, height: 1, rgba: vec![[255.0; 4]] };
        let dark = picture(Some(&white), pane(10.0, 80.0), DARK);
        assert!((3..57).all(|y| at(&dark, 40, y).g <= 97), "{:?}", at(&dark, 40, 3));
        let light = Tint { background: [244.0; 3], light: true, ..DARK };
        assert!(at(&picture(Some(&white), pane(10.0, 80.0), light), 40, 30).g > 240);
    }

    #[test]
    fn a_large_panel_is_whole() {
        // Drawn by several threads, each its own rows.
        let rgba = vec![[255.0, 0.0, 0.0, 255.0], [0.0, 0.0, 255.0, 255.0]];
        let frost = Frost { width: 1, height: 2, rgba };
        let large = Pane { x: 0.0, y: 0.0, width: 800.0, height: 803.0, window: (800.0, 803.0), ..pane(0.0, 0.0) };
        let drawn = picture(Some(&frost), large, DARK);
        let blue = |y: u32| i32::from(at(&drawn, 400, y).b) - i32::from(at(&drawn, 400, y).r);
        assert!((3..800).all(|y| (0..=3).contains(&(blue(y) - blue(y - 1)))), "a seam");
        assert!(blue(3) < -20 && blue(799) > 20);
    }

    #[test]
    fn a_panel_of_no_size_is_no_panic() {
        for (width, height) in [(0.0, 0.0), (-5.0, 10.0), (3.0, 1.0)] {
            for margin in [0.0, 20.0] {
                picture(None, Pane { width, height, margin, ..pane(10.0, 0.0) }, DARK);
            }
        }
    }
}
