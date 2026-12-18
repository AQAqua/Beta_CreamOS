use skia_safe::{surfaces, AlphaType, BlurStyle, Color, ColorType, ImageInfo, MaskFilter, Paint, Rect};

const TILE: i32 = 128;
const CORNER: u16 = 56;
const RADIUS: f32 = 24.0;
const SIGMA: f32 = 10.0;
const INSET: f32 = 32.0;

fn main() {
    let mut surface = surfaces::raster_n32_premul((TILE, TILE)).expect("raster surface");
    surface.canvas().clear(Color::TRANSPARENT);
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(Color::BLACK);
    let filter = MaskFilter::blur(BlurStyle::Normal, SIGMA, None);
    paint.set_mask_filter(filter);
    let side = TILE as f32 - INSET * 2.0;
    surface
        .canvas()
        .draw_round_rect(Rect::from_xywh(INSET, INSET, side, side), RADIUS, RADIUS, &paint);

    let info = ImageInfo::new(
        (TILE, TILE),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    let mut rgba = vec![0u8; (TILE * TILE * 4) as usize];
    let ok = surface.read_pixels(&info, &mut rgba, (TILE * 4) as usize, (0, 0));
    assert!(ok, "read_pixels failed");

    let mut out = Vec::with_capacity(12 + (TILE * TILE) as usize);
    out.extend_from_slice(b"CRSHD901");
    out.extend_from_slice(&(TILE as u16).to_le_bytes());
    out.extend_from_slice(&CORNER.to_le_bytes());
    let mut peak = 0u8;
    for index in 0..(TILE * TILE) as usize {
        let alpha = rgba[index * 4 + 3];
        peak = peak.max(alpha);
        out.push(alpha);
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../assets/skia/shadow9.raw");
    std::fs::write(&path, &out).expect("write asset");
    println!("wrote {} ({} bytes), peak alpha {}", path.display(), out.len(), peak);
}
