//! A CPU rasterizer for egui's triangles, so the window needs no GPU and no
//! OpenGL driver, as Qt Drift draws with Qt Quick's software renderer.
//!
//! egui hands over plain meshes: triangles whose vertices carry a position,
//! a premultiplied colour and a texture coordinate, anti-aliased already by
//! feathered edges. Blending is in gamma space, as egui's own renderers do:
//! the vertex colour times the texel, over the pixel below.

use std::collections::HashMap;

use eframe::egui::{
    Color32, Pos2, Rect, TextureFilter, TextureId, TextureOptions, TextureWrapMode, TexturesDelta,
    epaint::ClippedPrimitive, epaint::Mesh, epaint::Primitive, epaint::Vertex, epaint::image::ImageData,
};

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
    options: TextureOptions,
}

impl Texture {
    fn texel(&self, x: isize, y: isize) -> Color32 {
        let wrap = |i: isize, n: usize| -> usize {
            let n = n as isize;
            let i = match self.options.wrap_mode {
                TextureWrapMode::ClampToEdge => i.clamp(0, n - 1),
                TextureWrapMode::Repeat => i.rem_euclid(n),
                TextureWrapMode::MirroredRepeat => {
                    let m = i.rem_euclid(2 * n);
                    if m < n { m } else { 2 * n - 1 - m }
                }
            };
            i as usize
        };
        self.pixels[wrap(y, self.height) * self.width + wrap(x, self.width)]
    }

    /// The texture at `uv` (0–1), filtered as its options say. Drift draws
    /// everything at about its own size, so magnification's filter stands for both.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (x, y) = (u * self.width as f32, v * self.height as f32);
        if self.options.magnification == TextureFilter::Nearest {
            return rgba(self.texel(x.floor() as isize, y.floor() as isize));
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let [a, b, c, d] = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| rgba(self.texel(x0 + dx, y0 + dy)));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}

fn rgba(c: Color32) -> [f32; 4] {
    [c.r(), c.g(), c.b(), c.a()].map(f32::from)
}

/// The textures egui has handed over, and the drawing itself.
#[derive(Default)]
pub struct Raster {
    textures: HashMap<TextureId, Texture>,
}

impl Raster {
    /// Takes new textures and patches before a frame is drawn.
    pub fn set_textures(&mut self, delta: &mut TexturesDelta) {
        for (id, changes) in delta.set.drain() {
            for change in changes {
                let ImageData::Color(image) = &change.image;
                let [width, height] = image.resolution();
                match change.pos {
                    None => {
                        let pixels = image.pixels().to_vec();
                        self.textures.insert(id, Texture { width, height, pixels, options: change.options });
                    }
                    Some([x, y]) => {
                        let Some(texture) = self.textures.get_mut(&id) else { continue };
                        let cols = width.min(texture.width.saturating_sub(x));
                        for row in 0..height.min(texture.height.saturating_sub(y)) {
                            let to = (y + row) * texture.width + x;
                            let from = row * width;
                            texture.pixels[to..to + cols].copy_from_slice(&image.pixels()[from..from + cols]);
                        }
                    }
                }
            }
        }
    }

    /// Lets go of textures egui no longer uses, after a frame is drawn.
    pub fn free_textures(&mut self, delta: &mut TexturesDelta) {
        for id in delta.free.drain() {
            self.textures.remove(&id);
        }
    }

    /// Draws a frame into `pixels`, `width` wide, as `0x00RRGGBB`, over `clear`.
    pub fn paint(
        &self,
        primitives: &[ClippedPrimitive],
        pixels_per_point: f32,
        pixels: &mut [u32],
        width: usize,
        clear: Color32,
    ) {
        pixels.fill(pack([clear.r(), clear.g(), clear.b()].map(f32::from)));
        let height = pixels.len() / width.max(1);
        for primitive in primitives {
            let Primitive::Mesh(mesh) = &primitive.primitive else { continue };
            let Some(texture) = self.textures.get(&mesh.texture_id) else { continue };
            let clip = clip_box(primitive.clip_rect, pixels_per_point, width, height);
            if clip.0 < clip.2 && clip.1 < clip.3 {
                draw_mesh(mesh, texture, pixels_per_point, clip, pixels, width);
            }
        }
    }
}

