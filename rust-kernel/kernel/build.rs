use std::{collections::BTreeSet, env, fs, path::PathBuf};

fn build_atlas(
    font: &fontdue::Font,
    characters: &BTreeSet<char>,
    font_size: f32,
    cell_size: usize,
    name: &str,
) {
    const HEADER_SIZE: usize = 16;
    let record_size = 12 + cell_size * cell_size;
    let ascent = font
        .horizontal_line_metrics(font_size)
        .expect("MiSans font is missing line metrics")
        .ascent
        .round() as i16;
    let mut atlas = Vec::with_capacity(HEADER_SIZE + record_size * characters.len());
    atlas.extend_from_slice(b"CRFONT01");
    atlas.extend_from_slice(&(characters.len() as u32).to_le_bytes());
    atlas.extend_from_slice(&(font_size as u16).to_le_bytes());
    atlas.extend_from_slice(&(ascent as u16).to_le_bytes());

    for &character in characters {
        let (metrics, bitmap) = font.rasterize(character, font_size);
        assert!(
            metrics.width <= cell_size && metrics.height <= cell_size,
            "MiSans glyph U+{:04X} exceeds the {} atlas cell",
            character as u32,
            name
        );
        atlas.extend_from_slice(&(character as u32).to_le_bytes());
        atlas.push(metrics.width as u8);
        atlas.push(metrics.height as u8);
        atlas.extend_from_slice(&(metrics.xmin as i16).to_le_bytes());
        atlas.extend_from_slice(&(metrics.ymin as i16).to_le_bytes());
        atlas.extend_from_slice(&(metrics.advance_width.round() as u16).to_le_bytes());
        let bitmap_start = atlas.len();
        atlas.resize(bitmap_start + cell_size * cell_size, 0);
        for row in 0..metrics.height {
            let source_start = row * metrics.width;
            let target_start = bitmap_start + row * cell_size;
            atlas[target_start..target_start + metrics.width]
                .copy_from_slice(&bitmap[source_start..source_start + metrics.width]);
        }
    }

    let output_path = PathBuf::from(env::var_os("OUT_DIR").expect("missing output directory"))
        .join(format!("misans-{name}-atlas.bin"));
    fs::write(output_path, atlas).expect("failed to write the MiSans glyph atlas");
}

fn main() {
    let crate_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("missing crate path"));
    let project_dir = crate_dir.join("../..");
    let font_path = project_dir.join("vendor/fonts/MiSans-Regular.ttf");
    let source_dir = crate_dir.join("src");
    println!("cargo:rerun-if-changed={}", font_path.display());
    println!("cargo:rerun-if-changed={}", source_dir.display());
    println!(
        "cargo:rerun-if-changed={}",
        project_dir.join("assets/rust-wallpaper/blue_1280x720.rgb").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        project_dir.join("assets/rust-wallpaper/cream_1280x720.rgb").display()
    );

    let font_data = fs::read(font_path).expect("failed to read bundled MiSans font");
    let font = fontdue::Font::from_bytes(font_data, fontdue::FontSettings::default())
        .expect("failed to parse bundled MiSans font");
    let mut source = String::new();
    let mut entries: Vec<PathBuf> = fs::read_dir(&source_dir)
        .expect("missing kernel source directory")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .collect();
    entries.sort();
    for path in entries {
        source.push_str(&fs::read_to_string(path).expect("failed to read kernel UI source"));
    }
    let mut characters = BTreeSet::new();
    characters.extend((32u8..=126).map(char::from));
    characters.extend(
        source
            .chars()
            .filter(|character| !character.is_ascii() && !character.is_control()),
    );
    let title_characters: BTreeSet<char> = (32u8..=126).map(char::from).collect();

    // CJK 图集：中文按 5 个烘焙尺寸各烘一份，供文件管理器按精确字号选最近尺寸。
    let cjk_characters: BTreeSet<char> = characters
        .iter()
        .copied()
        .filter(|character| !character.is_ascii())
        .collect();
    for (size, cell) in [(12.0f32, 20usize), (14.0, 22), (16.0, 24), (20.0, 30), (28.0, 42)] {
        build_atlas(
            &font,
            &cjk_characters,
            size,
            cell,
            &format!("cjk{}", size as usize),
        );
    }

    build_atlas(&font, &characters, 16.0, 24, "body");
    build_atlas(&font, &characters, 24.0, 34, "heading");
    build_atlas(&font, &title_characters, 48.0, 56, "title");
}
