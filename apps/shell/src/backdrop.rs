//! The frosted backdrop behind the launcher: the wallpaper, small and
//! heavily blurred, so drawing it stretched under a tint reads as glass.

use norbanner_shell::icons::IconImage;

/// `image` fitted to `side`×`side` by averaging, to blur it or take its
/// colours without reading its file again. A smaller one is copied.
pub fn shrink(image: &IconImage, side: usize) -> IconImage {
    let (w, h) = (image.width as usize, image.height as usize);
    if w.max(h) <= side || image.bgra.len() < w * h * 4 {
        return image.clone();
    }
    let (sw, sh) = ((w * side / w.max(h)).max(1), (h * side / w.max(h)).max(1));
    let mut bgra = Vec::with_capacity(sw * sh * 4);
    for sy in 0..sh {
        let rows = sy * h / sh..((sy + 1) * h / sh).max(sy * h / sh + 1);
        for sx in 0..sw {
            let columns = sx * w / sw..((sx + 1) * w / sw).max(sx * w / sw + 1);
            let mut sum = [0u32; 4];
            for y in rows.clone() {
                let line = &image.bgra[(y * w + columns.start) * 4..(y * w + columns.end) * 4];
                for px in line.as_chunks::<4>().0 {
                    for (total, value) in sum.iter_mut().zip(px) {
                        *total += u32::from(*value);
                    }
                }
            }
            let n = (rows.len() * columns.len()) as u32;
            bgra.extend(sum.map(|total| (total / n) as u8));
        }
    }
    IconImage {
        width: sw as u32,
        height: sh as u32,
        bgra,
    }
}

/// A soft wash of a picture's colours (an album cover behind its music
/// widget): shrunk to a few pixels by averaging, then blurred, so nothing
/// of its shapes or letters shows, only its light.
pub fn ambient(image: &IconImage) -> IconImage {
    const SIDE: usize = 18;
    let (w, h) = (image.width as usize, image.height as usize);
    let mut small = IconImage {
        width: SIDE as u32,
        height: SIDE as u32,
        bgra: vec![0; SIDE * SIDE * 4],
    };
    if w == 0 || h == 0 || image.bgra.len() < w * h * 4 {
        return small;
    }
    for sy in 0..SIDE {
        for sx in 0..SIDE {
            let (x0, x1) = (sx * w / SIDE, ((sx + 1) * w / SIDE).max(sx * w / SIDE + 1));
            let (y0, y1) = (sy * h / SIDE, ((sy + 1) * h / SIDE).max(sy * h / SIDE + 1));
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let p = (y * w + x) * 4;
                    for c in 0..4 {
                        sum[c] += u32::from(image.bgra[p + c]);
                    }
                    n += 1;
                }
            }
            let o = (sy * SIDE + sx) * 4;
            for c in 0..4 {
                small.bgra[o + c] = (sum[c] / n.max(1)) as u8;
            }
        }
    }
    blur(&mut small, 3);
    small
}

/// Pick a coherent chromatic cluster from the original album art. Mixing
/// opposite hues (or using the blurred wash) loses the identity of the cover.
/// Sampling is bounded and the caller caches the result per artwork.
pub fn cover_color(art: &IconImage) -> Option<norbanner_theme::Color> {
    const BINS: usize = 24;
    let mut scores = [0.0f32; BINS];
    let mut sums = [[0.0f32; 3]; BINS];
    let mut counts = [0usize; BINS];
    let pixels = art.bgra.as_chunks::<4>().0;
    let stride = pixels.len().div_ceil(16_384).max(1);
    let mut sampled = 0usize;
    for px in pixels.iter().step_by(stride) {
        if px[3] < 128 { continue; }
        sampled += 1;
        let alpha = f32::from(px[3]);
        let (r, g, b) = (
            (f32::from(px[2]) / alpha).min(1.0),
            (f32::from(px[1]) / alpha).min(1.0),
            (f32::from(px[0]) / alpha).min(1.0),
        );
        let high = r.max(g).max(b);
        let low = r.min(g).min(b);
        let chroma = high - low;
        if high < 0.10 || chroma < 0.10 || chroma / high < 0.20 { continue; }
        let hue = if high == r {
            ((g - b) / chroma).rem_euclid(6.0)
        } else if high == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };
        let bin = (hue * BINS as f32 / 6.0).floor() as usize % BINS;
        let weight = chroma * chroma / high.sqrt();
        scores[bin] += weight;
        counts[bin] += 1;
        for (sum, value) in sums[bin].iter_mut().zip([r, g, b]) {
            *sum += value * weight;
        }
    }
    let neighbours = |i: usize| [(i + BINS - 1) % BINS, i, (i + 1) % BINS];
    let score = |i| {
        let [a, b, c] = neighbours(i);
        scores[b] + 0.6 * (scores[a] + scores[c])
    };
    let best = (0..BINS).max_by(|&a, &b| score(a).total_cmp(&score(b)))?;
    let mut total = 0.0f32;
    let mut count = 0usize;
    let mut rgb = [0.0f32; 3];
    for i in neighbours(best) {
        total += scores[i];
        count += counts[i];
        for (sum, value) in rgb.iter_mut().zip(sums[i]) { *sum += value; }
    }
    // Ignore isolated coloured specks in an otherwise monochrome image.
    if total <= 0.0 || count < sampled.div_ceil(100).max(1) { return None; }
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    if max <= 0.0 { return None; }
    Some(norbanner_theme::Color::rgba(rgb[0] / max, rgb[1] / max, rgb[2] / max, 1.0))
}