/// The clip rectangle in whole pixels, as a GPU scissor rounds it.
fn clip_box(rect: Rect, ppp: f32, width: usize, height: usize) -> (usize, usize, usize, usize) {
    let px = |v: f32, max: usize| ((v * ppp).round().max(0.0) as usize).min(max);
    (px(rect.min.x, width), px(rect.min.y, height), px(rect.max.x, width), px(rect.max.y, height))
}

fn pack(c: [f32; 3]) -> u32 {
    let [r, g, b] = c.map(|v| (v + 0.5) as u32);
    (r << 16) | (g << 8) | b
}

fn unpack(p: u32) -> [f32; 3] {
    [(p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff].map(|v| v as f32)
}

/// Premultiplied `src` over the pixel at `i`.
fn blend(pixels: &mut [u32], i: usize, src: [f32; 4]) {
    if src[3] >= 254.5 {
        pixels[i] = pack([src[0], src[1], src[2]]);
    } else if src[3] > 0.5 || src[0] + src[1] + src[2] > 1.5 {
        let keep = 1.0 - src[3] / 255.0;
        let dst = unpack(pixels[i]);
        pixels[i] = pack(std::array::from_fn(|c| (src[c] + dst[c] * keep).min(255.0)));
    }
}

fn edge(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

fn draw_mesh(
    mesh: &Mesh,
    texture: &Texture,
    ppp: f32,
    clip: (usize, usize, usize, usize),
    out: &mut [u32],
    width: usize,
) {
    for tri in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices.get(i as usize));
        if let (Some(a), Some(b), Some(c)) = (a, b, c) {
            draw_triangle([a, b, c], texture, ppp, clip, out, width);
        }
    }
}

fn draw_triangle(
    vertices: [&Vertex; 3],
    texture: &Texture,
    ppp: f32,
    (cx0, cy0, cx1, cy1): (usize, usize, usize, usize),
    out: &mut [u32],
    width: usize,
) {
    let [mut v0, mut v1, v2] = vertices;
    let pos = |v: &Vertex| Pos2::new(v.pos.x * ppp, v.pos.y * ppp);
    let (mut p0, mut p1, p2) = (pos(v0), pos(v1), pos(v2));
    let mut area = edge(p0, p1, p2);
    if area.abs() < 1e-6 {
        return;
    }
    // One winding for all, so "inside" means every edge function is positive.
    if area < 0.0 {
        std::mem::swap(&mut v0, &mut v1);
        std::mem::swap(&mut p0, &mut p1);
        area = -area;
    }
    let x0 = p0.x.min(p1.x).min(p2.x).floor().max(cx0 as f32) as usize;
    let x1 = (p0.x.max(p1.x).max(p2.x).ceil().max(0.0) as usize).min(cx1);
    let y0 = p0.y.min(p1.y).min(p2.y).floor().max(cy0 as f32) as usize;
    let y1 = (p0.y.max(p1.y).max(p2.y).ceil().max(0.0) as usize).min(cy1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    // A pixel centre exactly on an edge belongs to one triangle only (the
    // top-left rule), or the two triangles of every rectangle would blend
    // their shared edge twice.
    let top_left = |a: Pos2, b: Pos2| b.y < a.y || (b.y == a.y && b.x > a.x);
    let edges = [(p1, p2), (p2, p0), (p0, p1)];
    let bias = edges.map(|(a, b)| if top_left(a, b) { 0.0 } else { f32::MIN_POSITIVE });

    let colours = [v0, v1, v2].map(|v| rgba(v.color));
    let flat_colour = v0.color == v1.color && v1.color == v2.color;
    let flat_texel = (v0.uv == v1.uv && v1.uv == v2.uv).then(|| texture.sample(v0.uv.x, v0.uv.y));
    let flat = match (flat_colour, flat_texel) {
        (true, Some(t)) => Some(modulate(colours[0], t)),
        _ => None,
    };

    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let row = y * width;
        for x in x0..x1 {
            let p = Pos2::new(x as f32 + 0.5, py);
            let w = edges.map(|(a, b)| edge(a, b, p));
            if w[0] < bias[0] || w[1] < bias[1] || w[2] < bias[2] {
                continue;
            }
            let src = match flat {
                Some(src) => src,
                None => {
                    let l = w.map(|w| w / area);
                    let mix = |f: &dyn Fn(usize) -> f32| f(0) * l[0] + f(1) * l[1] + f(2) * l[2];
                    let colour: [f32; 4] = std::array::from_fn(|c| mix(&|i| colours[i][c]));
                    let texel = flat_texel.unwrap_or_else(|| {
                        let uv = [v0.uv, v1.uv, v2.uv];
                        texture.sample(mix(&|i| uv[i].x), mix(&|i| uv[i].y))
                    });
                    modulate(colour, texel)
                }
            };
            blend(out, row + x, src);
        }
    }
}

/// The vertex colour times the texel, both premultiplied.
fn modulate(colour: [f32; 4], texel: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|c| colour[c] * texel[c] / 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{ColorImage, Shape, epaint::ClippedShape, epaint::ImageDelta, pos2, vec2};

    fn white_texture(raster: &mut Raster) {
        let mut delta = TexturesDelta::default();
        let image = ColorImage::new([1, 1], vec![Color32::WHITE]);
        delta.set.insert(TextureId::default(), [ImageDelta::full(image, TextureOptions::LINEAR)].into_iter().collect());
        raster.set_textures(&mut delta);
    }

    fn mesh_rect(rect: Rect, colour: Color32) -> ClippedPrimitive {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(rect, colour);
        ClippedPrimitive { clip_rect: Rect::EVERYTHING, primitive: Primitive::Mesh(mesh) }
    }

    #[test]
    fn an_opaque_rectangle_covers_exactly_its_pixels() {
        let mut raster = Raster::default();
        white_texture(&mut raster);
        let mut px = vec![0; 8 * 8];
        let rect = Rect::from_min_size(pos2(2.0, 2.0), vec2(3.0, 4.0));
        raster.paint(&[mesh_rect(rect, Color32::RED)], 1.0, &mut px, 8, Color32::BLACK);
        let red: usize = px.iter().filter(|&&p| p == 0xff0000).count();
        assert_eq!(red, 12);
        assert_eq!(px[2 * 8 + 2], 0xff0000);
        assert_eq!(px[2 * 8 + 5], 0);
    }

    #[test]
    fn a_translucent_rectangle_blends_once_along_its_diagonal() {
        let mut raster = Raster::default();
        white_texture(&mut raster);
        let mut px = vec![0; 16 * 16];
        let half = Color32::from_white_alpha(128);
        raster.paint(
            &[mesh_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(16.0, 16.0)), half)],
            1.0,
            &mut px,
            16,
            Color32::BLACK,
        );
        assert!(px.iter().all(|&p| p == px[0]), "a seam where the two triangles meet");
        assert_eq!(px[0], 0x808080);
    }

    #[test]
    fn the_clip_rectangle_cuts() {
        let mut raster = Raster::default();
        white_texture(&mut raster);
        let mut px = vec![0; 8 * 8];
        let mut prim = mesh_rect(Rect::from_min_size(pos2(0.0, 0.0), vec2(8.0, 8.0)), Color32::GREEN);
        prim.clip_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(4.0, 2.0));
        raster.paint(&[prim], 1.0, &mut px, 8, Color32::BLACK);
        assert_eq!(px.iter().filter(|&&p| p != 0).count(), 8);
    }

    #[test]
    fn real_egui_shapes_draw_at_twice_the_scale() {
        let ctx = eframe::egui::Context::default();
        let mut raster = Raster::default();
        let output = ctx.run_ui(Default::default(), |ui| {
            ui.label("Hello, 夜に駆ける");
            ui.painter().add(Shape::circle_filled(pos2(40.0, 40.0), 10.0, Color32::YELLOW));
        });
        let mut textures = output.textures_delta;
        raster.set_textures(&mut textures);
        let shapes: Vec<ClippedShape> = output.shapes;
        let primitives = ctx.tessellate(shapes, 2.0);
        let mut px = vec![0; 200 * 200];
        raster.paint(&primitives, 2.0, &mut px, 200, Color32::BLACK);
        assert_eq!(px[80 * 200 + 80], 0xffff00, "the circle's centre, at 2× scale");
        assert!(px[..40 * 200].iter().any(|&p| p != 0), "the label");
    }
}