#[cfg(test)]
mod music_palette_cover_tests {
    use super::*;

    fn artwork(colours: &[[u8; 4]]) -> IconImage {
        IconImage { width: colours.len() as u32, height: 1,
            bgra: colours.iter().flatten().copied().collect() }
    }

    #[test]
    fn music_palette_does_not_mix_opposite_cover_hues() {
        let mut colours = vec![[0, 0, 240, 255]; 60];
        colours.extend([[240, 240, 0, 255]; 40]);
        let c = cover_color(&artwork(&colours)).unwrap();
        assert!(c.r > 0.9 && c.g < 0.1 && c.b < 0.1);
    }

    #[test]
    fn music_palette_detects_a_colour_accent_but_not_gray_or_noise() {
        let mut colours = vec![[220, 220, 220, 255]; 1000];
        assert!(cover_color(&artwork(&colours)).is_none());
        colours[0] = [255, 0, 255, 255];
        assert!(cover_color(&artwork(&colours)).is_none());
        colours.extend([[255, 0, 255, 255]; 80]);
        let c = cover_color(&artwork(&colours)).unwrap();
        assert!(c.r > 0.9 && c.b > 0.9 && c.g < 0.1);
    }
}

/// Blurs `image` in place with three box passes each way (close to a
/// Gaussian of the same radius). Edges repeat their last pixel.
pub fn blur(image: &mut IconImage, radius: usize) {
    let (w, h) = (image.width as usize, image.height as usize);
    if w == 0 || h == 0 || radius == 0 || image.bgra.len() < w * h * 4 {
        return;
    }
    let mut scratch = vec![0u8; w * h * 4];
    for _ in 0..3 {
        pass(&image.bgra, &mut scratch, w, h, radius, true);
        pass(&scratch, &mut image.bgra, w, h, radius, false);
    }
}

/// One box pass along rows (`horizontal`) or columns, `src` into `dst`.
fn pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: usize, i: usize| {
        if horizontal {
            (line * w + i) * 4
        } else {
            (i * w + line) * 4
        }
    };
    let span = (radius * 2 + 1) as u32;
    for line in 0..lines {
        let mut sum = [0u32; 4];
        // The window around index 0, edges clamped.
        for k in 0..=radius * 2 {
            let i = k.saturating_sub(radius).min(len - 1);
            let p = at(line, i);
            for c in 0..4 {
                sum[c] += u32::from(src[p + c]);
            }
        }
        for i in 0..len {
            let p = at(line, i);
            for c in 0..4 {
                dst[p + c] = ((sum[c] + span / 2) / span) as u8;
            }
            let out = at(line, i.saturating_sub(radius));
            let inn = at(line, (i + radius + 1).min(len - 1));
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(src[inn + c]) - u32::from(src[out + c]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> IconImage {
        let mut bgra = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y);
                bgra.extend_from_slice(&[v, v, v, 255]);
            }
        }
        IconImage {
            width: w,
            height: h,
            bgra,
        }
    }

    #[test]
    fn flat_stays_flat() {
        let mut img = image(9, 7, |_, _| 120);
        blur(&mut img, 3);
        assert!(img.bgra.chunks(4).all(|p| p == [120, 120, 120, 255]));
    }

    #[test]
    fn hard_edge_softens() {
        let mut img = image(20, 4, |x, _| if x < 10 { 0 } else { 255 });
        blur(&mut img, 2);
        let at = |x: usize| img.bgra[x * 4];
        assert!(at(0) < 10 && at(19) > 245);
        assert!(at(9) > 40 && at(10) < 215);
        assert!((0..19).all(|x| at(x) <= at(x + 1)));
    }
}
