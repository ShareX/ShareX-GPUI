//! The Filters effects of the effect browser (`Core/ImageEffects/Filters`): their definitions, sorted by name,
//! then each effect's code in the same order.

use super::helpers::*;
use super::skia::*;
use super::{effect, params, EffectCategory::*, EffectDefinition, Param, Values};
use sharex_render::sk_canvas::BlendMode as SkBlend;
use sharex_render::sk_shader::{Shader as SkShader, TileMode};
use image::RgbaImage;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use tiny_skia::{FillRule, FilterQuality, LineCap, LineJoin, Mask, Paint, PathBuilder, Pattern, Pixmap, Point, Rect, SpreadMode, Stroke, Transform};

pub(super) fn definitions() -> Vec<EffectDefinition> {
    vec![
        effect(
            "add_noise",
            "Add noise",
            "Adds random noise to the image.",
            "image-effect/spray-can",
            Filters,
            params![Param::slider("amount", "Amount", 0.0, 100.0, 8.0)],
            add_noise,
        ),
        effect(
            "anaglyph_3d",
            "Anaglyph 3D",
            "Simulates a retro anaglyph 3D stereoscopic effect.",
            "image-effect/glasses",
            Filters,
            params![
                Param::choice("mode", "Mode", &["Red / Cyan", "Amber / Blue", "Green / Magenta"], 0),
                Param::int_slider("separation_x", "Separation X", -100, 100, 10),
                Param::int_slider("separation_y", "Separation Y", -100, 100, 0),
                Param::slider("ghost_reduction", "Ghost reduction", 0.0, 100.0, 45.0),
            ],
            anaglyph_3d,
        ),
        effect(
            "anamorphic_lens_flare",
            "Anamorphic lens flare",
            "Adds cinematic horizontal lens flare streaks to bright areas.",
            "image-effect/sparkle",
            Filters,
            params![
                Param::slider("intensity", "Intensity", 0.0, 100.0, 60.0),
                Param::slider("threshold", "Threshold", 0.0, 100.0, 72.0),
                Param::slider("streak_length", "Streak length", 0.0, 100.0, 55.0),
                Param::slider("warmth", "Warmth", 0.0, 100.0, 45.0),
                Param::slider("ghosting", "Ghosting", 0.0, 100.0, 35.0),
            ],
            anamorphic_lens_flare,
        ),
        effect(
            "anime_speed_lines",
            "Anime speed lines",
            "Overlays radial speed lines in a manga/anime style.",
            "app/scan-line",
            Filters,
            params![
                Param::slider("density", "Density", 10.0, 100.0, 70.0),
                Param::slider("strength", "Strength", 0.0, 100.0, 65.0),
                Param::slider("focus_radius", "Focus radius", 0.0, 80.0, 18.0),
                Param::slider("center_x", "Center X", 0.0, 100.0, 50.0),
                Param::slider("center_y", "Center Y", 0.0, 100.0, 50.0),
                Param::slider("contrast", "Contrast", 0.0, 100.0, 35.0),
            ],
            anime_speed_lines,
        ),
        effect(
            "art_deco_border",
            "Art deco border",
            "Adds a bold Art Deco border with geometric fan motifs, stepped lines, and metallic gold accents.",
            "app/trophy",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 20, 300, 64),
                Param::color("bg_color", "Background color", [15, 15, 25, 255]),
                Param::color("accent_color", "Accent color", [212, 175, 55, 255]),
                Param::slider("fan_spacing", "Fan spacing", 30.0, 200.0, 80.0),
                Param::int_slider("fan_rays", "Fan rays", 3, 12, 7),
                Param::toggle("inner_lines", "Inner stepped lines", true),
            ],
            art_deco_border,
        ),
        effect(
            "ascii_art",
            "ASCII art",
            "Converts the image into ASCII character art.",
            "app/terminal",
            Filters,
            params![
                Param::int_slider("cell_size", "Cell size", 4, 24, 8),
                Param::slider("contrast", "Contrast", 50.0, 200.0, 110.0),
                Param::text("character_set", "Character set", DEFAULT_CHARSET),
                Param::toggle("invert", "Invert", false),
                Param::toggle("dark_background", "Dark background", true),
                Param::toggle("use_source_color", "Use source color", true),
            ],
            apply,
        ),
        effect(
            "bevel",
            "Bevel",
            "Adds a beveled edge effect with highlights and shadows.",
            "app/layers",
            Filters,
            params![
                Param::int_slider("size", "Size", 1, 40, 10),
                Param::slider("strength", "Strength", 0.0, 100.0, 70.0),
                Param::slider("light_angle", "Light angle", 0.0, 360.0, 225.0),
                Param::color("highlight_color", "Highlight color", [255, 255, 255, 217]),
                Param::color("shadow_color", "Shadow color", [0, 0, 0, 176]),
            ],
            bevel,
        ),
        effect(
            "block_glitch",
            "Block glitch / Databending",
            "Simulates digital glitch artifacts with displaced color blocks.",
            "image-effect/cpu",
            Filters,
            params![
                Param::int_slider("block_count", "Block count", 1, 240, 36),
                Param::int_slider("min_block_width", "Min block width", 4, 400, 24),
                Param::int_slider("max_block_width", "Max block width", 4, 900, 200),
                Param::int_slider("min_block_height", "Min block height", 2, 200, 6),
                Param::int_slider("max_block_height", "Max block height", 2, 500, 50),
                Param::int_slider("max_displacement", "Max displacement", 0, 500, 50),
                Param::int_slider("channel_shift", "Channel shift", 0, 64, 4),
                Param::slider("noise_amount", "Noise amount", 0.0, 100.0, 10.0),
            ],
            block_glitch,
        ),
        effect(
            "blood_splash",
            "Blood splash",
            "Overlays procedural blood splash and drip effects.",
            "image-effect/droplet",
            Filters,
            params![
                Param::slider("splash_amount", "Splash amount", 0.0, 100.0, 52.0),
                Param::slider("drip_length", "Drip length", 0.0, 100.0, 48.0),
                Param::slider("spread", "Spread", 0.0, 100.0, 42.0),
                Param::slider("darkness", "Darkness", 0.0, 100.0, 58.0),
                Param::slider("wet_shine", "Wet shine", 0.0, 100.0, 30.0),
            ],
            |s, v| blood_splash(s, v, DotNetRandom::shared().next_range(1, i32::MAX)),
        ),
        effect(
            "bloom",
            "Bloom",
            "Adds a soft glow bloom effect to bright areas.",
            "image-effect/sparkle",
            Filters,
            params![
                Param::slider("threshold", "Threshold", 0.0, 100.0, 65.0),
                Param::slider("soft_knee", "Soft knee", 0.0, 100.0, 35.0),
                Param::slider("radius", "Radius", 1.0, 100.0, 24.0),
                Param::slider("intensity", "Intensity", 0.0, 200.0, 85.0),
            ],
            bloom,
        ),
        effect(
            "blueprint_drawing",
            "Blueprint drawing",
            "Transforms the image into a blueprint-style drawing.",
            "image-effect/compass",
            Filters,
            params![
                Param::slider("line_strength", "Line strength", 0.0, 100.0, 75.0),
                Param::slider("detail", "Detail", 0.0, 100.0, 45.0),
                Param::slider("grid_intensity", "Grid intensity", 0.0, 100.0, 30.0),
                Param::slider("texture", "Texture", 0.0, 100.0, 25.0),
                Param::slider("glow", "Glow", 0.0, 100.0, 35.0),
            ],
            |s, v| blueprint_drawing(s, v, DotNetRandom::shared().next_range(1, i32::MAX)),
        ),
        effect(
            "blur",
            "Blur",
            "Applies a blur effect.",
            "image-editor/blur",
            Filters,
            params![Param::int_slider("radius", "Radius", 1, 200, 10)],
            |s, v| {
                let radius = v.int("radius");
                if radius <= 0 {
                    return s.clone();
                }
                blur_clamped_padded(s, radius as f32, radius as u32 * 2)
            },
        ),
        effect(
            "brick_wall_border",
            "Brick wall border",
            "Adds a procedural brick wall texture border with mortar lines, shading, and color variation.",
            "image-effect/brick-wall",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 10, 300, 56),
                Param::color("brick_color", "Brick color", [178, 90, 62, 255]),
                Param::color("mortar_color", "Mortar color", [195, 188, 175, 255]),
                Param::slider("mortar_thickness", "Mortar thickness", 1.0, 20.0, 4.0),
                Param::slider("color_variation", "Color variation", 0.0, 100.0, 40.0),
                Param::slider("bevel_strength", "Bevel strength", 0.0, 100.0, 50.0),
            ],
            brick_wall_border,
        ),
        effect(
            "cartoon_sticker_cutout",
            "Cartoon sticker cutout",
            "Applies a cartoon sticker cutout effect with quantized colors and ink edges.",
            "image-effect/sticker",
            Filters,
            params![
                Param::int_slider("colorLevels", "Color levels", 2, 20, 8),
                Param::int_slider("edgeThreshold", "Edge threshold", 5, 120, 32),
                Param::slider("inkStrength", "Ink strength", 0.0, 100.0, 85.0),
                Param::int_slider("stickerBorder", "Sticker border", 0, 10, 3),
                Param::slider("borderStrength", "Border strength", 0.0, 100.0, 90.0),
            ],
            cartoon_sticker_cutout,
        ),
        effect(
            "celtic_knot_border",
            "Celtic knot border",
            "Adds an interweaving Celtic knot pattern border inspired by Insular art manuscripts.",
            "image-effect/clover",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 16, 200, 52),
                Param::color("knot_color", "Knot color", [180, 140, 60, 255]),
                Param::color("bg_color", "Background color", [35, 55, 25, 255]),
                Param::slider("strand_width", "Strand width", 10.0, 80.0, 35.0),
                Param::toggle("outline_strands", "Outline strands", true),
                Param::toggle("inner_line", "Inner line", true),
            ],
            celtic_knot_border,
        ),
        effect(
            "chain_link_border",
            "Chain link border",
            "Adds a metallic chain-link fence border with interlocking wire loops and highlights.",
            "image-effect/fence",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 16, 250, 52),
                Param::color("wire_color", "Wire color", [170, 175, 180, 255]),
                Param::color("bg_color", "Background color", [35, 40, 48, 255]),
                Param::slider("cell_size", "Cell size", 8.0, 60.0, 20.0),
                Param::slider("wire_width", "Wire width", 1.0, 8.0, 2.5),
                Param::toggle("highlight", "Wire highlight", true),
            ],
            chain_link_border,
        ),
        effect(
            "chalk_drawing",
            "Chalk Drawing",
            "Simulates a chalk drawing on a dark surface.",
            "image-effect/chalk-brush",
            Filters,
            params![
                Param::slider("detail", "Detail", 0.0, 100.0, 50.0),
                Param::slider("roughness", "Roughness", 0.0, 100.0, 40.0),
                Param::color("chalk_color", "Chalk Color", [255, 255, 255, 255]),
                Param::color("board_color", "Board Color", [30, 50, 40, 255]),
            ],
            chalk_drawing,
        ),
        effect(
            "chromatic_aberration",
            "Chromatic aberration",
            "Simulates lens chromatic aberration with RGB channel splitting.",
            "image-effect/aperture",
            Filters,
            params![
                Param::slider("amount", "Amount", 0.0, 40.0, 8.0),
                // The C# slider keeps FloatSlider's defaults (ticks of 1, snapped) over 0..0.95.
                Param::slider("edgeStart", "Edge start", 0.0, 0.95, 0.20),
                Param::slider("strength", "Strength", 0.0, 100.0, 75.0),
            ],
            chromatic_aberration,
        ),
        effect(
            "chrome_metallic_border",
            "Chrome metallic border",
            "Adds a shiny chrome metallic border with realistic specular highlights and reflections.",
            "app/sparkles",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 4, 300, 36),
                Param::color("tint_color", "Tint color", [200, 205, 210, 255]),
                Param::slider("reflectivity", "Reflectivity", 0.0, 100.0, 80.0),
                Param::slider("bevel_strength", "Bevel strength", 0.0, 100.0, 70.0),
                Param::toggle("inner_line", "Inner line", true),
                Param::toggle("outer_line", "Outer line", true),
            ],
            chrome_metallic_border,
        ),
        effect(
            "circuit_board_border",
            "Circuit board border",
            "Adds a PCB circuit board border with copper traces, vias, and pads on a dark substrate.",
            "image-effect/circuit-board",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 20, 300, 64),
                Param::color("board_color", "Board color", [12, 58, 32, 255]),
                Param::color("trace_color", "Trace color", [184, 115, 51, 255]),
                Param::slider("trace_density", "Trace density", 10.0, 100.0, 55.0),
                Param::toggle("glow", "Trace glow", true),
                Param::toggle("inner_line", "Inner line", true),
            ],
            circuit_board_border,
        ),
        effect(
            "claymation_texture",
            "Claymation texture",
            "Gives the image a sculpted claymation look with chunky quantization and relief texture.",
            "image-effect/paint-roller",
            Filters,
            params![
                Param::int_slider("chunkSize", "Chunk size", 3, 18, 8),
                Param::slider("smoothness", "Smoothness", 0.0, 100.0, 55.0),
                Param::slider("relief", "Relief", 0.0, 100.0, 35.0),
                Param::slider("saturation", "Saturation", -100.0, 100.0, 20.0),
                Param::slider("textureGrain", "Texture grain", 0.0, 100.0, 30.0),
            ],
            |s, v| claymation_texture(s, v, DotNetRandom::shared().next_range(1, i32::MAX)),
        ),
        effect(
            "clouds",
            "Clouds",
            "Overlays procedurally generated clouds onto the image.",
            "app/cloud",
            Filters,
            params![
                Param::slider("coverage", "Coverage", 0.0, 100.0, 55.0),
                Param::slider("scale", "Scale", 0.0, 100.0, 72.0),
                Param::slider("heightBias", "Height bias", 0.0, 100.0, 62.0),
                Param::slider("softness", "Softness", 0.0, 100.0, 64.0),
                Param::slider("sunlight", "Sunlight", 0.0, 100.0, 38.0),
            ],
            clouds,
        ),
        effect(
            "color_depth",
            "Color depth",
            "Reduces the number of bits per color channel.",
            "app/layers",
            Filters,
            params![Param::int_slider("bitsPerChannel", "Bits per channel", 1, 8, 4)],
            color_depth,
        ),
        effect(
            "color_halftone",
            "Color halftone",
            "Simulates CMYK color halftone printing with rotated dot grids.",
            "image-effect/circle-dot",
            Filters,
            params![Param::int_slider("size", "Dot size", 4, 30, 8)],
            color_halftone,
        ),
        effect(
            "color_splash",
            "Color splash",
            "Keeps one color and desaturates the rest of the image.",
            "image-effect/droplets",
            Filters,
            params![Param::int_slider("hue", "Target hue", 0, 360, 0), Param::int_slider("tolerance", "Tolerance", 1, 180, 30)],
            color_splash,
        ),
        effect(
            "convolution_matrix",
            "Convolution matrix",
            "Applies a custom 3x3 convolution kernel to the image.",
            "app/grid",
            Filters,
            params![
                Param::int_number("x0y0", "X0 Y0", -99, 99, 0),
                Param::int_number("x1y0", "X1 Y0", -99, 99, 0),
                Param::int_number("x2y0", "X2 Y0", -99, 99, 0),
                Param::int_number("x0y1", "X0 Y1", -99, 99, 0),
                Param::int_number("x1y1", "X1 Y1", -99, 99, 1),
                Param::int_number("x2y1", "X2 Y1", -99, 99, 0),
                Param::int_number("x0y2", "X0 Y2", -99, 99, 0),
                Param::int_number("x1y2", "X1 Y2", -99, 99, 0),
                Param::int_number("x2y2", "X2 Y2", -99, 99, 0),
                Param::slider("factor", "Factor", 0.01, 10.0, 1.0),
                Param::int_number("offset", "Offset", -255, 255, 0),
            ],
            convolution_matrix,
        ),
        effect(
            "crimson_border",
            "Crimson border",
            "Adds a rich crimson/dark red border with an inner glow effect.",
            "image-effect/sword",
            Filters,
            params![
                Param::int_slider("size", "Size", 2, 60, 12),
                Param::color("color", "Color", [153, 0, 18, 255]),
                Param::slider("glow_strength", "Glow strength", 0.0, 100.0, 50.0),
                Param::toggle("inner_line", "Inner line", true),
                Param::toggle("outer_line", "Outer line", true),
            ],
            crimson_border,
        ),
        effect(
            "crosshatch",
            "Crosshatch",
            "Renders the image as a crosshatch pen drawing.",
            "app/hash",
            Filters,
            params![
                Param::int_slider("lineSpacing", "Line spacing", 4, 24, 8),
                Param::slider("lineThickness", "Line thickness", 0.5, 4.0, 1.2),
                Param::slider("contrast", "Contrast", 50.0, 200.0, 120.0),
                Param::int_slider("layerCount", "Layer count", 1, 6, 4),
            ],
            crosshatch,
        ),
        effect(
            "crt",
            "CRT",
            "Simulates a CRT monitor with scanlines, RGB shift, noise, and vignette.",
            "app/monitor",
            Filters,
            params![
                Param::slider("scanlineStrength", "Scanline strength", 0.0, 100.0, 35.0),
                Param::int_slider("rgbShift", "RGB shift", 0, 8, 1),
                Param::slider("noiseAmount", "Noise amount", 0.0, 100.0, 8.0),
                Param::slider("vignetteStrength", "Vignette strength", 0.0, 100.0, 18.0),
            ],
            crt,
        ),
        effect(
            "crystal_prism",
            "Crystal prism",
            "Refracts and disperses light through crystal-like facets.",
            "image-effect/gem",
            Filters,
            params![
                Param::int_slider("facetSize", "Facet size", 6, 96, 24),
                Param::slider("refraction", "Refraction", 0.0, 30.0, 8.0),
                Param::slider("dispersion", "Dispersion", 0.0, 20.0, 4.0),
                Param::slider("sparkle", "Sparkle", 0.0, 100.0, 25.0),
            ],
            crystal_prism,
        ),
        effect(
            "crystalize_shards",
            "Crystalize shards",
            "Breaks the image into crystalline Voronoi shards with edge highlights.",
            "image-effect/diamond",
            Filters,
            params![
                Param::int_slider("shardSize", "Shard size", 6, 80, 22),
                Param::slider("jitter", "Jitter", 0.0, 100.0, 65.0),
                Param::slider("edgeStrength", "Edge strength", 0.0, 100.0, 75.0),
                Param::slider("shine", "Shine", 0.0, 100.0, 30.0),
            ],
            crystalize_shards,
        ),
        effect(
            "cyanotype",
            "Cyanotype",
            "Simulates a cyanotype photographic printing process with blue-toned output.",
            "app/swatches",
            Filters,
            params![
                Param::slider("contrast", "Contrast", 50.0, 200.0, 118.0),
                Param::slider("paper_texture", "Paper texture", 0.0, 100.0, 34.0),
                Param::slider("stain", "Stain", 0.0, 100.0, 28.0),
                Param::slider("grain", "Grain", 0.0, 100.0, 12.0),
                Param::slider("vignette", "Vignette", 0.0, 100.0, 20.0),
            ],
            cyanotype,
        ),
        effect(
            "datamosh_smear",
            "Datamosh smear",
            "Simulates digital datamoshing with smeared pixel blocks and channel splitting.",
            "image-effect/cpu",
            Filters,
            params![
                Param::choice("direction", "Direction", &["Horizontal", "Vertical"], 0),
                Param::slider("smear_amount", "Smear amount", 0.0, 100.0, 58.0),
                Param::slider("corruption", "Corruption", 0.0, 100.0, 36.0),
                Param::int_slider("block_size", "Block size", 4, 64, 12),
                Param::slider("drift", "Drift", -100.0, 100.0, 24.0),
                Param::slider("channel_split", "Channel split", 0.0, 100.0, 25.0),
            ],
            datamosh_smear,
        ),
        effect(
            "diamond_pixelate",
            "Diamond pixelate",
            "Pixelates the image using diamond-shaped blocks.",
            "image-effect/diamond",
            Filters,
            params![Param::int_slider("size", "Size", 4, 100, 16)],
            diamond_pixelate,
        ),
        effect(
            "disposable_camera",
            "Disposable camera",
            "Simulates the look of a disposable film camera with flash, grain, and warmth.",
            "app/camera",
            Filters,
            params![
                Param::slider("flash", "Flash", 0.0, 100.0, 55.0),
                Param::slider("softness", "Softness", 0.0, 24.0, 8.0),
                Param::slider("grain", "Grain", 0.0, 100.0, 24.0),
                Param::slider("vignette", "Vignette", 0.0, 100.0, 34.0),
                Param::slider("warmth", "Warmth", 0.0, 100.0, 42.0),
            ],
            disposable_camera,
        ),
        effect(
            "dithering",
            "Dithering",
            "Applies dithering to reduce color depth with various methods and palettes.",
            "image-effect/checkerboard",
            Filters,
            params![
                Param::choice("method", "Method", &["Floyd-Steinberg", "Bayer 4x4"], 0),
                Param::choice("palette", "Palette", &["1-bit B&W", "Web safe 216", "RGB332", "Grayscale 4"], 0),
                Param::toggle("serpentine", "Serpentine", true),
                Param::slider("strength", "Strength", 0.0, 100.0, 100.0),
            ],
            dithering,
        ),
        effect(
            "dot_matrix",
            "Dot Matrix",
            "Simulates a vintage dot matrix printer output.",
            "app/printer",
            Filters,
            params![
                Param::int_slider("cell_size", "Cell Size", 3, 30, 8),
                Param::slider("dot_scale", "Dot Scale", 0.1, 1.0, 0.85).ticks(0.05, false).format("{0:0.00}"),
                Param::toggle("color_mode", "Color", false),
                Param::color("dot_color", "Dot Color", [20, 20, 20, 255]),
                Param::color("paper_color", "Paper Color", [250, 245, 235, 255]),
            ],
            dot_matrix,
        ),
        effect(
            "double_exposure",
            "Double exposure",
            "Blends a blurred ghost of the image over itself to simulate double exposure.",
            "app/images",
            Filters,
            params![
                Param::slider("blend_amount", "Blend amount", 0.0, 100.0, 62.0),
                Param::int_number("offset_x", "Offset X", -500, 500, 22),
                Param::int_number("offset_y", "Offset Y", -500, 500, -14),
                Param::slider("ghost_blur", "Ghost blur", 0.0, 30.0, 8.0),
                Param::slider("highlight_bias", "Highlight bias", 0.0, 100.0, 55.0),
                Param::slider("contrast", "Contrast", 50.0, 200.0, 112.0),
            ],
            double_exposure,
        ),
        effect(
            "dream_glow",
            "Dream glow",
            "Creates a dreamy soft glow by blending a blurred copy over the original.",
            "app/cloud",
            Filters,
            params![
                Param::int_slider("radius", "Blur radius", 1, 50, 15),
                Param::slider("opacity", "Blend opacity", 0.0, 100.0, 50.0),
            ],
            dream_glow,
        ),
        effect("edge_detect", "Edge detect", "Detects visible edges in the image.", "app/inspect-window", Filters, params![], |s, _| {
            convolve_3x3(s, &[-1.0, -1.0, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0], 1.0, 127.0, false)
        }),
        effect(
            "edge_feather",
            "Edge feather",
            "Softens the edges of non-transparent regions with a feathered alpha falloff.",
            "app/circle-dashed",
            Filters,
            params![Param::slider("radius", "Radius", 0.0, 100.0, 12.0)],
            edge_feather,
        ),
        effect("emboss", "Emboss", "Applies an emboss effect.", "app/stamp", Filters, params![], |s, _| {
            convolve_3x3(s, &[-1.0, 0.0, -1.0, 0.0, 4.0, 0.0, -1.0, 0.0, -1.0], 1.0, 127.0, false)
        }),
        effect(
            "embroidery",
            "Embroidery",
            "Simulates a cross-stitch embroidery pattern.",
            "app/stamp",
            Filters,
            params![
                Param::int_slider("stitch_size", "Stitch Size", 4, 40, 10),
                Param::int_slider("color_count", "Color Count", 2, 64, 16),
                Param::toggle("show_grid", "Show Grid", true),
                Param::color("fabric_color", "Fabric Color", [240, 235, 220, 255]),
            ],
            embroidery,
        ),
        effect(
            "engraving",
            "Engraving",
            "Simulates a line engraving effect like banknote illustrations.",
            "app/annotate",
            Filters,
            params![
                Param::slider("line_spacing", "Line Spacing", 2.0, 20.0, 5.0).ticks(0.5, false).format("{0:0.0}"),
                Param::slider("angle", "Angle", 0.0, 180.0, 45.0),
                Param::slider("line_width_max", "Max Line Width", 0.5, 8.0, 2.5).ticks(0.1, false).format("{0:0.0}"),
                Param::color("line_color", "Line Color", [20, 20, 40, 255]),
                Param::color("paper_color", "Paper Color", [245, 240, 230, 255]),
            ],
            engraving,
        ),
        effect(
            "etched_glass",
            "Etched glass",
            "Simulates an etched glass surface with frost, engraving, and refraction effects.",
            "image-effect/glass",
            Filters,
            params![
                Param::slider("frost", "Frost", 0.0, 100.0, 48.0),
                Param::slider("engrave", "Engrave", 0.0, 100.0, 68.0),
                Param::slider("refraction", "Refraction", 0.0, 100.0, 18.0),
                Param::slider("highlight", "Highlight", 0.0, 100.0, 42.0),
                Param::slider("background_fade", "Background fade", 0.0, 100.0, 38.0),
            ],
            etched_glass,
        ),
        effect(
            "film_grain",
            "Film grain",
            "Adds organic film-like grain texture.",
            "app/film",
            Filters,
            params![Param::int_slider("amount", "Amount", 1, 100, 30), Param::toggle("monochrome", "Monochrome", true)],
            film_grain,
        ),
        effect(
            "film_strip_frame",
            "Film strip frame",
            "Wraps the image in a cinema film strip frame with sprocket holes.",
            "app/film",
            Filters,
            params![
                Param::int_slider("border_size", "Border size", 10, 120, 40),
                Param::slider("hole_size", "Hole size", 20.0, 80.0, 55.0),
                Param::color("frame_color", "Frame color", [15, 15, 15, 255]),
                Param::toggle("side_strips", "Side strips", false),
                Param::toggle("scratches", "Scratches", true),
            ],
            film_strip_frame,
        ),
        effect(
            "frost_ice_border",
            "Frost ice border",
            "Adds a frosted ice crystal border with rime buildup and icy blue highlights.",
            "image-effect/snowflake",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 10, 300, 55),
                Param::color("ice_color", "Ice color", [200, 225, 255, 255]),
                Param::slider("crystallization", "Crystallization", 0.0, 100.0, 65.0),
                Param::slider("transparency", "Transparency", 0.0, 80.0, 25.0),
                Param::toggle("sparkle", "Ice sparkle", true),
            ],
            frost_ice_border,
        ),
        effect(
            "frosted_glass",
            "Frosted glass",
            "Simulates looking through frosted glass by randomizing nearby pixels.",
            "image-effect/snowflake",
            Filters,
            params![Param::int_slider("radius", "Radius", 1, 20, 5)],
            frosted_glass,
        ),
        effect(
            "frosted_glass_ice_edges",
            "Frosted glass + ice edges",
            "Combines frosted glass distortion with icy edge highlights and cool tinting.",
            "image-effect/snowflake",
            Filters,
            params![
                Param::slider("distortion", "Distortion", 0.0, 30.0, 10.0),
                Param::slider("blur", "Blur", 0.0, 100.0, 35.0),
                Param::int_slider("edge_threshold", "Edge threshold", 1, 120, 28),
                Param::slider("ice_strength", "Ice strength", 0.0, 100.0, 75.0),
                Param::slider("tint", "Tint", 0.0, 100.0, 35.0),
            ],
            frosted_glass_ice_edges,
        ),
        effect(
            "gaussian_blur",
            "Gaussian blur",
            "Applies a Gaussian blur effect.",
            "image-effect/gauge",
            Filters,
            params![Param::int_slider("radius", "Radius", 1, 200, 15)],
            |s, v| {
                let radius = v.int("radius").max(1) as u32;
                blur_clamped_padded(s, radius as f32 / 3.0, radius * 2)
            },
        ),
        effect(
            "ghost_trail",
            "Ghost trail",
            "Creates fading ghost copies offset from the original image.",
            "image-effect/ghost",
            Filters,
            params![
                Param::int_slider("copies", "Copies", 1, 8, 3),
                Param::int_slider("offset_x", "Offset X", -50, 50, 15),
                Param::int_slider("offset_y", "Offset Y", -50, 50, 5),
                Param::slider("fade", "Fade", 10.0, 90.0, 50.0),
            ],
            ghost_trail,
        ),
        effect(
            "glare",
            "Glare",
            "Adds a bright glare/light flare at a specified position.",
            "image-effect/sparkle",
            Filters,
            params![
                Param::slider("position_x", "Position X (%)", 0.0, 100.0, 50.0),
                Param::slider("position_y", "Position Y (%)", 0.0, 100.0, 30.0),
                Param::slider("radius", "Radius", 5.0, 100.0, 30.0),
                Param::slider("intensity", "Intensity", 0.0, 100.0, 80.0),
                Param::int_slider("ray_count", "Ray count", 0, 12, 6),
                Param::slider("ray_length", "Ray length", 0.0, 100.0, 50.0),
                Param::color("color", "Color", [255, 255, 255, 255]),
            ],
            glare,
        ),
        effect(
            "glitch_shift",
            "Glitch shift",
            "Randomly shifts horizontal bands of the image for a digital glitch look.",
            "app/zap",
            Filters,
            params![Param::int_slider("intensity", "Intensity", 1, 100, 30), Param::int_slider("bands", "Band count", 2, 50, 12)],
            glitch_shift,
        ),
        effect(
            "glow",
            "Glow",
            "Applies a glowing effect.",
            "app/lightbulb",
            Filters,
            params![
                Param::int_slider("size", "Size", 1, 100, 20).ticks(1.0, false),
                Param::slider("strength", "Strength", 1.0, 100.0, 80.0).ticks(1.0, false).format("{0:0}%"),
                Param::int_slider("offset_x", "Offset X", -100, 100, 0).ticks(1.0, false),
                Param::int_slider("offset_y", "Offset Y", -100, 100, 0).ticks(1.0, false),
                Param::color("color", "Color", [255, 255, 255, 255]),
                Param::toggle("auto_resize", "Auto resize", true),
            ],
            glow,
        ),
        effect(
            "golden_border",
            "Golden border",
            "Adds a luxurious picture frame border to the image.",
            "image-effect/crown",
            Filters,
            params![
                Param::int_slider("size", "Size", 5, 80, 25),
                Param::slider("bevel_strength", "Bevel strength", 0.0, 100.0, 60.0),
                Param::color("color", "Color", [212, 175, 55, 255]),
                Param::toggle("inner_border", "Inner border", true),
                Param::toggle("outer_border", "Outer border", true),
            ],
            golden_border,
        ),
        effect(
            "gradient_fade_border",
            "Gradient fade border",
            "Adds a multi-stop gradient border that smoothly fades between configurable colors.",
            "app/blend",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 10, 300, 50),
                Param::color("outer_color", "Outer color", [10, 10, 35, 255]),
                Param::color("mid_color", "Mid color", [60, 20, 120, 255]),
                Param::color("inner_color", "Inner color", [180, 80, 200, 255]),
                Param::slider("mid_position", "Mid-color position %", 10.0, 90.0, 50.0),
                Param::toggle("glow_edge", "Inner glow edge", true),
            ],
            gradient_fade_border,
        ),
        effect(
            "halation",
            "Halation",
            "Simulates film halation where bright areas bleed warm light into surrounding regions.",
            "image-effect/sunrise",
            Filters,
            params![
                Param::slider("threshold", "Threshold", 0.0, 100.0, 72.0),
                Param::slider("radius", "Radius", 1.0, 100.0, 18.0),
                Param::slider("strength", "Strength", 0.0, 150.0, 60.0),
                Param::slider("warmth", "Warmth", 0.0, 100.0, 70.0),
            ],
            halation,
        ),
        effect(
            "halftone",
            "Halftone",
            "Converts the image into a CMYK halftone dot pattern.",
            "image-effect/circle-dot",
            Filters,
            params![
                Param::int_slider("cell_size", "Cell size", 3, 24, 8),
                Param::slider("dot_softness", "Dot softness", 0.0, 100.0, 18.0),
                Param::slider("ink_strength", "Ink strength", 0.0, 100.0, 90.0),
                Param::slider("source_blend", "Source blend", 0.0, 100.0, 20.0),
                Param::slider("angle_offset", "Angle offset", -45.0, 45.0, 0.0),
            ],
            halftone,
        ),
        effect(
            "heat_haze_refraction",
            "Heat haze refraction",
            "Simulates heat haze refraction with wavy distortion.",
            "image-effect/thermometer-sun",
            Filters,
            params![
                Param::slider("strength", "Strength", 0.0, 100.0, 45.0),
                Param::slider("frequency", "Frequency", 0.0, 100.0, 40.0),
                Param::slider("blur_radius", "Blur radius", 0.0, 200.0, 10.0),
                Param::slider("offset", "Offset", -200.0, 200.0, 6.0),
                Param::slider("luminance_influence", "Luminance influence", 0.0, 100.0, 55.0),
            ],
            heat_haze_refraction,
        ),
        effect("heat_map", "Heat map", "Maps image luminance to a fire-like color gradient.", "image-effect/flame", Filters, &[], heat_map),
        effect(
            "hexagonal_pixelate",
            "Hexagonal pixelate",
            "Pixelates the image using hexagonal tiles.",
            "image-effect/hexagon",
            Filters,
            params![Param::int_slider("size", "Size", 4, 100, 16)],
            hexagonal_pixelate,
        ),
        effect(
            "hologram_scan",
            "Hologram scan",
            "Applies a holographic scanline effect with glitch and glow.",
            "image-effect/scan-face",
            Filters,
            params![
                Param::slider("scanline_strength", "Scanline strength", 0.0, 100.0, 45.0),
                Param::slider("glitch_amount", "Glitch amount", 0.0, 100.0, 25.0),
                Param::int_slider("chroma_shift", "Chroma shift", 0, 12, 2),
                Param::slider("glow_amount", "Glow amount", 0.0, 100.0, 30.0),
            ],
            hologram_scan,
        ),
        effect(
            "holographic_foil_shimmer",
            "Holographic foil shimmer",
            "Overlays a rainbow holographic foil shimmer effect.",
            "image-effect/rainbow",
            Filters,
            params![
                Param::slider("intensity", "Intensity", 0.0, 100.0, 65.0),
                Param::slider("scale", "Scale", 40.0, 300.0, 120.0),
                Param::slider("shift", "Shift", 0.0, 360.0, 0.0),
                Param::slider("specular", "Specular", 0.0, 100.0, 45.0),
                Param::slider("grain", "Grain", 0.0, 100.0, 20.0),
            ],
            holographic_foil_shimmer,
        ),
        effect(
            "infrared_false_color",
            "Infrared false color",
            "Simulates infrared false color photography.",
            "image-effect/flame",
            Filters,
            params![
                Param::slider("intensity", "Intensity", 0.0, 100.0, 68.0),
                Param::slider("foliage_shift", "Foliage shift", 0.0, 100.0, 78.0),
                Param::slider("sky_darkening", "Sky darkening", 0.0, 100.0, 44.0),
                Param::slider("glow", "Glow", 0.0, 100.0, 20.0),
                Param::slider("contrast", "Contrast", 50.0, 200.0, 118.0),
            ],
            infrared_false_color,
        ),
        effect(
            "ink_splatter_drips",
            "Ink splatter + drips",
            "Adds ink splatter blobs and vertical drip marks.",
            "image-effect/paint-brush",
            Filters,
            params![
                Param::slider("ink_amount", "Ink amount", 0.0, 100.0, 55.0),
                Param::slider("drip_length", "Drip length", 0.0, 100.0, 45.0),
                Param::slider("spread", "Spread", 0.0, 100.0, 35.0),
                Param::slider("paper_fade", "Paper fade", 0.0, 100.0, 20.0),
            ],
            ink_splatter_drips,
        ),
        effect(
            "inner_shadow",
            "Inner shadow",
            "Adds an inner shadow along the edges of opaque regions.",
            "image-effect/square-dashed",
            Filters,
            params![
                Param::slider("opacity", "Opacity", 0.0, 100.0, 70.0),
                Param::int_slider("size", "Size", 0, 300, 20),
                Param::color("color", "Color", [0, 0, 0, 255]),
                Param::int_number("offset_x", "Offset X", -300, 300, 0),
                Param::int_number("offset_y", "Offset Y", -300, 300, 0),
            ],
            inner_shadow,
        ),
        effect(
            "jpeg_artifact",
            "JPEG artifact",
            "Simulates JPEG compression artifacts with blocking and ringing.",
            "app/file-image",
            Filters,
            params![
                Param::slider("compression", "Compression", 0.0, 100.0, 62.0),
                Param::int_slider("block_size", "Block size", 4, 32, 8),
                Param::slider("chroma_bleed", "Chroma bleed", 0.0, 100.0, 45.0),
                Param::slider("ringing", "Ringing", 0.0, 100.0, 28.0),
            ],
            jpeg_artifact,
        ),
        effect(
            "lava_molten_border",
            "Lava molten border",
            "Adds a volcanic border with dark cracked rock and glowing molten lava seams.",
            "image-effect/flame",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 12, 300, 56),
                Param::color("rock_color", "Rock color", [30, 25, 22, 255]),
                Param::color("lava_color", "Lava color", [255, 80, 10, 255]),
                Param::slider("crack_density", "Crack density", 10.0, 100.0, 60.0),
                Param::slider("glow_intensity", "Glow intensity", 10.0, 100.0, 70.0),
                Param::toggle("ember_sparks", "Ember sparks", true),
            ],
            lava_molten_border,
        ),
        effect(
            "lens_blur",
            "Lens blur (bokeh)",
            "Applies a disc-shaped lens blur with highlight boost.",
            "image-effect/aperture",
            Filters,
            params![
                Param::int_slider("radius", "Radius", 1, 15, 8),
                Param::slider("highlight_threshold", "Highlight threshold", 0.0, 100.0, 70.0),
                Param::slider("highlight_boost", "Highlight boost", 0.0, 200.0, 85.0),
            ],
            lens_blur,
        ),
        effect(
            "light_leak",
            "Light leak",
            "Adds a warm film light leak effect.",
            "app/sun",
            Filters,
            params![
                Param::slider("intensity", "Intensity", 0.0, 100.0, 50.0),
                Param::color("color", "Color", [255, 160, 50, 255]),
                Param::choice("position", "Position", &["Top left", "Top right", "Bottom left", "Bottom right", "Left", "Right"], 1),
            ],
            light_leak,
        ),
        effect(
            "liquid_glass",
            "Liquid glass",
            "Distorts the image as if viewed through liquid glass.",
            "image-effect/glass",
            Filters,
            params![
                Param::slider("distortion", "Distortion", 0.0, 35.0, 9.0),
                Param::slider("refraction", "Refraction", 0.0, 100.0, 45.0),
                Param::int_slider("chroma_shift", "Chroma shift", 0, 8, 1),
                Param::slider("gloss", "Gloss", 0.0, 100.0, 40.0),
                Param::slider("flow_scale", "Flow scale", 40.0, 220.0, 100.0),
            ],
            liquid_glass,
        ),
        effect(
            "liquid_mercury",
            "Liquid mercury",
            "Transforms the image into a reflective liquid mercury surface.",
            "image-effect/droplet",
            Filters,
            params![
                Param::slider("reflection", "Reflection", 0.0, 100.0, 78.0),
                Param::slider("ripple", "Ripple", 0.0, 100.0, 42.0),
                Param::slider("shine", "Shine", 0.0, 100.0, 82.0),
                Param::slider("fluidity", "Fluidity", 0.0, 100.0, 55.0),
                Param::slider("depth", "Depth", 0.0, 100.0, 65.0),
            ],
            liquid_mercury,
        ),
        effect(
            "luminance_contour_lines",
            "Luminance contour lines",
            "Draws contour lines based on luminance quantization levels.",
            "image-effect/contours",
            Filters,
            params![
                Param::int_slider("levels", "Levels", 2, 64, 12),
                Param::slider("line_width", "Line width", 0.0, 200.0, 6.0),
                Param::slider("line_strength", "Line strength", 0.0, 100.0, 65.0),
                Param::slider("background_strength", "Background strength", 0.0, 100.0, 20.0),
                Param::slider("threshold", "Threshold", 0.0, 255.0, 0.0),
                Param::toggle("invert", "Invert", false),
                Param::color("line_color", "Line color", [0, 0, 0, 255]),
            ],
            luminance_contour_lines,
        ),
        effect(
            "macos_window",
            "macOS",
            "Wraps the image in a macOS-style window frame with a title bar and traffic light buttons.",
            "app/monitor",
            Filters,
            params![
                Param::text("title", "Title", ""),
                Param::int_slider("corner_radius", "Corner radius", 0, 30, 10),
                Param::toggle("dark_mode", "Dark mode", false),
                Param::int_slider("shadow_size", "Shadow size", 0, 60, 20),
                Param::int_slider("padding", "Padding", 0, 100, 20),
            ],
            macos_window,
        ),
        effect(
            "marble_border",
            "Marble border",
            "Adds a procedural marble-veined texture border around the image.",
            "image-effect/gem",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 2, 300, 50),
                Param::color("base_color", "Base color", [235, 230, 220, 255]),
                Param::color("vein_color", "Vein color", [90, 80, 70, 255]),
                Param::slider("vein_strength", "Vein strength", 0.0, 100.0, 60.0),
                Param::slider("vein_scale", "Vein scale", 5.0, 100.0, 30.0),
                Param::toggle("inner_bevel", "Inner bevel", true),
            ],
            marble_border,
        ),
        effect(
            "matrix_digital_rain",
            "Matrix digital rain",
            "Overlays a Matrix-style digital rain effect using source luminance.",
            "app/terminal",
            Filters,
            params![
                Param::int_slider("cell_size", "Cell size", 6, 24, 12),
                Param::slider("density", "Density", 0.0, 100.0, 85.0),
                Param::int_slider("trail_length", "Trail length", 3, 50, 12),
                Param::slider("glow_amount", "Glow amount", 0.0, 100.0, 40.0),
                Param::slider("source_blend", "Source blend", 0.0, 100.0, 22.0),
                Param::slider("rain_offset", "Rain offset", 0.0, 100.0, 0.0),
                Param::slider("luminance_influence", "Luminance influence", 0.0, 100.0, 65.0),
                Param::text("character_set", "Character set", r"01<>[]{}*+-/\=#$%&"),
            ],
            matrix_digital_rain,
        ),
        effect("mean_removal", "Mean removal", "Removes the mean value from colors.", "image-effect/sigma", Filters, params![], mean_removal),
        effect(
            "median_filter",
            "Median filter",
            "Applies a median filter to reduce noise while preserving edges.",
            "app/filter",
            Filters,
            params![Param::int_slider("radius", "Radius", 1, 5, 1)],
            median_filter,
        ),
        effect(
            "minecraft_grass",
            "Minecraft grass",
            "Adds a Minecraft-style pixelated grass border to the top or bottom of the image.",
            "image-effect/grass",
            Filters,
            params![
                Param::int_slider("block_size", "Block size", 4, 64, 16),
                Param::int_slider("grass_rows", "Grass rows", 1, 8, 2),
                Param::int_slider("dirt_rows", "Dirt rows", 1, 16, 4),
                Param::toggle("top_edge", "Top edge", false),
                Param::int_slider("overlap", "Overlap", 0, 8, 1),
                Param::color("grass_color", "Grass color", [89, 176, 48, 255]),
                Param::color("dirt_color", "Dirt color", [134, 96, 67, 255]),
            ],
            minecraft_grass,
        ),
        effect(
            "miniature",
            "Miniature",
            "Creates a toy miniature look by blurring top and bottom with boosted saturation.",
            "image-effect/cube",
            Filters,
            params![
                Param::int_slider("blur_radius", "Blur radius", 2, 40, 15),
                Param::slider("focus_position", "Focus position %", 10.0, 90.0, 50.0),
                Param::slider("focus_band", "Focus band %", 5.0, 50.0, 20.0),
                Param::slider("saturation", "Saturation boost", 0.0, 50.0, 20.0),
            ],
            miniature,
        ),
        effect(
            "mosaic_polygon",
            "Mosaic polygon",
            "Creates a mosaic using hexagonal or triangular polygon tiles.",
            "image-effect/hexagon",
            Filters,
            params![
                Param::int_slider("cell_size", "Cell size", 8, 80, 24),
                Param::choice("shape", "Shape", &["Hexagon", "Triangle"], 0),
                Param::slider("border_width", "Border width", 0.0, 6.0, 1.0),
                Param::slider("border_opacity", "Border opacity", 0.0, 100.0, 45.0),
                Param::slider("randomness", "Randomness", 0.0, 100.0, 18.0),
            ],
            mosaic_polygon,
        ),
        effect(
            "mosaic_tile_border",
            "Mosaic tile border",
            "Adds a colorful mosaic tile border with individual square tiles, grout lines, and subtle per-tile variation.",
            "app/grid",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 12, 300, 48),
                Param::slider("tile_size", "Tile size", 4.0, 60.0, 14.0),
                Param::color("grout_color", "Grout color", [210, 205, 195, 255]),
                Param::slider("grout_width", "Grout width", 0.5, 8.0, 2.0),
                Param::slider("color_variety", "Color variety", 0.0, 100.0, 70.0),
                Param::slider("saturation", "Saturation", 0.0, 100.0, 85.0),
            ],
            mosaic_tile_border,
        ),
        effect(
            "motion_blur",
            "Motion blur",
            "Applies a directional motion blur at a specified angle.",
            "app/move-horizontal",
            Filters,
            params![Param::int_slider("distance", "Distance", 1, 200, 12), Param::slider("angle", "Angle", 0.0, 360.0, 0.0)],
            motion_blur,
        ),
        effect(
            "nebula_starfield",
            "Nebula starfield",
            "Generates a procedural nebula and starfield overlay.",
            "app/sparkles",
            Filters,
            params![
                Param::slider("intensity", "Intensity", 0.0, 100.0, 70.0),
                Param::slider("scale", "Scale", 0.0, 100.0, 80.0),
                Param::slider("hue_shift", "Hue shift", -180.0, 180.0, -15.0),
                Param::slider("star_density", "Star density", 0.0, 100.0, 55.0),
                Param::slider("star_size", "Star size", 0.0, 200.0, 10.0),
                Param::slider("twinkle", "Twinkle", 0.0, 100.0, 40.0),
                Param::slider("vignette_strength", "Vignette strength", 0.0, 100.0, 18.0),
            ],
            nebula_starfield,
        ),
        effect(
            "neon_edge_glow",
            "Neon edge glow",
            "Detects edges and applies a neon glow effect.",
            "app/zap",
            Filters,
            params![
                Param::slider("edge_strength", "Edge strength", 0.1, 6.0, 2.2),
                Param::int_slider("threshold", "Threshold", 0, 255, 36),
                Param::slider("glow_radius", "Glow radius", 0.0, 40.0, 8.0),
                Param::slider("glow_intensity", "Glow intensity", 0.0, 250.0, 120.0),
                Param::slider("base_dim", "Base dim", 0.0, 100.0, 30.0),
                Param::color("neon_color", "Neon color", [0, 240, 255, 255]),
            ],
            neon_edge_glow,
        ),
        effect(
            "neon_glow_border",
            "Neon glow border",
            "Adds a vibrant neon light tube border with a diffused outer glow on a dark background.",
            "app/zap",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 10, 200, 50),
                Param::color("neon_color", "Neon color", [0, 255, 200, 255]),
                Param::slider("glow_intensity", "Glow intensity", 10.0, 100.0, 75.0),
                Param::slider("tube_width", "Tube width", 1.0, 20.0, 4.0),
                Param::color("bg_color", "Background color", [10, 10, 18, 255]),
                Param::toggle("double_tube", "Double tube", false),
            ],
            neon_glow_border,
        ),
        effect(
            "night_vision",
            "Night vision",
            "Simulates a night vision green phosphor display effect.",
            "app/scan-eye",
            Filters,
            params![
                Param::slider("intensity", "Intensity", 0.0, 100.0, 78.0),
                Param::slider("glow", "Glow", 0.0, 100.0, 42.0),
                Param::slider("noise", "Noise", 0.0, 100.0, 18.0),
                Param::slider("vignette", "Vignette", 0.0, 100.0, 45.0),
                Param::slider("scanlines", "Scanlines", 0.0, 100.0, 35.0),
            ],
            night_vision,
        ),
        effect(
            "oil_paint",
            "Oil paint",
            "Simulates an oil painting by quantizing color intensity levels.",
            "image-effect/paint-brush",
            Filters,
            params![Param::int_slider("radius", "Radius", 1, 6, 3), Param::int_slider("levels", "Levels", 8, 64, 24)],
            oil_paint,
        ),
        effect(
            "oil_slick_interference",
            "Oil slick interference",
            "Simulates iridescent oil slick interference patterns.",
            "image-effect/rainbow",
            Filters,
            params![
                Param::slider("intensity", "Intensity", 0.0, 100.0, 58.0),
                Param::slider("scale", "Scale", 0.0, 100.0, 70.0),
                Param::slider("darkness", "Darkness", 0.0, 100.0, 45.0),
                Param::slider("gloss", "Gloss", 0.0, 100.0, 60.0),
                Param::slider("shift", "Shift", 0.0, 360.0, 0.0),
            ],
            oil_slick_interference,
        ),
        effect(
            "old_camera_flash_burn",
            "Old camera flash burn",
            "Simulates an old camera flash burn with warm glow and edge burn effects.",
            "image-effect/flashlight",
            Filters,
            params![
                Param::slider("flash_strength", "Flash strength", 0.0, 100.0, 70.0),
                Param::slider("flash_radius", "Flash radius", 20.0, 100.0, 68.0),
                Param::slider("edge_burn", "Edge burn", 0.0, 100.0, 45.0),
                Param::slider("warmth", "Warmth", 0.0, 100.0, 35.0),
                Param::slider("grain", "Grain", 0.0, 100.0, 20.0),
                Param::slider("center_x", "Center X", 0.0, 100.0, 50.0),
                Param::slider("center_y", "Center Y", 0.0, 100.0, 50.0),
            ],
            old_camera_flash_burn,
        ),
        effect(
            "ornate_scroll_border",
            "Ornate scroll border",
            "Adds an elegant Victorian-style ornate border with decorative corner scrollwork and double-line detailing.",
            "image-effect/scroll",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 10, 200, 48),
                Param::color("frame_color", "Frame color", [245, 240, 220, 255]),
                Param::color("ornament_color", "Ornament color", [160, 130, 60, 255]),
                Param::slider("line_thickness", "Line thickness", 0.5, 6.0, 2.0),
                Param::toggle("fill_background", "Fill background", true),
                Param::toggle("shadow", "Shadow", true),
            ],
            ornate_scroll_border,
        ),
        effect(
            "outline",
            "Outline",
            "Applies an outline effect.",
            "image-effect/square-dashed",
            Filters,
            params![
                Param::int_slider("size", "Size", 1, 50, 3).ticks(1.0, false),
                Param::int_slider("padding", "Padding", 0, 100, 0).ticks(1.0, false),
                Param::toggle("outline_only", "Outline only", false),
                Param::color("color", "Color", [0, 0, 0, 255]),
            ],
            outline,
        ),
        effect(
            "palette_map",
            "Palette map",
            "Reduces the image to a limited color palette by quantization.",
            "app/swatches",
            Filters,
            params![Param::int_slider("levels", "Color levels", 2, 32, 6)],
            palette_map,
        ),
        effect(
            "paper_stencil_mask",
            "Paper stencil mask",
            "Applies a paper stencil mask effect with adjustable threshold and edge strength.",
            "app/stamp",
            Filters,
            params![
                Param::slider("threshold", "Threshold", 0.0, 255.0, 140.0),
                Param::slider("feather_radius", "Feather radius", 0.0, 200.0, 8.0),
                Param::slider("edge_strength", "Edge strength", 0.0, 100.0, 70.0),
                Param::slider("background_dim", "Background dim", 0.0, 100.0, 35.0),
                Param::toggle("invert_mask", "Invert mask", false),
                Param::color("stencil_color", "Stencil color", [0, 0, 0, 220]),
            ],
            paper_stencil_mask,
        ),
        effect(
            "pencil_sketch",
            "Pencil sketch",
            "Converts the image to a pencil sketch style drawing.",
            "app/edit",
            Filters,
            params![
                Param::int_slider("blur_radius", "Blur radius", 1, 24, 8),
                Param::slider("edge_strength", "Edge strength", 0.0, 160.0, 65.0),
                Param::slider("pencil_darkness", "Pencil darkness", 0.0, 100.0, 70.0),
                Param::slider("paper_brightness", "Paper brightness", 40.0, 130.0, 100.0),
            ],
            pencil_sketch,
        ),
        effect(
            "perlin_noise",
            "Perlin noise",
            "Generates a Perlin noise pattern and blends it with the image.",
            "image-effect/waves",
            Filters,
            params![
                Param::slider("scale", "Scale", 1.0, 500.0, 64.0).ticks(1.0, false),
                Param::int_slider("octaves", "Octaves", 1, 8, 4),
                Param::slider("persistence", "Persistence", 0.0, 1.0, 0.5).ticks(0.01, false).format("{0:0.00}"),
                Param::slider("strength", "Strength", 0.0, 100.0, 50.0).ticks(1.0, false),
                Param::toggle("monochrome", "Monochrome", true),
            ],
            perlin_noise,
        ),
        effect(
            "pixel_sorting",
            "Pixel sorting",
            "Sorts pixels along rows or columns based on brightness or hue thresholds.",
            "image-effect/sort-descending",
            Filters,
            params![
                Param::choice("direction", "Direction", &["Horizontal", "Vertical"], 1),
                Param::choice("metric", "Metric", &["Brightness", "Hue"], 0),
                Param::slider("threshold_low", "Threshold low", 0.0, 100.0, 12.0),
                Param::slider("threshold_high", "Threshold high", 0.0, 100.0, 85.0),
                Param::int_slider("min_span_length", "Min span length", 2, 256, 8),
                Param::int_slider("max_span_length", "Max span length", 2, 512, 120),
                Param::slider("sort_probability", "Sort probability", 0.0, 100.0, 85.0),
            ],
            pixel_sorting,
        ),
        effect(
            "pixelate",
            "Pixelate",
            "Pixelates the image.",
            "app/split",
            Filters,
            params![Param::int_slider("size", "Size", 1, 200, 10)],
            pixelate,
        ),
        effect(
            "plasma_energy_arcs",
            "Plasma energy arcs",
            "Generates plasma-like energy arcs overlaid on the image.",
            "app/zap",
            Filters,
            params![
                Param::slider("energy", "Energy", 0.0, 100.0, 65.0),
                Param::slider("arc_density", "Arc density", 0.0, 100.0, 46.0),
                Param::slider("glow", "Glow", 0.0, 100.0, 70.0),
                Param::slider("turbulence", "Turbulence", 0.0, 100.0, 52.0),
                Param::slider("thickness", "Thickness", 0.0, 100.0, 38.0),
            ],
            plasma_energy_arcs,
        ),
        effect(
            "pointillism",
            "Pointillism",
            "Renders the image as a pointillist painting with colored dots.",
            "image-effect/circle-dot",
            Filters,
            params![
                Param::int_slider("dot_size", "Dot size", 2, 24, 7),
                Param::slider("density", "Density", 10.0, 100.0, 72.0),
                Param::slider("jitter", "Jitter", 0.0, 100.0, 65.0),
                Param::slider("color_boost", "Color boost", 0.0, 100.0, 20.0),
                Param::slider("background_mix", "Background mix", 0.0, 100.0, 20.0),
            ],
            pointillism,
        ),
        effect(
            "polaroid_frame",
            "Polaroid frame",
            "Wraps the image in a Polaroid-style instant photo frame.",
            "app/camera",
            Filters,
            params![
                Param::int_slider("border_size", "Border size", 5, 100, 30),
                Param::int_slider("bottom_size", "Bottom size", 20, 200, 80),
                Param::slider("rotation", "Rotation", -30.0, 30.0, 0.0),
                Param::color("frame_color", "Frame color", [250, 249, 245, 255]),
                Param::text("caption", "Caption", ""),
                Param::int_slider("shadow_size", "Shadow size", 0, 60, 15),
            ],
            polaroid_frame,
        ),
        effect(
            "pop_art_grid",
            "Pop art grid",
            "Creates an Andy Warhol-style 2\u{d7}2 pop art grid with color variations.",
            "app/split",
            Filters,
            params![
                Param::color("color1", "Color 1", [255, 50, 50, 255]),
                Param::color("color2", "Color 2", [50, 200, 50, 255]),
                Param::color("color3", "Color 3", [50, 50, 255, 255]),
                Param::color("color4", "Color 4", [255, 200, 50, 255]),
                Param::slider("strength", "Color strength", 0.0, 100.0, 60.0),
            ],
            pop_art_grid,
        ),
        effect(
            "radial_rainbow",
            "Radial rainbow",
            "Applies a rainbow hue shift based on angle from center.",
            "image-effect/rainbow",
            Filters,
            params![Param::slider("strength", "Strength", 0.0, 100.0, 50.0), Param::int_slider("rotations", "Rotations", 1, 5, 1)],
            radial_rainbow,
        ),
        effect(
            "rainbow_border",
            "Rainbow border",
            "Adds a vivid rainbow gradient border that cycles through the full color spectrum.",
            "image-effect/rainbow",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 2, 300, 24),
                Param::slider("saturation", "Saturation", 0.0, 100.0, 100.0),
                Param::slider("brightness", "Brightness", 0.0, 100.0, 95.0),
                Param::slider("hue_offset", "Hue offset", 0.0, 360.0, 0.0),
                Param::slider("glow_strength", "Glow", 0.0, 100.0, 40.0),
                Param::toggle("inner_line", "Inner line", true),
            ],
            rainbow_border,
        ),
        effect(
            "rainy_window",
            "Rainy window",
            "Simulates looking through a rain-streaked window with distortion and mist.",
            "image-effect/cloud-rain",
            Filters,
            params![
                Param::slider("distortion", "Distortion", 0.0, 30.0, 8.0),
                Param::slider("streak_density", "Streak density", 0.0, 100.0, 45.0),
                Param::slider("mist_amount", "Mist amount", 0.0, 100.0, 25.0),
                Param::slider("droplet_amount", "Droplet amount", 0.0, 100.0, 35.0),
            ],
            rainy_window,
        ),
        effect(
            "reflection",
            "Reflection",
            "Adds a reflection to the bottom of the image.",
            "image-effect/flip-vertical",
            Filters,
            params![
                Param::int_slider("percentage", "Percentage", 1, 100, 20).ticks(1.0, false).format("{0:0}%"),
                Param::int_slider("max_alpha", "Max Alpha", 0, 255, 255).ticks(1.0, false),
                Param::int_slider("min_alpha", "Min Alpha", 0, 255, 0).ticks(1.0, false),
                Param::int_slider("offset", "Offset", 0, 100, 0).ticks(1.0, false),
                Param::toggle("skew", "Skew", false),
                Param::int_slider("skew_size", "Skew Size", 1, 100, 25).ticks(1.0, false),
            ],
            reflection,
        ),
        effect(
            "retro_sunset",
            "Retro sunset",
            "Overlays retro 80s-style sunset gradient bands.",
            "image-effect/sunset",
            Filters,
            params![Param::slider("strength", "Strength", 0.0, 100.0, 50.0), Param::toggle("horizontal_lines", "Horizontal lines", true)],
            retro_sunset,
        ),
        effect(
            "rgb_split",
            "RGB split",
            "Splits and offsets the red, green, and blue color channels.",
            "image-effect/rgb-split",
            Filters,
            params![
                Param::int_slider("offset_red_x", "Offset red X", -100, 100, -5),
                Param::int_slider("offset_red_y", "Offset red Y", -100, 100, 0),
                Param::int_slider("offset_green_x", "Offset green X", -100, 100, 0),
                Param::int_slider("offset_green_y", "Offset green Y", -100, 100, 0),
                Param::int_slider("offset_blue_x", "Offset blue X", -100, 100, 5),
                Param::int_slider("offset_blue_y", "Offset blue Y", -100, 100, 0),
            ],
            rgb_split,
        ),
        effect(
            "riso_print",
            "Riso print",
            "Simulates a risograph print with halftone dots and ink colors.",
            "app/printer",
            Filters,
            params![
                Param::slider("ink_strength", "Ink strength", 0.0, 100.0, 70.0),
                Param::slider("paper_fade", "Paper fade", 0.0, 100.0, 25.0),
                Param::slider("offset", "Offset", -200.0, 200.0, 3.0),
                Param::slider("dot_scale", "Dot scale", 0.0, 100.0, 18.0),
                Param::slider("ink_noise", "Ink noise", 0.0, 100.0, 35.0),
                Param::color("ink_color_a", "Ink color A", [220, 70, 70, 255]),
                Param::color("ink_color_b", "Ink color B", [70, 200, 210, 255]),
            ],
            riso_print,
        ),
        effect(
            "rope_border",
            "Rope border",
            "Adds a twisted rope/cord border with braided fiber detail and shading.",
            "app/link",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 12, 200, 40),
                Param::color("rope_color", "Rope color", [180, 145, 90, 255]),
                Param::color("bg_color", "Background color", [60, 45, 30, 255]),
                Param::slider("twist_density", "Twist density", 10.0, 100.0, 50.0),
                Param::slider("fiber_detail", "Fiber detail", 0.0, 100.0, 55.0),
            ],
            rope_border,
        ),
        effect(
            "rust_corrosion",
            "Rust / corrosion",
            "Simulates rust and corrosion effects with pitting and streaks.",
            "app/clear-all",
            Filters,
            params![
                Param::slider("corrosion", "Corrosion", 0.0, 100.0, 58.0),
                Param::slider("pitting", "Pitting", 0.0, 100.0, 44.0),
                Param::slider("streaks", "Streaks", 0.0, 100.0, 36.0),
                Param::slider("dirt", "Dirt", 0.0, 100.0, 26.0),
                Param::slider("edge_wear", "Edge wear", 0.0, 100.0, 52.0),
            ],
            rust_corrosion,
        ),
        effect(
            "scanline",
            "Scanlines",
            "Adds retro CRT-style horizontal scanlines.",
            "app/scan-line",
            Filters,
            params![Param::int_slider("spacing", "Line spacing", 2, 20, 4), Param::slider("opacity", "Opacity", 0.0, 100.0, 50.0)],
            scanline,
        ),
        effect(
            "shadow",
            "Shadow",
            "Adds a drop shadow to the image.",
            "image-effect/cloud-moon",
            Filters,
            params![
                Param::slider("opacity", "Opacity", 0.0, 100.0, 80.0).ticks(1.0, false).format("{0:0}%"),
                Param::int_slider("size", "Size", 0, 100, 20).ticks(1.0, false),
                Param::int_number("offset_x", "Offset X", -1000, 1000, 5),
                Param::int_number("offset_y", "Offset Y", -1000, 1000, 5),
                Param::color("color", "Color", [0, 0, 0, 255]),
                Param::toggle("auto_resize", "Auto resize", true),
            ],
            shadow,
        ),
        effect(
            "sharpen",
            "Sharpen",
            "Sharpens the image.",
            "app/crosshair",
            Filters,
            params![Param::int_slider("strength", "Strength", 0, 100, 50)],
            |s, v| {
                let strength = v.int("strength");
                if strength <= 0 {
                    return s.clone();
                }
                let k = (strength as f32 / 100.0).clamp(0.0, 1.0);
                let (center, edge) = (1.0 + 4.0 * k, -k);
                convolve_3x3(s, &[0.0, edge, 0.0, edge, center, edge, 0.0, edge, 0.0], 1.0, 0.0, true)
            },
        ),
        effect(
            "slice",
            "Slice",
            "Slices the image.",
            "image-effect/slice",
            Filters,
            params![
                Param::int_slider("min_height", "Min Height", 1, 100, 10).ticks(1.0, false),
                Param::int_slider("max_height", "Max Height", 1, 200, 100).ticks(1.0, false),
                Param::int_slider("min_shift", "Min Shift", 0, 100, 0).ticks(1.0, false),
                Param::int_slider("max_shift", "Max Shift", 0, 100, 10).ticks(1.0, false),
            ],
            slice,
        ),
        effect(
            "smoke_overlay",
            "Smoke overlay",
            "Adds a soft procedural smoke overlay to the image.",
            "image-effect/fog",
            Filters,
            params![
                Param::slider("density", "Density", 0.0, 100.0, 42.0),
                Param::slider("scale", "Scale", 0.0, 100.0, 68.0),
                Param::slider("drift", "Drift", -100.0, 100.0, 18.0),
                Param::slider("softness", "Softness", 0.0, 100.0, 55.0),
                Param::slider("contrast", "Contrast", 0.0, 100.0, 48.0),
            ],
            smoke_overlay,
        ),
        effect("smooth", "Smooth", "Applies a smoothing effect.", "image-effect/waves", Filters, params![], |s, _| {
            convolve_3x3(s, &[1.0 / 9.0; 9], 1.0, 0.0, false)
        }),
        effect(
            "snowfall_depth_fog",
            "Snowfall + depth fog",
            "Simulates snowfall with depth-based fog.",
            "image-effect/cloud-snow",
            Filters,
            params![
                Param::slider("snow_amount", "Snow amount", 0.0, 100.0, 55.0),
                Param::slider("flake_size", "Flake size", 1.0, 14.0, 5.0),
                Param::slider("wind", "Wind", -100.0, 100.0, 20.0),
                Param::slider("fog_amount", "Fog amount", 0.0, 100.0, 40.0),
                Param::slider("fog_height", "Fog height", 10.0, 100.0, 65.0),
            ],
            snowfall_depth_fog,
        ),
        effect(
            "sobel_edge",
            "Sobel edge",
            "Detects edges using the Sobel operator.",
            "app/region",
            Filters,
            params![Param::slider("strength", "Strength", 0.1, 5.0, 1.2), Param::int_slider("threshold", "Threshold", 0, 255, 20)],
            sobel_edge,
        ),
        effect(
            "soft_diffusion",
            "Soft diffusion",
            "Applies a soft diffusion glow with bloom and warmth.",
            "image-effect/soft-glow",
            Filters,
            params![
                Param::slider("amount", "Amount", 0.0, 100.0, 52.0),
                Param::slider("radius", "Radius", 0.0, 30.0, 12.0),
                Param::slider("highlight_bloom", "Highlight bloom", 0.0, 100.0, 40.0),
                Param::slider("contrast_softening", "Contrast softening", 0.0, 100.0, 28.0),
                Param::slider("warmth", "Warmth", 0.0, 100.0, 22.0),
            ],
            soft_diffusion,
        ),
        effect(
            "spin_blur",
            "Spin blur",
            "Applies a rotational motion blur around a center point.",
            "image-effect/rotate-clockwise",
            Filters,
            params![
                Param::slider("angle", "Angle", 0.0, 180.0, 20.0),
                Param::int_slider("samples", "Samples", 4, 64, 24),
                Param::slider("center_x", "Center X", 0.0, 100.0, 50.0),
                Param::slider("center_y", "Center Y", 0.0, 100.0, 50.0),
            ],
            spin_blur,
        ),
        effect(
            "stained_glass",
            "Stained glass",
            "Creates a stained glass mosaic effect with lead borders.",
            "image-effect/hexagon",
            Filters,
            params![
                Param::int_slider("tile_size", "Tile size", 6, 120, 22),
                Param::slider("irregularity", "Irregularity", 0.0, 100.0, 55.0),
                Param::slider("lead_width", "Lead width", 0.0, 12.0, 1.8),
                Param::slider("lead_opacity", "Lead opacity", 0.0, 100.0, 85.0),
                Param::slider("color_boost", "Color boost", 0.0, 100.0, 20.0),
            ],
            stained_glass,
        ),
        effect(
            "stained_glass_border",
            "Stained glass border",
            "Adds a stained glass border with jewel-toned glass panels divided by dark lead came lines.",
            "app/palette",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 20, 300, 60),
                Param::slider("panel_width", "Panel width", 10.0, 120.0, 40.0),
                Param::slider("lead_thickness", "Lead thickness", 1.0, 12.0, 3.5),
                Param::slider("glass_brightness", "Glass brightness", 30.0, 100.0, 75.0),
                Param::toggle("glow", "Glass glow", true),
                Param::toggle("inner_line", "Inner line", true),
            ],
            stained_glass_border,
        ),
        effect(
            "star_filter",
            "Star filter",
            "Adds star-shaped light streaks to bright areas.",
            "app/star",
            Filters,
            params![
                Param::slider("threshold", "Threshold", 0.0, 100.0, 74.0),
                Param::slider("length", "Length", 4.0, 80.0, 40.0),
                Param::slider("strength", "Strength", 0.0, 100.0, 58.0),
                Param::slider("rotation", "Rotation", 0.0, 360.0, 0.0),
                Param::slider("warmth", "Warmth", 0.0, 100.0, 48.0),
            ],
            star_filter,
        ),
        effect(
            "starfield_border",
            "Starfield border",
            "Adds a cosmic starfield border with scattered stars, nebula wisps, and subtle color tints.",
            "image-effect/orbit",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 12, 300, 60),
                Param::color("bg_color", "Background color", [5, 5, 18, 255]),
                Param::color("nebula_color", "Nebula tint", [40, 10, 80, 255]),
                Param::slider("star_density", "Star density", 10.0, 100.0, 65.0),
                Param::slider("nebula_intensity", "Nebula intensity", 0.0, 100.0, 45.0),
                Param::toggle("bright_stars", "Bright star glow", true),
            ],
            starfield_border,
        ),
        effect(
            "stripe_overlay",
            "Stripe overlay",
            "Overlays diagonal stripes on the image.",
            "image-effect/blinds",
            Filters,
            params![
                Param::int_slider("width", "Stripe width", 2, 50, 10),
                Param::int_slider("gap", "Gap width", 2, 50, 10),
                Param::int_slider("angle", "Angle", 0, 180, 45),
                Param::slider("opacity", "Opacity", 0.0, 100.0, 40.0),
                Param::color("color", "Color", [0, 0, 0, 255]),
            ],
            stripe_overlay,
        ),
        effect(
            "surface_blur",
            "Surface blur",
            "Blurs while preserving edges based on color similarity.",
            "image-effect/waves",
            Filters,
            params![Param::int_slider("radius", "Radius", 1, 8, 3), Param::int_slider("threshold", "Threshold", 1, 100, 24)],
            surface_blur,
        ),
        effect(
            "thermal_vision",
            "Thermal vision",
            "Maps image luminance to a thermal color gradient.",
            "image-effect/thermometer-sun",
            Filters,
            params![
                Param::int_slider("levels", "Levels", 3, 16, 8),
                Param::slider("contrast", "Contrast", 50.0, 200.0, 135.0),
                Param::slider("glow", "Glow", 0.0, 100.0, 28.0),
                Param::slider("blend", "Blend", 0.0, 100.0, 100.0),
                Param::toggle("invert", "Invert", false),
            ],
            thermal_vision,
        ),
        effect(
            "tilt_shift",
            "Tilt-shift",
            "Simulates a tilt-shift lens with selective focus.",
            "image-editor/blur",
            Filters,
            params![
                Param::choice("mode", "Mode", &["Linear", "Radial"], 0),
                Param::slider("blur_radius", "Blur radius", 0.0, 30.0, 12.0),
                Param::slider("focus_size", "Focus size", 5.0, 90.0, 30.0),
                Param::slider("focus_position_x", "Focus position X", 0.0, 100.0, 50.0),
                Param::slider("focus_position_y", "Focus position Y", 0.0, 100.0, 50.0),
                Param::slider("falloff", "Falloff", 1.0, 60.0, 24.0),
                Param::slider("saturation_boost", "Saturation boost", 0.0, 100.0, 35.0),
            ],
            tilt_shift,
        ),
        effect(
            "torn_edge",
            "Torn edge",
            "Adds a torn edge border effect.",
            "image-effect/torn-edge",
            Filters,
            params![
                Param::int_slider("depth", "Depth", 1, 100, 20).ticks(1.0, false),
                Param::int_slider("range", "Range", 1, 100, 20).ticks(1.0, false),
                Param::toggle("top", "Top", true),
                Param::toggle("right", "Right", true),
                Param::toggle("bottom", "Bottom", true),
                Param::toggle("left", "Left", true),
                Param::toggle("curved", "Curved edges", false),
            ],
            torn_edge,
        ),
        effect(
            "triangle_pixelate",
            "Triangle pixelate",
            "Pixelates the image using triangular tiles.",
            "image-effect/triangle",
            Filters,
            params![Param::int_slider("size", "Size", 8, 100, 24)],
            triangle_pixelate,
        ),
        effect(
            "tv_static",
            "TV static",
            "Blends black-and-white TV static noise over the image.",
            "image-effect/tv",
            Filters,
            params![Param::slider("amount", "Amount", 0.0, 100.0, 40.0)],
            tv_static,
        ),
        effect(
            "unsharp_mask",
            "Unsharp mask",
            "Sharpens the image using an unsharp mask technique.",
            "app/magic-wand",
            Filters,
            params![
                Param::slider("radius", "Radius", 1.0, 100.0, 5.0),
                Param::slider("amount", "Amount", 0.0, 500.0, 150.0),
                Param::int_slider("threshold", "Threshold", 0, 255, 0),
            ],
            unsharp_mask,
        ),
        effect(
            "vhs_tape_damage",
            "VHS tape damage",
            "Simulates VHS tape degradation with distortion, noise, and color bleeding.",
            "image-effect/videotape",
            Filters,
            params![
                Param::slider("distortion", "Distortion", 0.0, 100.0, 55.0),
                Param::slider("noise", "Noise", 0.0, 100.0, 28.0),
                Param::slider("color_bleed", "Color bleed", 0.0, 100.0, 30.0),
                Param::slider("tracking", "Tracking", 0.0, 100.0, 24.0),
                Param::slider("scanlines", "Scanlines", 0.0, 100.0, 48.0),
            ],
            vhs_tape_damage,
        ),
        effect(
            "vignette",
            "Vignette",
            "Applies a vignette effect.",
            "app/circle-dashed",
            Filters,
            params![
                Param::slider("strength", "Strength", 0.0, 1.0, 0.5).ticks(0.05, false).format("{0:0.00}"),
                Param::slider("radius", "Radius", 0.05, 0.999, 0.75).ticks(0.01, false).format("{0:0.00}"),
            ],
            vignette,
        ),
        effect(
            "vintage_print_damage",
            "Vintage print damage",
            "Simulates aged print damage with sepia toning, grain, scratches, and dust.",
            "image-effect/newspaper",
            Filters,
            params![
                Param::slider("sepia_amount", "Sepia amount", 0.0, 100.0, 65.0),
                Param::slider("fade_amount", "Fade amount", 0.0, 100.0, 30.0),
                Param::slider("grain_amount", "Grain amount", 0.0, 100.0, 25.0),
                Param::slider("scratch_amount", "Scratch amount", 0.0, 100.0, 25.0),
                Param::slider("dust_amount", "Dust amount", 0.0, 100.0, 20.0),
            ],
            vintage_print_damage,
        ),
        effect(
            "voronoi_mosaic",
            "Voronoi Mosaic",
            "Divides the image into Voronoi cells colored by average region color.",
            "image-effect/hexagon",
            Filters,
            params![
                Param::int_slider("cell_count", "Cell Count", 10, 2000, 300),
                Param::toggle("draw_edges", "Draw Edges", true),
                Param::slider("edge_thickness", "Edge Thickness", 0.5, 5.0, 1.0).ticks(0.5, false).format("{0:0.0}"),
                Param::color("edge_color", "Edge Color", [0, 0, 0, 255]),
            ],
            voronoi_mosaic,
        ),
        effect(
            "watercolor_kuwahara",
            "Watercolor / Kuwahara",
            "Applies a Kuwahara filter for a watercolor painting effect.",
            "image-effect/paint-brush",
            Filters,
            params![
                Param::int_slider("radius", "Radius", 2, 10, 4),
                Param::slider("saturation_boost", "Saturation boost", 0.0, 100.0, 20.0),
                Param::slider("detail_blend", "Detail blend", 0.0, 100.0, 18.0),
            ],
            watercolor_kuwahara,
        ),
        effect(
            "watercolor_border",
            "Watercolor border",
            "Adds a soft watercolor wash border with organic, painted edges that bleed into the image.",
            "image-effect/droplets",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 10, 300, 60),
                Param::color("wash_color", "Wash color", [185, 160, 130, 255]),
                Param::slider("edge_roughness", "Edge roughness", 0.0, 100.0, 65.0),
                Param::slider("bleed_amount", "Bleed amount", 0.0, 100.0, 40.0),
                Param::slider("opacity", "Opacity", 10.0, 100.0, 90.0),
            ],
            watercolor_border,
        ),
        effect(
            "wave_edge",
            "Wave edge",
            "Adds a wavy edge to the image.",
            "image-effect/waves",
            Filters,
            params![
                Param::int_slider("depth", "Depth", 1, 100, 15).ticks(1.0, false),
                Param::int_slider("range", "Range", 1, 100, 20).ticks(1.0, false),
                Param::toggle("top", "Top", true),
                Param::toggle("right", "Right", true),
                Param::toggle("bottom", "Bottom", true),
                Param::toggle("left", "Left", true),
            ],
            wave_edge,
        ),
        effect(
            "wet_plate_collodion",
            "Wet plate collodion",
            "Simulates the wet plate collodion photographic process with stains and silvering.",
            "app/film",
            Filters,
            params![
                Param::slider("contrast", "Contrast", 50.0, 200.0, 132.0),
                Param::slider("plate_stains", "Plate stains", 0.0, 100.0, 34.0),
                Param::slider("scratches", "Scratches", 0.0, 100.0, 24.0),
                Param::slider("silvering", "Silvering", 0.0, 100.0, 36.0),
                Param::slider("vignette", "Vignette", 0.0, 100.0, 58.0),
            ],
            wet_plate_collodion,
        ),
        effect(
            "wind_streaks",
            "Wind streaks",
            "Adds directional wind streak trails to bright areas.",
            "image-effect/wind",
            Filters,
            params![
                Param::int_slider("length", "Streak length", 5, 100, 30),
                Param::int_slider("threshold", "Brightness threshold", 100, 254, 200),
                Param::slider("opacity", "Opacity", 0.0, 100.0, 40.0),
                Param::choice("direction", "Direction", &["Left", "Right"], 1),
            ],
            wind_streaks,
        ),
        effect(
            "windows11_window",
            "Windows 11",
            "Wraps the image in a Windows 11-style window frame with a title bar and window controls.",
            "app/monitor",
            Filters,
            params![
                Param::text("title", "Title", ""),
                Param::int_slider("corner_radius", "Corner radius", 0, 16, 8),
                Param::toggle("dark_mode", "Dark mode", false),
                Param::int_slider("shadow_size", "Shadow size", 0, 60, 16),
                Param::int_slider("padding", "Padding", 0, 100, 20),
            ],
            windows11,
        ),
        effect(
            "woodcut_print",
            "Woodcut Print",
            "Simulates a woodcut or linocut print style.",
            "image-effect/axe",
            Filters,
            params![
                Param::slider("threshold", "Threshold", 0.0, 100.0, 50.0),
                Param::slider("edge_strength", "Edge Strength", 0.0, 100.0, 60.0),
                Param::slider("grain_amount", "Wood Grain", 0.0, 100.0, 30.0),
                Param::color("ink_color", "Ink Color", [15, 10, 5, 255]),
                Param::color("paper_color", "Paper Color", [235, 225, 200, 255]),
            ],
            woodcut_print,
        ),
        effect(
            "wooden_frame",
            "Wooden frame",
            "Adds a procedural wooden frame around the image.",
            "image-effect/frame",
            Filters,
            params![
                Param::int_number("frame_width", "Frame width", 2, 300, 48),
                Param::slider("grain_strength", "Grain strength", 0.0, 100.0, 60.0),
                Param::slider("bevel_strength", "Bevel strength", 0.0, 100.0, 65.0),
                Param::color("wood_color", "Wood color", [139, 94, 60, 255]),
            ],
            wooden_frame,
        ),
        effect(
            "x_ray_scan",
            "X-ray scan",
            "Simulates an X-ray scan with edge detection and glow effects.",
            "app/scan-eye",
            Filters,
            params![
                Param::slider("contrast", "Contrast", 0.0, 100.0, 70.0),
                Param::slider("glow", "Glow", 0.0, 100.0, 60.0),
                Param::slider("edge_boost", "Edge boost", 0.0, 100.0, 68.0),
                Param::slider("scanlines", "Scanlines", 0.0, 100.0, 40.0),
                Param::slider("noise", "Noise", 0.0, 100.0, 14.0),
            ],
            x_ray_scan,
        ),
        effect(
            "zigzag_border",
            "Zigzag border",
            "Adds a border with decorative jagged zigzag inner teeth that bite into the image edges.",
            "image-effect/waves",
            Filters,
            params![
                Param::int_number("border_size", "Border size", 8, 200, 36),
                Param::slider("teeth_height", "Teeth height", 5.0, 80.0, 40.0),
                Param::slider("teeth_width", "Teeth width", 4.0, 80.0, 24.0),
                Param::color("frame_color", "Frame color", [40, 40, 50, 255]),
                Param::color("accent_color", "Accent color", [220, 180, 60, 255]),
                Param::toggle("accent_stripe", "Accent stripe", true),
            ],
            zigzag_border,
        ),
        effect(
            "zoom_blur",
            "Zoom blur",
            "Applies a radial zoom blur emanating from a center point.",
            "app/zoom-in",
            Filters,
            params![
                Param::slider("strength", "Strength", 0.0, 100.0, 35.0),
                Param::int_slider("samples", "Samples", 4, 64, 24),
                Param::slider("center_x", "Center X", 0.0, 100.0, 50.0),
                Param::slider("center_y", "Center Y", 0.0, 100.0, 50.0),
            ],
            zoom_blur,
        ),
    ]
}

// ---------------------------------------------------------------------------------------------------------------------
// Add noise

fn add_noise(source: &RgbaImage, v: &Values) -> RgbaImage {
    let amount = v.f32("amount").clamp(0.0, 100.0);
    let amplitude = round_half_even(amount * 1.27) as i32;
    if amplitude <= 0 {
        return source.clone();
    }
    let src = skia_pixels(source);
    let (w, h) = (source.width() as usize, source.height() as usize);
    let seed = 1337u32.wrapping_mul(747_796_405);
    let clamp = |v: i32| v.clamp(0, 255) as u8;
    par_rows(w, h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let c = src[i];
            let mut hh = noise_hash(i as u32 ^ seed);
            let nr = ((hh & 0xFF) as i32 - 128) * amplitude / 128;
            hh = noise_hash(hh ^ 0x9E37_79B9);
            let ng = ((hh & 0xFF) as i32 - 128) * amplitude / 128;
            hh = noise_hash(hh ^ 0x85EB_CA6B);
            let nb = ((hh & 0xFF) as i32 - 128) * amplitude / 128;
            *d = [clamp(c[0] as i32 + nr), clamp(c[1] as i32 + ng), clamp(c[2] as i32 + nb), c[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Anaglyph 3D

fn anaglyph_3d(source: &RgbaImage, v: &Values) -> RgbaImage {
    let ghost = v.f32("ghost_reduction").clamp(0.0, 100.0) / 100.0;
    let (sx, sy) = (v.int("separation_x"), v.int("separation_y"));
    if sx == 0 && sy == 0 {
        return source.clone();
    }
    let mode = v.choice("mode");
    let (w, h) = (source.width() as usize, source.height() as usize);
    let px = skia_pixels(source);
    let s = src_of(&px, w, h);
    let (half_x, half_y) = (sx as f32 * 0.5, sy as f32 * 0.5);
    par_rows(w, h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let left = s.bilinear(x as f32 - half_x, y as f32 - half_y);
            let right = s.bilinear(x as f32 + half_x, y as f32 + half_y);
            let lg = luminance01(left);
            let rg = luminance01(right);
            let f = |c: u8| c as f32 / 255.0;
            let (r, g, b) = match mode {
                1 => (lerp(f(left[0]), lg, ghost * 0.85), lerp(f(left[1]), lg, ghost * 0.50), lerp(f(right[2]), rg, ghost)),
                2 => (lerp(f(right[0]), rg, ghost * 0.85), lerp(f(left[1]), lg, ghost), lerp(f(right[2]), rg, ghost * 0.85)),
                _ => (lerp(f(left[0]), lg, ghost), lerp(f(right[1]), rg, ghost * 0.90), lerp(f(right[2]), rg, ghost)),
            };
            *d = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), ((left[3] as u32 + right[3] as u32) / 2) as u8];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Anamorphic lens flare

fn screen_overlay(source: f32, overlay: f32) -> f32 {
    let overlay = overlay.max(0.0).min(1.0);
    1.0 - ((1.0 - source) * (1.0 - overlay))
}

fn anamorphic_lens_flare(source: &RgbaImage, v: &Values) -> RgbaImage {
    let intensity = v.f32("intensity").clamp(0.0, 100.0) / 100.0;
    let threshold = v.f32("threshold").clamp(0.0, 100.0) / 100.0;
    let streak = v.f32("streak_length").clamp(0.0, 100.0) / 100.0;
    let warmth = v.f32("warmth").clamp(0.0, 100.0) / 100.0;
    let ghosting = v.f32("ghosting").clamp(0.0, 100.0) / 100.0;
    if intensity <= 0.0001 {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let px = skia_pixels(source);
    let s = src_of(&px, w, h);
    let center_x = (w as f32 - 1.0) * 0.5;
    let center_y = (h as f32 - 1.0) * 0.5;
    let sigma = 0.14 + (streak * 0.22);
    let sigma_inv = 1.0 / (2.0 * sigma * sigma).max(0.0001);
    let max_offset = 10.0 + (streak * 120.0);
    let steps = 5 + round_half_even(streak * 4.0) as i32;
    let weights: Vec<f32> = (-steps..=steps).map(|i| 1.0 / (1.0 + (i.abs() as f32 * 0.7))).collect();

    let warm_g = lerp(1.0, 0.86, warmth);
    let warm_b = lerp(1.0, 0.58, warmth);
    let ghost_r = lerp(0.88, 1.0, warmth);
    let ghost_g = 0.82;
    let ghost_b = lerp(1.0, 0.74, warmth);
    let bright_div = (1.0 - threshold).max(0.0001);
    let ghost_div = (1.0 - (threshold * 0.82)).max(0.0001);

    par_rows(w, h, |y, row| {
        let y_norm = (y as f32 - center_y) / (h as f32 - 1.0).max(1.0);
        let profile = 0.62 + (0.38 * (-(y_norm * y_norm) * sigma_inv).exp());
        for (x, d) in row.iter_mut().enumerate() {
            let c = px[y * w + x];
            let (sr, sg, sb) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
            let mut flare = 0.0;
            for (k, i) in (-steps..=steps).enumerate() {
                let t = i as f32 / steps.max(1) as f32;
                let offset = t * max_offset;
                let sample = s.bilinear(x as f32 + offset, y as f32);
                let lum = luminance(sample) / 255.0;
                let bright = clamp01((lum - threshold) / bright_div);
                flare += bright * weights[k];
            }
            let gx = ((w as f32 - 1.0) - x as f32) + ((x as f32 - center_x) * (0.40 + (ghosting * 0.85)));
            let gl = luminance(s.bilinear(gx, y as f32)) / 255.0;
            let mut ghost = clamp01((gl - (threshold * 0.82)) / ghost_div);
            ghost *= intensity * ghosting * 0.55 * profile;
            let fs = flare * intensity * 0.12 * profile;
            let or = (fs * 1.0) + (ghost * ghost_r);
            let og = (fs * warm_g) + (ghost * ghost_g);
            let ob = (fs * warm_b) + (ghost * ghost_b);
            *d = [
                to_byte(screen_overlay(sr, or) * 255.0),
                to_byte(screen_overlay(sg, og) * 255.0),
                to_byte(screen_overlay(sb, ob) * 255.0),
                c[3],
            ];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Anime speed lines

fn anime_speed_lines(source: &RgbaImage, v: &Values) -> RgbaImage {
    let density = v.f32("density").clamp(10.0, 100.0) / 100.0;
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    let focus_radius = v.f32("focus_radius").clamp(0.0, 80.0) / 100.0;
    let contrast = v.f32("contrast").clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0001 {
        return source.clone();
    }
    const SEED: i32 = 9911;
    let (w, h) = (source.width() as usize, source.height() as usize);
    let px = skia_pixels(source);
    let center_x = (v.f32("center_x").clamp(0.0, 100.0) / 100.0) * (w as f32 - 1.0);
    let center_y = (v.f32("center_y").clamp(0.0, 100.0) / 100.0) * (h as f32 - 1.0);
    let min_dim = (w as f32).min(h as f32);
    let focus_px = min_dim * focus_radius;
    let feather_px = (min_dim * 0.22).max(8.0);
    let freq = 40.0 + (density * 180.0);
    let base_desat = 0.25 + (contrast * 0.45);

    par_rows(w, h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let c = px[y * w + x];
            let (mut r, mut g, mut b, a) = (c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32);
            let gray = (0.2126 * r) + (0.7152 * g) + (0.0722 * b);
            r = lerp(r, gray, base_desat);
            g = lerp(g, gray, base_desat);
            b = lerp(b, gray, base_desat);

            let dx = x as f32 - center_x;
            let dy = y as f32 - center_y;
            let dist = ((dx * dx) + (dy * dy)).sqrt();
            let radial = smooth_step(focus_px, focus_px + feather_px, dist);
            let theta = dy.atan2(dx);
            let band_phase = (dist * 0.018) + (hash01((dist * 0.12) as i32, (theta * 160.0) as i32, SEED) * 0.85);
            let stripe = 0.5 + (0.5 * ((theta * freq) + band_phase).sin());
            let bright_line = stripe.powf(36.0);
            let dark_line = (1.0 - stripe).powf(30.0);
            let line_mask = radial * strength;
            let bright_mix = bright_line * line_mask * 0.92;
            let dark_mix = dark_line * line_mask * 0.58;
            r = lerp(r, 255.0, bright_mix);
            g = lerp(g, 255.0, bright_mix);
            b = lerp(b, 255.0, bright_mix);
            r = lerp(r, 0.0, dark_mix);
            g = lerp(g, 0.0, dark_mix);
            b = lerp(b, 0.0, dark_mix);
            *d = [to_byte(r), to_byte(g), to_byte(b), to_byte(a)];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Art deco border

fn art_deco_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let border = clamp_i(v.int("border_size"), 20, 300);
    let spacing = v.f32("fan_spacing").clamp(30.0, 200.0);
    let rays = clamp_i(v.int("fan_rays"), 3, 12);
    let bg = v.color("bg_color");
    let accent = v.color("accent_color");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    // `new SKBitmap(w, h, source.ColorType, source.AlphaType)`.
    let mut canvas = new_canvas(nw as u32, nh as u32);
    canvas.clear(bg);
    let accent_fill = [accent[0], accent[1], accent[2], 40];
    let b = border as f32;
    let (fw, fh) = (nw as f32, nh as f32);
    let radius = b * 0.65;
    let stroke = |width: f32| Stroke { width, ..Default::default() };

    // `DrawFanRow` and `DrawFanColumn`: the rays from the centre, then the half circle's arc.
    let fan = |canvas: &mut sharex_render::sk_canvas::Canvas, cx: f32, cy: f32, angle0: f32, arc_start: f32| {
        let mut path = SkPath::new();
        for i in 0..=rays {
            let a = angle0 + PI * i as f32 / rays as f32;
            path.move_to(cx, cy);
            path.line_to(cx + a.cos() * radius, cy + a.sin() * radius);
        }
        path.add_arc(cx - radius, cy - radius, cx + radius, cy + radius, arc_start, 180.0);
        canvas.fill_path(&path, FillRule::Winding, accent_fill, true);
        canvas.stroke_path(&path, &stroke(1.5), accent, true);
    };
    for (cy, flip) in [(b * 0.5, false), (fh - b * 0.5, true)] {
        let mut cx = b;
        while cx <= fw - b {
            fan(&mut canvas, cx, cy, if flip { 0.0 } else { PI }, if flip { 0.0 } else { 180.0 });
            cx += spacing;
        }
    }
    for (cx, flip) in [(b * 0.5, false), (fw - b * 0.5, true)] {
        let mut cy = b;
        while cy <= fh - b {
            fan(&mut canvas, cx, cy, if flip { -PI / 2.0 } else { PI / 2.0 }, if flip { 270.0 } else { 90.0 });
            cy += spacing;
        }
    }

    canvas_stroke_rect(&mut canvas, 2.0, 2.0, fw - 4.0, fh - 4.0, 2.0, accent);
    canvas_stroke_rect(&mut canvas, 6.0, 6.0, fw - 12.0, fh - 12.0, 2.0, accent);
    canvas_stroke_rect(&mut canvas, b - 2.0, b - 2.0, sw as f32 + 4.0, sh as f32 + 4.0, 2.0, accent);
    if v.bool("inner_lines") {
        let thin = [accent[0], accent[1], accent[2], 100];
        let inset = b * 0.25;
        canvas_stroke_rect(&mut canvas, inset, inset, fw - inset * 2.0, fh - inset * 2.0, 1.0, thin);
        let inset2 = b * 0.75;
        canvas_stroke_rect(&mut canvas, inset2, inset2, fw - inset2 * 2.0, fh - inset2 * 2.0, 1.0, thin);
    }
    let size = b * 0.3;
    for (cx, cy) in [(4.0, 4.0), (fw - 4.0, 4.0), (4.0, fh - 4.0), (fw - 4.0, fh - 4.0)] {
        let mut path = SkPath::new();
        path.move_to(cx, cy - size);
        path.line_to(cx + size, cy);
        path.line_to(cx, cy + size);
        path.line_to(cx - size, cy);
        path.close();
        canvas.stroke_path(&path, &stroke(1.5), accent, true);
    }
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    from_canvas(&canvas)
}



// ---------------------------------------------------------------------------------------------------------------------
// ASCII art

const DEFAULT_CHARSET: &str = "@%#*+=-:. ";

/// A glyph's coverage, rasterized once at the sub-pixel offset every cell draws it at.
struct Glyph {
    mask: Option<tiny_skia::Mask>,
    /// The mask's top-left relative to the cell's top-left.
    dx: i32,
    dy: i32,
}

fn glyph(c: char, size: f32, baseline_offset: f32) -> Glyph {
    let t = text_path(&c.to_string(), "Consolas", size, false, false);
    let none = Glyph { mask: None, dx: 0, dy: 0 };
    let Some(path) = t.path else { return none };
    // DrawText(x0, y0 + baselineOffset): the outline's top-left is at (x0, y0 + baselineOffset - baseline).
    let oy = baseline_offset - t.baseline;
    let b = path.bounds();
    let mx = -(b.left().floor() as i32) + 1;
    let my = -((b.top() + oy).floor() as i32) + 1;
    let mw = (b.right().ceil() as i32 + mx + 2).max(1) as u32;
    let mh = ((b.bottom() + oy).ceil() as i32 + my + 2).max(1) as u32;
    let Some(mut mask) = tiny_skia::Mask::new(mw, mh) else { return none };
    mask.fill_path(&path, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::from_translate(mx as f32, my as f32 + oy));
    Glyph { mask: Some(mask), dx: -mx, dy: -my }
}

fn normalize_character_set(input: &str) -> Vec<char> {
    if input.is_empty() {
        return DEFAULT_CHARSET.chars().collect();
    }
    let mut chars: Vec<char> = Vec::with_capacity(input.len());
    for c in input.chars() {
        if !chars.contains(&c) {
            chars.push(c);
        }
    }
    if chars.len() == 1 {
        chars.push(' ');
    }
    chars
}

fn monochrome(dark_background: bool, luminance: f32, alpha: u8) -> Px {
    let v = if dark_background { to_byte((0.80 + (0.20 * luminance)) * 255.0) } else { to_byte((0.10 + (0.55 * (1.0 - luminance))) * 255.0) };
    [v, v, v, alpha]
}

fn apply(source: &RgbaImage, v: &Values) -> RgbaImage {
    let cell = clamp_i(v.int("cell_size"), 4, 24);
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    let charset = normalize_character_set(v.text("character_set"));
    let invert = v.bool("invert");
    let dark = v.bool("dark_background");
    let use_source = v.bool("use_source_color");

    let (width, height) = (source.width() as i32, source.height() as i32);
    let src = skia_pixels(source);
    let bg: Px = if dark { [12, 12, 12, 255] } else { [255, 255, 255, 255] };
    let mut out = vec![bg; src.len()];

    let size = cell as f32 * 1.02;
    let baseline_offset = cell as f32 * 0.90;
    // With the system's glyph masks, each cell's character is drawn as `canvas.DrawText` draws it; without them, a
    // glyph's outline is rasterized once and stamped.
    let font = FontSpec::new("Consolas", size, false, false);
    let mut text_canvas = text_backend().and_then(|_| {
        let mut p = Pixmap::new(width as u32, height as u32)?;
        p.fill(color(bg));
        Some(p)
    });
    let glyphs: Vec<Glyph> = if text_canvas.is_some() {
        Vec::new()
    } else {
        charset.iter().map(|&c| if c.is_whitespace() { Glyph { mask: None, dx: 0, dy: 0 } } else { glyph(c, size, baseline_offset) }).collect()
    };

    let columns = (width as f32 / cell as f32).ceil() as i32;
    let rows = (height as f32 / cell as f32).ceil() as i32;
    let n = charset.len() as i32;
    for row in 0..rows {
        let y0 = row * cell;
        let y1 = height.min(y0 + cell);
        for col in 0..columns {
            let x0 = col * cell;
            let x1 = width.min(x0 + cell);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            let (mut sr, mut sg, mut sb, mut sa) = (0f32, 0f32, 0f32, 0f32);
            let mut count = 0;
            for y in y0..y1 {
                let r = (y * width) as usize;
                for x in x0..x1 {
                    let c = src[r + x as usize];
                    sr += c[0] as f32;
                    sg += c[1] as f32;
                    sb += c[2] as f32;
                    sa += c[3] as f32;
                    count += 1;
                }
            }
            let inv = 1.0 / count as f32;
            let (ar, ag, ab) = (sr * inv, sg * inv, sb * inv);
            let aa = to_byte(sa * inv);

            let mut lum = ((0.2126 * ar) + (0.7152 * ag) + (0.0722 * ab)) / 255.0;
            lum = (((lum - 0.5) * contrast) + 0.5).clamp(0.0, 1.0);
            if invert {
                lum = 1.0 - lum;
            }
            let index = clamp_i(round_half_even(lum * (n - 1) as f32) as i32, 0, n - 1) as usize;
            if charset[index].is_whitespace() {
                continue;
            }
            let color = if use_source { [to_byte(ar), to_byte(ag), to_byte(ab), aa] } else { monochrome(dark, lum, aa) };
            if let Some(canvas) = &mut text_canvas {
                let mut utf8 = [0u8; 4];
                draw_text(&mut canvas.as_mut(), &font, charset[index].encode_utf8(&mut utf8), x0 as f32, y0 as f32 + baseline_offset, color, Transform::identity(), None);
                continue;
            }
            let g = &glyphs[index];
            let Some(mask) = &g.mask else { continue };
            composite(&mut out, width, height, mask, x0 + g.dx, y0 + g.dy, color);
        }
    }
    if let Some(canvas) = &text_canvas {
        return from_pixmap(canvas);
    }
    from_pixels(width as u32, height as u32, out)
}

/// Source-over of `color` through `mask` at (`ox`, `oy`) onto an opaque image.
fn composite(out: &mut [Px], width: i32, height: i32, mask: &tiny_skia::Mask, ox: i32, oy: i32, color: Px) {
    let (mw, mh) = (mask.width() as i32, mask.height() as i32);
    let data = mask.data();
    let a = color[3] as f32 / 255.0;
    for my in 0..mh {
        let y = oy + my;
        if y < 0 || y >= height {
            continue;
        }
        for mx in 0..mw {
            let x = ox + mx;
            if x < 0 || x >= width {
                continue;
            }
            let cov = data[(my * mw + mx) as usize];
            if cov == 0 {
                continue;
            }
            let k = cov as f32 / 255.0 * a;
            let d = &mut out[(y * width + x) as usize];
            for i in 0..3 {
                d[i] = to_byte(color[i] as f32 * k + d[i] as f32 * (1.0 - k));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Bevel

fn bevel_edge_weights(length: usize, size: i32, from_start: bool) -> Vec<f32> {
    (0..length)
        .map(|i| {
            let d = if from_start { i as i32 } else { (length - 1 - i) as i32 };
            if d < 0 || d >= size { 0.0 } else { 1.0 - smooth_step(0.0, size as f32, d as f32) }
        })
        .collect()
}

fn bevel_sample_alpha(px: &[Px], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let (right, bottom) = (w as i32 - 1, h as i32 - 1);
    let x = x.clamp(0.0, right as f32);
    let y = y.clamp(0.0, bottom as f32);
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = if x0 < right { x0 + 1 } else { right };
    let y1 = if y0 < bottom { y0 + 1 } else { bottom };
    let (tx, ty) = (x - x0 as f32, y - y0 as f32);
    let a = |xx: i32, yy: i32| px[yy as usize * w + xx as usize][3] as f32;
    let a0 = lerp(a(x0, y0), a(x1, y0), tx);
    let a1 = lerp(a(x0, y1), a(x1, y1), tx);
    lerp(a0, a1, ty) / 255.0
}

fn bevel(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = clamp_i(v.int("size"), 1, 40);
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    let hi = v.color("highlight_color");
    let sh = v.color("shadow_color");
    if strength <= 0.0 || size <= 0 || (hi[3] == 0 && sh[3] == 0) {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let px = skia_pixels(source);
    let transparent = px.iter().any(|p| p[3] != 255);
    let angle = v.f32("light_angle") * std::f32::consts::PI / 180.0;
    let (dir_x, dir_y) = (angle.cos(), angle.sin());
    let samples = clamp_i(size, 1, 12) as usize;
    let mut weight_sum = 0.0;
    let mut offsets = vec![0f32; samples];
    let mut weights = vec![0f32; samples];
    for i in 0..samples {
        let t = (i as f32 + 1.0) / samples as f32;
        offsets[i] = t * size as f32;
        weights[i] = 1.0 - (t * 0.72);
        weight_sum += weights[i];
    }
    let hi_alpha = hi[3] as f32 / 255.0;
    let sh_alpha = sh[3] as f32 / 255.0;
    let left_w = bevel_edge_weights(w, size, true);
    let right_w = bevel_edge_weights(w, size, false);
    let top_w = bevel_edge_weights(h, size, true);
    let bottom_w = bevel_edge_weights(h, size, false);
    let (mut off_x, mut off_y) = (vec![0i32; samples], vec![0i32; samples]);
    if transparent {
        for i in 0..samples {
            off_x[i] = round_half_even(dir_x * offsets[i]) as i32;
            off_y[i] = round_half_even(dir_y * offsets[i]) as i32;
        }
    }
    par_rows(w, h, |y, row| {
        let (tw, bw) = (top_w[y], bottom_w[y]);
        for (x, d) in row.iter_mut().enumerate() {
            let o = px[y * w + x];
            if o[3] == 0 {
                *d = o;
                continue;
            }
            let oa = o[3] as f32 / 255.0;
            let (lw, rw) = (left_w[x], right_w[x]);
            let bound_response = (lw * -dir_x) + (rw * dir_x) + (tw * -dir_y) + (bw * dir_y);
            let bound_presence = clamp01(lw.max(rw).max(tw.max(bw)) + ((lw + rw + tw + bw).min(1.0) * 0.35));
            let mut response = bound_response * 0.95;
            let mut edge = bound_presence;
            if transparent {
                let mut ar = 0.0;
                let mut ae = 0.0;
                for i in 0..samples {
                    let (dx, dy) = (off_x[i], off_y[i]);
                    let toward = bevel_sample_alpha(&px, w, h, (x as i32 + dx) as f32, (y as i32 + dy) as f32);
                    let away = bevel_sample_alpha(&px, w, h, (x as i32 - dx) as f32, (y as i32 - dy) as f32);
                    let delta = away - toward;
                    ar += delta * weights[i];
                    ae += delta.abs() * weights[i];
                }
                ar /= weight_sum;
                ae = clamp01((ae / weight_sum) * 1.45);
                response += ar * 1.25;
                edge = clamp01(edge.max(ae));
            }
            let hm = clamp01(response.max(0.0) * 1.55 * strength) * edge * hi_alpha * oa;
            let sm = clamp01((-response).max(0.0) * 1.55 * strength) * edge * sh_alpha * oa;
            let (mut r, mut g, mut b) = (o[0] as f32, o[1] as f32, o[2] as f32);
            if sm > 0.0 {
                r = lerp(r, sh[0] as f32, sm);
                g = lerp(g, sh[1] as f32, sm);
                b = lerp(b, sh[2] as f32, sm);
            }
            if hm > 0.0 {
                r = lerp(r, hi[0] as f32, hm);
                g = lerp(g, hi[1] as f32, hm);
                b = lerp(b, hi[2] as f32, hm);
            }
            let lift = (hm - sm) * 26.0 * strength;
            *d = [to_byte(r + lift), to_byte(g + lift), to_byte(b + lift), o[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Block glitch / Databending

fn block_glitch(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (width, height) = (source.width() as i32, source.height() as i32);
    let block_count = clamp_i(v.int("block_count"), 1, 240);
    let min_w = clamp_i(v.int("min_block_width"), 4, 400);
    let max_w = clamp_i(v.int("max_block_width"), min_w, 900);
    let min_h = clamp_i(v.int("min_block_height"), 2, 200);
    let max_h = clamp_i(v.int("max_block_height"), min_h, 500);
    let max_shift = clamp_i(v.int("max_displacement"), 0, 500);
    let channel_shift = clamp_i(v.int("channel_shift"), 0, 64);
    let noise = v.f32("noise_amount").clamp(0.0, 100.0) / 100.0;

    let src = skia_pixels(source);
    let mut dst = src.clone();
    let mut random = DotNetRandom::new(1945);
    for _ in 0..block_count {
        let bw = random.next_range(min_w, max_w + 1);
        let bh = random.next_range(min_h, max_h + 1);
        let x = random.next_range(0, (width - 1).max(1));
        let y = random.next_range(0, (height - 1).max(1));
        let right = width.min(x + bw);
        let bottom = height.min(y + bh);
        if right <= x || bottom <= y {
            continue;
        }
        let dx = random.next_range(-max_shift, max_shift + 1);
        let dy = random.next_range(-(max_shift / 6).max(1), ((max_shift / 6) + 1).max(2));
        let red_shift = random.next_range(-channel_shift, channel_shift + 1);
        let blue_shift = random.next_range(-channel_shift, channel_shift + 1);
        for py in y..bottom {
            for px in x..right {
                let sx = clamp_i(px + dx, 0, width - 1);
                let sy = clamp_i(py + dy, 0, height - 1);
                let sr = clamp_i(sx + red_shift, 0, width - 1);
                let sb = clamp_i(sx - blue_shift, 0, width - 1);
                let base = src[(sy * width + sx) as usize];
                let rc = src[(sy * width + sr) as usize];
                let bc = src[(sy * width + sb) as usize];
                let mut n = || if noise > 0.0 { (random.next_double() as f32 * 2.0 - 1.0) * noise * 48.0 } else { 0.0 };
                let (nr, ng, nb) = (n(), n(), n());
                dst[(py * width + px) as usize] = [to_byte(rc[0] as f32 + nr), to_byte(base[1] as f32 + ng), to_byte(bc[2] as f32 + nb), base[3]];
            }
        }
    }
    from_pixels(width as u32, height as u32, dst)
}

// ---------------------------------------------------------------------------------------------------------------------
// Blood splash

fn sample_droplet(x: f32, y: f32, cx: f32, cy: f32, radius: f32, seed: i32) -> f32 {
    let dx = x - cx;
    let dy = y - cy;
    let dist = ((dx * dx) + (dy * dy)).sqrt();
    let edge = hash01((cx * 0.25) as i32, (cy * 0.25) as i32, seed);
    let r = radius * (0.78 + (edge * 0.34));
    1.0 - smooth_step(r * 0.22, r, dist)
}

fn sample_splash_mask(x: i32, y: i32, cell: f32, radius: f32, density: f32, seed: i32) -> f32 {
    let cell_x = (x as f32 / cell).floor() as i32;
    let cell_y = (y as f32 / cell).floor() as i32;
    let (fx, fy) = (x as f32, y as f32);
    let mut strongest = 0f32;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let nx = cell_x + ox;
            let ny = cell_y + oy;
            if hash01(nx, ny, seed) > density {
                continue;
            }
            let cx = (nx as f32 + hash01(nx, ny, seed ^ 157)) * cell;
            let cy = (ny as f32 + hash01(nx, ny, seed ^ 389)) * cell;
            let local = radius * (0.48 + (hash01(nx, ny, seed ^ 701) * 0.92));
            strongest = strongest.max(sample_droplet(fx, fy, cx, cy, local, seed ^ 911));
            for i in 0..3 {
                let chance = hash01((nx * 17) + i, (ny * 19) - i, seed ^ 1237);
                if chance > 0.82 {
                    continue;
                }
                let angle = hash01((nx * 23) + i, (ny * 29) + i, seed ^ 1601) * TAU;
                let orbit = local * (0.32 + (hash01((nx * 31) + i, (ny * 37) + i, seed ^ 1907) * 1.12));
                let sat_x = cx + (angle.cos() * orbit);
                let sat_y = cy + (angle.sin() * orbit * (0.72 + (chance * 0.55)));
                let sat_r = local * (0.16 + (chance * 0.32));
                strongest = strongest.max(sample_droplet(fx, fy, sat_x, sat_y, sat_r, seed ^ (2401 + i)));
            }
        }
    }
    strongest
}

fn sample_droplet_field(x: i32, y: i32, cell: f32, radius: f32, density: f32, seed: i32) -> f32 {
    let cell_x = (x as f32 / cell).floor() as i32;
    let cell_y = (y as f32 / cell).floor() as i32;
    let mut strongest = 0f32;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let nx = cell_x + ox;
            let ny = cell_y + oy;
            if hash01(nx, ny, seed) > density {
                continue;
            }
            let cx = (nx as f32 + hash01(nx, ny, seed ^ 223)) * cell;
            let cy = (ny as f32 + hash01(nx, ny, seed ^ 521)) * cell;
            let local = radius * (0.65 + (hash01(nx, ny, seed ^ 883) * 0.9));
            strongest = strongest.max(sample_droplet(x as f32, y as f32, cx, cy, local, seed ^ 1291));
        }
    }
    strongest
}

#[allow(clippy::too_many_arguments)]
fn sample_drip_mask(x: i32, y: i32, height: i32, cell_w: f32, probability: f32, drip_length: f32, spread: f32, seed: i32) -> f32 {
    let column = (x as f32 / cell_w).floor() as i32;
    let (fx, fy) = (x as f32, y as f32);
    let mut strongest = 0f32;
    for c in column - 2..=column + 2 {
        if hash01(c, 0, seed) > probability {
            continue;
        }
        let base_x = (c as f32 + hash01(c, 1, seed ^ 191)) * cell_w;
        let start_y = hash01(c, 2, seed ^ 487) * height as f32 * 0.58;
        let length = (0.12 + (drip_length * 0.9)) * (0.36 + (hash01(c, 3, seed ^ 761) * 0.88)) * height as f32;
        let thickness = (1.15 + (spread * 3.8)) * (0.68 + (hash01(c, 4, seed ^ 1033) * 0.85));
        let dy = fy - start_y;
        if dy < 0.0 || dy > length {
            continue;
        }
        let sway = ((hash01(c, 5, seed ^ 1327) * 2.0) - 1.0) * spread * 5.5;
        let frequency = 0.012 + (hash01(c, 6, seed ^ 1607) * 0.035);
        let phase = hash01(c, 7, seed ^ 1931) * TAU;
        let lane_x = base_x + ((dy * frequency) + phase).sin() * sway + (dy * sway * 0.018);
        let dx = (fx - lane_x).abs();
        let line = 1.0 - smooth_step(thickness * 0.45, thickness, dx);
        if line <= 0.0 {
            continue;
        }
        let fade = 1.0 - smooth_step(0.0, length, dy);
        let drip = line * (0.48 + (0.52 * fade));
        let tip_y = start_y + length;
        let tdx = fx - lane_x;
        let tdy = fy - tip_y;
        let tip_dist = ((tdx * tdx) + ((tdy * tdy) * 0.52)).sqrt();
        let tip = 1.0 - smooth_step(thickness * 0.24, thickness * 1.75, tip_dist);
        let sdx = fx - base_x;
        let sdy = fy - start_y;
        let shoulder_dist = ((sdx * sdx) + ((sdy * sdy) * 0.7)).sqrt();
        let shoulder = 1.0 - smooth_step(thickness * 0.20, thickness * 1.9, shoulder_dist);
        strongest = strongest.max(drip.max((tip * 0.92).max(shoulder * 0.38)));
    }
    strongest
}

fn blood_splash(source: &RgbaImage, v: &Values, seed: i32) -> RgbaImage {
    let amount = v.f32("splash_amount").clamp(0.0, 100.0) / 100.0;
    let drip_length = v.f32("drip_length").clamp(0.0, 100.0) / 100.0;
    let spread = v.f32("spread").clamp(0.0, 100.0) / 100.0;
    let darkness = v.f32("darkness").clamp(0.0, 100.0) / 100.0;
    let wet_shine = v.f32("wet_shine").clamp(0.0, 100.0) / 100.0;
    if amount <= 0.0001 {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let splash_cell = 18.0 + ((1.0 - spread) * 20.0);
    let splash_radius = 5.5 + (spread * 15.5);
    let splash_density = 0.025 + (amount * 0.16);
    let spray_cell = 10.0 + ((1.0 - spread) * 10.0);
    let spray_radius = 0.85 + (spread * 2.5);
    let spray_density = 0.035 + (amount * 0.22);
    let drip_cell = 16.0 + ((1.0 - spread) * 18.0);
    let drip_probability = 0.08 + (amount * 0.26);
    let px = skia_pixels(source);
    par_rows(w, h, |y, row| {
        let yi = y as i32;
        for (x, d) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let c = px[y * w + x];
            let (mut r, mut g, mut b, a) = (c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32);
            let splash = sample_splash_mask(xi, yi, splash_cell, splash_radius, splash_density, seed ^ 991);
            let spray = sample_droplet_field(xi, yi, spray_cell, spray_radius, spray_density, seed ^ 2081);
            let drips = sample_drip_mask(xi, yi, h as i32, drip_cell, drip_probability, drip_length, spread, seed ^ 4201);
            let mist = hash01(xi, yi, seed ^ 6311).powf(24.0) * amount * (0.18 + (spread * 0.45));
            let mask = ((splash * 0.98) + (spray * 0.58) + (drips * 0.88) + (mist * 0.32)).clamp(0.0, 1.0) * (0.52 + (amount * 0.48));
            if mask > 0.0001 {
                let clot = (splash - 0.32).max(0.0) * (0.85 + (darkness * 0.35));
                let pooled = clot.max(drips * 0.28);
                let dark_mix = ((darkness * 0.72) + (pooled * 0.55)).clamp(0.0, 1.0);
                let tr = lerp(198.0, 78.0, dark_mix);
                let tg = lerp(24.0, 6.0, dark_mix);
                let tb = lerp(26.0, 10.0, dark_mix);
                let coverage = (mask + (splash * 0.12)).clamp(0.0, 1.0);
                r = lerp(r, tr, coverage);
                g = lerp(g, tg, coverage);
                b = lerp(b, tb, coverage);
                let absorb = ((pooled * 0.24) + (darkness * mask * 0.16)).clamp(0.0, 0.42);
                r *= 1.0 - (absorb * 0.18);
                g *= 1.0 - (absorb * 0.34);
                b *= 1.0 - (absorb * 0.38);
                if wet_shine > 0.0001 {
                    let shine_noise = hash01((x as f32 * 0.28) as i32, (y as f32 * 0.28) as i32, seed ^ 7607);
                    let shine_mask = smooth_step(0.76, 0.985, shine_noise) * smooth_step(0.22, 0.82, splash.max(drips));
                    let shine = shine_mask * wet_shine * (0.25 + (0.75 * splash.max(drips)));
                    if shine > 0.0001 {
                        r = lerp(r, 255.0, shine * 0.24);
                        g = lerp(g, 132.0, shine * 0.20);
                        b = lerp(b, 122.0, shine * 0.14);
                    }
                }
            }
            *d = [to_byte(r), to_byte(g), to_byte(b), to_byte(a)];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Bloom

fn bloom_channel(source: u8, bloom: u8, intensity: f32) -> u8 {
    let src = source as f32 / 255.0;
    let bloom = (bloom as f32 / 255.0) * intensity;
    let mut screened = 1.0 - ((1.0 - src) * (1.0 - bloom.clamp(0.0, 1.0)));
    if bloom > 1.0 {
        screened += (bloom - 1.0) * 0.40;
    }
    to_byte(screened * 255.0)
}

fn bloom(source: &RgbaImage, v: &Values) -> RgbaImage {
    let threshold = v.f32("threshold").clamp(0.0, 100.0) / 100.0;
    let soft_knee = v.f32("soft_knee").clamp(0.0, 100.0) / 100.0;
    let radius = v.f32("radius").clamp(1.0, 100.0);
    let intensity = v.f32("intensity").clamp(0.0, 200.0) / 100.0;
    if intensity <= 0.0 {
        return source.clone();
    }
    let half_knee = soft_knee * 0.5;
    let low = (threshold - half_knee).clamp(0.0, 1.0);
    let high = (threshold + half_knee).clamp(0.0, 1.0);
    let bright = map_pixels(source, |c| {
        let c = skia_px(c);
        let lum = luminance(c) / 255.0;
        let mask = if soft_knee > 0.0 { smooth_step(low, high, lum) } else if lum >= threshold { 1.0 } else { 0.0 };
        if mask <= 0.0 {
            return TRANSPARENT;
        }
        let gain = mask * (0.35 + (0.65 * lum));
        [to_byte(c[0] as f32 * gain), to_byte(c[1] as f32 * gain), to_byte(c[2] as f32 * gain), to_byte(c[3] as f32 * gain)]
    });
    // `new SKBitmap { Pixels = ... }` stores the bright pass premultiplied.
    let bright = from_pixmap(&to_pixmap(&bright));
    let blurred = blurred_clamp(&bright, radius);
    let src = Src::new(source);
    let bl = Src::new(&blurred);
    par_rows(src.w, src.h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let s = skia_px(src.at(x, y));
            let b = bl.at(x, y);
            *d = [bloom_channel(s[0], b[0], intensity), bloom_channel(s[1], b[1], intensity), bloom_channel(s[2], b[2], intensity), s[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Blueprint drawing

fn blueprint_drawing(source: &RgbaImage, v: &Values, seed: i32) -> RgbaImage {
    let line_strength = v.f32("line_strength").clamp(0.0, 100.0) / 100.0;
    let detail = v.f32("detail").clamp(0.0, 100.0) / 100.0;
    let grid = v.f32("grid_intensity").clamp(0.0, 100.0) / 100.0;
    let texture = v.f32("texture").clamp(0.0, 100.0) / 100.0;
    let glow = v.f32("glow").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (source.width() as usize, source.height() as usize);
    let (right, bottom) = (w - 1, h - 1);
    let center_x = right as f32 * 0.5;
    let center_y = bottom as f32 * 0.5;
    let inv_spacing = 1.0 / (10.0 + ((1.0 - detail) * 20.0));
    let px = skia_pixels(source);
    let lum: Vec<f32> = px.iter().map(|&c| luminance(c) / 255.0).collect();
    let fr = (right as f32).max(1.0);
    let fb = (bottom as f32).max(1.0);
    par_rows(w, h, |y, row| {
        let y_up = y.saturating_sub(1);
        let y_down = if y < bottom { y + 1 } else { bottom };
        for (x, d) in row.iter_mut().enumerate() {
            let x_left = x.saturating_sub(1);
            let x_right = if x < right { x + 1 } else { right };
            let i = y * w + x;
            let l = lum[i];
            let gx = (lum[y * w + x_right] - lum[y * w + x_left]).abs();
            let gy = (lum[y_down * w + x] - lum[y_up * w + x]).abs();
            let edge = ((gx + gy) * (1.7 + (line_strength * 2.4))).clamp(0.0, 1.0);
            let tonal = (1.0 - l).powf(0.65 + ((1.0 - detail) * 1.5)) * (0.2 + (detail * 0.35));
            let line_mask = ((edge * (0.72 + (line_strength * 0.75))) + tonal).clamp(0.0, 1.0);

            let nx = x as f32 / fr;
            let ny = y as f32 / fb;
            let dx = (x as f32 - center_x) / fr;
            let dy = (y as f32 - center_y) / fb;
            let dist = ((dx * dx) + (dy * dy)).sqrt();
            let vignette = 1.0 - smooth_step(0.35, 0.95, dist);
            let base = 0.42 + (0.38 * vignette);

            let gxl = ((x as f32 * inv_spacing) - round_half_even(x as f32 * inv_spacing)).abs();
            let gyl = ((y as f32 * inv_spacing) - round_half_even(y as f32 * inv_spacing)).abs();
            let grid_line = (1.0 - (gxl * 18.0)).max(1.0 - (gyl * 18.0)).clamp(0.0, 1.0) * grid * 0.45;

            let na = ((hash01((nx * 1024.0) as i32, (ny * 1024.0) as i32, seed) * 2.0) - 1.0) * texture;
            let nb = ((hash01((nx * 320.0) as i32, (ny * 320.0) as i32, seed ^ 431) * 2.0) - 1.0) * texture * 0.6;
            let paper = (na + nb) * 12.0;

            let br = 10.0 + (12.0 * base) + (16.0 * grid_line) + paper;
            let bg = 52.0 + (46.0 * base) + (28.0 * grid_line) + paper;
            let bb = 122.0 + (88.0 * base) + (46.0 * grid_line) + paper;
            let glow_mix = line_mask * (0.55 + (glow * 0.45));
            let mut r = lerp(br, 230.0, glow_mix);
            let mut g = lerp(bg, 242.0, glow_mix);
            let mut b = lerp(bb, 255.0, glow_mix);
            let cyan = line_mask * glow * 0.28;
            r = lerp(r, 136.0, cyan);
            g = lerp(g, 224.0, cyan);
            b = lerp(b, 255.0, cyan);
            *d = [to_byte(r), to_byte(g), to_byte(b), px[i][3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Brick wall border

fn brick_wall_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 3271;
    let border = clamp_i(v.int("border_size"), 10, 300);
    let mortar_t = v.f32("mortar_thickness").clamp(1.0, 20.0);
    let color_var = v.f32("color_variation").clamp(0.0, 100.0) / 100.0;
    let bevel = v.f32("bevel_strength").clamp(0.0, 100.0) / 100.0;
    let brick = v.color("brick_color");
    let mortar = v.color("mortar_color");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let brick_h = (border as f32 * 0.45).max(mortar_t * 2.0 + 4.0);
    let brick_w = brick_h * 2.4;
    let mortar_h = mortar_t / brick_h;
    let mortar_w = mortar_t / brick_w;

    let px = par_rows(nw as usize, nh as usize, |py, row| {
        let py = py as i32;
        let top = py < border;
        let bottom = py >= border + sh;
        for (px, d) in row.iter_mut().enumerate() {
            let px = px as i32;
            let left = px < border;
            let right = px >= border + sw;
            if !top && !bottom && !left && !right {
                continue;
            }
            let (lx, ly) = if top {
                (px as f32, py as f32)
            } else if bottom {
                ((nw - 1 - px) as f32, (nh - 1 - py) as f32)
            } else if left {
                (py as f32, px as f32)
            } else {
                ((nh - 1 - py) as f32, (nw - 1 - px) as f32)
            };
            let brow = (ly / brick_h) as i32;
            let row_frac = (ly % brick_h) / brick_h;
            let offset = if brow % 2 == 0 { 0.0 } else { brick_w * 0.5 };
            let col = ((lx + offset) / brick_w) as i32;
            let col_frac = ((lx + offset) % brick_w) / brick_w;
            if row_frac < mortar_h || col_frac < mortar_w {
                *d = mortar;
                continue;
            }
            let var1 = hash01(col, brow ^ (brow.wrapping_mul(31).wrapping_add(SEED)), SEED);
            let var2 = hash01(col ^ col.wrapping_mul(13), brow, SEED ^ 0x5A);
            let red_var = (var1 - 0.5) * color_var * 0.5;
            let green_var = (var2 - 0.5) * color_var * 0.25;
            let bevel_frac = (row_frac - mortar_h).min(1.0 - row_frac).min((col_frac - mortar_w).min(1.0 - col_frac));
            let bevel_shade = if bevel > 0.0 { (1.0 - smooth_step(0.0, 0.18, bevel_frac)) * bevel * 0.35 } else { 0.0 };
            let surface = hash01((lx * 2.0) as i32, (ly * 2.0) as i32, SEED ^ 0x99) * 0.08 - 0.04;
            let r = brick[0] as f32 / 255.0 + red_var + surface - bevel_shade;
            let g = brick[1] as f32 / 255.0 + green_var * 0.5 + surface * 0.4 - bevel_shade;
            let b = brick[2] as f32 / 255.0 - red_var * 0.2 - bevel_shade;
            *d = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), 255];
        }
    });
    let mut canvas = to_pixmap(&px);
    draw_bitmap(&mut canvas, source, border, border);
    if let Some(r) = tiny_skia::Rect::from_xywh(border as f32 - mortar_t * 0.5, border as f32 - mortar_t * 0.5, sw as f32 + mortar_t, sh as f32 + mortar_t) {
        let mut paint = paint(mortar);
        paint.anti_alias = false;
        let s = tiny_skia::Stroke { width: mortar_t, ..Default::default() };
        canvas.stroke_path(&PathBuilder::from_rect(r), &paint, &s, tiny_skia::Transform::identity(), None);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Cartoon sticker cutout

fn cartoon_sticker_cutout(source: &RgbaImage, v: &Values) -> RgbaImage {
    let levels = clamp_i(v.int("colorLevels"), 2, 20);
    let threshold = clamp_i(v.int("edgeThreshold"), 5, 120);
    let ink = v.f32("inkStrength").clamp(0.0, 100.0) / 100.0;
    let radius = clamp_i(v.int("stickerBorder"), 0, 10);
    let border_strength = v.f32("borderStrength").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (source.width() as usize, source.height() as usize);
    let (right, bottom) = (w as i32 - 1, h as i32 - 1);
    let step = 255.0 / (levels - 1) as f32;
    let quantize = |c: u8| to_byte(round_half_even(c as f32 / step) * step);
    let quantized: Vec<Px> = skia_pixels(source).iter().map(|c| [quantize(c[0]), quantize(c[1]), quantize(c[2]), c[3]]).collect();

    let edge_img = par_rows(w, h, |y, row| {
        let y_up = y.saturating_sub(1);
        let y_down = if (y as i32) < bottom { y + 1 } else { y };
        for (x, d) in row.iter_mut().enumerate() {
            let x_left = x.saturating_sub(1);
            let x_right = if (x as i32) < right { x + 1 } else { x };
            let l = quantized[y * w + x_left];
            let r = quantized[y * w + x_right];
            let u = quantized[y_up * w + x];
            let dn = quantized[y_down * w + x];
            let diff = |a: Px, b: Px| (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).sum::<i32>();
            let edge = (diff(r, l) + diff(dn, u)) / 6;
            let n = (edge - threshold) * 255 / (255 - threshold).max(1);
            let m = if n <= 0 { 0 } else { n.min(255) as u8 };
            *d = [m, 0, 0, 0];
        }
    });
    let edge_mask: Vec<u8> = edge_img.as_raw().chunks_exact(4).map(|p| p[0]).collect();

    let border_mask: Option<Vec<u8>> = (radius > 0 && border_strength > 0.001).then(|| {
        let r2 = radius * radius;
        let img = par_rows(w, h, |y, row| {
            for (x, d) in row.iter_mut().enumerate() {
                let mut max = 0u8;
                'search: for ky in -radius..=radius {
                    let sy = clamp_i(y as i32 + ky, 0, bottom) as usize;
                    for kx in -radius..=radius {
                        if kx * kx + ky * ky > r2 {
                            continue;
                        }
                        let sx = clamp_i(x as i32 + kx, 0, right) as usize;
                        let value = edge_mask[sy * w + sx];
                        if value > max {
                            max = value;
                            if max == 255 {
                                break 'search;
                            }
                        }
                    }
                }
                *d = [max, 0, 0, 0];
            }
        });
        img.as_raw().chunks_exact(4).map(|p| p[0]).collect()
    });

    par_rows(w, h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let base = quantized[i];
            let (mut r, mut g, mut b) = (base[0] as f32, base[1] as f32, base[2] as f32);
            let edge = edge_mask[i] as f32 / 255.0;
            let ink_mix = edge * ink;
            if let Some(bm) = &border_mask {
                let border = bm[i] as f32 / 255.0;
                let mix = (border - (edge * 0.65)).max(0.0) * border_strength;
                if mix > 0.001 {
                    r = lerp(r, 255.0, mix);
                    g = lerp(g, 255.0, mix);
                    b = lerp(b, 255.0, mix);
                }
            }
            if ink_mix > 0.001 {
                r = lerp(r, 0.0, ink_mix);
                g = lerp(g, 0.0, ink_mix);
                b = lerp(b, 0.0, ink_mix);
            }
            *d = [to_byte(r), to_byte(g), to_byte(b), base[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Celtic knot border

fn celtic_knot_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let border = clamp_i(v.int("border_size"), 16, 200);
    let strand_frac = v.f32("strand_width").clamp(10.0, 80.0) / 100.0;
    let knot = v.color("knot_color");
    let bg = v.color("bg_color");
    let outline = v.bool("outline_strands");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    let b = border as f32;
    let (fw, fh, fsh) = (nw as f32, nh as f32, sh as f32);
    let rect = |x: f32, y: f32, w: f32, h: f32| {
        let mut p = SkPath::new();
        p.add_rect(x, y, x + w, y + h, 0);
        p
    };
    for (x, y, w, h) in [(0.0, 0.0, fw, b), (0.0, fh - b, fw, b), (0.0, b, b, fsh), (fw - b, b, b, fsh)] {
        canvas.fill_path(&rect(x, y, w, h), FillRule::Winding, bg, false);
    }
    let strand_w = b * strand_frac;
    // DarkenColor: (byte)(int)(c * 0.7), truncated.
    let dark = |c: u8| (c as f32 * (1.0 - 0.3)) as i32 as u8;
    let outline_color = [dark(bg[0]), dark(bg[1]), dark(bg[2]), bg[3]];
    let cell = b * 1.2;
    let bands = [(0.0, 0.0, fw, b, true), (0.0, fh - b, fw, b, true), (0.0, b, b, fsh, false), (fw - b, b, b, fsh, false)];
    for (rx, ry, rw, rh, horizontal) in bands {
        canvas.save();
        canvas.clip_path(&rect(rx, ry, rw, rh), FillRule::Winding);
        let primary = if horizontal { rw } else { rh };
        let mid = if horizontal { ry + rh * 0.5 } else { rx + rw * 0.5 };
        let amplitude = if horizontal { rh * 0.25 } else { rw * 0.25 };
        let cells = 2.max((primary / cell) as i32 + 1);
        for strand in 0..2 {
            let phase = strand as f32 * PI;
            let segments = cells * 8;
            let seg_len = primary / segments as f32;
            let mut path = SkPath::new();
            for s in 0..=segments {
                let along = s as f32 * seg_len;
                let angle = (along / cell) * PI * 2.0 + phase;
                let wave = angle.sin() * amplitude;
                let (px, py) = if horizontal { (rx + along, mid + wave) } else { (mid + wave, ry + along) };
                if s == 0 {
                    path.move_to(px, py);
                } else {
                    path.line_to(px, py);
                }
            }
            if outline {
                canvas.stroke_path(&path, &round_stroke(strand_w + 3.0), outline_color, true);
            }
            canvas.stroke_path(&path, &round_stroke(strand_w), knot, true);
        }
        canvas.restore();
    }
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    if v.bool("inner_line") {
        canvas_stroke_rect(&mut canvas, b - 1.25, b - 1.25, sw as f32 + 2.5, fsh + 2.5, 2.5, knot);
    }
    canvas_stroke_rect(&mut canvas, 1.0, 1.0, fw - 2.0, fh - 2.0, 2.0, knot);
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Chain link border

fn chain_link_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let border = clamp_i(v.int("border_size"), 16, 250);
    let cell = v.f32("cell_size").clamp(8.0, 60.0);
    let wire_w = v.f32("wire_width").clamp(1.0, 8.0);
    let wire = v.color("wire_color");
    let highlight = v.bool("highlight");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    // `new SKBitmap(w, h, source.ColorType, source.AlphaType)`.
    let mut canvas = new_canvas(nw as u32, nh as u32);
    canvas.clear(v.color("bg_color"));
    let half = cell * 0.5;
    let light = |c: u8| to_byte(c as f32 + (255 - c) as f32 * 0.4);
    let dark = |c: u8| to_byte(c as f32 * (1.0 - 0.3));
    let hl_color = [light(wire[0]), light(wire[1]), light(wire[2]), wire[3]];
    let wire_stroke = Stroke { width: wire_w, line_cap: LineCap::Round, ..Default::default() };
    let hl_stroke = Stroke { width: wire_w * 0.5, line_cap: LineCap::Round, ..Default::default() };
    let b = border as f32;
    let bands = [
        (0.0, 0.0, nw as f32, b),
        (0.0, b + sh as f32, nw as f32, b),
        (0.0, b, b, sh as f32),
        (b + sw as f32, b, b, sh as f32),
    ];
    for (bx, by, bw, bh) in bands {
        canvas.save();
        let mut band = SkPath::new();
        band.add_rect(bx, by, bx + bw, by + bh, 0);
        canvas.clip_path(&band, FillRule::Winding);
        let (start_x, start_y) = (bx - cell * 2.0, by - cell * 2.0);
        let (end_x, end_y) = (bx + bw + cell * 2.0, by + bh + cell * 2.0);
        let mut y = start_y;
        while y <= end_y {
            let mut x = start_x;
            while x <= end_x {
                let mut path = SkPath::new();
                path.move_to(x, y - half);
                path.line_to(x + half, y);
                path.line_to(x, y + half);
                path.line_to(x - half, y);
                path.line_to(x, y - half);
                canvas.stroke_path(&path, &wire_stroke, wire, true);
                if highlight {
                    let mut path = SkPath::new();
                    path.move_to(x - half, y);
                    path.line_to(x, y - half);
                    path.line_to(x + half, y);
                    canvas.stroke_path(&path, &hl_stroke, hl_color, true);
                }
                x += cell;
            }
            y += cell;
        }
        canvas.restore();
    }
    canvas_stroke_rect(&mut canvas, b - 1.0, b - 1.0, sw as f32 + 2.0, sh as f32 + 2.0, wire_w * 1.5, [dark(wire[0]), dark(wire[1]), dark(wire[2]), wire[3]]);
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Chalk Drawing

fn chalk_drawing(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (source.width() as usize, source.height() as usize);
    let detail = v.f32("detail").clamp(0.0, 100.0) / 100.0;
    let roughness = v.f32("roughness").clamp(0.0, 100.0) / 100.0;
    let px = skia_pixels(source);
    let lum: Vec<f32> = px.iter().map(|c| (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32) / 255.0).collect();

    let mut edges = vec![0f32; w * h];
    let mut max_edge = 0f32;
    for y in 1..h.saturating_sub(1) {
        let row = y * w;
        for x in 1..w - 1 {
            let l = |xx: usize, yy: usize| lum[yy * w + xx];
            let gx = -l(x - 1, y - 1) + l(x + 1, y - 1) - 2.0 * l(x - 1, y) + 2.0 * l(x + 1, y) - l(x - 1, y + 1) + l(x + 1, y + 1);
            let gy = -l(x - 1, y - 1) - 2.0 * l(x, y - 1) - l(x + 1, y - 1) + l(x - 1, y + 1) + 2.0 * l(x, y + 1) + l(x + 1, y + 1);
            let m = (gx * gx + gy * gy).sqrt();
            edges[row + x] = m;
            if m > max_edge {
                max_edge = m;
            }
        }
    }
    if max_edge > 0.0 {
        let inv = 1.0 / max_edge;
        for e in &mut edges {
            *e *= inv;
        }
    }
    let mut rng: i32 = 12345;
    let noise: Vec<f32> = (0..w * h)
        .map(|_| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            (rng & 0x7FFF_FFFF) as f32 / i32::MAX as f32
        })
        .collect();

    let (board, chalk) = (v.color("board_color"), v.color("chalk_color"));
    let f = |c: u8| c as f32 / 255.0;
    let edge_weight = 0.3 + detail * 0.7;
    let lum_weight = 1.0 - edge_weight * 0.5;
    par_rows(w, h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let l = lum[i];
            let mut k = (edges[i] * edge_weight + l * lum_weight).clamp(0.0, 1.0);
            k *= 1.0 - roughness * (1.0 - noise[i]) * 0.6;
            k *= l.powf(0.5);
            k = k.clamp(0.0, 1.0);
            let ch = |c: usize| {
                let (b, c) = (f(board[c]), f(chalk[c]));
                round_half_even((b + (c - b) * k).clamp(0.0, 1.0) * 255.0) as u8
            };
            *d = [ch(0), ch(1), ch(2), px[i][3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Chromatic aberration

fn chromatic_aberration(source: &RgbaImage, v: &Values) -> RgbaImage {
    let amount = v.f32("amount").clamp(0.0, 40.0);
    let edge_start = v.f32("edgeStart").clamp(0.0, 0.95);
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    if amount <= 0.0 || strength <= 0.0 {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let px = skia_pixels(source);
    let s = src_of(&px, w, h);
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let inv_cx = if cx > 0.0 { 1.0 / cx } else { 0.0 };
    let inv_cy = if cy > 0.0 { 1.0 / cy } else { 0.0 };
    par_rows(w, h, |y, row| {
        let dyn_ = (y as f32 - cy) * inv_cy;
        for (x, d) in row.iter_mut().enumerate() {
            let o = px[y * w + x];
            let dxn = (x as f32 - cx) * inv_cx;
            let dist = ((dxn * dxn) + (dyn_ * dyn_)).sqrt() * INV_SQRT2;
            let radial = smooth_step(edge_start, 1.0, dist);
            if radial <= 0.0 {
                *d = o;
                continue;
            }
            let len = ((dxn * dxn) + (dyn_ * dyn_)).sqrt();
            let dir_x = if len > 0.0001 { dxn / len } else { 0.0 };
            let dir_y = if len > 0.0001 { dyn_ / len } else { 0.0 };
            let mix = strength * radial;
            if mix <= 0.0001 {
                *d = o;
                continue;
            }
            let shift = amount * radial;
            let sr = s.bilinear(x as f32 + (dir_x * shift), y as f32 + (dir_y * shift));
            let sb = s.bilinear(x as f32 - (dir_x * shift), y as f32 - (dir_y * shift));
            let split = smooth_step(0.01, 0.30, (luminance01(sr) - luminance01(sb)).abs());
            let boost = mix * (0.85 + (1.35 * split));
            let f = |c: u8| c as f32;
            let red = lerp(f(o[0]), f(sr[0]), mix) + ((sr[0] as i32 - o[0] as i32) as f32 * boost);
            let green = lerp(f(o[1]), (sr[1] as i32 + o[1] as i32 + sb[1] as i32) as f32 / 3.0, mix * 0.06);
            let blue = lerp(f(o[2]), f(sb[2]), mix) + ((sb[2] as i32 - o[2] as i32) as f32 * boost);
            let alpha = lerp(f(o[3]), (sr[3] as i32 + o[3] as i32 + sb[3] as i32) as f32 / 3.0, mix);
            *d = [to_byte(red), to_byte(green), to_byte(blue), to_byte(alpha)];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Chrome metallic border

const CHROME_STOPS: [(f32, f32); 9] =
    [(0.00, 0.15), (0.10, 0.80), (0.22, 0.48), (0.38, 0.12), (0.52, 0.72), (0.68, 0.90), (0.80, 0.55), (0.90, 0.22), (1.00, 0.35)];

fn chrome_gradient(t: f32, reflectivity: f32) -> f32 {
    for i in 1..CHROME_STOPS.len() {
        let (p0, v0) = CHROME_STOPS[i - 1];
        let (p1, v1) = CHROME_STOPS[i];
        if t <= p1 {
            let local = (t - p0) / (p1 - p0);
            return lerp(0.5, lerp(v0, v1, local), reflectivity);
        }
    }
    0.5
}

fn chrome_metallic_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let border = clamp_i(v.int("border_size"), 4, 300);
    let reflectivity = v.f32("reflectivity").clamp(0.0, 100.0) / 100.0;
    let bevel = v.f32("bevel_strength").clamp(0.0, 100.0) / 100.0;
    let tint = v.color("tint_color");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let (tr, tg, tb) = (tint[0] as f32 / 200.0, tint[1] as f32 / 200.0, tint[2] as f32 / 200.0);
    let b = border as f32;
    let (inner_r, inner_b) = ((border + sw) as f32, (border + sh) as f32);
    let px = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let top = y < border;
        let bottom = y >= border + sh;
        for (x, d) in row.iter_mut().enumerate() {
            let x = x as i32;
            let left = x < border;
            let right = x >= border + sw;
            if !top && !bottom && !left && !right {
                continue;
            }
            let (fx, fy) = (x as f32, y as f32);
            let cx = fx.clamp(b, inner_r - 1.0);
            let cy = fy.clamp(b, inner_b - 1.0);
            let cross = (((fx - cx) * (fx - cx) + (fy - cy) * (fy - cy)).sqrt() / b).clamp(0.0, 1.0);
            let mut value = chrome_gradient(cross, reflectivity);
            let in_x = x >= border && x < border + sw;
            let in_y = y >= border && y < border + sh;
            let side = if top && in_x {
                bevel * 0.5
            } else if bottom && in_x {
                bevel * -0.4
            } else if left && in_y {
                bevel * 0.2
            } else if right && in_y {
                bevel * -0.2
            } else {
                0.0
            };
            value = (value + side * 0.12).clamp(0.0, 1.0);
            let brightness = value * 255.0;
            *d = [to_byte(brightness * tr), to_byte(brightness * tg), to_byte(brightness * tb), 255];
        }
    });
    // `new SKBitmap(w, h, source.ColorType, source.AlphaType) { Pixels = ... }`: opaque or transparent pixels, which
    // premultiplying leaves as they are.
    let mut canvas = new_canvas(nw as u32, nh as u32);
    canvas.pixels_mut().copy_from_slice(&skia_pixels(&px));
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    // `DrawRect` with a miter-joined stroke: `SkScan::AntiFrameRect`.
    if v.bool("inner_line") {
        canvas_stroke_rect(&mut canvas, b - 0.5, b - 0.5, sw as f32 + 1.0, sh as f32 + 1.0, 1.0, [40, 40, 45, 255]);
    }
    if v.bool("outer_line") {
        canvas_stroke_rect(&mut canvas, 0.75, 0.75, nw as f32 - 1.5, nh as f32 - 1.5, 1.5, [20, 20, 22, 255]);
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Circuit board border

/// A stroke drawn on a canvas with `SKMaskFilter.CreateBlur(Normal, sigma)`: the outline's coverage, blurred, then
/// `color` drawn through it (`blitMask`) inside the canvas's clip.
fn canvas_blurred_stroke(canvas: &mut sharex_render::sk_canvas::Canvas, path: &tiny_skia::Path, stroke: &tiny_skia::Stroke, sigma: f32, color: Px) {
    let Some(outline) = path.stroke(stroke, 1.0) else { return };
    let reach = blur_reach(sigma) as i32 + 1;
    let b = outline.bounds();
    let (mx0, my0) = (b.left().floor() as i32 - reach, b.top().floor() as i32 - reach);
    let (mw, mh) = ((b.right().ceil() as i32 + reach - mx0).max(1) as u32, (b.bottom().ceil() as i32 + reach - my0).max(1) as u32);
    let sk = sharex_render::sk_path::SkPath::from_path(&outline).translated(-mx0 as f32, -my0 as f32);
    let mut mask = sharex_render::scan::fill_sk_path_mask(&sk, FillRule::Winding, false, true, mw, mh);
    blur_alpha(&mut mask, mw as usize, mh as usize, sigma, sigma);
    canvas.fill_mask(mx0, my0, mw, &mask, color);
}

fn line(x1: f32, y1: f32, x2: f32, y2: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(x1, y1);
    pb.line_to(x2, y2);
    pb.finish()
}

fn circuit_board_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    const SEED: i32 = 8157;
    let border = clamp_i(v.int("border_size"), 20, 300);
    let density = v.f32("trace_density").clamp(10.0, 100.0) / 100.0;
    let board = v.color("board_color");
    let trace = v.color("trace_color");
    let glow = v.bool("glow");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    let b = border as f32;
    let (fw, fh, fsh) = (nw as f32, nh as f32, sh as f32);
    for (x, y, w, h) in [(0.0, 0.0, fw, b), (0.0, fh - b, fw, b), (0.0, b, b, fsh), (fw - b, b, b, fsh)] {
        let mut r = SkPath::new();
        r.add_rect(x, y, x + w, y + h, 0);
        canvas.fill_path(&r, FillRule::Winding, board, false);
    }
    let trace_w = (b * 0.045).max(1.5);
    let pad_r = trace_w * 1.8;
    let grid_step = (b * 0.22).max(6.0) as i32;
    let glow_color = [trace[0], trace[1], trace[2], 45];
    let glow_stroke = tiny_skia::Stroke { width: trace_w * 3.5, ..Default::default() };
    let trace_stroke = round_stroke(trace_w);
    let bands = [
        (0.0, 0.0, fw, b, true, SEED ^ 0x1A),
        (0.0, fh - b, fw, b, true, SEED ^ 0x2B),
        (0.0, b, b, fsh, false, SEED ^ 0x3C),
        (fw - b, b, b, fsh, false, SEED ^ 0x4D),
    ];
    let sk_line = |x1: f32, y1: f32, x2: f32, y2: f32| {
        let mut p = SkPath::new();
        p.move_to(x1, y1);
        p.line_to(x2, y2);
        p
    };
    let circle = |canvas: &mut sharex_render::sk_canvas::Canvas, x: f32, y: f32, r: f32, c: Px| {
        let mut p = SkPath::new();
        p.add_circle(x, y, r);
        canvas.fill_path(&p, FillRule::Winding, c, true);
    };
    for (rx, ry, rw, rh, horizontal, seed) in bands {
        canvas.save();
        let mut band = SkPath::new();
        band.add_rect(rx, ry, rx + rw, ry + rh, 0);
        canvas.clip_path(&band, FillRule::Winding);
        let primary = if horizontal { rw } else { rh };
        let cross_len = if horizontal { rh } else { rw };
        let num = (primary / grid_step as f32 * density) as i32 + 1;
        for i in 0..num {
            let h1 = hash01(i, seed, seed ^ 0x7F);
            let h2 = hash01(i, seed ^ 0x13, seed);
            let h3 = hash01(i, seed ^ 0x31, seed ^ 0x55);
            let along = h1 * primary;
            let across = h2 * cross_len * 0.85 + cross_len * 0.05;
            let t_len = (0.15 + h3 * 0.65) * primary * 0.5;
            let t_end = (along + t_len).min(primary - 1.0);
            let (x1, y1, x2, y2) = if horizontal { (rx + along, ry + across, rx + t_end, ry + across) } else { (rx + across, ry + along, rx + across, ry + t_end) };
            if glow {
                if let Some(path) = line(x1, y1, x2, y2) {
                    canvas_blurred_stroke(&mut canvas, &path, &glow_stroke, trace_w * 1.5, glow_color);
                }
            }
            canvas.stroke_path(&sk_line(x1, y1, x2, y2), &trace_stroke, trace, true);
            circle(&mut canvas, x1, y1, pad_r, trace);
            let via_r = pad_r * 0.85;
            circle(&mut canvas, x2, y2, via_r * 1.5, trace);
            circle(&mut canvas, x2, y2, via_r * 0.65, board);
            let h4 = hash01(i, seed ^ 0x9A, seed ^ 0xCF);
            if h4 < 0.4 && t_len > grid_step as f32 * 1.5 {
                let elbow_at = along + t_len * 0.5;
                let elbow_cross = across + (if h4 < 0.2 { -1.0 } else { 1.0 }) * grid_step as f32 * (0.5 + h3 * 0.8);
                let (ex, ey, ex2, ey2) = if horizontal {
                    (rx + elbow_at, ry + across, rx + elbow_at, ry + elbow_cross)
                } else {
                    (rx + across, ry + elbow_at, rx + elbow_cross, ry + elbow_at)
                };
                canvas.stroke_path(&sk_line(ex, ey, ex2, ey2), &trace_stroke, trace, true);
                circle(&mut canvas, ex2, ey2, pad_r * 0.9, trace);
            }
        }
        canvas.restore();
    }
    draw_bitmap_mut(&mut canvas_pixmap(&mut canvas), source, border, border);
    if v.bool("inner_line") {
        canvas_stroke_rect(&mut canvas, b - trace_w * 0.4, b - trace_w * 0.4, sw as f32 + trace_w * 0.8, fsh + trace_w * 0.8, trace_w * 0.8, [trace[0], trace[1], trace[2], 200]);
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Claymation texture

fn claymation_texture(source: &RgbaImage, v: &Values, seed: i32) -> RgbaImage {
    let chunk = clamp_i(v.int("chunkSize"), 3, 18);
    let smoothness = v.f32("smoothness").clamp(0.0, 100.0) / 100.0;
    let relief = v.f32("relief").clamp(0.0, 100.0) / 100.0;
    let saturation = v.f32("saturation").clamp(-100.0, 100.0) / 100.0;
    let grain = v.f32("textureGrain").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (source.width() as usize, source.height() as usize);
    let (right, bottom) = (w as i32 - 1, h as i32 - 1);
    let blur_radius = clamp_i(chunk / 4, 1, 4);
    let smooth_mix = smoothness * 0.9;
    let sat_factor = 1.0 + saturation;
    let cell = chunk as f32 * 1.85;
    let levels = clamp_i(20 - chunk, 5, 18);
    let step = 255.0 / (levels - 1) as f32;
    let quantize = |v: f32| round_half_even(v / step) * step;
    let px = skia_pixels(source);
    par_rows(w, h, |y, row| {
        let yi = y as i32;
        let y_up = (yi - blur_radius).max(0) as usize;
        let y_down = (yi + blur_radius).min(bottom) as usize;
        for (x, d) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let x_left = (xi - blur_radius).max(0) as usize;
            let x_right = (xi + blur_radius).min(right) as usize;
            let c = px[y * w + x];
            let n = px[y_up * w + x];
            let s = px[y_down * w + x];
            let we = px[y * w + x_left];
            let e = px[y * w + x_right];
            let nw = px[y_up * w + x_left];
            let se = px[y_down * w + x_right];
            let avg = |i: usize| {
                ((c[i] as f32 * 3.0) + (n[i] as f32 * 1.5) + (s[i] as f32 * 1.5) + (we[i] as f32 * 1.5) + (e[i] as f32 * 1.5) + nw[i] as f32 + se[i] as f32) / 10.0
            };
            let mut r = quantize(lerp(c[0] as f32, avg(0), smooth_mix));
            let mut g = quantize(lerp(c[1] as f32, avg(1), smooth_mix));
            let mut b = quantize(lerp(c[2] as f32, avg(2), smooth_mix));

            let fx = x as f32 / cell;
            let fy = y as f32 / cell;
            let cx = fx.floor() as i32;
            let cy = fy.floor() as i32;
            let (tx, ty) = (fx - cx as f32, fy - cy as f32);
            let n00 = hash01(cx, cy, seed);
            let n10 = hash01(cx + 1, cy, seed);
            let n01 = hash01(cx, cy + 1, seed);
            let n11 = hash01(cx + 1, cy + 1, seed);
            let coarse = lerp(lerp(n00, n10, tx), lerp(n01, n11, tx), ty);
            let ridge_a = (((x as f32 + (coarse * 13.0)) / cell) * std::f32::consts::PI * 2.0).sin();
            let ridge_b = (((y as f32 - (coarse * 11.0)) / cell) * std::f32::consts::PI * 2.0).cos();
            let ridge = ridge_a * ridge_b;
            let fine = ((hash01(xi, yi, seed ^ 919) * 2.0) - 1.0) * grain;
            let relief_offset = (((coarse - 0.5) * 2.0) + (ridge * 0.65)) * relief * 23.0;
            let offset = relief_offset + fine * (4.0 + (relief * 7.0));
            r += offset + (relief * 2.0);
            g += offset;
            b += offset - (relief * 2.5);
            let gray = (0.2126 * r) + (0.7152 * g) + (0.0722 * b);
            r = gray + ((r - gray) * sat_factor);
            g = gray + ((g - gray) * sat_factor);
            b = gray + ((b - gray) * sat_factor);
            *d = [to_byte(r), to_byte(g), to_byte(b), c[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Clouds

#[derive(Default)]
struct Cloud {
    field: f32,
    light: f32,
    shadow: f32,
}

fn accumulate_puff(x: f32, y: f32, cx: f32, cy: f32, radius: f32, c: &mut Cloud) {
    let nx = (x - cx) / (radius * 1.18);
    let dy = y - cy;
    let ny = if dy < 0.0 { dy / (radius * 0.96) } else { dy / (radius * 0.70) };
    let dist = ((nx * nx) + (ny * ny)).sqrt();
    if dist >= 1.0 {
        return;
    }
    let puff = 1.0 - smooth_step(0.10, 1.0, dist);
    let local_light = clamp01(0.72 - (nx * 0.34) - (ny * 0.58));
    let underside = clamp01((ny * 0.90) + 0.12);
    c.field = 1.0 - ((1.0 - c.field) * (1.0 - puff));
    c.light = c.light.max(puff * local_light);
    c.shadow = c.shadow.max(puff * (1.0 - local_light) * underside);
}

fn sample_cloud_layer(x: f32, y: f32, cell: f32, spawn_threshold: f32, seed: i32) -> Cloud {
    let mut c = Cloud::default();
    let cell_x = (x / cell).floor() as i32;
    let cell_y = (y / cell).floor() as i32;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let nx = cell_x.wrapping_add(ox);
            let ny = cell_y.wrapping_add(oy);
            if hash01(nx, ny, seed) < spawn_threshold {
                continue;
            }
            let cx = (nx as f32 + 0.18 + (hash01(nx, ny, seed ^ 0x0713) * 0.64)) * cell;
            let cy = (ny as f32 + 0.22 + (hash01(nx, ny, seed ^ 0x1731) * 0.52)) * cell;
            let radius = cell * (0.28 + (hash01(nx, ny, seed ^ 0x2A51) * 0.20));
            accumulate_puff(x, y, cx, cy, radius, &mut c);
            if hash01(nx, ny, seed ^ 0x3C17) > 0.32 {
                let angle = hash01(nx, ny, seed ^ 0x49D3) * (std::f32::consts::PI * 2.0);
                let offset = radius * (0.35 + (hash01(nx, ny, seed ^ 0x5123) * 0.40));
                let sat_r = radius * (0.42 + (hash01(nx, ny, seed ^ 0x6891) * 0.28));
                let sx = cx + (angle.cos() * offset);
                let sy = cy + (angle.sin() * offset * 0.72);
                accumulate_puff(x, y, sx, sy, sat_r, &mut c);
            }
        }
    }
    c
}

fn sample_billow(x: f32, y: f32, octaves: i32, lacunarity: f32, gain: f32, seed: i32) -> f32 {
    1.0 - ((fractal_noise(x, y, octaves, lacunarity, gain, seed) * 2.0) - 1.0).abs()
}

fn clouds(source: &RgbaImage, v: &Values) -> RgbaImage {
    let coverage = v.f32("coverage").clamp(0.0, 100.0) / 100.0;
    let scale = v.f32("scale").clamp(0.0, 100.0) / 100.0;
    let height_bias = v.f32("heightBias").clamp(0.0, 100.0) / 100.0;
    let softness = v.f32("softness").clamp(0.0, 100.0) / 100.0;
    let sunlight = v.f32("sunlight").clamp(0.0, 100.0) / 100.0;
    if coverage <= 0.0001 {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let px = skia_pixels(source);
    let cell = 36.0 + (scale * 140.0);
    let detail_cell = (cell * 0.52).max(18.0);
    let warp_freq = 0.0045 + ((1.0 - scale) * 0.012);
    let warp_amount = 10.0 + (scale * 40.0);
    let erosion_freq = 0.010 + ((1.0 - scale) * 0.020);
    let spawn = 0.82 - (coverage * 0.45);
    let inv_w = if w > 1 { 1.0 / (w as f32 - 1.0) } else { 0.0 };
    let inv_h = if h > 1 { 1.0 / (h as f32 - 1.0) } else { 0.0 };
    par_rows(w, h, |y, row| {
        let fy = y as f32;
        let vv = fy * inv_h;
        let band_start = 0.20 + (height_bias * 0.55);
        let vertical = 1.0 - smooth_step(band_start, 1.0, vv);
        for (x, d) in row.iter_mut().enumerate() {
            let src = px[y * w + x];
            let (sr, sg, sb) = (src[0] as f32 / 255.0, src[1] as f32 / 255.0, src[2] as f32 / 255.0);
            let fx = x as f32;
            let u = fx * inv_w;
            let warp_x = ((fractal_noise((fx * warp_freq) + 4.7, (fy * warp_freq * 0.92) - 2.1, 3, 2.02, 0.56, 1411) * 2.0) - 1.0) * warp_amount;
            let warp_y = ((fractal_noise((fx * warp_freq * 0.88) - 6.4, (fy * warp_freq) + 3.6, 3, 2.10, 0.54, 2311) * 2.0) - 1.0) * (warp_amount * 0.65);
            let sx = fx + warp_x;
            let sy = fy + warp_y;
            let macro_ = sample_cloud_layer(sx, sy, cell, spawn, 3571);
            let detail = sample_cloud_layer(sx + (cell * 0.24), sy - (cell * 0.15), detail_cell, spawn + 0.08, 5171);
            let field = 1.0 - ((1.0 - macro_.field) * (1.0 - (detail.field * 0.72)));
            let breakup = sample_billow((sx * erosion_freq) - 3.2, (sy * erosion_freq) + 5.9, 3, 2.00, 0.56, 6211);
            let curls = fractal_noise((sx * erosion_freq * 2.2) + 11.3, (sy * erosion_freq * 1.9) - 7.6, 2, 2.12, 0.58, 7351);
            let bank_wave = 0.5 + (0.5 * ((u * 5.6) + (vv * 1.7) + 0.8).sin());
            let mut structure = field * (0.72 + (0.22 * breakup) + (0.10 * curls));
            structure = clamp01(structure + (bank_wave * 0.07));
            let threshold = 0.30 - (coverage * 0.18) - (vertical * 0.08);
            let mut mask = smooth_step(threshold, 0.84, structure * (0.70 + (0.30 * vertical)));
            mask = mask.powf(1.45 - (softness * 0.95));
            let light = macro_.light.max(detail.light * 0.88);
            let shadow = macro_.shadow.max(detail.shadow * 0.92);
            let sun_bias = clamp01(0.68 + (((0.78 - u) * 0.42) + ((0.40 - vv) * 0.74)));
            let highlight = sunlight * mask * (0.18 + (0.34 * light) + (0.18 * sun_bias));
            let shade = mask * ((0.08 + (0.22 * shadow)) * (0.90 - (sunlight * 0.20)));
            let body = 0.79 + (0.12 * structure) + (0.05 * breakup);
            let cr = clamp01(body - shade + (highlight * 1.06));
            let cg = clamp01((body + 0.03) - (shade * 0.94) + highlight);
            let cb = clamp01((body + 0.08) - (shade * 0.84) + (highlight * 0.82));
            let haze = coverage * vertical * (0.006 + (0.016 * structure));
            let hr = lerp(sr, 0.84, haze);
            let hg = lerp(sg, 0.89, haze);
            let hb = lerp(sb, 0.95, haze);
            let blend = mask * (0.52 + (coverage * 0.34));
            *d = [to_byte(lerp(hr, cr, blend) * 255.0), to_byte(lerp(hg, cg, blend) * 255.0), to_byte(lerp(hb, cb, blend) * 255.0), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Color depth

fn color_depth(source: &RgbaImage, v: &Values) -> RgbaImage {
    let bits = clamp_i(v.int("bitsPerChannel"), 1, 8);
    if bits == 8 {
        return source.clone();
    }
    let interval = 255.0 / (2f64.powi(bits) - 1.0);
    let remap = |c: u8| round_half_even_f64(round_half_even_f64(c as f64 / interval) * interval) as u8;
    let table: [u8; 256] = std::array::from_fn(|i| remap(i as u8));
    map_pixels(source, |c| {
        let c = skia_px(c);
        [table[c[0] as usize], table[c[1] as usize], table[c[2] as usize], c[3]]
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Color halftone

fn color_halftone(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size").max(4);
    let (w, h) = (source.width() as i32, source.height() as i32);
    let px = skia_pixels(source);
    // The C# rotates each channel's grid but then samples and draws at the unrotated grid point, so all four share
    // one axis-aligned grid: gx, gy = -size, 0, size, ... below w + 2 size and h + 2 size.
    let count = |len: i32| ((len + size * 2 - 1 + size) / size).max(0) as usize;
    let (gw, gh) = (count(w), count(h));
    // Dot radii per grid point and channel (cyan, magenta, yellow, key), 0 when no dot is drawn.
    let mut radii = vec![[0f32; 4]; gw * gh];
    for j in 0..gh {
        let gy = -size + j as i32 * size;
        for i in 0..gw {
            let gx = -size + i as i32 * size;
            let sc = px[(clamp_i(gy, 0, h - 1) * w + clamp_i(gx, 0, w - 1)) as usize];
            let values = [
                1.0 - sc[0] as f32 / 255.0,
                1.0 - sc[1] as f32 / 255.0,
                1.0 - sc[2] as f32 / 255.0,
                1.0 - (0.2126 * sc[0] as f32 + 0.7152 * sc[1] as f32 + 0.0722 * sc[2] as f32) / 255.0,
            ];
            for (r, value) in radii[j * gw + i].iter_mut().zip(values) {
                let dot = size as f32 * 0.5 * value;
                *r = if dot > 0.5 { dot } else { 0.0 };
            }
        }
    }
    // Each channel's dots drawn antialiased with Multiply onto white, channel after channel, as Skia draws them. The
    // dots of one channel are at most as wide as the grid step, so they never overlap and go in one path.
    const COLORS: [Px; 4] = [[0, 255, 255, 255], [255, 0, 255, 255], [255, 255, 0, 255], [0, 0, 0, 255]];
    let mut canvas = filled_pixmap(w as u32, h as u32, [255, 255, 255, 255]);
    for (ch, color) in COLORS.iter().enumerate() {
        let mut pb = tiny_skia::PathBuilder::new();
        for j in 0..gh {
            let gy = (-size + j as i32 * size) as f32;
            for i in 0..gw {
                let r = radii[j * gw + i][ch];
                if r > 0.0 {
                    push_circle(&mut pb, (-size + i as i32 * size) as f32, gy, r);
                }
            }
        }
        if let Some(path) = pb.finish() {
            let mut p = paint(*color);
            p.blend_mode = tiny_skia::BlendMode::Multiply;
            canvas.fill_path(&path, &p, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
        }
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Color splash

fn color_splash(source: &RgbaImage, v: &Values) -> RgbaImage {
    let target = v.int("hue") as f32;
    let tol = v.int("tolerance") as f32;
    map_pixels(source, |c| {
        let c = skia_px(c);
        let (hue, sat, _) = to_hsl(c);
        let mut diff = (hue - target).abs();
        if diff > 180.0 {
            diff = 360.0 - diff;
        }
        if diff <= tol && sat > 5.0 {
            c
        } else {
            let gray = (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) as u8;
            [gray, gray, gray, c[3]]
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Convolution matrix

fn convolution_matrix(s: &RgbaImage, v: &Values) -> RgbaImage {
    let factor = v.number("factor").max(0.01) as f32;
    let gain = 1.0 / factor;
    let bias = v.int("offset") as f32;
    let k = |key: &str| v.int(key) as f32;
    let kernel = [k("x0y0"), k("x1y0"), k("x2y0"), k("x0y1"), k("x1y1"), k("x2y1"), k("x0y2"), k("x1y2"), k("x2y2")];
    convolve_3x3(s, &kernel, gain, bias, false)
}

// ---------------------------------------------------------------------------------------------------------------------
// Crimson border

fn crimson_border(s: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size").clamp(2, 60);
    let glow = v.f32("glow_strength").clamp(0.0, 100.0) / 100.0;
    let (sw, sh) = (s.width() as i32, s.height() as i32);
    let (nw, nh) = (sw + size * 2, sh + size * 2);
    let (nwf, nhf, sizef) = (nw as f32, nh as f32, size as f32);
    let base = v.color("color");
    let dark = darken(base, 0.5);
    let light = lighten(base, 0.3);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    canvas.fill_rect(0.0, 0.0, nwf, nhf, base, true);
    if glow > 0.0 {
        let gw = sizef * 0.7;
        let clear = with_alpha(base, 0);
        let d200 = with_alpha(dark, byte(200.0 * glow));
        let d180 = with_alpha(dark, byte(180.0 * glow));
        let iw = sizef * 0.4;
        let l120 = with_alpha(light, byte(120.0 * glow));
        let bands = [
            ((0.0, 0.0), (0.0, gw), d200, (0.0, 0.0, nwf, gw)),
            ((0.0, nhf), (0.0, nhf - gw), d200, (0.0, nhf - gw, nwf, gw)),
            ((0.0, 0.0), (gw, 0.0), d180, (0.0, 0.0, gw, nhf)),
            ((nwf, 0.0), (nwf - gw, 0.0), d180, (nwf - gw, 0.0, gw, nhf)),
            ((0.0, sizef), (0.0, sizef - iw), l120, (sizef, sizef - iw, sw as f32, iw)),
            ((0.0, nhf - sizef), (0.0, nhf - sizef + iw), l120, (sizef, nhf - sizef, sw as f32, iw)),
        ];
        for (p0, p1, from, rect) in bands {
            canvas_gradient_rect(&mut canvas, p0, p1, from, clear, rect);
        }
    }
    canvas.draw_image(size, size, s.width(), &skia_pixels(s), straight_store());
    if v.bool("inner_line") {
        canvas_stroke_rect(&mut canvas, sizef - 0.5, sizef - 0.5, (sw + 1) as f32, (sh + 1) as f32, 1.0, with_alpha(light, 180));
    }
    if v.bool("outer_line") {
        canvas_stroke_rect(&mut canvas, 0.5, 0.5, nwf - 1.0, nhf - 1.0, 1.5, dark);
    }
    from_canvas(&canvas)
}

/// `canvas.DrawRect(x, y, w, h, paint)` with an antialiased paint whose shader is the linear gradient from `p0` to
/// `p1` (`SKShader.CreateLinearGradient`, evenly spaced, clamped) of `from` to `to`.
fn canvas_gradient_rect(canvas: &mut sharex_render::sk_canvas::Canvas, p0: (f32, f32), p1: (f32, f32), from: Px, to: Px, rect: (f32, f32, f32, f32)) {
    if let Some(shader) = SkShader::linear(p0, p1, &[from, to], None, TileMode::Clamp) {
        let (x, y, w, h) = rect;
        canvas.fill_rect_shader(x, y, x + w, y + h, &shader, SkBlend::SrcOver, true);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Crosshatch

fn is_line(value: f32, spacing: f32, thickness: f32) -> bool {
    let mut m = value % spacing;
    if m < 0.0 {
        m += spacing;
    }
    m.min(spacing - m) <= thickness * 0.5
}

// The diagonals use the C# code's 0.7071, not the exact 1 / sqrt(2), so the lines fall where they do there.
#[allow(clippy::approx_constant)]
fn crosshatch(s: &RgbaImage, v: &Values) -> RgbaImage {
    let spacing = v.int("lineSpacing").clamp(4, 24) as f32;
    let thickness = v.f32("lineThickness").clamp(0.5, 4.0);
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    let layers = v.int("layerCount").clamp(1, 6);
    let src = pixels(s);
    let w = s.width() as usize;
    const T: [f32; 6] = [0.14, 0.28, 0.42, 0.58, 0.74, 0.88];
    par_rows(w, s.height() as usize, |y, row| {
        let yi = y as i32;
        let yf = y as f32;
        for (x, out) in row.iter_mut().enumerate() {
            let c = src[y * w + x];
            let xi = x as i32;
            let xf = x as f32;
            let lum = luminance(c) / 255.0;
            let lum = ((lum - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
            let dark = 1.0 - lum;
            let mut active = 0;
            if layers >= 1 && dark > T[0] && is_line(((xi + yi) as f32 * 0.7071).abs(), spacing, thickness) {
                active += 1;
            }
            if layers >= 2 && dark > T[1] && is_line(((xi - yi) as f32 * 0.7071).abs(), spacing, thickness) {
                active += 1;
            }
            if layers >= 3 && dark > T[2] && is_line(yf, spacing, thickness) {
                active += 1;
            }
            if layers >= 4 && dark > T[3] && is_line(xf, spacing, thickness) {
                active += 1;
            }
            if layers >= 5 && dark > T[4] && is_line(xf * 0.5 + yf, spacing, thickness) {
                active += 1;
            }
            if layers >= 6 && dark > T[5] && is_line(xf * 0.5 - yf, spacing, thickness) {
                active += 1;
            }
            let ink = active as f32 / layers as f32;
            let value = (lum * (1.0 - ink * 0.94)).min(lum + 0.06).clamp(0.0, 1.0);
            let b = to_byte(value * 255.0);
            *out = [b, b, b, c[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// CRT

fn crt(source: &RgbaImage, v: &Values) -> RgbaImage {
    let scanline = v.f32("scanlineStrength").clamp(0.0, 100.0) / 100.0;
    let shift = clamp_i(v.int("rgbShift"), 0, 8);
    let noise = v.f32("noiseAmount").clamp(0.0, 100.0);
    let vignette = v.f32("vignetteStrength").clamp(0.0, 100.0) / 100.0;
    if scanline <= 0.0 && shift == 0 && noise <= 0.0 && vignette <= 0.0 {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let right = w as i32 - 1;
    let amplitude = round_half_even(noise * 0.6) as i32;
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let inv_cx = if cx > 0.0 { 1.0 / cx } else { 1.0 };
    let inv_cy = if cy > 0.0 { 1.0 / cy } else { 1.0 };
    let px = skia_pixels(source);
    let seed = 1337u32.wrapping_mul(747_796_405);
    let clamp = |v: i32| v.clamp(0, 255) as u8;
    par_rows(w, h, |y, row| {
        let base = y * w;
        let line_factor = if scanline > 0.0 { 1.0 - (scanline * if y & 1 == 0 { 0.62 } else { 0.18 }) } else { 1.0 };
        let dy = (y as f32 - cy) * inv_cy;
        for (x, d) in row.iter_mut().enumerate() {
            let idx = base + x;
            let xr = clamp_i(x as i32 + shift, 0, right) as usize;
            let xb = clamp_i(x as i32 - shift, 0, right) as usize;
            let (sr, sg, sb) = (px[base + xr], px[idx], px[base + xb]);
            let (mr, mg, mb) = match x % 3 {
                0 => (1.06, 0.97, 0.93),
                1 => (0.93, 1.06, 0.97),
                _ => (0.97, 0.93, 1.06),
            };
            let mut vf = 1.0;
            if vignette > 0.0 {
                let dx = (x as f32 - cx) * inv_cx;
                let dist = ((dx * dx) + (dy * dy)).sqrt() * INV_SQRT2;
                let t = ((dist - 0.55) / 0.45).clamp(0.0, 1.0);
                vf = 1.0 - (vignette * (t * t * (3.0 - (2.0 * t))));
            }
            let brightness = line_factor * vf;
            let (mut nr, mut ng, mut nb) = (0, 0, 0);
            if amplitude > 0 {
                let mut hh = noise_hash(idx as u32 ^ seed);
                nr = ((hh & 0xFF) as i32 - 128) * amplitude / 128;
                hh = noise_hash(hh ^ 0x9E37_79B9);
                ng = ((hh & 0xFF) as i32 - 128) * amplitude / 128;
                hh = noise_hash(hh ^ 0x85EB_CA6B);
                nb = ((hh & 0xFF) as i32 - 128) * amplitude / 128;
            }
            let r = round_half_even(sr[0] as f32 * mr * brightness) as i32 + nr;
            let g = round_half_even(sg[1] as f32 * mg * brightness) as i32 + ng;
            let b = round_half_even(sb[2] as f32 * mb * brightness) as i32 + nb;
            *d = [clamp(r), clamp(g), clamp(b), sg[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Crystal prism

fn crystal_prism(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 4771;
    let facet = v.int("facetSize").clamp(6, 96);
    let refraction = v.f32("refraction").clamp(0.0, 30.0);
    let dispersion = v.f32("dispersion").clamp(0.0, 20.0);
    let sparkle = v.f32("sparkle").clamp(0.0, 100.0) / 100.0;
    if refraction <= 0.0 && dispersion <= 0.0 && sparkle <= 0.0 {
        return s.clone();
    }
    let px = pixels(s);
    let (w, h) = (s.width() as usize, s.height() as usize);
    let src = Src { px: &px, w, h };
    let ff = facet as f32;
    let blend_strength = 0.58 + 0.25 * (refraction / 30.0);
    par_rows(w, h, |y, row| {
        let yi = y as i32;
        for (x, out) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let (cx, cy) = (xi / facet, yi / facet);
            let h0 = hash01(cx, cy, SEED);
            let h1 = hash01(cx, cy, SEED ^ 149);
            let h2 = hash01(cx, cy, SEED ^ 313);
            let h3 = hash01(cx, cy, SEED ^ 341);
            let center_x = (cx as f32 + 0.20 + 0.60 * h0) * ff;
            let center_y = (cy as f32 + 0.20 + 0.60 * h1) * ff;
            let dx = x as f32 - center_x;
            let dy = y as f32 - center_y;
            let dist = (dx * dx + dy * dy).sqrt();
            let radial = 1.0 - clamp01(dist / (ff * 0.85));
            let angle = h2 * std::f32::consts::TAU;
            let (dir_x, dir_y) = (angle.cos(), angle.sin());
            let mag = refraction * (0.30 + 0.70 * radial);
            let sx = x as f32 + dir_x * mag;
            let sy = y as f32 + dir_y * mag;
            let disp = dispersion * (0.25 + 0.75 * radial);
            let c_r = src.bilinear(sx + dir_y * disp, sy - dir_x * disp);
            let c_g = src.bilinear(sx, sy);
            let c_b = src.bilinear(sx - dir_y * disp, sy + dir_x * disp);
            let shade = 0.88 + (h3 - 0.5) * 0.30;
            let mut pr = c_r[0] as f32 / 255.0 * shade;
            let mut pg = c_g[1] as f32 / 255.0 * shade;
            let mut pb = c_b[2] as f32 / 255.0 * shade;
            let fx = (xi % facet) as f32 / ff;
            let fy = (yi % facet) as f32 / ff;
            let border = fx.min(1.0 - fx).min(fy.min(1.0 - fy));
            let edge = 1.0 - smooth_step(0.04, 0.28, border);
            let mask = edge * edge * sparkle;
            pr += mask * 0.32;
            pg += mask * 0.34;
            pb += mask * 0.38;
            let o = px[y * w + x];
            let r = lerp(o[0] as f32 / 255.0, pr, blend_strength);
            let g = lerp(o[1] as f32 / 255.0, pg, blend_strength);
            let b = lerp(o[2] as f32 / 255.0, pb, blend_strength);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), o[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Crystalize shards

fn crystalize_shards(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 4242;
    let cell = v.int("shardSize").clamp(6, 80) as f32;
    let inv = 1.0 / cell;
    let jitter = v.f32("jitter").clamp(0.0, 100.0) / 100.0;
    let edge_strength = v.f32("edgeStrength").clamp(0.0, 100.0) / 100.0;
    let shine = v.f32("shine").clamp(0.0, 100.0) / 100.0;
    let px = pixels(s);
    let (w, h) = (s.width() as usize, s.height() as usize);
    let src = Src { px: &px, w, h };
    par_rows(w, h, |y, row| {
        let yf = y as f32;
        for (x, out) in row.iter_mut().enumerate() {
            let xf = x as f32;
            let cx = (xf * inv).floor() as i32;
            let cy = (yf * inv).floor() as i32;
            let (mut nearest_d, mut second_d) = (f32::MAX, f32::MAX);
            let (mut nsx, mut nsy) = (xf, yf);
            let (mut ncx, mut ncy) = (cx, cy);
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let (gx, gy) = (cx + ox, cy + oy);
                    let jx = (hash01(gx, gy, SEED) * 2.0 - 1.0) * 0.45 * jitter;
                    let jy = (hash01(gx, gy, SEED ^ 911) * 2.0 - 1.0) * 0.45 * jitter;
                    let seed_x = (gx as f32 + 0.5 + jx) * cell;
                    let seed_y = (gy as f32 + 0.5 + jy) * cell;
                    let (dx, dy) = (seed_x - xf, seed_y - yf);
                    let d = dx * dx + dy * dy;
                    if d < nearest_d {
                        second_d = nearest_d;
                        nearest_d = d;
                        nsx = seed_x;
                        nsy = seed_y;
                        ncx = gx;
                        ncy = gy;
                    } else if d < second_d {
                        second_d = d;
                    }
                }
            }
            let c = src.bilinear(nsx, nsy);
            let (mut r, mut g, mut b, a) = (c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32);
            let nearest = nearest_d.max(0.0).sqrt();
            let second = second_d.max(0.0).sqrt();
            let mut edge = 1.0 - smooth_step(0.0, cell * 0.12, second - nearest);
            edge *= edge_strength;
            let facet_noise = hash01(ncx, ncy, SEED ^ 1777);
            let center = 1.0 - (nearest / cell.max(1.0)).min(1.0);
            let shade = 1.0 + (facet_noise - 0.5) * 0.25 + center * shine * 0.45;
            r *= shade;
            g *= shade;
            b *= shade;
            if edge > 0.001 {
                let ed = edge * 0.78;
                r = lerp(r, r * 0.22, ed);
                g = lerp(g, g * 0.26, ed);
                b = lerp(b, b * 0.34, ed);
                let glint = edge * (0.20 + facet_noise * 0.25);
                r += 38.0 * glint;
                g += 52.0 * glint;
                b += 80.0 * glint;
            }
            *out = [to_byte(r), to_byte(g), to_byte(b), to_byte(a)];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Cyanotype

fn cyanotype(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 1842;
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    let paper_texture = v.f32("paper_texture").clamp(0.0, 100.0) / 100.0;
    let stain = v.f32("stain").clamp(0.0, 100.0) / 100.0;
    let grain = v.f32("grain").clamp(0.0, 100.0) / 100.0;
    let vignette = v.f32("vignette").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (s.width() as usize, s.height() as usize);
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let max_dist = (cx * cx + cy * cy).sqrt().max(1.0);
    const PAPER: Px = [241, 236, 220, 255];
    const MID: Px = [87, 136, 170, 255];
    const DEEP: Px = [11, 45, 92, 255];
    let px = pixels(s);
    par_rows(w, h, |y, row| {
        let (yi, yf) = (y as i32, y as f32);
        for (x, out) in row.iter_mut().enumerate() {
            let (xi, xf) = (x as i32, x as f32);
            let c = px[y * w + x];
            let lum = apply_contrast(luminance(c) / 255.0, contrast);
            let ink = 1.0 - lum;
            let tone = if ink < 0.36 { lerp_color(PAPER, MID, ink / 0.36) } else { lerp_color(MID, DEEP, (ink - 0.36) / 0.64) };
            let paper_noise = (fractal_noise(xf * 0.022, yf * 0.022, 4, 2.1, 0.55, SEED) - 0.5) * paper_texture;
            let stain_noise = fractal_noise(xf * 0.006, yf * 0.006, 5, 2.0, 0.5, SEED ^ 901);
            let stain_mask = smooth_step(0.56, 0.92, stain_noise) * stain;
            let grain_noise = (hash01(xi, yi, SEED ^ 2111) * 2.0 - 1.0) * grain * 0.08;
            let radial = ((xf - cx).powf(2.0) + (yf - cy).powf(2.0)).sqrt() / max_dist;
            let vm = clamp01(1.0 - vignette * radial.powf(1.7) * 0.24);
            let r = clamp01((tone[0] as f32 / 255.0 + paper_noise * 0.08 + stain_mask * 0.06 + grain_noise) * vm);
            let g = clamp01((tone[1] as f32 / 255.0 + paper_noise * 0.10 + stain_mask * 0.08 + grain_noise) * vm);
            let b = clamp01((tone[2] as f32 / 255.0 + paper_noise * 0.14 + stain_mask * 0.10 + grain_noise) * vm);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), c[3]];
        }
    })
}

/// `AnalogEffectHelper.LerpColor` / `DistortionEffectHelper.Blend`.
fn lerp_color(from: Px, to: Px, t: f32) -> Px {
    let a = clamp01(t);
    std::array::from_fn(|i| to_byte(lerp(from[i] as f32, to[i] as f32, a)))
}

// ---------------------------------------------------------------------------------------------------------------------
// Datamosh smear

fn datamosh_smear(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 9011;
    let smear = v.f32("smear_amount").clamp(0.0, 100.0) / 100.0;
    let corruption = v.f32("corruption").clamp(0.0, 100.0) / 100.0;
    let block = v.int("block_size").clamp(4, 64);
    let drift = v.f32("drift").clamp(-100.0, 100.0);
    let split = v.f32("channel_split").clamp(0.0, 100.0) / 100.0 * 7.0;
    if smear <= 0.0001 && corruption <= 0.0001 && drift.abs() <= 0.0001 {
        return s.clone();
    }
    let (w, h) = (s.width() as usize, s.height() as usize);
    let px = pixels(s);
    let src = Src { px: &px, w, h };
    let distance = smear * block as f32 * 5.5;
    let b = block as usize;
    let pick = |sr: Px, sg: Px, sb: Px| [sr[0], sg[1], sb[2], sg[3]];
    if v.choice("direction") == 0 {
        par_rows(w, h, |y, row| {
            let yi = y as i32;
            let row_noise = hash01(yi / block, 7, SEED) * 2.0 - 1.0;
            let base_shift = ((y as f32 * 0.09 + 0.4).sin() + row_noise * 1.15) * drift * 0.34;
            let mut carry = 0f32;
            let mut bx = 0;
            while bx < w {
                let bi = (bx / b) as i32;
                let trigger = hash01(bi, yi / block, SEED ^ 313);
                if trigger > 1.0 - corruption * 0.78 {
                    let sign = hash01(bi, yi, SEED ^ 743) * 2.0 - 1.0;
                    carry += sign * distance * (0.35 + trigger);
                } else {
                    carry *= 0.82;
                }
                for x in bx..(bx + b).min(w) {
                    let fx = x as f32 - carry - base_shift;
                    let yf = y as f32;
                    row[x] = pick(src.bilinear(fx + split, yf), src.bilinear(fx, yf), src.bilinear(fx - split, yf));
                }
                bx += b;
            }
        })
    } else {
        // Each column carries its smear down its blocks: work the shifts out per column first, then fill by rows.
        let blocks = h.div_ceil(b);
        let mut carries = vec![0f32; w * blocks];
        let mut base_shifts = vec![0f32; w];
        for x in 0..w {
            let xi = x as i32;
            let col_noise = hash01(xi / block, 11, SEED) * 2.0 - 1.0;
            base_shifts[x] = ((x as f32 * 0.07 + 1.1).cos() + col_noise * 1.20) * drift * 0.34;
            let mut carry = 0f32;
            for bi in 0..blocks {
                let trigger = hash01(xi / block, bi as i32, SEED ^ 919);
                if trigger > 1.0 - corruption * 0.78 {
                    let sign = hash01(xi, bi as i32, SEED ^ 1597) * 2.0 - 1.0;
                    carry += sign * distance * (0.35 + trigger);
                } else {
                    carry *= 0.82;
                }
                carries[x * blocks + bi] = carry;
            }
        }
        par_rows(w, h, |y, row| {
            let bi = y / b;
            for (x, out) in row.iter_mut().enumerate() {
                let xf = x as f32;
                let fy = y as f32 - carries[x * blocks + bi] - base_shifts[x];
                *out = pick(src.bilinear(xf, fy + split), src.bilinear(xf, fy), src.bilinear(xf, fy - split));
            }
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Diamond pixelate

fn diamond_pixelate(s: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size").max(4);
    let (w, h) = (s.width() as i32, s.height() as i32);
    let px = pixels(s);
    let half = size / 2;
    // Every diamond is the same path at a whole-pixel offset, so its non-antialiased coverage is drawn once and
    // stamped in the C# drawing order (later diamonds over earlier ones).
    let span = (half * 2 + 1) as u32;
    let mut mask_pm = tiny_skia::Pixmap::new(span, span).expect("non-empty size");
    let mut pb = tiny_skia::PathBuilder::new();
    let c = half as f32;
    pb.move_to(c, 0.0);
    pb.line_to(c + c, c);
    pb.line_to(c, c + c);
    pb.line_to(0.0, c);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut p = paint([255, 255, 255, 255]);
        p.anti_alias = false;
        mask_pm.fill_path(&path, &p, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
    }
    let mask: Vec<(i32, i32)> = mask_pm
        .pixels()
        .iter()
        .enumerate()
        .filter(|(_, p)| p.alpha() > 0)
        .map(|(i, _)| ((i as u32 % span) as i32 - half, (i as u32 / span) as i32 - half))
        .collect();
    let mut out = vec![TRANSPARENT; (w * h) as usize];
    let mut cy = 0;
    while cy < h + size {
        let mut cx = 0;
        while cx < w + size {
            let offset_x = if (cy / half) % 2 == 0 { 0 } else { half };
            let dx = cx + offset_x;
            let color = px[(cy.clamp(0, h - 1) * w + dx.clamp(0, w - 1)) as usize];
            for &(mx, my) in &mask {
                let (x, y) = (dx + mx, cy + my);
                if x >= 0 && y >= 0 && x < w && y < h {
                    out[(y * w + x) as usize] = color;
                }
            }
            cx += size;
        }
        cy += half;
    }
    from_pixels(w as u32, h as u32, out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Disposable camera

fn disposable_camera(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 1996;
    let flash = v.f32("flash").clamp(0.0, 100.0) / 100.0;
    let softness = v.f32("softness").clamp(0.0, 24.0);
    let grain = v.f32("grain").clamp(0.0, 100.0) / 100.0;
    let vignette = v.f32("vignette").clamp(0.0, 100.0) / 100.0;
    let warmth = v.f32("warmth").clamp(0.0, 100.0) / 100.0;
    if flash <= 0.0001 && softness <= 0.0001 && grain <= 0.0001 && vignette <= 0.0001 && warmth <= 0.0001 {
        return s.clone();
    }
    let (w, h) = (s.width() as usize, s.height() as usize);
    let center_x = (w as f32 - 1.0) * 0.56;
    let center_y = (h as f32 - 1.0) * 0.44;
    let max_dist = (center_x * center_x + center_y * center_y).sqrt().max(1.0);
    let px = pixels(s);
    let blurred = if softness > 0.01 { Some(pixels(&blurred_clamp(s, softness))) } else { None };
    let soft_px = blurred.as_deref().unwrap_or(&px);
    let sigma_inv = 1.0 / (2.0 * (0.22 + flash * 0.20f32).powf(2.0)).max(0.0001);
    let soft_mix = softness / 24.0 * 0.34;
    let contrast = 1.08 + flash * 0.16 + warmth * 0.08;
    let (wd, hd) = ((w as i32 - 1).max(1) as f32, (h as i32 - 1).max(1) as f32);
    par_rows(w, h, |y, row| {
        let yf = y as f32;
        for (x, out) in row.iter_mut().enumerate() {
            let xf = x as f32;
            let c = px[y * w + x];
            let sc = soft_px[y * w + x];
            let mut r = apply_contrast(lerp(c[0] as f32 / 255.0, sc[0] as f32 / 255.0, soft_mix), contrast);
            let mut g = apply_contrast(lerp(c[1] as f32 / 255.0, sc[1] as f32 / 255.0, soft_mix), contrast);
            let mut b = apply_contrast(lerp(c[2] as f32 / 255.0, sc[2] as f32 / 255.0, soft_mix), contrast);
            let dx = (xf - center_x) / wd;
            let dy = (yf - center_y) / hd;
            let dist = (dx * dx + dy * dy).sqrt();
            let flash_mask = flash * (-(dist * dist) * sigma_inv).exp();
            r = screen(r, flash_mask * (0.22 + warmth * 0.10));
            g = screen(g, flash_mask * 0.18);
            b = screen(b, flash_mask * (0.11 - warmth * 0.02));
            if warmth > 0.0001 {
                let mix = warmth * (0.14 + flash_mask * 0.30);
                r = lerp(r, (r + 0.22).min(1.0), mix);
                g = lerp(g, (g + 0.10).min(1.0), mix * 0.75);
                b = lerp(b, (b - 0.05).max(0.0), mix * 0.70);
            }
            let radial = ((xf - (w as f32 - 1.0) * 0.5).powf(2.0) + (yf - (h as f32 - 1.0) * 0.5).powf(2.0)).sqrt() / max_dist;
            let vm = clamp01(1.0 - vignette * radial.powf(1.85) * 0.62);
            let noise = (hash01(x as i32, y as i32, SEED) * 2.0 - 1.0) * grain * 0.11;
            r = clamp01(r * vm + noise * 1.02);
            g = clamp01(g * vm + noise);
            b = clamp01(b * vm + noise * 0.92);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), c[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Dithering

fn quantize_channel(value: f32, levels: i32) -> u8 {
    let clamped = value.clamp(0.0, 255.0) / 255.0;
    let steps = levels - 1;
    let q = round_half_even(clamped * steps as f32) as i32;
    to_byte(q as f32 / steps as f32 * 255.0)
}

fn quantize_to_palette(r: f32, g: f32, b: f32, palette: usize) -> [u8; 3] {
    match palette {
        0 => {
            let bw = if 0.2126 * r + 0.7152 * g + 0.0722 * b >= 128.0 { 255 } else { 0 };
            [bw; 3]
        }
        1 => [quantize_channel(r, 6), quantize_channel(g, 6), quantize_channel(b, 6)],
        2 => [quantize_channel(r, 8), quantize_channel(g, 8), quantize_channel(b, 4)],
        _ => [quantize_channel(0.2126 * r + 0.7152 * g + 0.0722 * b, 4); 3],
    }
}

fn dithering(s: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (s.width() as usize, s.height() as usize);
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0 {
        return s.clone();
    }
    let px = pixels(s);
    let palette = v.choice("palette");
    let dithered: Vec<[u8; 3]> = if v.choice("method") == 1 {
        const BAYER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        px.iter()
            .enumerate()
            .map(|(i, c)| {
                let (x, y) = (i % w, i / w);
                let bias = (BAYER[y & 3][x & 3] as f32 / 16.0 - 0.5) * 36.0;
                quantize_to_palette(c[0] as f32 + bias, c[1] as f32 + bias, c[2] as f32 + bias, palette)
            })
            .collect()
    } else {
        let serpentine = v.bool("serpentine");
        let mut ch: Vec<[f32; 3]> = px.iter().map(|c| [c[0] as f32, c[1] as f32, c[2] as f32]).collect();
        let mut out = vec![[0u8; 3]; px.len()];
        for y in 0..h {
            let reverse = serpentine && y & 1 == 1;
            let dir: isize = if reverse { -1 } else { 1 };
            for k in 0..w {
                let x = if reverse { w - 1 - k } else { k };
                let index = y * w + x;
                let c = ch[index];
                let q = quantize_to_palette(c[0], c[1], c[2], palette);
                out[index] = q;
                let e = [c[0] - q[0] as f32, c[1] - q[1] as f32, c[2] - q[2] as f32];
                let xi = x as isize;
                for (tx, ty, f) in [(xi + dir, y, 7.0 / 16.0), (xi - dir, y + 1, 3.0 / 16.0), (xi, y + 1, 5.0 / 16.0), (xi + dir, y + 1, 1.0 / 16.0)] {
                    if tx < 0 || tx >= w as isize || ty >= h {
                        continue;
                    }
                    let t = &mut ch[ty * w + tx as usize];
                    for i in 0..3 {
                        t[i] = (t[i] + e[i] * f).clamp(0.0, 255.0);
                    }
                }
            }
        }
        out
    };
    let out: Vec<Px> = px
        .iter()
        .zip(&dithered)
        .map(|(c, d)| {
            let m = |i: usize| to_byte(lerp(c[i] as f32, d[i] as f32, strength));
            [m(0), m(1), m(2), c[3]]
        })
        .collect();
    from_pixels(w as u32, h as u32, out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Dot Matrix

fn dot_matrix(s: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (s.width() as usize, s.height() as usize);
    let size = v.int("cell_size").clamp(2, 100) as usize;
    let dot_scale = v.f32("dot_scale").clamp(0.05, 1.0);
    let max_radius = size as f32 * 0.5 * dot_scale;
    let px = pixels(s);
    let (cols, rows) = (w.div_ceil(size), h.div_ceil(size));
    // `new SKBitmap(w, h, source.ColorType, source.AlphaType)` cleared to the paper.
    let mut canvas = new_canvas(w as u32, h as u32);
    canvas.clear(v.color("paper_color"));
    let color_mode = v.bool("color_mode");
    let dot_color = v.color("dot_color");
    for gy in 0..rows {
        for gx in 0..cols {
            let (x0, y0) = (gx * size, gy * size);
            let (x1, y1) = ((x0 + size).min(w), (y0 + size).min(h));
            let (mut sr, mut sg, mut sb, mut count) = (0i64, 0i64, 0i64, 0i64);
            for py in y0..y1 {
                for c in &px[py * w + x0..py * w + x1] {
                    sr += c[0] as i64;
                    sg += c[1] as i64;
                    sb += c[2] as i64;
                    count += 1;
                }
            }
            if count == 0 {
                continue;
            }
            let (ar, ag, ab) = ((sr / count) as u8, (sg / count) as u8, (sb / count) as u8);
            let lum = (0.299 * ar as f32 + 0.587 * ag as f32 + 0.114 * ab as f32) / 255.0;
            let radius = (1.0 - lum) * max_radius;
            if radius < 0.3 {
                continue;
            }
            let color = if color_mode { [ar, ag, ab, 255] } else { dot_color };
            let mut dot = sharex_render::sk_path::SkPath::new();
            dot.add_circle(x0 as f32 + size as f32 * 0.5, y0 as f32 + size as f32 * 0.5, radius);
            canvas.fill_path(&dot, FillRule::Winding, color, true);
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Double exposure

fn double_exposure(s: &RgbaImage, v: &Values) -> RgbaImage {
    let blend = v.f32("blend_amount").clamp(0.0, 100.0) / 100.0;
    let blur_r = v.f32("ghost_blur").clamp(0.0, 30.0);
    let bias = v.f32("highlight_bias").clamp(0.0, 100.0) / 100.0;
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    let (ox, oy) = (v.int("offset_x"), v.int("offset_y"));
    if blend <= 0.0001 && blur_r <= 0.0001 && ox == 0 && oy == 0 {
        return s.clone();
    }
    let (w, h) = (s.width() as usize, s.height() as usize);
    let px = pixels(s);
    let ghost_px = if blur_r > 0.01 { Some(pixels(&blurred_clamp(s, blur_r))) } else { None };
    let ghost = Src { px: ghost_px.as_deref().unwrap_or(&px), w, h };
    par_rows(w, h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let c = px[y * w + x];
            let g = ghost.bilinear((x as i32 - ox) as f32, (y as i32 - oy) as f32);
            let (sr, sg, sb) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
            let gl = luminance(g) / 255.0;
            let gr = apply_contrast(lerp(g[0] as f32 / 255.0, gl * (1.12 + bias * 0.48), 0.68), contrast);
            let gg = apply_contrast(lerp(g[1] as f32 / 255.0, gl * 0.95, 0.78), contrast);
            let gb = apply_contrast(lerp(g[2] as f32 / 255.0, gl * 0.82, 0.84), contrast);
            let local = blend * (0.55 + gl * 0.45);
            let r = lerp(sr, screen(sr, gr), local);
            let gch = lerp(sg, screen(sg, gg), local * 0.92);
            let b = lerp(sb, screen(sb, gb), local * 0.88);
            *out = [to_byte(r * 255.0), to_byte(gch * 255.0), to_byte(b * 255.0), c[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Dream glow

fn dream_glow(s: &RgbaImage, v: &Values) -> RgbaImage {
    let alpha = (v.f32("opacity") / 100.0).clamp(0.0, 1.0);
    let radius = v.int("radius");
    if alpha <= 0.0 || radius <= 0 {
        return s.clone();
    }
    let blurred = blur(s, radius as f32, radius as f32);
    let mut pm = to_pixmap(s);
    draw_layer(&mut pm, &to_pixmap(&blurred), 0, 0, Blend::Screen, byte(255.0 * alpha) as f32 / 255.0);
    from_pixmap(&pm)
}

// ---------------------------------------------------------------------------------------------------------------------
// Edge feather

fn edge_feather(s: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.f32("radius").clamp(0.0, 100.0);
    if radius <= 0.01 {
        return s.clone();
    }
    let (w, h) = (s.width() as usize, s.height() as usize);
    let px = pixels(s);
    // The mask is opaque where alpha is over 16; outside the image is transparent, so the padded blur of the C#
    // code is a plain blur.
    let mut mask: Vec<u8> = px.iter().map(|c| if c[3] > 16 { 255 } else { 0 }).collect();
    let sigma = (radius / 3.0).max(0.001);
    blur_alpha(&mut mask, w, h, sigma, sigma);
    let out: Vec<Px> = px
        .iter()
        .zip(&mask)
        .map(|(c, &m)| [c[0], c[1], c[2], to_byte(c[3] as f32 * (m as f32 / 255.0))])
        .collect();
    from_pixels(w as u32, h as u32, out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Embroidery

fn embroidery_quantize(value: u8, levels: i32) -> u8 {
    let step = 255.0 / (levels - 1) as f32;
    let q = round_half_even(value as f32 / step) as i32;
    (round_half_even(q as f32 * step) as i32).clamp(0, 255) as u8
}

fn embroidery(s: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (s.width() as usize, s.height() as usize);
    let size = v.int("stitch_size").clamp(2, 100) as usize;
    let colors = v.int("color_count").clamp(2, 256);
    let px = pixels(s);
    let levels = 2.max((colors as f32).powf(1.0 / 3.0).ceil() as i32);
    let fabric = v.color("fabric_color");
    // `new SKBitmap(w, h, source.ColorType, source.AlphaType)` cleared to the fabric.
    let mut canvas = new_canvas(w as u32, h as u32);
    canvas.clear(fabric);
    let line = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let mut p = sharex_render::sk_path::SkPath::new();
        p.move_to(x0, y0);
        p.line_to(x1, y1);
        p
    };
    let (cols, rows) = (w.div_ceil(size), h.div_ceil(size));
    let stroke_w = (size as f32 * 0.15).max(1.0);
    let stroke = Stroke { width: stroke_w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
    for gy in 0..rows {
        for gx in 0..cols {
            let (x0, y0) = (gx * size, gy * size);
            let (x1, y1) = ((x0 + size).min(w), (y0 + size).min(h));
            let (mut sr, mut sg, mut sb, mut count) = (0i64, 0i64, 0i64, 0i64);
            for py in y0..y1 {
                for c in &px[py * w + x0..py * w + x1] {
                    sr += c[0] as i64;
                    sg += c[1] as i64;
                    sb += c[2] as i64;
                    count += 1;
                }
            }
            if count == 0 {
                continue;
            }
            let q = |sum: i64| embroidery_quantize((sum / count) as u8, levels);
            let color = [q(sr), q(sg), q(sb), 255];
            let margin = size as f32 * 0.1;
            let (sx, sy) = (x0 as f32 + margin, y0 as f32 + margin);
            let (ex, ey) = (x1 as f32 - margin, y1 as f32 - margin);
            canvas.stroke_path(&line(sx, sy, ex, ey), &stroke, color, true);
            canvas.stroke_path(&line(sx, ey, ex, sy), &stroke, color, true);
        }
    }
    if v.bool("show_grid") {
        let c = |v: u8| (v as i32 - 30).clamp(0, 255) as u8;
        let grid = [c(fabric[0]), c(fabric[1]), c(fabric[2]), 80];
        let thin = Stroke { width: 1.0, ..Default::default() };
        let (wf, hf) = (w as f32, h as f32);
        for gx in 0..=cols {
            let x = (gx * size).min(w - 1) as f32;
            canvas.stroke_path(&line(x, 0.0, x, hf), &thin, grid, false);
        }
        for gy in 0..=rows {
            let y = (gy * size).min(h - 1) as f32;
            canvas.stroke_path(&line(0.0, y, wf, y), &thin, grid, false);
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Engraving

fn engraving(s: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (s.width() as usize, s.height() as usize);
    let spacing = v.f32("line_spacing").clamp(1.0, 50.0);
    let max_width = v.f32("line_width_max").clamp(0.1, 20.0);
    let angle = v.f32("angle") * std::f32::consts::PI / 180.0;
    let lum: Vec<f32> = pixels(s).iter().map(|c| (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32) / 255.0).collect();
    // `new SKBitmap(w, h, source.ColorType, source.AlphaType)` cleared to the paper.
    let mut canvas = new_canvas(w as u32, h as u32);
    canvas.clear(v.color("paper_color"));
    let (cos_a, sin_a) = (angle.cos(), angle.sin());
    let (wi, hi) = (w as i32, h as i32);
    let diagonal = (wi.wrapping_mul(wi).wrapping_add(hi.wrapping_mul(hi)) as f32).sqrt();
    let line_count = (diagonal / spacing).ceil() as i32 + 1;
    let line_color = v.color("line_color");
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    for i in -line_count..=line_count {
        let offset = i as f32 * spacing;
        let bx = cx + cos_a * offset;
        let by = cy + sin_a * offset;
        let x0 = bx - sin_a * diagonal;
        let y0 = by + cos_a * diagonal;
        let x1 = bx + sin_a * diagonal;
        let y1 = by - cos_a * diagonal;
        let steps = (diagonal * 2.0 / spacing) as i32 + 1;
        let (mut prev_x, mut prev_y) = (x0, y0);
        for st in 1..=steps {
            let t = st as f32 / steps as f32;
            let px = x0 + (x1 - x0) * t;
            let py = y0 + (y1 - y0) * t;
            let (sx, sy) = (round_half_even(px) as i32, round_half_even(py) as i32);
            if sx >= 0 && sx < wi && sy >= 0 && sy < hi {
                let width = (1.0 - lum[sy as usize * w + sx as usize]) * max_width;
                if width > 0.05 {
                    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
                    let mut segment = sharex_render::sk_path::SkPath::new();
                    segment.move_to(prev_x, prev_y);
                    segment.line_to(px, py);
                    canvas.stroke_path(&segment, &stroke, line_color, true);
                }
            }
            prev_x = px;
            prev_y = py;
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Etched glass

fn etched_glass(s: &RgbaImage, v: &Values) -> RgbaImage {
    let frost = v.f32("frost").clamp(0.0, 100.0) / 100.0;
    let engrave = v.f32("engrave").clamp(0.0, 100.0) / 100.0;
    let refraction = v.f32("refraction").clamp(0.0, 100.0) / 100.0;
    let highlight = v.f32("highlight").clamp(0.0, 100.0) / 100.0;
    let fade = v.f32("background_fade").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (s.width() as usize, s.height() as usize);
    let px = pixels(s);
    let src = Src { px: &px, w, h };
    let refraction_px = 0.6 + refraction * 5.4;
    par_rows(w, h, |y, row| {
        let yi = y as i32;
        let (top, bottom) = (y.saturating_sub(2), (y + 2).min(h - 1));
        let (top1, bottom1) = (y.saturating_sub(1), (y + 1).min(h - 1));
        for (x, out) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let c = px[y * w + x];
            let nx = (hash01(xi / 3, yi / 3, 2011) * 2.0 - 1.0) * refraction_px;
            let ny = (hash01(xi / 3, yi / 3, 3001) * 2.0 - 1.0) * refraction_px;
            let refracted = src.bilinear(x as f32 + nx, y as f32 + ny);
            // SampleBlurred: the pixel and the ones two away on each side, averaged.
            let (left, right) = (x.saturating_sub(2), (x + 2).min(w - 1));
            let taps = [c, px[y * w + left], px[y * w + right], px[top * w + x], px[bottom * w + x]];
            let avg = |i: usize| to_byte(taps.iter().map(|t| t[i] as f32).fold(0.0, |a, b| a + b) / 5.0);
            let blurred = [avg(0), avg(1), avg(2)];
            let lum = luminance(refracted) / 255.0;
            // SampleEdge.
            let (left1, right1) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let l = |p: Px| luminance(p) / 255.0;
            let edge = clamp01(
                ((l(px[y * w + right1]) - l(px[y * w + left1])).abs() + (l(px[bottom1 * w + x]) - l(px[top1 * w + x])).abs()) * 1.25,
            );
            let base_r = lerp(c[0] as f32 / 255.0, blurred[0] as f32 / 255.0, fade * 0.72);
            let base_g = lerp(c[1] as f32 / 255.0, blurred[1] as f32 / 255.0, fade * 0.72);
            let base_b = lerp(c[2] as f32 / 255.0, blurred[2] as f32 / 255.0, fade * 0.72);
            let gray = lum * 0.88 + 0.07;
            let mut r = lerp(base_r, gray + 0.07, frost * 0.58);
            let mut g = lerp(base_g, gray + 0.08, frost * 0.60);
            let mut b = lerp(base_b, gray + 0.10, frost * 0.64);
            let engraving = edge * engrave;
            r *= 1.0 - engraving * 0.36;
            g *= 1.0 - engraving * 0.38;
            b *= 1.0 - engraving * 0.40;
            let spec = edge * highlight;
            r = lerp(r, 1.0, spec * 0.16);
            g = lerp(g, 1.0, spec * 0.18);
            b = lerp(b, 1.0, spec * 0.22);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), c[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Film grain

fn film_grain(s: &RgbaImage, v: &Values) -> RgbaImage {
    let px = pixels(s);
    let mut rng = DotNetRandom::new(42);
    let range = (v.int("amount") as f32 * 2.55) as i32;
    let clamp = |v: i32| v.clamp(0, 255) as u8;
    let mono = v.bool("monochrome");
    let out: Vec<Px> = px
        .iter()
        .map(|c| {
            if mono {
                let n = rng.next_range(-range, range + 1);
                [clamp(c[0] as i32 + n), clamp(c[1] as i32 + n), clamp(c[2] as i32 + n), c[3]]
            } else {
                let r = clamp(c[0] as i32 + rng.next_range(-range, range + 1));
                let g = clamp(c[1] as i32 + rng.next_range(-range, range + 1));
                let b = clamp(c[2] as i32 + rng.next_range(-range, range + 1));
                [r, g, b, c[3]]
            }
        })
        .collect();
    from_pixels(s.width(), s.height(), out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Film strip frame

fn film_strip_frame(s: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let border = v.int("border_size").clamp(10, 120);
    let hole_fraction = v.f32("hole_size").clamp(20.0, 80.0) / 100.0;
    let (sw, sh) = (s.width() as i32, s.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let (nwf, nhf, bf) = (nw as f32, nh as f32, border as f32);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    let frame = v.color("frame_color");
    for (x, y, w, h) in [(0.0, 0.0, nwf, bf), (0.0, nhf - bf, nwf, bf), (0.0, bf, bf, sh as f32), (nwf - bf, bf, bf, sh as f32)] {
        canvas.fill_rect(x, y, x + w, y + h, frame, false);
    }
    canvas.draw_image(border, border, s.width(), &skia_pixels(s), straight_store());
    if v.bool("scratches") {
        let mut seed: i32 = 7391;
        // A 0.7 wide stroke without antialiasing is no hairline to Skia: its outline is filled.
        let line = Stroke { width: 0.7, ..Default::default() };
        for _ in 0..10 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let x = ((seed as u32) % (nw as u32)) as f32 / nwf * nwf;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let alpha = ((seed as u32) % 100) as f32 / 100.0 * 0.35 + 0.07;
            let mut p = SkPath::new();
            p.move_to(x, 0.0);
            p.line_to(x, nhf);
            canvas.stroke_path(&p, &line, [140, 140, 140, byte(alpha * 255.0)], false);
        }
    }
    let hole_h = bf * hole_fraction;
    let hole_w = hole_h;
    let radius = hole_h * 0.15;
    let margin_v = (bf - hole_h) / 2.0;
    let step = hole_w * 1.75;
    let mut holes = SkPath::new();
    let mut hole = |x: f32, y: f32| holes.add_round_rect(x, y, x + hole_w, y + hole_h, radius, radius);
    let mut x = step * 0.4;
    while x + hole_w <= nwf - step * 0.2 {
        hole(x, margin_v);
        hole(x, nhf - bf + margin_v);
        x += step;
    }
    if v.bool("side_strips") {
        let margin_h = (bf - hole_w) / 2.0;
        let mut y = bf + step * 0.4;
        while y + hole_h <= nhf - bf - step * 0.2 {
            hole(margin_h, y);
            hole(nwf - bf + margin_h, y);
            y += step;
        }
    }
    // `DrawRoundRect` with `SKBlendMode.Clear` and no antialiasing: the holes do not overlap, so one path clears them.
    let covered = sharex_render::scan::fill_sk_path_mask(&holes, FillRule::Winding, false, false, nw as u32, nh as u32);
    for (px, &c) in canvas.pixels_mut().iter_mut().zip(&covered) {
        if c != 0 {
            *px = [0; 4];
        }
    }
    canvas.frame_rect(bf - 0.6, bf - 0.6, bf + sw as f32 + 0.6, bf + sh as f32 + 0.6, 1.2, [60, 60, 60, 255]);
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Frost ice border

fn frost_ice_border(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 4519;
    let border = v.int("border_size").clamp(10, 300);
    let crystal = v.f32("crystallization").clamp(0.0, 100.0) / 100.0;
    let transparency = v.f32("transparency").clamp(0.0, 80.0) / 100.0;
    let (sw, sh) = (s.width() as i32, s.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let ice = v.color("ice_color");
    let (ice_r, ice_g, ice_b) = (ice[0] as f32 / 255.0, ice[1] as f32 / 255.0, ice[2] as f32 / 255.0);
    let bf = border as f32;
    let (inner_l, inner_t, inner_r, inner_b) = (bf, bf, (border + sw) as f32, (border + sh) as f32);
    let frame = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let (top, bottom) = (y < border, y >= border + sh);
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (left, right) = (x < border, x >= border + sw);
            if !top && !bottom && !left && !right {
                continue;
            }
            let (xf, yf) = (x as f32, y as f32);
            let cx = xf.clamp(inner_l, inner_r - 1.0);
            let cy = yf.clamp(inner_t, inner_b - 1.0);
            let cross = (((xf - cx) * (xf - cx) + (yf - cy) * (yf - cy)).sqrt() / bf).clamp(0.0, 1.0);
            let thickness = smooth_step(0.0, 0.5, cross);
            let coarse = fractal_noise(xf * 0.02, yf * 0.02, 4, 2.5, 0.45, SEED);
            let fine = fractal_noise(xf * 0.08, yf * 0.08, 3, 2.0, 0.5, SEED ^ 0x3F);
            let pattern = coarse + fine * 0.5;
            let crystallized = if crystal > 0.0 { pattern.clamp(0.0, 1.0).powf(1.0 - crystal * 0.7) } else { pattern };
            let highlight = smooth_step(0.55, 0.75, crystallized);
            let mut r = lerp(ice_r, 1.0, highlight * 0.6);
            let mut g = lerp(ice_g, 1.0, highlight * 0.5);
            let b = lerp(ice_b, 1.0, highlight * 0.35);
            let vein = smooth_step(0.2, 0.35, pattern);
            r -= vein * 0.12;
            g -= vein * 0.06;
            let mut alpha = lerp(1.0 - transparency, 1.0, thickness);
            alpha *= 0.85 + crystallized * 0.15;
            let alpha = alpha.clamp(0.0, 1.0);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), to_byte(alpha * 255.0)];
        }
    });
    let mut pm = to_pixmap(&frame);
    draw_bitmap(&mut pm, s, border, border);
    if v.bool("sparkle") {
        let count = (nw + nh) / 12;
        let star = Stroke { width: 0.5, ..Default::default() };
        for i in 0..count {
            let hx = hash01(i, SEED ^ 0xAA, SEED);
            let hy = hash01(i, SEED ^ 0xBB, SEED ^ 0x11);
            let hs = hash01(i, SEED ^ 0xCC, SEED ^ 0x22);
            let sx = (hx * nw as f32) as i32;
            let sy = (hy * nh as f32) as i32;
            if !(sx < border || sx >= border + sw || sy < border || sy >= border + sh) {
                continue;
            }
            let radius = 0.8 + hs * 2.2;
            let (sxf, syf) = (sx as f32, sy as f32);
            fill_circle(&mut pm, sxf, syf, radius, &paint([255, 255, 255, byte(140.0 + hs * 115.0)]));
            if hs > 0.5 {
                let len = radius * 2.5;
                let p = paint([255, 255, 255, byte(80.0 + hs * 80.0)]);
                draw_line(&mut pm, sxf - len, syf, sxf + len, syf, &star, &p);
                draw_line(&mut pm, sxf, syf - len, sxf, syf + len, &star, &p);
            }
        }
    }
    from_pixmap(&pm)
}

// ---------------------------------------------------------------------------------------------------------------------
// Frosted glass

fn frosted_glass(s: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.int("radius").max(1);
    let (w, h) = (s.width() as i32, s.height() as i32);
    let px = pixels(s);
    let mut rng = DotNetRandom::new(42);
    let mut out = Vec::with_capacity(px.len());
    for y in 0..h {
        for x in 0..w {
            let ox = (x + rng.next_range(-radius, radius + 1)).clamp(0, w - 1);
            let oy = (y + rng.next_range(-radius, radius + 1)).clamp(0, h - 1);
            out.push(px[(oy * w + ox) as usize]);
        }
    }
    from_pixels(w as u32, h as u32, out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Frosted glass + ice edges

fn frosted_glass_ice_edges(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 1337;
    let distortion = v.f32("distortion").clamp(0.0, 30.0);
    let blur_mix = v.f32("blur").clamp(0.0, 100.0) / 100.0;
    let threshold = v.int("edge_threshold").clamp(1, 120) as f32;
    let ice = v.f32("ice_strength").clamp(0.0, 100.0) / 100.0;
    let tint = v.f32("tint").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (s.width() as usize, s.height() as usize);
    let px = pixels(s);
    let src = Src { px: &px, w, h };
    let lum: Vec<f32> = px.iter().map(|c| luminance(*c) / 255.0).collect();
    par_rows(w, h, |y, row| {
        let yi = y as i32;
        let (up, down) = (y.saturating_sub(1), (y + 1).min(h - 1));
        for (x, out) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let coarse_x = hash01(xi / 9, yi / 9, SEED) * 2.0 - 1.0;
            let coarse_y = hash01(xi / 9, yi / 9, SEED ^ 977) * 2.0 - 1.0;
            let fine = hash01(xi, yi, SEED ^ 4099) * 2.0 - 1.0;
            let sx = x as f32 + (coarse_x * 0.75 + fine * 0.25) * distortion;
            let sy = y as f32 + (coarse_y * 0.75 - fine * 0.25) * distortion;
            let c = src.bilinear(sx, sy);
            let (mut r, mut g, mut b, mut a) = (c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32);
            if blur_mix > 0.001 {
                let s1 = src.bilinear(sx - 1.0, sy);
                let s2 = src.bilinear(sx + 1.0, sy);
                let s3 = src.bilinear(sx, sy - 1.0);
                let s4 = src.bilinear(sx, sy + 1.0);
                let avg = |i: usize| (s1[i] as i32 + s2[i] as i32 + s3[i] as i32 + s4[i] as i32) as f32 * 0.25;
                r = lerp(r, avg(0), blur_mix * 0.85);
                g = lerp(g, avg(1), blur_mix * 0.85);
                b = lerp(b, avg(2), blur_mix * 0.85);
                a = lerp(a, avg(3), blur_mix * 0.6);
            }
            let (left, right) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let grad_x = (lum[y * w + right] - lum[y * w + left]).abs();
            let grad_y = (lum[down * w + x] - lum[up * w + x]).abs();
            let metric = (grad_x + grad_y) * 255.0;
            let edge = clamp01((metric - threshold) / (255.0 - threshold).max(1.0)) * ice;
            let cool = tint * 0.45 + edge * 0.55;
            r = lerp(r, r * 0.82 + 16.0, cool);
            g = lerp(g, g * 0.95 + 24.0, cool);
            b = lerp(b, b * 1.08 + 56.0, cool);
            if edge > 0.001 {
                let spec = hash01(xi, yi, SEED ^ 12345).powf(18.0) * edge;
                let glow = edge * (0.55 + spec * 0.8);
                r += 120.0 * glow;
                g += 142.0 * glow;
                b += 175.0 * glow;
            }
            *out = [to_byte(r), to_byte(g), to_byte(b), to_byte(a)];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Ghost trail

fn ghost_trail(source: &RgbaImage, v: &Values) -> RgbaImage {
    let copies = v.int("copies").max(1);
    let (ox, oy) = (v.int("offset_x"), v.int("offset_y"));
    let fade_step = (v.f32("fade") / 100.0).clamp(0.1, 0.9);
    let src = to_pixmap(source);
    let mut canvas = Pixmap::new(source.width(), source.height()).expect("non-empty size");
    for i in (1..=copies).rev() {
        let alpha = (1.0 - fade_step).powi(i);
        let a = (255.0 * alpha) as u8;
        draw_layer(&mut canvas, &src, ox * i, oy * i, Blend::SrcOver, a as f32 / 255.0);
    }
    draw_layer(&mut canvas, &src, 0, 0, Blend::SrcOver, 1.0);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Glare

fn glare(source: &RgbaImage, v: &Values) -> RgbaImage {
    let intensity = v.f32("intensity").clamp(0.0, 100.0) / 100.0;
    if intensity <= 0.0 {
        return source.clone();
    }
    let (w, h) = (source.width() as f32, source.height() as f32);
    let cx = w * v.f32("position_x").clamp(0.0, 100.0) / 100.0;
    let cy = h * v.f32("position_y").clamp(0.0, 100.0) / 100.0;
    let diagonal = diagonal_of(source);
    let radius_px = diagonal * v.f32("radius").clamp(5.0, 100.0) / 200.0;
    let ray_length_px = diagonal * v.f32("ray_length").clamp(0.0, 100.0) / 200.0;
    let c = v.color("color");
    let mut canvas = canvas_from_image(source);
    let glare_alpha = (255.0 * intensity) as u8;
    let center = with_alpha(c, glare_alpha);
    let edge = with_alpha(c, 0);
    let mid = with_alpha(c, (glare_alpha as f32 * 0.4) as u8);
    if let Some(shader) = SkShader::radial((cx, cy), radius_px, &[center, mid, edge], Some(&[0.0, 0.4, 1.0]), TileMode::Clamp) {
        canvas.fill_rect_shader(0.0, 0.0, w, h, &shader, SkBlend::Screen, true);
    }
    let ray_count = v.int("ray_count").clamp(0, 12);
    if ray_count > 0 && ray_length_px > 1.0 {
        let angle_step = 360.0 / ray_count as f32;
        let stroke = Stroke { width: radius_px * 0.15, line_cap: LineCap::Round, ..Default::default() };
        for i in 0..ray_count {
            let angle = i as f32 * angle_step * std::f32::consts::PI / 180.0;
            let (ex, ey) = (cx + angle.cos() * ray_length_px, cy + angle.sin() * ray_length_px);
            if let Some(shader) = SkShader::linear((cx, cy), (ex, ey), &[center, edge], Some(&[0.0, 1.0]), TileMode::Clamp) {
                let mut ray = sharex_render::sk_path::SkPath::new();
                ray.move_to(cx, cy);
                ray.line_to(ex, ey);
                canvas.stroke_path_shader(&ray, &stroke, &shader, SkBlend::Screen, true);
            }
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Glitch shift

fn glitch_shift(source: &RgbaImage, v: &Values) -> RgbaImage {
    let intensity = v.int("intensity");
    if intensity <= 0 {
        return source.clone();
    }
    let (w, h) = (source.width() as i32, source.height() as i32);
    let src = pixels(source);
    let mut dst = src.clone();
    let mut rng = DotNetRandom::new(42);
    let max_shift = w * intensity / 100;
    let band_count = v.int("bands").max(2);
    for _ in 0..band_count {
        let band_start = rng.next_max(h);
        let band_height = rng.next_range(2, 3.max(h / band_count));
        let shift = rng.next_range(-max_shift, max_shift + 1);
        for y in band_start..(band_start + band_height).min(h) {
            for x in 0..w {
                let sx = x - shift;
                dst[(y * w + x) as usize] = if sx >= 0 && sx < w { src[(y * w + sx) as usize] } else { [0, 0, 0, 255] };
            }
        }
    }
    from_pixels(w as u32, h as u32, dst)
}

// ---------------------------------------------------------------------------------------------------------------------
// Glow

fn glow(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size");
    let (ox, oy) = (v.int("offset_x"), v.int("offset_y"));
    let auto = v.bool("auto_resize");
    let pad = if auto { size } else { 0 };
    let (left, right) = if auto { ((-ox).max(0) + pad, ox.max(0) + pad) } else { (0, 0) };
    let (top, bottom) = if auto { ((-oy).max(0) + pad, oy.max(0) + pad) } else { (0, 0) };
    let (nw, nh) = (source.width() as i32 + left + right, source.height() as i32 + top + bottom);
    let mut canvas = Pixmap::new(nw.max(1) as u32, nh.max(1) as u32).expect("non-empty size");
    let glow_color = with_alpha(v.color("color"), (255.0 * v.f32("strength") / 100.0) as u8);
    let tinted = map_pixels(source, |c| blend_color_filter_px(c, glow_color, Blend::SrcIn));
    draw_blurred(&mut canvas, &to_pixmap(&tinted), left + ox, top + oy, size as f32, Blend::SrcOver, 1.0);
    draw_layer(&mut canvas, &to_pixmap(source), left, top, Blend::SrcOver, 1.0);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Golden border

fn golden_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size").clamp(5, 80);
    let bevel = v.f32("bevel_strength").clamp(0.0, 100.0) / 100.0;
    let base = v.color("color");
    let (dark, light, highlight) = (darken(base, 0.55), lighten(base, 0.35), lighten(base, 0.60));
    let (nw, nh) = (source.width() as i32 + size * 2, source.height() as i32 + size * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    draw_golden_frame(&mut canvas, nw as f32, nh as f32, size as f32, bevel, base, dark, light, highlight);
    canvas.draw_image(size, size, source.width(), &skia_pixels(source), straight_store());
    if v.bool("inner_border") {
        canvas_stroke_rect(&mut canvas, (size - 1) as f32, (size - 1) as f32, (source.width() + 2) as f32, (source.height() + 2) as f32, 1.5, dark);
    }
    if v.bool("outer_border") {
        canvas_stroke_rect(&mut canvas, 0.5, 0.5, (nw - 1) as f32, (nh - 1) as f32, 1.5, dark);
    }
    from_canvas(&canvas)
}

#[allow(clippy::too_many_arguments)]
fn draw_golden_frame(c: &mut sharex_render::sk_canvas::Canvas, width: f32, height: f32, size: f32, bevel: f32, base: Px, dark: Px, light: Px, highlight: Px) {
    c.fill_rect(0.0, 0.0, width, size, base, true);
    c.fill_rect(0.0, height - size, width, height, base, true);
    c.fill_rect(0.0, 0.0, size, height, base, true);
    c.fill_rect(width - size, 0.0, width, height, base, true);
    if bevel <= 0.0 {
        return;
    }
    let clear = with_alpha(base, 0);
    let a = |v: f32| (v * bevel) as u8;
    let bw = size * 0.35 * bevel;
    canvas_gradient_rect(c, (0.0, 0.0), (0.0, bw), with_alpha(highlight, a(200.0)), clear, (0.0, 0.0, width, bw));
    canvas_gradient_rect(c, (0.0, 0.0), (bw, 0.0), with_alpha(highlight, a(180.0)), clear, (0.0, 0.0, bw, height));
    canvas_gradient_rect(c, (0.0, height), (0.0, height - bw), with_alpha(dark, a(200.0)), clear, (0.0, height - bw, width, bw));
    canvas_gradient_rect(c, (width, 0.0), (width - bw, 0.0), with_alpha(dark, a(200.0)), clear, (width - bw, 0.0, bw, height));
    let ib = size * 0.25 * bevel;
    canvas_gradient_rect(c, (0.0, size), (0.0, size - ib), with_alpha(dark, a(160.0)), clear, (size, size - ib, width - size * 2.0, ib));
    canvas_gradient_rect(c, (size, 0.0), (size - ib, 0.0), with_alpha(dark, a(140.0)), clear, (size - ib, size, ib, height - size * 2.0));
    canvas_gradient_rect(c, (0.0, height - size), (0.0, height - size + ib), with_alpha(light, a(140.0)), clear, (size, height - size, width - size * 2.0, ib));
    canvas_gradient_rect(c, (width - size, 0.0), (width - size + ib, 0.0), with_alpha(light, a(140.0)), clear, (width - size, size, ib, height - size * 2.0));
    let groove = size * 0.5;
    let stroke = Stroke { width: 1.0, ..Default::default() };
    for (color, d) in [(with_alpha(dark, a(120.0)), 0.0), (with_alpha(highlight, a(80.0)), 1.0)] {
        for (x0, y0, x1, y1) in [(0.0, groove + d, width, groove + d), (0.0, height - groove + d, width, height - groove + d), (groove + d, 0.0, groove + d, height), (width - groove + d, 0.0, width - groove + d, height)] {
            let mut line = sharex_render::sk_path::SkPath::new();
            line.move_to(x0, y0);
            line.line_to(x1, y1);
            c.stroke_path(&line, &stroke, color, true);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Gradient fade border

fn gradient_fade_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let border = v.int("border_size").clamp(10, 300);
    let mid_t = v.f32("mid_position").clamp(10.0, 90.0) / 100.0;
    let (outer, mid, inner) = (v.color("outer_color"), v.color("mid_color"), v.color("inner_color"));
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let lerp_c = |a: Px, b: Px, t: f32| -> Px { std::array::from_fn(|i| to_byte(a[i] as f32 + (b[i] as f32 - a[i] as f32) * t)) };
    let frame = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let (top, bottom) = (y < border, y >= border + sh);
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (left, right) = (x < border, x >= border + sw);
            if !top && !bottom && !left && !right {
                continue;
            }
            let dl = if left { border - x } else { 0 };
            let dr = if right { x - border - sw + 1 } else { 0 };
            let dt = if top { border - y } else { 0 };
            let db = if bottom { y - border - sh + 1 } else { 0 };
            let dist = dl.max(dr).max(dt.max(db));
            let t = (dist as f32 / border as f32).clamp(0.0, 1.0);
            *out = if t < mid_t {
                lerp_c(inner, mid, smooth_step(0.0, 1.0, t / mid_t))
            } else {
                lerp_c(mid, outer, smooth_step(0.0, 1.0, (t - mid_t) / (1.0 - mid_t)))
            };
        }
    });
    let mut canvas = to_pixmap(&frame);
    draw_bitmap(&mut canvas, source, border, border);
    if v.bool("glow_edge") {
        let mut layer = Pixmap::new(nw as u32, nh as u32).expect("non-empty size");
        stroke_frame(&mut layer, border as f32, border as f32, sw as f32, sh as f32, 3.0, with_alpha(inner, 120), Transform::identity());
        draw_blurred(&mut canvas, &layer, 0, 0, 4.0, Blend::SrcOver, 1.0);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Halation

fn halation(source: &RgbaImage, v: &Values) -> RgbaImage {
    let threshold = v.f32("threshold").clamp(0.0, 100.0) / 100.0;
    let radius = v.f32("radius").clamp(1.0, 100.0);
    let strength = v.f32("strength").clamp(0.0, 150.0) / 100.0;
    let warmth = v.f32("warmth").clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0 {
        return source.clone();
    }
    let src = pixels(source);
    let (w, h) = (source.width(), source.height());
    let low = (threshold - 0.18).clamp(0.0, 1.0);
    let high = (threshold + 0.12).clamp(0.0, 1.0);
    let red_boost = lerp(1.20, 1.85, warmth);
    let green_boost = lerp(0.55, 0.85, warmth);
    let blue_boost = lerp(0.35, 0.15, warmth);
    let halo_src: Vec<Px> = src
        .iter()
        .map(|&c| {
            let l = luminance01(c);
            let mask = smooth_step(low, high, l);
            if mask <= 0.0 {
                return TRANSPARENT;
            }
            let gain = mask * (0.40 + 0.60 * l.powf(1.4));
            skia_round_trip([
                to_byte(c[0] as f32 * gain * red_boost),
                to_byte(c[1] as f32 * gain * green_boost),
                to_byte(c[2] as f32 * gain * blue_boost),
                to_byte(c[3] as f32 * mask),
            ])
        })
        .collect();
    let halo = blurred_clamp(&from_pixels(w, h, halo_src), radius);
    let halo = pixels(&halo);
    let blend = |s: u8, n: f32| {
        let src = s as f32 / 255.0;
        let mut screen = 1.0 - (1.0 - src) * (1.0 - n.clamp(0.0, 1.0));
        if n > 1.0 {
            screen += (n - 1.0) * 0.35;
        }
        to_byte(screen * 255.0)
    };
    let out: Vec<Px> = src
        .iter()
        .zip(&halo)
        .map(|(&s, &hl)| {
            let hr = (hl[0] as f32 / 255.0) * strength * (1.0 + warmth * 0.5);
            let hg = (hl[1] as f32 / 255.0) * strength * (0.85 + warmth * 0.15);
            let hb = (hl[2] as f32 / 255.0) * strength * (0.65 - warmth * 0.25);
            [blend(s[0], hr), blend(s[1], hg), blend(s[2], hb), s[3]]
        })
        .collect();
    from_pixels(w, h, out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Halftone

fn halftone(source: &RgbaImage, v: &Values) -> RgbaImage {
    let cell = v.int("cell_size").clamp(3, 24) as f32;
    let softness = v.f32("dot_softness").clamp(0.0, 100.0) / 100.0;
    let ink = v.f32("ink_strength").clamp(0.0, 100.0) / 100.0;
    let source_blend = v.f32("source_blend").clamp(0.0, 100.0) / 100.0;
    let offset = v.f32("angle_offset").clamp(-45.0, 45.0) * (std::f32::consts::PI / 180.0);
    let rot = |deg: f32| {
        let a = deg * (std::f32::consts::PI / 180.0) + offset;
        (a.cos(), a.sin())
    };
    let (cr, mr, yr, kr) = (rot(15.0), rot(75.0), (offset.cos(), offset.sin()), rot(45.0));
    let src = pixels(source);
    let w = source.width() as usize;
    let coverage = |x: f32, y: f32, (c, s): (f32, f32), intensity: f32| -> f32 {
        if intensity <= 0.0001 {
            return 0.0;
        }
        let u = (x * c + y * s) / cell;
        let vv = (-x * s + y * c) / cell;
        let fu = u - u.floor() - 0.5;
        let fv = vv - vv.floor() - 0.5;
        let distance = (fu * fu + fv * fv).sqrt();
        let radius = 0.5 * intensity.clamp(0.0, 1.0).sqrt();
        let soft = 0.01 + softness * 0.14;
        1.0 - smooth_step((radius - soft).max(0.0), radius + soft, distance)
    };
    par_rows(w, source.height() as usize, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let p = src[y * w + x];
            let (r, g, b) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
            let mut k = 1.0 - r.max(g.max(b));
            let denom = 1.0 - k;
            let (c, m, yv) = if denom <= 0.0001 {
                (0.0, 0.0, 0.0)
            } else {
                (((1.0 - r - k) / denom).clamp(0.0, 1.0), ((1.0 - g - k) / denom).clamp(0.0, 1.0), ((1.0 - b - k) / denom).clamp(0.0, 1.0))
            };
            if denom > 0.0001 {
                k = k.clamp(0.0, 1.0);
            }
            let (fx, fy) = (x as f32, y as f32);
            let dots = [
                (coverage(fx, fy, cr, c) * ink, [0.0, 1.0, 1.0]),
                (coverage(fx, fy, mr, m) * ink, [1.0, 0.0, 1.0]),
                (coverage(fx, fy, yr, yv) * ink, [1.0, 1.0, 0.0]),
                (coverage(fx, fy, kr, k) * ink * 1.1, [0.0, 0.0, 0.0]),
            ];
            let mut o = [1.0f32; 3];
            for (alpha, color) in dots {
                let t = alpha.clamp(0.0, 1.0);
                for i in 0..3 {
                    o[i] = lerp(o[i], color[i], t);
                }
            }
            let s = [r, g, b];
            *out = [
                to_byte(lerp(o[0], s[0], source_blend) * 255.0),
                to_byte(lerp(o[1], s[1], source_blend) * 255.0),
                to_byte(lerp(o[2], s[2], source_blend) * 255.0),
                p[3],
            ];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Heat haze refraction

fn heat_haze_refraction(source: &RgbaImage, v: &Values) -> RgbaImage {
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0 {
        return source.clone();
    }
    let frequency = v.f32("frequency").clamp(0.0, 100.0) / 100.0;
    let blur_radius = v.f32("blur_radius").clamp(0.0, 30.0);
    let max_offset = v.f32("offset").clamp(-200.0, 200.0) * (0.5 + 1.2 * frequency) * strength;
    let lum_influence = v.f32("luminance_influence").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (source.width() as usize, source.height() as usize);
    let src_px = pixels(source);
    let blurred = (blur_radius > 0.01 && strength > 0.01).then(|| pixels(&blur(source, blur_radius, blur_radius)));
    let inv_w = 1.0 / (w as i32 - 1).max(1) as f32;
    let inv_h = 1.0 / (h as i32 - 1).max(1) as f32;
    const SEED: i32 = 2026;
    let phase = (SEED % 10_000) as f32 * 0.017;
    let sampler = Src { px: &src_px, w, h };
    par_rows(w, h, |y, row| {
        let vv = y as f32 * inv_h;
        for (x, out) in row.iter_mut().enumerate() {
            let idx = y * w + x;
            let s = src_px[idx];
            let lum_weight = lerp(1.0, luminance01(s), lum_influence);
            let u = x as f32 * inv_w;
            let w1 = ((u * 10.0 + vv * 6.0) * (0.6 + frequency * 1.8) + phase).sin();
            let w2 = ((u * 7.0 - vv * 12.0) * (0.4 + frequency * 1.7) - phase * 1.23).cos();
            let dx = (w1 * 0.60 + w2 * 0.40) * max_offset * lum_weight;
            let dy = (w2 * 0.55 - w1 * 0.45) * max_offset * lum_weight;
            let warped = sampler.bilinear(x as f32 + dx, y as f32 + dy);
            let mut wc = [warped[0] as f32 / 255.0, warped[1] as f32 / 255.0, warped[2] as f32 / 255.0];
            if let Some(bl) = &blurred {
                let b = bl[idx];
                let mix = strength * (0.25 + 0.75 * (blur_radius / 30.0));
                for i in 0..3 {
                    wc[i] = lerp(wc[i], b[i] as f32 / 255.0, mix);
                }
            }
            *out = [
                to_byte(lerp(s[0] as f32 / 255.0, wc[0], strength) * 255.0),
                to_byte(lerp(s[1] as f32 / 255.0, wc[1], strength) * 255.0),
                to_byte(lerp(s[2] as f32 / 255.0, wc[2], strength) * 255.0),
                s[3],
            ];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Heat map

fn heat_map(source: &RgbaImage, _: &Values) -> RgbaImage {
    let src = pixels(source);
    let out = src
        .iter()
        .map(|&c| {
            let t = luminance01(c);
            let b = |v: f32| v as u8;
            let (r, g, bl) = if t < 0.2 {
                (0, 0, b(t / 0.2 * 255.0))
            } else if t < 0.4 {
                (0, b((t - 0.2) / 0.2 * 255.0), 255)
            } else if t < 0.6 {
                (0, 255, b((1.0 - (t - 0.4) / 0.2) * 255.0))
            } else if t < 0.8 {
                (b((t - 0.6) / 0.2 * 255.0), 255, 0)
            } else {
                let s = (t - 0.8) / 0.2;
                (255, b((1.0 - s) * 255.0), b(s * 255.0))
            };
            [r, g, bl, c[3]]
        })
        .collect();
    from_pixels(source.width(), source.height(), out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Hexagonal pixelate

/// `HexagonalPixelateImageEffect.Apply`.
fn hexagonal_pixelate(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size").max(4);
    let (w, h) = (source.width() as i32, source.height() as i32);
    let s = Src::new(source);
    let mut canvas = tiny_skia::Pixmap::new(w as u32, h as u32).expect("non-empty size");
    let size_f = size as f32;
    let hex_w = size_f * 2.0;
    let hex_h = size_f * 3f32.sqrt();
    let mut row = -1.0f32;
    while row * hex_h / 2.0 < h as f32 + hex_h {
        let y_center = row * hex_h / 2.0;
        let x_offset = if row % 2.0 == 0.0 { 0.0 } else { size_f * 1.5 };
        let mut col = -1.0f32;
        while col * hex_w * 0.75 < w as f32 + hex_w {
            let x_center = col * size_f * 3.0 + x_offset;
            let sx = (x_center as i32).clamp(0, w - 1) as usize;
            let sy = (y_center as i32).clamp(0, h - 1) as usize;
            let c = skia_px(s.at(sx, sy));
            if c[3] > 0 {
                let mut pb = tiny_skia::PathBuilder::new();
                for i in 0..6 {
                    let angle = PI / 3.0 * i as f32 - PI / 6.0;
                    let (x, y) = (x_center + size_f * angle.cos(), y_center + size_f * angle.sin());
                    if i == 0 {
                        pb.move_to(x, y);
                    } else {
                        pb.line_to(x, y);
                    }
                }
                pb.close();
                if let Some(path) = pb.finish() {
                    let mut p = paint(c);
                    p.anti_alias = false;
                    canvas.fill_path(&path, &p, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
                }
            }
            col += 1.0;
        }
        row += 1.0;
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Hologram scan

/// `HologramScanImageEffect.Apply`.
fn hologram_scan(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 6006;
    let scanline = v.f32("scanline_strength").clamp(0.0, 100.0) / 100.0;
    let glitch = v.f32("glitch_amount").clamp(0.0, 100.0) / 100.0;
    let chroma = v.int("chroma_shift").clamp(0, 12);
    let glow = v.f32("glow_amount").clamp(0.0, 100.0) / 100.0;
    if scanline <= 0.0 && glitch <= 0.0 && chroma <= 0 && glow <= 0.0 {
        return source.clone();
    }
    let s = Src::new(source);
    let chroma = chroma as f32;
    par_rows(s.w, s.h, |y, row| {
        let yi = y as i32;
        let yf = y as f32;
        let band = yi / 6;
        let band_noise = hash01(band, 13, SEED);
        let band_sign = hash01(band, 31, SEED) * 2.0 - 1.0;
        let max_shift = glitch * 18.0;
        let burst = if band_noise > 0.60 { (band_noise - 0.60) / 0.40 } else { 0.0 };
        let row_shift = burst * max_shift * band_sign + (yf * 0.11 + SEED as f32 * 0.001).sin() * glitch * 2.5;
        let line_sine = 0.5 + 0.5 * (yf * PI).sin();
        let scanline_factor = 1.0 - scanline * (0.30 + 0.70 * line_sine);
        for (x, out) in row.iter_mut().enumerate() {
            let fx = x as f32 + row_shift;
            let sample_r = s.bilinear(fx + chroma, yf);
            let sample_g = s.bilinear(fx, yf);
            let sample_b = s.bilinear(fx - chroma, yf);
            let r = sample_r[0] as f32 / 255.0;
            let g = sample_g[1] as f32 / 255.0;
            let b = sample_b[2] as f32 / 255.0;
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let mut hr = lum * 0.18 + r * 0.20;
            let mut hg = lum * 0.85 + g * 0.35;
            let mut hb = lum * 1.25 + b * 0.45;
            let pulse = 0.85 + 0.15 * (yf * 0.45 + x as f32 * 0.03 + SEED as f32 * 0.0003).sin();
            hr *= scanline_factor * pulse;
            hg *= scanline_factor * pulse;
            hb *= scanline_factor * pulse;
            let glow_boost = glow * lum.powf(2.2);
            hr += glow_boost * 0.08;
            hg += glow_boost * 0.25;
            hb += glow_boost * 0.45;
            if band_noise > 0.92 && hash01(x as i32, yi, SEED ^ 99) > 0.97 {
                hr += 0.35;
                hg += 0.35;
                hb += 0.35;
            }
            *out = rgb01(hr, hg, hb, sample_g[3]);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Holographic foil shimmer

/// `HolographicFoilShimmerImageEffect.Apply`.
fn holographic_foil_shimmer(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 2026;
    let intensity = v.f32("intensity").clamp(0.0, 100.0) / 100.0;
    let scale = v.f32("scale").clamp(40.0, 300.0);
    let inv_scale = 1.0 / scale;
    let phase = v.f32("shift").clamp(0.0, 360.0) * (PI / 180.0);
    let specular = v.f32("specular").clamp(0.0, 100.0) / 100.0;
    let grain = v.f32("grain").clamp(0.0, 100.0) / 100.0;
    if intensity <= 0.0001 {
        return source.clone();
    }
    let s = Src::new(source);
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let src = skia_px(s.at(x, y));
            let (sr, sg, sb) = (src[0] as f32 / 255.0, src[1] as f32 / 255.0, src[2] as f32 / 255.0);
            let lum = 0.2126 * sr + 0.7152 * sg + 0.0722 * sb;
            let u = x as f32 * inv_scale;
            let vv = y as f32 * inv_scale;
            let wave_a = (u * 2.7 + vv * 1.9 + phase).sin();
            let wave_b = (u * 3.6 - vv * 2.2 - phase * 0.7).cos();
            let wave_c = ((u + vv) * 4.1 + phase * 1.3).sin();
            let wave = wave_a * 0.45 + wave_b * 0.35 + wave_c * 0.2;
            let mut hue = wave * 0.5 + 0.5 + u * 0.08 + vv * 0.04;
            hue -= hue.floor();
            let sat = 0.65 + 0.25 * lum;
            let val = 0.80 + 0.20 * lum;
            let (hr, hg, hb) = hsv_to_rgb(hue, sat, val);
            let scan = 0.5 + 0.5 * (((u + vv * 0.35) * 35.0) + phase * 2.0).sin();
            let shimmer = intensity * (scan * 0.55 + 0.45);
            let spec_band = (u * 8.0 - vv * 5.0 + phase * 1.5).sin();
            let spec_band = spec_band.max(0.0).powf(8.0) * specular;
            let mut or = hr * shimmer + spec_band;
            let mut og = hg * shimmer + spec_band * 0.92;
            let mut ob = hb * shimmer + spec_band * 1.08;
            if grain > 0.001 {
                let micro = hash01(x as i32, y as i32, SEED);
                let sparkle = micro.powf(22.0) * grain * 1.8;
                or += sparkle;
                og += sparkle * 0.95;
                ob += sparkle * 1.1;
            }
            let blend = intensity * (0.42 + 0.58 * lum);
            let scr = |c: f32, o: f32| 1.0 - (1.0 - c) * (1.0 - o.min(1.0));
            *out = rgb01(lerp(sr, scr(sr, or), blend), lerp(sg, scr(sg, og), blend), lerp(sb, scr(sb, ob), blend), src[3]);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Infrared false color

/// `AnalogEffectHelper.FromHsl`: the hue wrapped into 0..360, saturation and lightness clamped.
fn analog_from_hsl(mut h: f32, s: f32, l: f32, a: u8) -> Px {
    if !h.is_finite() {
        h = 0.0;
    }
    while h < 0.0 {
        h += 360.0;
    }
    while h >= 360.0 {
        h -= 360.0;
    }
    from_hsl(h, s.clamp(0.0, 100.0), l.clamp(0.0, 100.0), a)
}

/// `InfraredFalseColorImageEffect.Apply`.
fn infrared_false_color(source: &RgbaImage, v: &Values) -> RgbaImage {
    let intensity = v.f32("intensity").clamp(0.0, 100.0) / 100.0;
    let foliage_shift = v.f32("foliage_shift").clamp(0.0, 100.0) / 100.0;
    let sky_darkening = v.f32("sky_darkening").clamp(0.0, 100.0) / 100.0;
    let glow = v.f32("glow").clamp(0.0, 100.0) / 100.0;
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    if intensity <= 0.0001 {
        return source.clone();
    }
    let glow_bitmap = (glow > 0.01).then(|| blurred_clamp(source, 6.0 + glow * 12.0));
    let s = Src::new(source);
    let g = Src::new(glow_bitmap.as_ref().unwrap_or(source));
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let src = skia_px(s.at(x, y));
            let (h, sat, l) = to_hsl(src);
            let (nh, ns, nl);
            let is_foliage = (45.0..=170.0).contains(&h) && sat >= 18.0;
            let is_sky = (170.0..=260.0).contains(&h) && sat >= 12.0;
            if is_foliage {
                nh = lerp(h, 8.0 + l * 0.16, foliage_shift * (0.55 + intensity * 0.35));
                ns = 100f32.min(sat * (1.0 + 0.18 * intensity + 0.32 * foliage_shift));
                nl = 100f32.min(l + intensity * 14.0 + foliage_shift * 10.0);
            } else if is_sky {
                nh = lerp(h, 196.0, 0.22 + intensity * 0.28);
                ns = 100f32.min(sat * (1.03 + 0.10 * intensity));
                nl = 0f32.max(l * (1.0 - sky_darkening * 0.46));
            } else {
                nh = lerp(h, h + 6.0, intensity * 0.10);
                ns = 100f32.min(sat * (1.0 + intensity * 0.06));
                nl = (l + intensity * 3.0).clamp(0.0, 100.0);
            }
            let mapped = analog_from_hsl(nh, ns, nl, src[3]);
            let mut r = apply_contrast(mapped[0] as f32 / 255.0, contrast);
            let mut gg = apply_contrast(mapped[1] as f32 / 255.0, contrast);
            let mut b = apply_contrast(mapped[2] as f32 / 255.0, contrast);
            if glow > 0.0001 {
                let mask = 0f32.max((luminance01(skia_px(g.at(x, y))) - 0.52) / 0.48);
                let mask = mask.powf(1.55) * glow;
                r = screen(r, mask * 0.80);
                gg = screen(gg, mask * 0.18);
                b = screen(b, mask * 0.42);
            }
            *out = rgb01(r, gg, b, src[3]);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Ink splatter + drips

/// `InkSplatterDripsImageEffect.Apply`; its seed is `Random.Shared.Next(1, int.MaxValue)`.
fn ink_splatter_drips(source: &RgbaImage, v: &Values) -> RgbaImage {
    let seed = DotNetRandom::shared().next_range(1, i32::MAX);
    ink_splatter_drips_seeded(source, v, seed)
}

fn ink_splatter_drips_seeded(source: &RgbaImage, v: &Values, seed: i32) -> RgbaImage {
    let ink_amount = v.f32("ink_amount").clamp(0.0, 100.0) / 100.0;
    let drip_length = v.f32("drip_length").clamp(0.0, 100.0) / 100.0;
    let spread = v.f32("spread").clamp(0.0, 100.0) / 100.0;
    let paper_fade = v.f32("paper_fade").clamp(0.0, 100.0) / 100.0;
    if ink_amount <= 0.0001 && paper_fade <= 0.0001 {
        return source.clone();
    }
    let height = source.height() as i32;
    let splat_cell = 14.0 + (1.0 - spread) * 16.0;
    let splat_radius = 3.6 + spread * 11.5;
    let splat_density = 0.04 + ink_amount * 0.25;
    let drip_cell = 12.0 + (1.0 - spread) * 24.0;
    let drip_probability = 0.12 + ink_amount * 0.42;
    let s = Src::new(source);
    par_rows(s.w, s.h, |y, row| {
        let yi = y as i32;
        for (x, out) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let src = skia_px(s.at(x, y));
            let (mut r, mut g, mut b, a) = (src[0] as f32, src[1] as f32, src[2] as f32, src[3] as f32);
            if paper_fade > 0.0001 {
                let gray = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let paper_noise = (hash01(xi, yi, seed ^ 131) * 2.0 - 1.0) * paper_fade * 8.0;
                let target = gray + 9.0 * paper_fade + paper_noise;
                let mix = paper_fade * 0.48;
                r = lerp(r, target, mix);
                g = lerp(g, target, mix);
                b = lerp(b, target + 4.0, mix);
            }
            let splatter = splat_mask(xi, yi, splat_cell, splat_radius, splat_density, seed ^ 991);
            let drips = drip_mask(xi, yi, height, drip_cell, drip_probability, drip_length, spread, seed ^ 3701);
            let speckle = hash01(xi, yi, seed ^ 5239).powf(26.0) * ink_amount * 0.85;
            let ink_mask = (splatter * 0.9 + drips * 0.85 + speckle).clamp(0.0, 1.0) * ink_amount;
            if ink_mask > 0.0001 {
                let bleed = (splatter - 0.25).max(0.0) * 0.3;
                r = lerp(r, 11.0 + bleed * 10.0, ink_mask);
                g = lerp(g, 11.0 + bleed * 8.0, ink_mask);
                b = lerp(b, 15.0 + bleed * 12.0, ink_mask);
            }
            *out = [to_byte(r), to_byte(g), to_byte(b), to_byte(a)];
        }
    })
}

fn splat_mask(x: i32, y: i32, cell: f32, radius: f32, density: f32, seed: i32) -> f32 {
    let cell_x = (x as f32 / cell).floor() as i32;
    let cell_y = (y as f32 / cell).floor() as i32;
    let mut best = 0.0f32;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let (nx, ny) = (cell_x + ox, cell_y + oy);
            if hash01(nx, ny, seed) > density {
                continue;
            }
            let cx = (nx as f32 + hash01(nx, ny, seed ^ 177)) * cell;
            let cy = (ny as f32 + hash01(nx, ny, seed ^ 571)) * cell;
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let dist = (dx * dx + dy * dy).sqrt();
            let local = radius * (0.42 + hash01(nx, ny, seed ^ 887) * 0.95);
            let core = 1.0 - smooth_step(local * 0.28, local, dist);
            if core > best {
                best = core;
            }
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn drip_mask(x: i32, y: i32, height: i32, cell_w: f32, probability: f32, drip_length: f32, spread: f32, seed: i32) -> f32 {
    let column = (x as f32 / cell_w).floor() as i32;
    let mut strongest = 0.0f32;
    for c in column - 1..=column + 1 {
        if hash01(c, 0, seed) > probability {
            continue;
        }
        let cx = (c as f32 + hash01(c, 1, seed ^ 211)) * cell_w;
        let start_y = hash01(c, 2, seed ^ 419) * height as f32 * 0.75;
        let len = (0.08 + drip_length * 0.85) * (0.4 + hash01(c, 3, seed ^ 677) * 0.9) * height as f32;
        let thickness = (0.9 + spread * 3.2) * (0.65 + hash01(c, 4, seed ^ 991) * 0.95);
        let dy = y as f32 - start_y;
        if dy < 0.0 || dy > len {
            continue;
        }
        let dx = (x as f32 - cx).abs();
        let line = 1.0 - smooth_step(thickness * 0.45, thickness, dx);
        if line <= 0.0 {
            continue;
        }
        let tail_fade = 1.0 - smooth_step(0.0, len, dy);
        let mut drip = line * (0.55 + 0.45 * tail_fade);
        let tip_y = start_y + len;
        let (tdx, tdy) = (x as f32 - cx, y as f32 - tip_y);
        let tip_dist = (tdx * tdx + tdy * tdy * 0.55).sqrt();
        let tip = 1.0 - smooth_step(thickness * 0.2, thickness * 1.6, tip_dist);
        drip = drip.max(tip * 0.9);
        if drip > strongest {
            strongest = drip;
        }
    }
    strongest
}

// ---------------------------------------------------------------------------------------------------------------------
// Inner shadow

/// `InnerShadowImageEffect.Apply`.
fn inner_shadow(source: &RgbaImage, v: &Values) -> RgbaImage {
    let opacity = v.f32("opacity").clamp(0.0, 100.0) / 100.0;
    let size = v.int("size").clamp(0, 300);
    let color = v.color("color");
    let (ox, oy) = (v.int("offset_x"), v.int("offset_y"));
    if opacity <= 0.0 || (size <= 0 && ox == 0 && oy == 0) || color[3] == 0 {
        return source.clone();
    }
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    // The alpha mask drawn at (-offset_x, -offset_y), transparent where it leaves the image.
    let mut mask = vec![0u8; w * h];
    for y in 0..h {
        let sy = y as i64 + oy as i64;
        if sy < 0 || sy >= h as i64 {
            continue;
        }
        for x in 0..w {
            let sx = x as i64 + ox as i64;
            if sx >= 0 && sx < w as i64 {
                mask[y * w + x] = s.at(sx as usize, sy as usize)[3];
            }
        }
    }
    let radius = size as f32 / 2.0;
    if size > 0 && radius > 0.01 {
        let sigma = 0.001f32.max(radius / 3.0);
        blur_alpha(&mut mask, w, h, sigma, sigma);
    }
    let color_alpha = color[3] as f32 / 255.0;
    par_rows(w, h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let src = skia_px(s.at(x, y));
            let sa = src[3] as f32 / 255.0;
            if sa <= 0.0 {
                *out = src;
                continue;
            }
            let shifted = mask[y * w + x] as f32 / 255.0;
            let mix = clamp01(sa - shifted) * opacity * color_alpha;
            *out = [
                to_byte(lerp(src[0] as f32, color[0] as f32, mix)),
                to_byte(lerp(src[1] as f32, color[1] as f32, mix)),
                to_byte(lerp(src[2] as f32, color[2] as f32, mix)),
                src[3],
            ];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// JPEG artifact

/// `JpegArtifactImageEffect.Apply`. It simulates the artifacts with its own block math and does not encode a JPEG.
fn jpeg_artifact(source: &RgbaImage, v: &Values) -> RgbaImage {
    let amount = v.f32("compression").clamp(0.0, 100.0) / 100.0;
    let block = v.int("block_size").clamp(4, 32) as usize;
    let chroma_bleed = v.f32("chroma_bleed").clamp(0.0, 100.0) / 100.0;
    let ringing = v.f32("ringing").clamp(0.0, 100.0) / 100.0;
    if amount <= 0.0001 && ringing <= 0.0001 {
        return source.clone();
    }
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let luma_step = 1.0 + amount * 22.0;
    let chroma_step = 2.0 + amount * 38.0;
    let chroma_mix = 0.15 + chroma_bleed * 0.70 + amount * 0.08;
    // Rows of blocks are independent: build them band by band.
    let band_rows = |by: usize, out: &mut [Px]| {
        let y1 = h.min(by + block);
        let mut bx = 0;
        while bx < w {
            let x1 = w.min(bx + block);
            let (mut ay, mut acb, mut acr, mut count) = (0f32, 0f32, 0f32, 0);
            for y in by..y1 {
                for x in bx..x1 {
                    let (yy, cb, cr) = to_ycbcr(skia_px(s.at(x, y)));
                    ay += yy;
                    acb += cb;
                    acr += cr;
                    count += 1;
                }
            }
            if count > 0 {
                let inv = 1.0 / count as f32;
                ay *= inv;
                acb *= inv;
                acr *= inv;
            }
            for y in by..y1 {
                for x in bx..x1 {
                    let src = skia_px(s.at(x, y));
                    let (yy, cb, cr) = to_ycbcr(src);
                    let qy = quantize_step(lerp(yy, ay, amount * 0.16), luma_step);
                    let qcb = quantize_step(lerp(cb, acb, chroma_mix), chroma_step);
                    let qcr = quantize_step(lerp(cr, acr, chroma_mix), chroma_step);
                    out[(y - by) * w + x] = from_ycbcr(qy, qcb, qcr, src[3]);
                }
            }
            bx += block;
        }
    };
    let mut compressed = vec![TRANSPARENT; w * h];
    let bands = h.div_ceil(block);
    let threads = if w * h < 65_536 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get()).min(bands) };
    let per_thread = bands.div_ceil(threads.max(1));
    std::thread::scope(|scope| {
        for (t, chunk) in compressed.chunks_mut(per_thread * block * w).enumerate() {
            let band_rows = &band_rows;
            scope.spawn(move || {
                for (i, band) in chunk.chunks_mut(block * w).enumerate() {
                    band_rows((t * per_thread + i) * block, band);
                }
            });
        }
    });
    if ringing <= 0.0001 {
        return from_pixels(w as u32, h as u32, compressed);
    }
    let c = &compressed;
    let bs = block as i32;
    par_rows(w, h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let current = c[y * w + x];
            let boundary = boundary_factor(x as i32, y as i32, bs);
            if boundary <= 0.0 {
                *out = current;
                continue;
            }
            let lum_left = luminance(c[y * w + x.saturating_sub(1)]);
            let lum_right = luminance(c[y * w + (x + 1).min(w - 1)]);
            let lum_top = luminance(c[y.saturating_sub(1) * w + x]);
            let lum_bottom = luminance(c[(y + 1).min(h - 1) * w + x]);
            let edge = ((lum_right - lum_left) + (lum_bottom - lum_top)) * 0.25;
            let (xi, yi) = (x as i32, y as i32);
            let oscillation = ((xi + yi) as f32 * 0.82 + ((xi / bs) + (yi / bs)) as f32 * 1.7).sin();
            let sharpen = edge * oscillation * ringing * boundary * 0.32;
            *out = [
                to_byte(current[0] as f32 + sharpen * 1.05),
                to_byte(current[1] as f32 + sharpen * 0.86),
                to_byte(current[2] as f32 - sharpen * 0.30),
                current[3],
            ];
        }
    })
}

fn quantize_step(value: f32, step: f32) -> f32 {
    round_half_even(value / step) * step
}

fn boundary_factor(x: i32, y: i32, block: i32) -> f32 {
    let (lx, ly) = (x % block, y % block);
    let fx = if lx <= 1 || lx >= block - 2 { 1.0 } else { 0.0 };
    let fy = if ly <= 1 || ly >= block - 2 { 1.0 } else { 0.0 };
    f32::max(fx, fy)
}

fn to_ycbcr(c: Px) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] as f32, c[1] as f32, c[2] as f32);
    (0.299 * r + 0.587 * g + 0.114 * b, 128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b, 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b)
}

fn from_ycbcr(y: f32, cb: f32, cr: f32, a: u8) -> Px {
    let r = y + 1.402 * (cr - 128.0);
    let g = y - 0.344136 * (cb - 128.0) - 0.714136 * (cr - 128.0);
    let b = y + 1.772 * (cb - 128.0);
    [to_byte(r), to_byte(g), to_byte(b), a]
}

// ---------------------------------------------------------------------------------------------------------------------
// Lava molten border

/// `LavaMoltenBorderImageEffect.Apply`: the image grows by the border on every side.
fn lava_molten_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 8371;
    let border = v.int("border_size").clamp(12, 300);
    let rock = v.color("rock_color");
    let lava = v.color("lava_color");
    let density = v.f32("crack_density").clamp(10.0, 100.0) / 100.0;
    let glow_str = v.f32("glow_intensity").clamp(10.0, 100.0) / 100.0;
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let noise_scale = 0.04 + density * 0.06;
    let crack_width = 0.08 + density * 0.12;
    let rock_f = [rock[0] as f32 / 255.0, rock[1] as f32 / 255.0, rock[2] as f32 / 255.0];
    let lava_f = [lava[0] as f32 / 255.0, lava[1] as f32 / 255.0, lava[2] as f32 / 255.0];
    let base = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let top = y < border;
        let bottom = y >= border + sh;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            if !top && !bottom && x >= border && x < border + sw {
                continue;
            }
            let (xf, yf) = (x as f32, y as f32);
            let n1 = fractal_noise(xf * noise_scale, yf * noise_scale, 4, 2.0, 0.5, SEED);
            let n2 = fractal_noise(xf * noise_scale * 1.7 + 100.0, yf * noise_scale * 1.7 + 200.0, 3, 2.0, 0.5, SEED ^ 0x55);
            let crack1 = 1.0 - smooth_step(0.0, crack_width, n1.abs());
            let crack2 = 1.0 - smooth_step(0.0, crack_width, n2.abs());
            let crack = crack1.max(crack2);
            let lava_blend = crack * glow_str;
            let rock_noise = hash01(x, y, SEED ^ 0x77) * 0.15 - 0.075;
            let mut c: [f32; 3] = std::array::from_fn(|i| (rock_f[i] + rock_noise) * (1.0 - lava_blend) + lava_f[i] * lava_blend);
            if crack > 0.7 {
                let boost = (crack - 0.7) / 0.3 * glow_str;
                c[0] += boost * 0.6;
                c[1] += boost * 0.3;
                c[2] += boost * 0.05;
            }
            *out = rgb01(c[0], c[1], c[2], 255);
        }
    });
    let mut canvas = to_pixmap(&base);
    if v.bool("ember_sparks") {
        let count = (nw + nh) / 8;
        for i in 0..count {
            let sx = hash01(i, 0, SEED ^ 0xAB) * nw as f32;
            let sy = hash01(0, i, SEED ^ 0xCD) * nh as f32;
            let b = border as f32;
            let in_border = sx < b || sx >= b + sw as f32 || sy < b || sy >= b + sh as f32;
            if !in_border {
                continue;
            }
            if fractal_noise(sx * noise_scale, sy * noise_scale, 4, 2.0, 0.5, SEED).abs() > 0.15 {
                continue;
            }
            let brightness = hash01(i, i, SEED ^ 0xEF);
            let color = [
                to_byte(255.0 * (0.8 + brightness * 0.2)),
                to_byte(180.0 * brightness),
                to_byte(40.0 * brightness),
                to_byte(150.0 + brightness * 100.0),
            ];
            if let Some(path) = circle_path(sx, sy, 1.0 + brightness * 2.0) {
                fill_blurred(&mut canvas, &path, None, color, 2.0);
            }
        }
    }
    let glow = [lava[0], lava[1], lava[2], (60.0 * glow_str) as u8];
    if let Some(rect) = tiny_skia::Rect::from_xywh(border as f32, border as f32, sw as f32, sh as f32) {
        let path = tiny_skia::PathBuilder::from_rect(rect);
        let stroke = tiny_skia::Stroke { width: 4.0, ..Default::default() };
        fill_blurred(&mut canvas, &path, Some(&stroke), glow, 6.0);
    }
    draw_layer(&mut canvas, &to_pixmap(source), border, border, Blend::SrcOver, 1.0);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Lens blur (bokeh)

/// `LensBlurImageEffect.Apply`: a disc kernel, its taps weighted up on highlights.
fn lens_blur(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.int("radius").clamp(1, 15);
    let threshold = v.f32("highlight_threshold").clamp(0.0, 100.0) / 100.0;
    let boost = v.f32("highlight_boost").clamp(0.0, 200.0) / 100.0;
    let use_boost = boost > 0.001;
    let threshold_inv = 1.0 / 0.0001f32.max(1.0 - threshold);
    if radius <= 1 && boost <= 0.01 {
        return source.clone();
    }
    let s = Src::new(source);
    let (w, h) = (s.w as i32, s.h as i32);
    let mut kernel: Vec<(i32, i32, f32)> = Vec::new();
    let inv_radius = 1.0 / radius as f32;
    for y in -radius..=radius {
        for x in -radius..=radius {
            let d2 = x * x + y * y;
            if d2 > radius * radius {
                continue;
            }
            let distance = (d2 as f32).sqrt() * inv_radius;
            kernel.push((x, y, 1.0 - distance * 0.35));
        }
    }
    let px: Vec<Px> = s.px.iter().map(|&c| skia_px(c)).collect();
    // The highlight weight of each source pixel, 1 when the boost is off.
    let hw: Vec<f32> = px
        .iter()
        .map(|c| {
            let mut weight = 1.0f32;
            if use_boost {
                let lum = (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0;
                if lum > threshold {
                    weight += (lum - threshold) * threshold_inv * boost;
                }
            }
            weight
        })
        .collect();
    par_rows(s.w, s.h, |y, row| {
        let y = y as i32;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (mut sr, mut sg, mut sb, mut sa, mut sw) = (0f32, 0f32, 0f32, 0f32, 0f32);
            let interior = x >= radius && y >= radius && x + radius < w && y + radius < h;
            for &(kx, ky, kw) in &kernel {
                let i = if interior {
                    ((y + ky) * w + x + kx) as usize
                } else {
                    ((y + ky).clamp(0, h - 1) * w + (x + kx).clamp(0, w - 1)) as usize
                };
                let c = px[i];
                let wt = kw * hw[i];
                sr += c[0] as f32 * wt;
                sg += c[1] as f32 * wt;
                sb += c[2] as f32 * wt;
                sa += c[3] as f32 * wt;
                sw += wt;
            }
            *out = if sw <= 0.0001 {
                px[(y * w + x) as usize]
            } else {
                let inv = 1.0 / sw;
                [to_byte(sr * inv), to_byte(sg * inv), to_byte(sb * inv), to_byte(sa * inv)]
            };
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Light leak

/// `SKColors.Transparent`: transparent WHITE (0x00FFFFFF) in SkiaSharp, which matters where a gradient fades to it
/// (Skia interpolates gradient colors unpremultiplied, so the color shifts toward white as it fades).
const SK_TRANSPARENT: Px = [255, 255, 255, 0];

/// `LightLeakImageEffect.Apply`: a radial gradient from a corner or side, screened over the image.
fn light_leak(source: &RgbaImage, v: &Values) -> RgbaImage {
    let alpha = (v.f32("intensity") / 100.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return source.clone();
    }
    let (w, h) = (source.width() as f32, source.height() as f32);
    let center = match v.choice("position") {
        0 => Point::from_xy(0.0, 0.0),
        1 => Point::from_xy(w, 0.0),
        2 => Point::from_xy(0.0, h),
        3 => Point::from_xy(w, h),
        4 => Point::from_xy(0.0, h / 2.0),
        5 => Point::from_xy(w, h / 2.0),
        _ => Point::from_xy(w, 0.0),
    };
    let wi = source.width() as i32;
    let hi = source.height() as i32;
    let radius = ((wi * wi + hi * hi) as f32).sqrt() * 0.8;
    let c = v.color("color");
    let leak = with_alpha(c, (255.0 * alpha) as u8);
    let mut canvas = canvas_from_image(source);
    if let Some(shader) = SkShader::radial((center.x, center.y), radius, &[leak, SK_TRANSPARENT], Some(&[0.0, 1.0]), TileMode::Clamp) {
        canvas.fill_rect_shader(0.0, 0.0, w, h, &shader, SkBlend::Screen, false);
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Liquid glass

/// `LiquidGlassImageEffect.Apply`.
fn liquid_glass(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 9421;
    let distortion = v.f32("distortion").clamp(0.0, 35.0);
    let refraction = v.f32("refraction").clamp(0.0, 100.0) / 100.0;
    let chroma = v.int("chroma_shift").clamp(0, 8);
    let gloss = v.f32("gloss").clamp(0.0, 100.0) / 100.0;
    let flow_scale = v.f32("flow_scale").clamp(40.0, 220.0) / 100.0;
    if distortion <= 0.0 && refraction <= 0.0 && chroma <= 0 && gloss <= 0.0 {
        return source.clone();
    }
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let freq_x = 0.072 / flow_scale;
    let freq_y = 0.061 / flow_scale;
    let lum = |c: Px| luminance(skia_px(c)) / 255.0;
    par_rows(w, h, |y, row| {
        let (yi, yf) = (y as i32, y as f32);
        let y_top = y.saturating_sub(1);
        let y_bottom = (y + 1).min(h - 1);
        for (x, out) in row.iter_mut().enumerate() {
            let (xi, xf) = (x as i32, x as f32);
            let cell = hash01(xi / 18, yi / 18, SEED) * 2.0 - 1.0;
            let wave1 = (xf * freq_x + yf * (freq_y * 0.45) + cell * 2.4 + SEED as f32 * 0.001).sin();
            let wave2 = (xf * (freq_x * 0.58) - yf * (freq_y * 1.12) + cell * 1.7).cos();
            let wave3 = ((xi + yi) as f32 * (freq_x * 0.62) + cell * 3.1).sin();
            let mut ox = distortion * (0.52 * wave1 + 0.26 * wave3);
            let mut oy = distortion * (0.46 * wave2 - 0.22 * wave3);
            if refraction > 0.0 {
                let gx = lum(s.at((x + 1).min(w - 1), y)) - lum(s.at(x.saturating_sub(1), y));
                let gy = lum(s.at(x, y_bottom)) - lum(s.at(x, y_top));
                let edge = (gx * gx + gy * gy).sqrt();
                let boost = 1.0 + edge * 3.2 * refraction;
                ox = ox * boost + gx * refraction * distortion * 3.0;
                oy = oy * boost + gy * refraction * distortion * 3.0;
            }
            let (sx, sy) = (xf + ox, yf + oy);
            let (mut r, mut g, mut b, a);
            if chroma > 0 {
                let shift = chroma as f32 * 0.75;
                let cr = s.bilinear(sx + shift, sy - shift * 0.15);
                let cg = s.bilinear(sx, sy);
                let cb = s.bilinear(sx - shift, sy + shift * 0.15);
                (r, g, b, a) = (cr[0] as f32, cg[1] as f32, cb[2] as f32, cg[3]);
            } else {
                let c = s.bilinear(sx, sy);
                (r, g, b, a) = (c[0] as f32, c[1] as f32, c[2] as f32, c[3]);
            }
            if refraction > 0.0 {
                let n1 = s.bilinear(sx + 1.0, sy);
                let n2 = s.bilinear(sx - 1.0, sy);
                let n3 = s.bilinear(sx, sy + 1.0);
                let n4 = s.bilinear(sx, sy - 1.0);
                let avg = |i: usize| (n1[i] as f32 + n2[i] as f32 + n3[i] as f32 + n4[i] as f32) * 0.25;
                let mix = 0.06 + 0.18 * refraction;
                r = lerp(r, avg(0), mix);
                g = lerp(g, avg(1), mix);
                b = lerp(b, avg(2), mix);
            }
            let ridge = (wave1 - wave2).abs();
            let micro = wave3.abs();
            let spec = (1.0 - ridge * 1.35).max(0.0).powf(6.0);
            let streak = (1.0 - micro * 1.55).max(0.0).powf(4.0);
            let l = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
            let highlight = gloss * (spec * 0.62 + streak * 0.24 + l.powf(2.8) * 0.14);
            r += highlight * 88.0;
            g += highlight * 102.0;
            b += highlight * 126.0;
            let tint = (0.04 + 0.10 * refraction) * (0.4 + 0.6 * gloss);
            r = lerp(r, r + 6.0, tint);
            g = lerp(g, g + 12.0, tint);
            b = lerp(b, b + 22.0, tint);
            *out = [to_byte(r), to_byte(g), to_byte(b), a];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Liquid mercury

/// `LiquidMercuryImageEffect.Apply`.
fn liquid_mercury(source: &RgbaImage, v: &Values) -> RgbaImage {
    let reflection = v.f32("reflection").clamp(0.0, 100.0) / 100.0;
    let ripple = v.f32("ripple").clamp(0.0, 100.0) / 100.0;
    let shine = v.f32("shine").clamp(0.0, 100.0) / 100.0;
    let fluidity = v.f32("fluidity").clamp(0.0, 100.0) / 100.0;
    let depth = v.f32("depth").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let inv_w = 1.0 / 1.max(w as i32 - 1) as f32;
    let inv_h = 1.0 / 1.max(h as i32 - 1) as f32;
    let lum = |c: Px| luminance(skia_px(c)) / 255.0;
    par_rows(w, h, |y, row| {
        let vv = y as f32 * inv_h;
        for (x, out) in row.iter_mut().enumerate() {
            let src = skia_px(s.at(x, y));
            let l = lum(src);
            let gx = lum(s.at((x + 1).min(w - 1), y)) - lum(s.at(x.saturating_sub(1), y));
            let gy = lum(s.at(x, (y + 1).min(h - 1))) - lum(s.at(x, y.saturating_sub(1)));
            let u = x as f32 * inv_w;
            let wave_a = (u * 12.0 + vv * 6.5 + 0.8).sin();
            let wave_b = (u * 7.5 - vv * 14.0 - 1.4).cos();
            let field = (wave_a * 0.6 + wave_b * 0.4) * ripple;
            let mut nx = -gx * (1.35 + depth * 3.8) + field * 0.45;
            let mut ny = -gy * (1.35 + depth * 3.8) + field * 0.22;
            let mut nz = 1.0f32;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            if len <= 0.0001 {
                (nx, ny, nz) = (0.0, 0.0, 1.0);
            } else {
                let inv = 1.0 / len;
                nx *= inv;
                ny *= inv;
                nz *= inv;
            }
            let ru = u + nx * (0.55 + fluidity * 0.55) + wave_b * fluidity * 0.05;
            let rv = vv - ny * (0.85 + fluidity * 0.45) + wave_a * fluidity * 0.03;
            let env = sample_environment(ru, rv);
            let diffuse = clamp01(nz * 0.65 + 0.15);
            let fresnel = (1.0 - clamp01(nz)).powf(2.7);
            let specular = clamp01(nx * -0.22 + ny * -0.32 + nz * 0.92).powf(12.0 + shine * 42.0);
            let mut metal = clamp01(l * 0.20 + diffuse * 0.26 + env * (0.32 + reflection * 0.42));
            metal = clamp01((metal - 0.5) * (1.15 + depth * 1.55) + 0.5);
            let mut silver = lerp(0.06, 0.94, metal);
            silver = lerp(silver, 1.0, specular * (0.34 + shine * 0.46));
            silver = lerp(silver, 1.0, fresnel * (0.20 + reflection * 0.22));
            let cool = 0.01 + env * 0.03;
            *out = rgb01(clamp01(silver - cool), clamp01(silver), clamp01(silver + cool * 1.25), src[3]);
        }
    })
}

fn sample_environment(u: f32, v: f32) -> f32 {
    let a = (u * 11.5 + v * 2.1 + 0.7).sin();
    let b = (u * 18.5 - v * 8.2 - 1.1).cos();
    let c = ((u * 0.82 + v * 1.28) * 12.0 + 2.6).sin();
    (a * 0.42 + b * 0.36 + c * 0.22) * 0.5 + 0.5
}

// ---------------------------------------------------------------------------------------------------------------------
// Luminance contour lines

/// `LuminanceContourLinesImageEffect.Apply`.
fn luminance_contour_lines(source: &RgbaImage, v: &Values) -> RgbaImage {
    let levels = v.int("levels").clamp(2, 64);
    let bg_strength = v.f32("background_strength").clamp(0.0, 100.0) / 100.0;
    let line_strength = v.f32("line_strength").clamp(0.0, 100.0) / 100.0;
    if line_strength <= 0.0 && bg_strength <= 0.0 {
        return source.clone();
    }
    let bias = v.f32("threshold").clamp(0.0, 255.0) / 255.0;
    let line_width = v.f32("line_width").clamp(0.0, 200.0) / 200.0;
    let feather = 0.04 + 0.22 * line_width;
    let lc = v.color("line_color");
    let la = lc[3] as f32 / 255.0;
    let (lr, lg, lb) = (lc[0] as f32 / 255.0, lc[1] as f32 / 255.0, lc[2] as f32 / 255.0);
    let invert = v.bool("invert");
    let levels_f = levels as f32;
    map_pixels(source, |c| {
        let src = skia_px(c);
        let lum = clamp01(luminance(src) / 255.0 + bias);
        let scaled = lum * levels_f;
        let q = scaled.floor();
        let frac = scaled - q;
        let q_lum = clamp01((q + 0.5) / levels_f);
        let dist = frac.min(1.0 - frac);
        let t = smooth_step(0.0, feather, dist);
        let mut mask = 1.0 - t;
        mask *= mask;
        if invert {
            mask = 1.0 - mask;
        }
        let bg = clamp01(lerp(lum, q_lum, bg_strength));
        let mix = mask * line_strength * la;
        rgb01(lerp(bg, lr, mix), lerp(bg, lg, mix), lerp(bg, lb, mix), src[3])
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// macOS


/// `MacOSWindowImageEffect.Apply`: the image in a window frame with a title bar, on a canvas grown by the padding
/// and the shadow.
fn macos_window(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    const TITLE_BAR: i32 = 38;
    const BUTTON_RADIUS: f32 = 6.0;
    const BUTTON_SPACING: f32 = 20.0;
    const BUTTON_LEFT: f32 = 14.0;
    let corner = v.int("corner_radius").clamp(0, 30) as f32;
    let shadow = v.int("shadow_size").clamp(0, 60);
    let padding = v.int("padding").clamp(0, 100);
    let dark = v.bool("dark_mode");
    let (ww, wh) = (source.width() as i32, TITLE_BAR + source.height() as i32);
    let (tw, th) = (ww + padding * 2 + shadow * 2, wh + padding * 2 + shadow * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(tw as u32, th as u32);
    let (wx, wy) = ((padding + shadow) as f32, (padding + shadow) as f32);
    let (wwf, whf) = (ww as f32, wh as f32);
    let mut window = SkPath::new();
    window.add_round_rect(wx, wy, wx + wwf, wy + whf, corner, corner);
    if shadow > 0 {
        // A round rectangle without radii is drawn as a rectangle (`SkCanvas::onDrawRRect`).
        if corner > 0.0 {
            canvas_blurred_fill(&mut canvas, &window, shadow as f32 / 2.0, [0, 0, 0, 60]);
        } else {
            canvas_blurred_rect(&mut canvas, wx, wy, wx + wwf, wy + whf, shadow as f32 / 2.0, [0, 0, 0, 60]);
        }
    }
    let hair = Stroke { width: 1.0, ..Default::default() };
    canvas.save();
    canvas.clip_path(&window, FillRule::Winding);
    let (bar, bar_border) = if dark { ([56, 55, 57, 255], [45, 44, 46, 255]) } else { ([232, 232, 232, 255], [208, 208, 208, 255]) };
    let mut r = SkPath::new();
    r.add_rect(wx, wy, wx + wwf, wy + TITLE_BAR as f32, 0);
    canvas.fill_path(&r, FillRule::Winding, bar, true);
    let line_y = wy + TITLE_BAR as f32;
    let mut line = SkPath::new();
    line.move_to(wx, line_y);
    line.line_to(wx + wwf, line_y);
    canvas.stroke_path(&line, &hair, bar_border, true);
    let by = wy + TITLE_BAR as f32 / 2.0;
    let bx = wx + BUTTON_LEFT + BUTTON_RADIUS;
    for (i, c) in [[255u8, 95, 87, 255], [255, 189, 46, 255], [39, 201, 63, 255]].into_iter().enumerate() {
        let mut circle = SkPath::new();
        circle.add_circle(bx + BUTTON_SPACING * i as f32, by, BUTTON_RADIUS);
        canvas.fill_path(&circle, FillRule::Winding, c, true);
        let edge = [(c[0] as f32 * 0.8) as u8, (c[1] as f32 * 0.8) as u8, (c[2] as f32 * 0.8) as u8, 200];
        canvas.stroke_path(&circle, &Stroke { width: 0.5, ..Default::default() }, edge, true);
    }
    let title = v.text("title");
    if !title.trim().is_empty() {
        let text_color = if dark { [220, 220, 220, 255] } else { [74, 74, 74, 255] };
        // "San Francisco", then "Segoe UI", Medium: the system's sans serif.
        let text_y = wy + TITLE_BAR as f32 / 2.0 + 13.0 / 3.0;
        // Not installed, "San Francisco" gives the default family in Medium (Segoe UI Semibold, as DirectWrite matches
        // 500 there). The shared text engine (no backend) takes an empty family as its default sans serif, in Regular.
        let font = match text_backend() {
            Some(_) => FontSpec { family: "San Francisco", size: 13.0, weight: 500, italic: false },
            None => FontSpec::new("", 13.0, false, false),
        };
        let width = text_backend().map_or_else(|| measure_text(title, font.family, 13.0, false, false), |b| b.measure(&font, title));
        let mask = canvas_clip_mask(&canvas);
        draw_text(&mut canvas_pixmap(&mut canvas), &font, title, wx + wwf / 2.0 - width / 2.0, text_y, text_color, Transform::identity(), mask.as_ref());
    }
    canvas.draw_image(wx as i32, wy as i32 + TITLE_BAR, source.width(), &skia_pixels(source), straight_store());
    canvas.restore();
    let border = if dark { [70, 70, 70, 180] } else { [180, 180, 180, 180] };
    if corner > 0.0 {
        canvas.stroke_path(&window, &hair, border, true);
    } else {
        // A round rectangle without radii is drawn as a rectangle (`SkDraw::drawRRect`).
        canvas_stroke_rect(&mut canvas, wx, wy, wwf, whf, 1.0, border);
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Marble border

/// `MarbleBorderImageEffect.Apply`: the image grows by the border on every side.
fn marble_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let border = v.int("border_size").clamp(2, 300);
    let vein_str = v.f32("vein_strength").clamp(0.0, 100.0) / 100.0;
    let scale = v.f32("vein_scale").clamp(5.0, 100.0) / 1000.0;
    let base = v.color("base_color");
    let vein = v.color("vein_color");
    let bevel = v.bool("inner_bevel");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let frame = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let band_y = y < border || y >= border + sh;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            if !band_y && x >= border && x < border + sw {
                continue;
            }
            let turbulence = fractal_noise(x as f32 * scale, y as f32 * scale, 6, 2.0, 0.5, 42);
            let diag = (x + y) as f32 * scale * 2.0;
            let marble = ((diag + vein_str * turbulence * 20.0).sin() + 1.0) * 0.5;
            let marble = marble.powf(1.5);
            let mut c = [
                to_byte(lerp(base[0] as f32, vein[0] as f32, marble)),
                to_byte(lerp(base[1] as f32, vein[1] as f32, marble)),
                to_byte(lerp(base[2] as f32, vein[2] as f32, marble)),
                255,
            ];
            if bevel {
                let depth = inner_bevel_shade(x, y, border, sw, sh);
                if depth > 0.0 {
                    c = shade(c, -depth * 0.25);
                }
            }
            *out = c;
        }
    });
    let mut canvas = to_pixmap(&frame);
    draw_layer(&mut canvas, &to_pixmap(source), border, border, Blend::SrcOver, 1.0);
    let b = border as f32;
    if let Some(r) = Rect::from_xywh(b - 0.75, b - 0.75, sw as f32 + 1.5, sh as f32 + 1.5) {
        let path = tiny_skia::PathBuilder::from_rect(r);
        canvas.stroke_path(&path, &paint(shade(vein, -0.3)), &tiny_skia::Stroke { width: 1.5, ..Default::default() }, Transform::identity(), None);
    }
    from_pixmap(&canvas)
}

fn inner_bevel_shade(x: i32, y: i32, border: i32, sw: i32, sh: i32) -> f32 {
    let zone = border as f32 * 0.4;
    let (il, it, ir, ib) = (border as f32, border as f32, (border + sw) as f32, (border + sh) as f32);
    let (xf, yf) = (x as f32, y as f32);
    let mut d = f32::MAX;
    if xf < il {
        d = d.min(il - xf);
    }
    if xf >= ir {
        d = d.min(xf - (ir - 1.0));
    }
    if yf < it {
        d = d.min(it - yf);
    }
    if yf >= ib {
        d = d.min(yf - (ib - 1.0));
    }
    let t = 1.0 - (d / zone).clamp(0.0, 1.0);
    smooth_step(0.0, 1.0, t)
}

fn shade(c: Px, amount: f32) -> Px {
    rgb01(c[0] as f32 / 255.0 + amount, c[1] as f32 / 255.0 + amount, c[2] as f32 / 255.0 + amount, c[3])
}

// ---------------------------------------------------------------------------------------------------------------------
// Matrix digital rain

const MATRIX_CHARS: &str = "01<>[]{}*+-/\\=#$%&";

/// `MatrixDigitalRainImageEffect.Apply`.
fn matrix_digital_rain(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 1337;
    let (width, height) = (source.width() as i32, source.height() as i32);
    let cell = v.int("cell_size").clamp(6, 24);
    let density = v.f32("density").clamp(0.0, 100.0) / 100.0;
    let trail = v.int("trail_length").clamp(3, 50);
    let glow = v.f32("glow_amount").clamp(0.0, 100.0) / 100.0;
    let source_blend = v.f32("source_blend").clamp(0.0, 100.0) / 100.0;
    let rain_offset = v.f32("rain_offset").clamp(0.0, 100.0) / 100.0;
    let lum_influence = v.f32("luminance_influence").clamp(0.0, 100.0) / 100.0;
    // NormalizeCharacters, in UTF-16 units as C# indexes the string.
    let set = v.text("character_set");
    let chars: Vec<u16> = if set.trim().is_empty() {
        MATRIX_CHARS.encode_utf16().collect()
    } else {
        let mut c: Vec<u16> = set.trim().encode_utf16().collect();
        if c.len() == 1 {
            c.push(u16::from(b'0'));
        }
        c
    };
    let columns = (width as f32 / cell as f32).ceil() as i32;
    let rows = (height as f32 / cell as f32).ceil() as i32;
    let s = Src::new(source);
    let mut canvas = filled_pixmap(width as u32, height as u32, [0, 12, 0, 255]);
    if source_blend > 0.0 {
        let alpha = to_byte(source_blend * 255.0);
        draw_layer(&mut canvas, &to_pixmap(source), 0, 0, Blend::SrcOver, alpha as f32 / 255.0);
    }
    let font_size = cell as f32 * 1.02;
    let font = FontSpec::new("Consolas", font_size, false, false);
    // The outlines, for the blurred glow.
    let mut glyphs: HashMap<u16, TextPath> = HashMap::new();
    let glow_sigma = 2.2 + glow * 3.4;
    let baseline = cell as f32 * 0.88;
    let len = chars.len() as f32;
    for col in 0..columns {
        let head = ((hash01(col, SEED, SEED ^ 9) + rain_offset) % 1.0) * rows as f32;
        let head2 = ((hash01(col, SEED ^ 37, SEED ^ 101) + rain_offset * 0.63) % 1.0) * rows as f32;
        for row in 0..rows {
            let (x0, y0) = (col * cell, row * cell);
            if x0 >= width || y0 >= height {
                continue;
            }
            let (x1, y1) = (width.min(x0 + cell), height.min(y0 + cell));
            let (lum, alpha) = average_luminance(&s, x0 as usize, y0 as usize, x1 as usize, y1 as usize);
            let spawn = hash01(col, row, SEED ^ 503);
            let local_density = density * (0.35 + 0.65 * (lum_influence * lum + (1.0 - lum_influence)));
            if spawn > local_density {
                continue;
            }
            let t1 = row_trail_factor(row, head, rows, trail as f32);
            let t2 = row_trail_factor(row, head2, rows, trail as f32 * 0.75);
            let trail_factor = t1.max(t2);
            let base_intensity = lum * lum_influence + 0.35 * (1.0 - lum_influence);
            let intensity = (base_intensity * 0.55 + trail_factor * 0.9).clamp(0.0, 1.2);
            if intensity <= 0.03 {
                continue;
            }
            let mut index = ((lum * len + row as f32 * 0.61 + col as f32 * 0.17) % len).floor().abs() as usize;
            if index >= chars.len() {
                index = chars.len() - 1;
            }
            let unit = chars[index];
            let glyph = glyphs.entry(unit).or_insert_with(|| text_path(&String::from_utf16_lossy(&[unit]), "Consolas", font_size, false, false));
            let Some(path) = glyph.path.as_ref() else { continue };
            let transform = Transform::from_translate(x0 as f32, y0 as f32 + baseline - glyph.baseline);
            let glow_strength = glow * (intensity - 0.35).max(0.0);
            if glow_strength > 0.0 {
                let c = [
                    to_byte(56.0 + intensity * 72.0),
                    to_byte(180.0 + intensity * 60.0),
                    to_byte(56.0 + intensity * 70.0),
                    to_byte(glow_strength * 180.0),
                ];
                if let Some(p) = path.clone().transform(transform) {
                    fill_blurred(&mut canvas, &p, None, c, glow_sigma);
                }
            }
            // `canvas.DrawText` with a plain paint: the system's hinted glyph masks, as Skia draws them.
            let c = [to_byte(28.0 + intensity * 118.0), to_byte(120.0 + intensity * 135.0), to_byte(28.0 + intensity * 118.0), alpha];
            if text_backend().is_some() {
                let text = String::from_utf16_lossy(&[unit]);
                draw_text(&mut canvas.as_mut(), &font, &text, x0 as f32, y0 as f32 + baseline, c, Transform::identity(), None);
            } else {
                canvas.fill_path(path, &paint(c), tiny_skia::FillRule::Winding, transform, None);
            }
        }
    }
    from_pixmap(&canvas)
}

fn row_trail_factor(row: i32, head: f32, rows: i32, length: f32) -> f32 {
    let mut dist = row as f32 - head;
    if dist < 0.0 {
        dist += rows as f32;
    }
    if dist < 0.0 || dist > length {
        return 0.0;
    }
    1.0 - dist / length.max(1.0)
}

fn average_luminance(s: &Src, x0: usize, y0: usize, x1: usize, y1: usize) -> (f32, u8) {
    let (mut sum_lum, mut sum_alpha, mut count) = (0f32, 0f32, 0);
    for y in y0..y1 {
        for x in x0..x1 {
            let c = skia_px(s.at(x, y));
            sum_lum += luminance(c) / 255.0;
            sum_alpha += c[3] as f32;
            count += 1;
        }
    }
    if count == 0 {
        return (0.0, 255);
    }
    let inv = 1.0 / count as f32;
    (sum_lum * inv, to_byte(sum_alpha * inv))
}

// ---------------------------------------------------------------------------------------------------------------------
// Mean removal

/// `MeanRemovalImageEffect.Apply`: a 3 x 3 sharpening convolution.
fn mean_removal(source: &RgbaImage, _: &Values) -> RgbaImage {
    convolve_3x3(source, &[-1.0, -1.0, -1.0, -1.0, 9.0, -1.0, -1.0, -1.0, -1.0], 1.0, 0.0, false)
}

// ---------------------------------------------------------------------------------------------------------------------
// Median filter

/// `MedianFilterImageEffect.Apply`: each channel the median of its own values over the square around the pixel.
fn median_filter(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.int("radius").clamp(1, 5) as i64;
    let s = Src::new(source);
    let (w, h) = (s.w as i64, s.h as i64);
    let samples = ((radius * 2 + 1) * (radius * 2 + 1)) as usize;
    par_rows(s.w, s.h, |y, row| {
        let mut ch = [vec![0u8; samples], vec![0u8; samples], vec![0u8; samples], vec![0u8; samples]];
        for (x, out) in row.iter_mut().enumerate() {
            let mut n = 0;
            for ky in -radius..=radius {
                let sy = (y as i64 + ky).clamp(0, h - 1) as usize;
                for kx in -radius..=radius {
                    let sx = (x as i64 + kx).clamp(0, w - 1) as usize;
                    let c = skia_px(s.at(sx, sy));
                    for i in 0..4 {
                        ch[i][n] = c[i];
                    }
                    n += 1;
                }
            }
            let mid = n >> 1;
            *out = std::array::from_fn(|i| *ch[i][..n].select_nth_unstable(mid).1);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Minecraft grass

/// `MinecraftGrassImageEffect.Apply`: grass and dirt blocks along the bottom (or top) edge; the image grows by the
/// border less the overlap.
fn minecraft_grass(source: &RgbaImage, v: &Values) -> RgbaImage {
    let block = v.int("block_size").clamp(4, 64);
    let grass_rows = v.int("grass_rows").clamp(1, 8);
    let dirt_rows = v.int("dirt_rows").clamp(1, 16);
    let top = v.bool("top_edge");
    let grass = v.color("grass_color");
    let dirt = v.color("dirt_color");
    let total_rows = grass_rows + dirt_rows;
    let border_h = total_rows * block;
    let overlap = v.int("overlap").clamp(0, 8) * block;
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    // The C# canvas has no size left when the overlap eats the image and the border; keep one row.
    let new_h = (sh + border_h - overlap).max(1);
    let mut canvas = Pixmap::new(sw as u32, new_h as u32).expect("non-empty size");
    let image_y = if top { border_h - overlap } else { 0 };
    draw_layer(&mut canvas, &to_pixmap(source), 0, image_y, Blend::SrcOver, 1.0);
    let border_y = if top { 0 } else { sh - overlap };
    let cols = (sw + block - 1) / block;
    let fill = |canvas: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Px| {
        // Skia fills a rectangle without antialiasing over its edges rounded to whole pixels (`SkScalarRoundToInt`);
        // tiny-skia would drop the fraction instead.
        let round = |v: f32| (v + 0.5).floor();
        let (l, t, r, b) = (round(x), round(y), round(x + w), round(y + h));
        if let Some(r) = Rect::from_ltrb(l, t, r, b) {
            let mut p = paint(c);
            p.anti_alias = false;
            canvas.fill_rect(r, &p, Transform::identity(), None);
        }
    };
    let byte = |v: i32| v.clamp(0, 255) as u8;
    for col in 0..cols {
        let jagged = if hash01(col, 0, 42) > 0.5 { block } else { 0 };
        for row in 0..total_rows {
            let x = col * block;
            let y = if top { border_h - (row + 1) * block } else { border_y + row * block };
            let from_top = if top { total_rows - 1 - row } else { row };
            if from_top == 0 && jagged > 0 {
                continue;
            }
            let variation = hash01(col, row, 137);
            let base = if from_top < grass_rows {
                let r_var = (variation * 20.0 - 10.0) as i32;
                let g_var = (variation * 30.0 - 15.0) as i32;
                [byte(grass[0] as i32 + r_var), byte(grass[1] as i32 + g_var), byte(grass[2] as i32 + r_var), 255]
            } else {
                let d_var = (variation * 24.0 - 12.0) as i32;
                [byte(dirt[0] as i32 + d_var), byte(dirt[1] as i32 + d_var), byte(dirt[2] as i32 + d_var + 4), 255]
            };
            let draw_w = block.min(sw - x);
            if draw_w <= 0 {
                continue;
            }
            fill(&mut canvas, x as f32, y as f32, draw_w as f32, block as f32, base);
            if hash01(col, row + 100, 271) > 0.6 {
                let speckle = 1.max(block / 4);
                let sx = x as f32 + hash01(col, row, 311) * (block - speckle) as f32;
                let sy = y as f32 + hash01(col, row, 419) * (block - speckle) as f32;
                let c = [byte(base[0] as i32 - 25), byte(base[1] as i32 - 20), byte(base[2] as i32 - 20), 255];
                fill(&mut canvas, sx, sy, speckle as f32, speckle as f32, c);
            }
        }
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Miniature

/// `MiniatureImageEffect.Apply`: blurred above and below a sharp band, saturation boosted.
fn miniature(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.int("blur_radius").max(1) as f32;
    let h = source.height() as f32;
    let blurred = blur(source, radius, radius);
    let focus_y = h * v.f32("focus_position") / 100.0;
    let band_half = h * v.f32("focus_band") / 200.0;
    let top_edge = focus_y - band_half;
    let bottom_edge = focus_y + band_half;
    let sat_boost = 1.0 + v.f32("saturation") / 100.0;
    let s = Src::new(source);
    let b = Src::new(&blurred);
    par_rows(s.w, s.h, |y, row| {
        let yf = y as f32;
        let t = if yf < top_edge {
            1.0 - ((top_edge - yf) / (top_edge + 1.0)).clamp(0.0, 1.0)
        } else if yf > bottom_edge {
            1.0 - ((yf - bottom_edge) / (h - bottom_edge + 1.0)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let sharp_weight = t * t * (3.0 - 2.0 * t);
        for (x, out) in row.iter_mut().enumerate() {
            let sp = skia_px(s.at(x, y));
            let bp = skia_px(b.at(x, y));
            let mix = |i: usize| (sp[i] as f32 * sharp_weight + bp[i] as f32 * (1.0 - sharp_weight)) as u8;
            let (hue, sat, lum) = to_hsl([mix(0), mix(1), mix(2), sp[3]]);
            *out = from_hsl(hue, (sat * sat_boost).clamp(0.0, 100.0), lum, sp[3]);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Mosaic polygon

/// `MosaicPolygonImageEffect.Apply`: hexagon or triangle tiles in the color under their (jittered) centers.
fn mosaic_polygon(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 9031;
    let (width, height) = (source.width() as f32, source.height() as f32);
    let cell = v.int("cell_size").clamp(8, 80) as f32;
    let border_width = v.f32("border_width").clamp(0.0, 6.0);
    let border_opacity = v.f32("border_opacity").clamp(0.0, 100.0) / 100.0;
    let randomness = v.f32("randomness").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let mut canvas = new_canvas(source.width(), source.height());
    let stroke_color = [0, 0, 0, to_byte(255.0 * border_opacity)];
    let stroke = tiny_skia::Stroke { width: border_width, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
    let draw = |canvas: &mut sharex_render::sk_canvas::Canvas, points: &[(f32, f32)], c: Px| {
        let mut path = sharex_render::sk_path::SkPath::new();
        path.move_to(points[0].0, points[0].1);
        for p in &points[1..] {
            path.line_to(p.0, p.1);
        }
        path.close();
        canvas.fill_path(&path, tiny_skia::FillRule::Winding, c, true);
        if border_width > 0.0 && stroke_color[3] > 0 {
            canvas.stroke_path(&path, &stroke, stroke_color, true);
        }
    };
    if v.choice("shape") == 0 {
        let radius = cell * 0.5;
        let vertical = 1.732_050_8 * radius;
        let horizontal = 1.5 * radius;
        let jitter = randomness * radius * 0.45;
        let mut col = -1i32;
        loop {
            let center_x = radius + col as f32 * horizontal;
            if center_x > width + radius {
                break;
            }
            let start_y = radius + if col & 1 != 0 { vertical * 0.5 } else { 0.0 };
            let mut center_y = start_y - vertical;
            while center_y < height + radius {
                let gx = col + 4096;
                let gy = ((center_y + vertical) / vertical.max(0.0001)).floor() as i32;
                let ox = (hash01(gx, gy, SEED ^ 17) * 2.0 - 1.0) * jitter;
                let oy = (hash01(gx, gy, SEED ^ 73) * 2.0 - 1.0) * jitter;
                let (cx, cy) = (center_x + ox, center_y + oy);
                let c = s.bilinear(cx, cy);
                let points: Vec<(f32, f32)> = (0..6)
                    .map(|i| {
                        let angle = std::f32::consts::PI / 3.0 * i as f32 - std::f32::consts::PI / 6.0;
                        (cx + angle.cos() * radius, cy + angle.sin() * radius)
                    })
                    .collect();
                draw(&mut canvas, &points, c);
                center_y += vertical;
            }
            col += 1;
        }
    } else {
        let side = cell;
        let tri_h = side * 0.866_025_4;
        let half = side * 0.5;
        let jitter = randomness * side * 0.30;
        let rows = (height / tri_h).ceil() as i32 + 2;
        let cols = (width / half).ceil() as i32 + 2;
        for row in -1..rows {
            let base_y = row as f32 * tri_h;
            for col in -1..cols {
                let base_x = col as f32 * half;
                let up = (row + col) & 1 == 0;
                let (p1, p2, p3) = if up {
                    ((base_x, base_y + tri_h), (base_x + half, base_y), (base_x + side, base_y + tri_h))
                } else {
                    ((base_x, base_y), (base_x + side, base_y), (base_x + half, base_y + tri_h))
                };
                let mut cx = (p1.0 + p2.0 + p3.0) / 3.0;
                let mut cy = (p1.1 + p2.1 + p3.1) / 3.0;
                cx += (hash01(col, row, SEED ^ 173) * 2.0 - 1.0) * jitter;
                cy += (hash01(col, row, SEED ^ 719) * 2.0 - 1.0) * jitter;
                let c = s.bilinear(cx, cy);
                draw(&mut canvas, &[p1, p2, p3], c);
            }
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Mosaic tile border

/// `MosaicTileBorderImageEffect.Apply`: the image grows by the border on every side.
fn mosaic_tile_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 5923;
    let border = v.int("border_size").clamp(12, 300);
    let tile = v.f32("tile_size").clamp(4.0, 60.0);
    let grout_w = v.f32("grout_width").clamp(0.5, 8.0);
    let variety = v.f32("color_variety").clamp(0.0, 100.0) / 100.0;
    let sat = v.f32("saturation").clamp(0.0, 100.0);
    let grout = v.color("grout_color");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let half = grout_w * 0.5;
    let frame = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let band_y = y < border || y >= border + sh;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            if !band_y && x >= border && x < border + sw {
                continue;
            }
            let (xf, yf) = (x as f32, y as f32);
            let col = (xf / tile).floor() as i32;
            let row = (yf / tile).floor() as i32;
            let mut wx = xf % tile;
            let mut wy = yf % tile;
            if wx < 0.0 {
                wx += tile;
            }
            if wy < 0.0 {
                wy += tile;
            }
            if wx < half || wx > tile - half || wy < half || wy > tile - half {
                *out = grout;
                continue;
            }
            let hue = hash01(col, row, SEED) * 360.0 * variety;
            let brightness = 55.0 + hash01(col ^ 0x55, row ^ 0xAA, SEED ^ 0x17) * 40.0;
            let c = from_hsv(hue, sat, brightness, 255);
            let dist = (wx - half).min(tile - half - wx).min((wy - half).min(tile - half - wy));
            let bevel = smooth_step(tile * 0.15, 0.0, dist) * 0.2;
            let noise = (hash01(x, y, SEED ^ 0x99) - 0.5) * 0.06;
            *out = rgb01(c[0] as f32 / 255.0 - bevel + noise, c[1] as f32 / 255.0 - bevel + noise, c[2] as f32 / 255.0 - bevel + noise, 255);
        }
    });
    let mut canvas = to_pixmap(&frame);
    draw_layer(&mut canvas, &to_pixmap(source), border, border, Blend::SrcOver, 1.0);
    let b = border as f32;
    if let Some(r) = Rect::from_xywh(b - grout_w * 0.5, b - grout_w * 0.5, sw as f32 + grout_w, sh as f32 + grout_w) {
        let mut p = paint(grout);
        p.anti_alias = false;
        let path = tiny_skia::PathBuilder::from_rect(r);
        canvas.stroke_path(&path, &p, &tiny_skia::Stroke { width: grout_w, ..Default::default() }, Transform::identity(), None);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Motion blur

/// `MotionBlurImageEffect.Apply`: the average of `distance` pixels along the angle, the nearest pixel each.
fn motion_blur(source: &RgbaImage, v: &Values) -> RgbaImage {
    let distance = v.int("distance").clamp(1, 200);
    if distance <= 1 {
        return source.clone();
    }
    let s = Src::new(source);
    let (right, bottom) = (s.w as i32 - 1, s.h as i32 - 1);
    let radians = v.f32("angle") * (std::f32::consts::PI / 180.0);
    let (dx, dy) = (radians.cos(), radians.sin());
    let start = -((distance - 1) / 2);
    let end = distance / 2;
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let mut sum = [0i32; 4];
            let mut samples = 0;
            for i in start..=end {
                let sx = (round_half_even(x as f32 + i as f32 * dx) as i32).clamp(0, right);
                let sy = (round_half_even(y as f32 + i as f32 * dy) as i32).clamp(0, bottom);
                let c = skia_px(s.at(sx as usize, sy as usize));
                for k in 0..4 {
                    sum[k] += c[k] as i32;
                }
                samples += 1;
            }
            *out = std::array::from_fn(|k| (sum[k] / samples) as u8);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Nebula starfield

/// `NebulaStarfieldImageEffect.Apply`.
fn nebula_starfield(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 1337;
    let intensity = v.f32("intensity").clamp(0.0, 100.0) / 100.0;
    if intensity <= 0.0 {
        return source.clone();
    }
    let scale = v.f32("scale").clamp(0.0, 100.0) / 100.0;
    let hue_shift = v.f32("hue_shift").clamp(-180.0, 180.0);
    let star_density = v.f32("star_density").clamp(0.0, 100.0) / 100.0;
    let star_size = v.f32("star_size").clamp(0.0, 200.0) / 200.0;
    let twinkle = v.f32("twinkle").clamp(0.0, 100.0) / 100.0;
    let vignette = v.f32("vignette_strength").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let (w, h) = (s.w as i32, s.h as i32);
    let (wf, hf) = (w as f32, h as f32);
    let cx = hash01(SEED, 1, SEED ^ 31) * (w - 1) as f32;
    let cy = hash01(SEED, 2, SEED ^ 47) * (h - 1) as f32;
    let max_dist = ((w - 1) as f32 * (w - 1) as f32 + (h - 1) as f32 * (h - 1) as f32).sqrt().max(1.0);
    let base_hue = (hue_shift + 180.0) * (1.0 / 360.0);
    let (neb_r, neb_g, neb_b) = nebula_hsv_to_rgb(base_hue, 0.85, 1.0);
    let cell = (round_half_even(10.0 - star_size * 6.0) as i32).clamp(3, 16);
    let threshold = 1.0 - star_density;
    let radius_base = 0.18 + 0.55 * star_size;
    let radius_feather = 0.05 + 0.10 * star_size;
    let freq = 0.25 + scale * 2.25;
    let phase = (SEED % 1000) as f32 * 0.013;
    let u_div = 1.max(w - 1) as f32;
    let v_div = 1.max(h - 1) as f32;
    par_rows(s.w, s.h, |y, row| {
        let (yi, yf) = (y as i32, y as f32);
        for (x, out) in row.iter_mut().enumerate() {
            let (xi, xf) = (x as i32, x as f32);
            let src = skia_px(s.at(x, y));
            let nx = (xf - cx) / wf;
            let ny = (yf - cy) / hf;
            let dist = (nx * nx + ny * ny).sqrt();
            let u = xf / u_div;
            let vv = yf / v_div;
            let wave_a = (u * freq * 8.0 + vv * freq * 5.0 + phase).sin();
            let wave_b = (u * freq * 13.0 - vv * freq * 9.0 + phase * 1.37).sin();
            let wave_c = ((u + vv) * freq * 7.0 + phase * 0.77).sin();
            let noise = (wave_a * 0.45 + wave_b * 0.35 + wave_c * 0.20) * 0.5 + 0.5;
            let falloff = (-(dist * dist) * (2.2 + scale * 3.2)).exp();
            let nebula = intensity * (0.10 + 0.90 * noise) * falloff;
            let (cell_x, cell_y) = (xi / cell, yi / cell);
            let mut star = 0.0f32;
            if hash01(cell_x, cell_y, SEED ^ 0x3A17) > threshold {
                let ox = hash01(cell_x, cell_y, SEED ^ 0xBEEF);
                let oy = hash01(cell_x, cell_y, SEED ^ 0xCAFE);
                let scx = (cell_x * cell) as f32 + ox * cell as f32;
                let scy = (cell_y * cell) as f32 + oy * cell as f32;
                let (dx, dy) = (xf - scx, yf - scy);
                let mut d01 = (dx * dx + dy * dy).sqrt() / (cell as f32 * 0.5);
                let tseed = hash01(cell_x, cell_y, SEED ^ 0x51A7);
                let wave = 0.5 + 0.5 * (tseed * std::f32::consts::PI * 10.0 + phase + cell_x as f32 * 0.91 + cell_y as f32 * 1.37).sin();
                let t_radius = lerp(1.0, 0.82 + wave * 0.70, twinkle);
                let t_intensity = lerp(1.0, 0.35 + wave * 1.65, twinkle);
                d01 /= 0.35f32.max(t_radius);
                let r = radius_base;
                let fw = radius_feather * lerp(1.0, 1.35, twinkle);
                star = 1.0 - smooth_step(r, r + fw, d01);
                if twinkle > 0.001 {
                    let streak_scale = 0.08 + star_size * 0.20;
                    let ax = dx.abs() / 0.0001f32.max(cell as f32 * streak_scale);
                    let ay = dy.abs() / 0.0001f32.max(cell as f32 * streak_scale);
                    let sx = 1.0 - smooth_step(0.2, 1.45, ax);
                    let sy = 1.0 - smooth_step(0.2, 1.45, ay);
                    let halo = 1.0 - smooth_step(r * 0.7, r + (1.25 + star_size), d01);
                    let glint = sx.max(sy) * halo;
                    star = star * t_intensity + glint * twinkle * (t_intensity - 1.0).max(0.0) * 0.45;
                }
            }
            let star_strength = intensity * star * (0.25 + 0.75 * star_size);
            let r_center = ((xf - cx) * (xf - cx) + (yf - cy) * (yf - cy)).sqrt() / max_dist;
            let vign = clamp01(1.0 - vignette * r_center * r_center);
            let add = (nebula + star_strength).min(1.0);
            let remaining = 1.0 - add;
            let mix = |c: u8, n: f32| ((c as f32 / 255.0) * remaining + n * nebula + n * star_strength) * vign;
            *out = rgb01(mix(src[0], neb_r), mix(src[1], neb_g), mix(src[2], neb_b), src[3]);
        }
    })
}

fn nebula_hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = h - h.floor();
    if s <= 0.0001 {
        return (v, v, v);
    }
    let scaled = h * 6.0;
    let sector = scaled.floor() as i32;
    let frac = scaled - sector as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * frac);
    let t = v * (1.0 - s * (1.0 - frac));
    match sector {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Neon edge glow

/// `NeonEdgeGlowImageEffect.Apply`: Sobel edges in the neon color, blurred into a glow and added to the dimmed image.
fn neon_edge_glow(source: &RgbaImage, v: &Values) -> RgbaImage {
    let edge_strength = v.f32("edge_strength").clamp(0.1, 6.0);
    let threshold = v.int("threshold").clamp(0, 255);
    let glow_radius = v.f32("glow_radius").clamp(0.0, 40.0);
    let glow_intensity = v.f32("glow_intensity").clamp(0.0, 250.0) / 100.0;
    let base_dim = v.f32("base_dim").clamp(0.0, 100.0) / 100.0;
    let neon = v.color("neon_color");
    // `source.Pixels`, as the premultiplied bitmap hands them out.
    let src_px = pixels(source);
    let (w, h) = (source.width() as usize, source.height() as usize);
    let neon_alpha = neon[3] as f32 / 255.0;
    let luma: Vec<i32> = src_px.iter().map(|&c| ((c[0] as i32 * 77 + c[1] as i32 * 150 + c[2] as i32 * 29) >> 8) & 0xFF).collect();
    let core = par_rows(w, h, |y, row| {
        let (r0, r1, r2) = (y.saturating_sub(1) * w, y * w, (y + 1).min(h - 1) * w);
        for (x, out) in row.iter_mut().enumerate() {
            let (x0, x2) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let (p00, p01, p02) = (luma[r0 + x0], luma[r0 + x], luma[r0 + x2]);
            let (p10, p12) = (luma[r1 + x0], luma[r1 + x2]);
            let (p20, p21, p22) = (luma[r2 + x0], luma[r2 + x], luma[r2 + x2]);
            let gx = (-p00 + p02) + (-2 * p10 + 2 * p12) + (-p20 + p22);
            let gy = (-p00 - 2 * p01 - p02) + (p20 + 2 * p21 + p22);
            let magnitude = ((gx * gx + gy * gy) as f32).sqrt() * edge_strength;
            let mask = edge_mask(magnitude, threshold) * neon_alpha;
            let src = src_px[y * w + x];
            *out = [to_byte(neon[0] as f32 * mask), to_byte(neon[1] as f32 * mask), to_byte(neon[2] as f32 * mask), to_byte(src[3] as f32 * mask)];
        }
    });
    let glow = blurred_clamp(&core, glow_radius);
    let base_factor = 1.0 - base_dim;
    let core_gain = 0.85 + 0.35 * glow_intensity.min(1.6);
    let c = Src::new(&core);
    let g = Src::new(&glow);
    par_rows(w, h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let src = src_px[y * w + x];
            // The core is read from the pixel array as written; the glow from the blurred bitmap, as Skia stores it.
            let k = c.at(x, y);
            let gl = skia_px(g.at(x, y));
            let ch = |i: usize| to_byte(src[i] as f32 * base_factor + k[i] as f32 * core_gain + gl[i] as f32 * glow_intensity);
            *out = [ch(0), ch(1), ch(2), src[3]];
        }
    })
}

fn edge_mask(magnitude: f32, threshold: i32) -> f32 {
    if magnitude <= threshold as f32 {
        return 0.0;
    }
    let denom = 1f32.max(255.0 - threshold as f32);
    let t = clamp01((magnitude - threshold as f32) / denom);
    t * t * (3.0 - 2.0 * t)
}

// ---------------------------------------------------------------------------------------------------------------------
// Neon glow border

/// `NeonGlowBorderImageEffect.Apply`: a dark border with neon tubes and their glow; the image grows by the border.
fn neon_glow_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let border = v.int("border_size").clamp(10, 200);
    let glow = v.f32("glow_intensity").clamp(10.0, 100.0) / 100.0;
    let tube = v.f32("tube_width").clamp(1.0, 20.0);
    let neon = v.color("neon_color");
    let bg = v.color("bg_color");
    let (nw, nh) = (source.width() as i32 + border * 2, source.height() as i32 + border * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    canvas.clear(bg);
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    // `DrawRect(rect, paint)` with a miter-joined stroke: `SkScan::AntiFrameRect`, or, under a blur mask filter, the
    // rectangle's path stroked by Skia's stroker and blurred.
    let stroke_rect = |canvas: &mut sharex_render::sk_canvas::Canvas, offset: f32, width: f32, color: Px, sigma: Option<f32>| {
        let (r, b) = (nw as f32 - offset, nh as f32 - offset);
        match sigma {
            Some(sigma) if sigma > 0.0 => {
                let mut path = SkPath::new();
                path.add_rect(offset, offset, r, b, 0);
                canvas_blurred_sk_stroke(canvas, &path, &tiny_skia::Stroke { width, ..Default::default() }, sigma, color);
            }
            _ => canvas.frame_rect(offset, offset, r, b, width, color),
        }
    };
    let tube_offset = border as f32 * 0.5;
    let glow_sigma = border as f32 * 0.35 * glow;
    let alpha = |a: f32| (a * glow) as u8;
    stroke_rect(&mut canvas, tube_offset, tube * 5.0, with_alpha(neon, alpha(120.0)), Some(glow_sigma));
    stroke_rect(&mut canvas, tube_offset, tube * 3.0, with_alpha(neon, alpha(180.0)), Some(glow_sigma * 0.35));
    stroke_rect(&mut canvas, tube_offset, tube, [255, 255, 255, alpha(220.0)], None);
    stroke_rect(&mut canvas, tube_offset, tube * 1.4, with_alpha(neon, alpha(240.0)), None);
    if v.bool("double_tube") {
        let inner = border as f32 * 0.78;
        stroke_rect(&mut canvas, inner, tube * 2.5, with_alpha(neon, alpha(100.0)), Some(glow_sigma * 0.25));
        stroke_rect(&mut canvas, inner, tube * 0.8, with_alpha(neon, alpha(200.0)), None);
    }
    from_canvas(&canvas)
}

/// A stroke drawn on a canvas with `SKMaskFilter.CreateBlur(Normal, sigma)`, as Skia does it: the outline from its
/// stroker ([`sharex_render::sk_canvas::stroke_coverage`]) filled antialiased into a mask, blurred, then `color` drawn
/// through it (`blitMask`) inside the canvas's clip.
fn canvas_blurred_sk_stroke(canvas: &mut sharex_render::sk_canvas::Canvas, path: &sharex_render::sk_path::SkPath, stroke: &tiny_skia::Stroke, sigma: f32, color: Px) {
    let Some(b) = path.to_path().map(|p| p.bounds()) else { return };
    // A miter reaches `miter_limit` half-widths past a corner.
    let reach = blur_reach(sigma) as i32 + 2 + (stroke.width * 0.5 * stroke.miter_limit.max(1.0)).ceil() as i32;
    let (mx0, my0) = (b.left().floor() as i32 - reach, b.top().floor() as i32 - reach);
    let (mw, mh) = ((b.right().ceil() as i32 + reach - mx0).max(1) as u32, (b.bottom().ceil() as i32 + reach - my0).max(1) as u32);
    let mut mask = sharex_render::sk_canvas::stroke_coverage(&path.translated(-mx0 as f32, -my0 as f32), stroke, true, mw, mh);
    blur_alpha(&mut mask, mw as usize, mh as usize, sigma, sigma);
    canvas.fill_mask(mx0, my0, mw, &mask, color);
}

// ---------------------------------------------------------------------------------------------------------------------
// Night vision

/// `NightVisionImageEffect.Apply`.
fn night_vision(source: &RgbaImage, v: &Values) -> RgbaImage {
    let intensity = v.f32("intensity").clamp(0.0, 100.0) / 100.0;
    let glow = v.f32("glow").clamp(0.0, 100.0) / 100.0;
    let noise = v.f32("noise").clamp(0.0, 100.0) / 100.0;
    let vignette = v.f32("vignette").clamp(0.0, 100.0) / 100.0;
    let scanlines = v.f32("scanlines").clamp(0.0, 100.0) / 100.0;
    if intensity <= 0.0001 {
        return source.clone();
    }
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let cx = (w as i32 - 1) as f32 * 0.5;
    let cy = (h as i32 - 1) as f32 * 0.5;
    let max_dist = (cx * cx + cy * cy).sqrt().max(1.0);
    let lum = |c: Px| luminance(skia_px(c)) / 255.0;
    par_rows(w, h, |y, row| {
        let yf = y as f32;
        let scan = 1.0 - scanlines * 0.16 * (0.5 + 0.5 * (yf * std::f32::consts::PI).sin());
        for (x, out) in row.iter_mut().enumerate() {
            let src = skia_px(s.at(x, y));
            let l = lum(src);
            let mut avg = l;
            avg += lum(s.at(x.saturating_sub(1), y));
            avg += lum(s.at((x + 1).min(w - 1), y));
            avg += lum(s.at(x, y.saturating_sub(1)));
            avg += lum(s.at(x, (y + 1).min(h - 1)));
            avg /= 5.0;
            let mut phosphor = lerp(l, avg, glow * 0.45) + l.powf(0.82) * glow * 0.26;
            phosphor *= 0.72 + intensity * 0.68;
            let (dx, dy) = (x as f32 - cx, yf - cy);
            let dist = (dx * dx + dy * dy).sqrt() / max_dist;
            let vmask = clamp01(1.0 - vignette * dist * dist) * (1.02 - dist * 0.08);
            let grain = (hash01(x as i32, y as i32, 1229) * 2.0 - 1.0) * noise * 0.12;
            let r = clamp01((phosphor * 0.12 + grain * 0.35) * vmask * scan);
            let g = clamp01((phosphor * 1.08 + grain) * vmask * scan);
            let b = clamp01((phosphor * 0.18 + grain * 0.28) * vmask * scan);
            *out = rgb01(r, g, b, src[3]);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Oil paint

/// `OilPaintImageEffect.Apply`: each pixel the average of the most common intensity level around it.
fn oil_paint(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.int("radius").clamp(1, 6) as i64;
    let levels = v.int("levels").clamp(8, 64) as usize;
    let s = Src::new(source);
    let (w, h) = (s.w as i64, s.h as i64);
    // The intensity level of each pixel, computed once.
    let px: Vec<Px> = s.px.iter().map(|&c| skia_px(c)).collect();
    let level: Vec<u8> = px
        .iter()
        .map(|c| (((c[0] as usize + c[1] as usize + c[2] as usize) * levels / 768).min(levels - 1)) as u8)
        .collect();
    par_rows(s.w, s.h, |y, row| {
        let mut count = [0i32; 64];
        let mut sums = [[0i32; 4]; 64];
        for (x, out) in row.iter_mut().enumerate() {
            count[..levels].fill(0);
            sums[..levels].fill([0; 4]);
            for ky in -radius..=radius {
                let sy = (y as i64 + ky).clamp(0, h - 1);
                for kx in -radius..=radius {
                    let sx = (x as i64 + kx).clamp(0, w - 1);
                    let i = (sy * w + sx) as usize;
                    let l = level[i] as usize;
                    let c = px[i];
                    count[l] += 1;
                    for k in 0..4 {
                        sums[l][k] += c[k] as i32;
                    }
                }
            }
            let mut best = 0;
            for i in 1..levels {
                if count[i] > count[best] {
                    best = i;
                }
            }
            let n = count[best].max(1);
            *out = std::array::from_fn(|k| (sums[best][k] / n) as u8);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Oil slick interference

/// `OilSlickInterferenceImageEffect.Apply`.
fn oil_slick_interference(source: &RgbaImage, v: &Values) -> RgbaImage {
    let intensity = v.f32("intensity").clamp(0.0, 100.0) / 100.0;
    let scale = 24.0 + v.f32("scale").clamp(0.0, 100.0) / 100.0 * 180.0;
    let inv_scale = 1.0 / scale;
    let darkness = v.f32("darkness").clamp(0.0, 100.0) / 100.0;
    let gloss = v.f32("gloss").clamp(0.0, 100.0) / 100.0;
    let shift = v.f32("shift").clamp(0.0, 360.0) / 360.0;
    if intensity <= 0.0001 {
        return source.clone();
    }
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let lum = |c: Px| luminance(skia_px(c)) / 255.0;
    let screen = |src: f32, overlay: f32| 1.0 - (1.0 - src) * (1.0 - clamp01(overlay));
    par_rows(w, h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let src = skia_px(s.at(x, y));
            let (sr, sg, sb) = (src[0] as f32 / 255.0, src[1] as f32 / 255.0, src[2] as f32 / 255.0);
            let l = 0.2126 * sr + 0.7152 * sg + 0.0722 * sb;
            let ll = lum(s.at(x.saturating_sub(1), y));
            let lr = lum(s.at((x + 1).min(w - 1), y));
            let lt = lum(s.at(x, y.saturating_sub(1)));
            let lb = lum(s.at(x, (y + 1).min(h - 1)));
            let edge = clamp01(((lr - ll).abs() + (lb - lt).abs()) * 1.2);
            let u = x as f32 * inv_scale;
            let vv = y as f32 * inv_scale;
            let wave_a = (u * 2.7 + vv * 1.6 + 0.7).sin();
            let wave_b = (u * 4.4 - vv * 2.8 - 1.1).cos();
            let wave_c = ((u + vv) * 3.6 + 1.9).sin();
            let bands = (wave_a * 0.40 + wave_b * 0.34 + wave_c * 0.26) * 0.5 + 0.5;
            let mut hue = shift + bands * 0.32 + u * 0.06 + vv * 0.03;
            hue -= hue.floor();
            let slick = clamp01(intensity * ((1.0 - l) * 0.45 + edge * 0.30 + bands * 0.25));
            let (ir, ig, ib) = hsv_to_rgb(hue, 0.84, 0.92 + gloss * 0.08);
            let dark_r = sr * (1.0 - darkness * 0.58);
            let dark_g = sg * (1.0 - darkness * 0.60);
            let dark_b = sb * (1.0 - darkness * 0.66);
            let gloss_mask = gloss * smooth_step(0.58, 0.96, bands);
            let or = ir * slick + gloss_mask * 0.24;
            let og = ig * slick + gloss_mask * 0.20;
            let ob = ib * slick + gloss_mask * 0.28;
            *out = rgb01(screen(dark_r, or), screen(dark_g, og), screen(dark_b, ob), src[3]);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Old camera flash burn

fn old_camera_flash_burn(source: &RgbaImage, v: &Values) -> RgbaImage {
    let flash_strength = v.f32("flash_strength").clamp(0.0, 100.0) / 100.0;
    let flash_radius = v.f32("flash_radius").clamp(20.0, 100.0) / 100.0;
    let edge_burn = v.f32("edge_burn").clamp(0.0, 100.0) / 100.0;
    let warmth = v.f32("warmth").clamp(0.0, 100.0);
    let grain = v.f32("grain").clamp(0.0, 100.0) / 100.0;
    if flash_strength <= 0.0001 && edge_burn <= 0.0001 && grain <= 0.0001 {
        return source.clone();
    }
    let right = (source.width() as i32 - 1).max(1) as f32;
    let bottom = (source.height() as i32 - 1).max(1) as f32;
    let cx = (v.f32("center_x").clamp(0.0, 100.0) / 100.0) * right;
    let cy = (v.f32("center_y").clamp(0.0, 100.0) / 100.0) * bottom;
    let inv_width = 1.0 / right;
    let inv_height = 1.0 / bottom;
    let sigma = 0.06 + flash_radius * 0.38;
    let sigma_inv = 1.0 / (2.0 * sigma * sigma).max(0.0001);
    per_pixel(source, |x, y, src| {
        let (mut r, mut g, mut b, a) = (src[0] as f32, src[1] as f32, src[2] as f32, src[3] as f32);
        let (xf, yf) = (x as f32, y as f32);
        let dx = (xf - cx) * inv_width;
        let dy = (yf - cy) * inv_height;
        let dist = (dx * dx + dy * dy).sqrt();
        let flash = flash_strength * (-(dist * dist) * sigma_inv).exp();
        if flash > 0.0001 {
            let shoulder = flash.powf(0.72);
            let warm_g = 242.0 + warmth * 0.10;
            let warm_b = 218.0 - warmth * 0.08;
            r = lerp(r, 255.0, shoulder);
            g = lerp(g, warm_g, shoulder * 0.94);
            b = lerp(b, warm_b, shoulder * 0.82);
        }
        if edge_burn > 0.0001 {
            let burn_ring = smooth_step(0.54, 1.05, dist);
            if burn_ring > 0.0001 {
                let na = hash01((xf * 0.12) as i32, (yf * 0.12) as i32, 611);
                let nb = hash01((xf * 0.032) as i32, (yf * 0.032) as i32, 1201);
                let burn = burn_ring * edge_burn * (0.68 + 0.32 * (na * 0.6 + nb * 0.4));
                let burn_r = 220.0 + warmth * 0.22;
                let burn_g = 98.0 + warmth * 0.18;
                let burn_b = 36.0 + warmth * 0.12;
                r = lerp(r, burn_r, burn * 0.44);
                g = lerp(g, burn_g, burn * 0.38);
                b = lerp(b, burn_b, burn * 0.30);
                let dark = burn * 0.45;
                r *= 1.0 - dark * 0.60;
                g *= 1.0 - dark * 0.68;
                b *= 1.0 - dark * 0.78;
            }
        }
        if grain > 0.0001 {
            let noise = (hash01(x as i32, y as i32, 1703) * 2.0 - 1.0) * grain * 18.0;
            r += noise * 1.05;
            g += noise;
            b += noise * 0.9;
        }
        [to_byte(r), to_byte(g), to_byte(b), to_byte(a)]
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Ornate scroll border

fn ornate_scroll_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    use tiny_skia::{FillRule, LineCap, LineJoin, Stroke};
    let border = v.int("border_size").clamp(10, 200);
    let line_thick = v.f32("line_thickness").clamp(0.5, 6.0);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (new_w, new_h) = (sw + border * 2, sh + border * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(new_w as u32, new_h as u32);
    let (w, h, b) = (new_w as f32, new_h as f32, border as f32);
    let rect = |x: f32, y: f32, rw: f32, rh: f32| {
        let mut p = SkPath::new();
        p.add_rect(x, y, x + rw, y + rh, 0);
        p
    };
    if v.bool("shadow") {
        canvas_blurred_rect(&mut canvas, b + 3.0, b + 4.0, b + 3.0 + sw as f32, b + 4.0 + sh as f32, b * 0.18, [0, 0, 0, 40]);
    }
    if v.bool("fill_background") {
        canvas.fill_path(&rect(0.0, 0.0, w, h), FillRule::Winding, v.color("frame_color"), true);
    }
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    // The subtle inner shadow over the image's top-left edge. It ends at `SKColors.Transparent`, transparent white,
    // and Skia interpolates unpremultiplied colours.
    if let Some(shader) = SkShader::linear((b, b), (b + b * 0.15, b + b * 0.15), &[[0, 0, 0, 45], SK_TRANSPARENT], None, TileMode::Clamp) {
        canvas.fill_rect_shader(b, b, b + sw as f32, b + sh as f32, &shader, SkBlend::SrcOver, true);
    }
    let ornament = v.color("ornament_color");
    let stroke = |width: f32| Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
    // `DrawRect` with round joins is no plain frame to Skia (`easy_rect_join`): it strokes the rectangle's path.
    let frame = |canvas: &mut sharex_render::sk_canvas::Canvas, x: f32, y: f32, rw: f32, rh: f32, width: f32| {
        canvas.stroke_path(&rect(x, y, rw, rh), &stroke(width), ornament, true);
    };
    frame(&mut canvas, line_thick / 2.0, line_thick / 2.0, w - line_thick, h - line_thick, line_thick);
    let inset = b * 0.30;
    frame(&mut canvas, inset, inset, w - inset * 2.0, h - inset * 2.0, line_thick);
    let inset2 = b * 0.70;
    frame(&mut canvas, inset2, inset2, w - inset2 * 2.0, h - inset2 * 2.0, line_thick);
    let inset_mid = b * 0.50;
    frame(&mut canvas, inset_mid, inset_mid, w - inset_mid * 2.0, h - inset_mid * 2.0, line_thick * 0.5);
    // Corner and mid-side ornaments: a filled diamond with a dot (the shared paint is already in fill style).
    let ornament_at = |canvas: &mut sharex_render::sk_canvas::Canvas, cx: f32, cy: f32, size: f32| {
        let mut path = SkPath::new();
        path.move_to(cx, cy - size);
        path.line_to(cx + size * 0.55, cy);
        path.line_to(cx, cy + size);
        path.line_to(cx - size * 0.55, cy);
        path.close();
        canvas.fill_path(&path, FillRule::Winding, ornament, true);
        let mut dot = SkPath::new();
        dot.add_circle(cx, cy, size * 0.18);
        canvas.fill_path(&dot, FillRule::Winding, ornament, true);
    };
    let orn_size = (b * 0.35).min(18.0);
    for (cx, cy) in [(inset, inset), (w - inset, inset), (inset, h - inset), (w - inset, h - inset)] {
        ornament_at(&mut canvas, cx, cy, orn_size);
    }
    let orn_small = orn_size * 0.65;
    for (cx, cy) in [(w * 0.5, inset), (w * 0.5, h - inset), (inset, h * 0.5), (w - inset, h * 0.5)] {
        ornament_at(&mut canvas, cx, cy, orn_small);
    }
    // Corner scrollwork: two S-curves from each corner.
    let scroll_stroke = stroke(line_thick * 0.9);
    let size = b * 0.40;
    let half = line_thick * 0.5;
    for (corner, (x, y)) in [(half, half), (w - half, half), (half, h - half), (w - half, h - half)].into_iter().enumerate() {
        let sx = if corner == 0 || corner == 2 { 1.0 } else { -1.0 };
        let sy = if corner == 0 || corner == 1 { 1.0 } else { -1.0 };
        let mut hs = SkPath::new();
        hs.move_to(x, y);
        hs.cubic_to(x + sx * size * 0.4, y, x + sx * size * 0.7, y + sy * size * 0.2, x + sx * size * 0.8, y + sy * size * 0.5);
        hs.cubic_to(x + sx * size * 0.85, y + sy * size * 0.7, x + sx * size * 0.65, y + sy * size * 0.85, x + sx * size * 0.45, y + sy * size * 0.75);
        let mut vs = SkPath::new();
        vs.move_to(x, y);
        vs.cubic_to(x, y + sy * size * 0.4, x + sx * size * 0.2, y + sy * size * 0.7, x + sx * size * 0.5, y + sy * size * 0.8);
        vs.cubic_to(x + sx * size * 0.7, y + sy * size * 0.85, x + sx * size * 0.85, y + sy * size * 0.65, x + sx * size * 0.75, y + sy * size * 0.45);
        for path in [hs, vs] {
            canvas.stroke_path(&path, &scroll_stroke, ornament, true);
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Outline

fn outline(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size");
    let padding = v.int("padding").max(0);
    if size <= 0 {
        return source.clone();
    }
    let color = v.color("color");
    let expand = (size + padding) as u32;
    let (w, h) = (source.width() + expand * 2, source.height() + expand * 2);
    let mut canvas = tiny_skia::Pixmap::new(w, h).expect("non-empty size");
    // SKImageFilter.CreateDilate draws the dilated source, which reaches past the bitmap: dilate on the padded image.
    let padded = crop_rect_signed(source, -(expand as i32), -(expand as i32), w, h);
    let tinted = map_pixels(&dilate(&padded, expand, expand), |c| blend_color_filter_px(c, color, Blend::SrcIn));
    draw_layer(&mut canvas, &to_pixmap(&tinted), 0, 0, Blend::SrcOver, 1.0);
    if padding > 0 {
        let gap = dilate(&padded, padding as u32, padding as u32);
        draw_layer(&mut canvas, &to_pixmap(&gap), 0, 0, Blend::DstOut, 1.0);
    }
    let src = to_pixmap(source);
    let mode = if v.bool("outline_only") { Blend::DstOut } else { Blend::SrcOver };
    draw_layer(&mut canvas, &src, expand as i32, expand as i32, mode, 1.0);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Palette map

fn palette_map(source: &RgbaImage, v: &Values) -> RgbaImage {
    let levels = v.int("levels").clamp(2, 32);
    let step = 255.0 / (levels - 1) as f32;
    let quantize = |value: u8| -> u8 {
        let index = (round_half_even(value as f32 / step) as i32).clamp(0, levels - 1);
        ((index as f32 * step) as i32).clamp(0, 255) as u8
    };
    per_pixel(source, |_, _, c| [quantize(c[0]), quantize(c[1]), quantize(c[2]), c[3]])
}

// ---------------------------------------------------------------------------------------------------------------------
// Paper stencil mask

fn paper_stencil_mask(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 1337;
    let threshold01 = v.f32("threshold").clamp(0.0, 255.0) / 255.0;
    let feather_px = v.f32("feather_radius").clamp(0.0, 200.0);
    let feather = feather_px.clamp(0.0, 30.0) / 30.0;
    let feather_range = 0.02 + 0.13 * feather;
    let edge_strength01 = v.f32("edge_strength").clamp(0.0, 100.0) / 100.0;
    let background_dim = v.f32("background_dim");
    if edge_strength01 <= 0.0 && background_dim <= 0.0 {
        return source.clone();
    }
    let dim_factor = clamp01(1.0 - background_dim.clamp(0.0, 100.0) / 100.0);
    let stencil = v.color("stencil_color");
    let stencil_mix_cap = (stencil[3] as f32 / 255.0) * edge_strength01;
    let (sr, sg, sb) = (stencil[0] as f32 / 255.0, stencil[1] as f32 / 255.0, stencil[2] as f32 / 255.0);
    let invert = v.bool("invert_mask");
    per_pixel(source, |x, y, src| {
        let lum01 = (0.2126 * src[0] as f32 + 0.7152 * src[1] as f32 + 0.0722 * src[2] as f32) / 255.0;
        let jitter = (hash01(x as i32, y as i32, SEED ^ 0xCAFE) * 2.0 - 1.0) * 0.003;
        let t0 = threshold01 - feather_range + jitter;
        let t1 = threshold01 + feather_range + jitter;
        let mut mask_alpha = smooth_step(t0, t1, lum01);
        if invert {
            mask_alpha = 1.0 - mask_alpha;
        }
        let mix = clamp01(mask_alpha * stencil_mix_cap);
        let out_r = lerp((src[0] as f32 / 255.0) * dim_factor, sr, mix);
        let out_g = lerp((src[1] as f32 / 255.0) * dim_factor, sg, mix);
        let out_b = lerp((src[2] as f32 / 255.0) * dim_factor, sb, mix);
        [to_byte(out_r * 255.0), to_byte(out_g * 255.0), to_byte(out_b * 255.0), src[3]]
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Pencil sketch

fn pencil_sketch(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (source.width() as usize, source.height() as usize);
    let blur_radius = v.int("blur_radius").clamp(1, 24) as usize;
    let edge_strength = v.f32("edge_strength").clamp(0.0, 160.0) / 100.0;
    let darkness = v.f32("pencil_darkness").clamp(0.0, 100.0) / 100.0;
    let paper = v.f32("paper_brightness").clamp(40.0, 130.0) / 100.0;
    let src = skia_pixels(source);
    let gray: Vec<f32> = src.iter().map(|c| (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0).collect();
    let inverse: Vec<f32> = gray.iter().map(|g| 1.0 - g).collect();
    let blurred_inverse = box_blur_clamped(&inverse, w, h, blur_radius);
    let edges = sobel(&gray, w, h);
    par_rows(w, h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let dodge = gray[i] / (1.0 - blurred_inverse[i]).max(0.03);
            let sketch = dodge.clamp(0.0, 1.0);
            let edge_darken = edges[i] * edge_strength * 0.85;
            let mut value = (sketch - edge_darken).clamp(0.0, 1.0);
            let gamma = 1.0 + darkness * 1.75;
            value = value.powf(gamma);
            value = lerp(value, 1.0, (paper - 1.0).clamp(0.0, 0.6));
            let g = to_byte(value * 255.0);
            *d = [g, g, g, src[i][3]];
        }
    })
}

/// `PencilSketchImageEffect.BoxBlur`: a running-sum box blur of `2 radius + 1`, edges clamped, rows then columns.
fn box_blur_clamped(source: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let r = radius as i64;
    let window = (radius * 2 + 1) as f32;
    let (right, bottom) = (w as i64 - 1, h as i64 - 1);
    let mut horizontal = vec![0f32; source.len()];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let band = h.div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (bi, chunk) in horizontal.chunks_mut(band * w).enumerate() {
            s.spawn(move || {
                for (ri, out) in chunk.chunks_mut(w).enumerate() {
                    let row = &source[(bi * band + ri) * w..][..w];
                    let mut acc = 0f32;
                    for k in -r..=r {
                        acc += row[k.clamp(0, right) as usize];
                    }
                    for x in 0..w as i64 {
                        out[x as usize] = acc / window;
                        let remove = (x - r).clamp(0, right) as usize;
                        let add = (x + r + 1).clamp(0, right) as usize;
                        acc += row[add] - row[remove];
                    }
                }
            });
        }
    });
    let mut vertical = vec![0f32; source.len()];
    // Columns are independent: compute them in bands of columns, each written through its own transposed buffer.
    let col_band = w.div_ceil(threads).max(1);
    let horizontal = &horizontal;
    let cols: Vec<Vec<f32>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..w.div_ceil(col_band))
            .map(|bi| {
                s.spawn(move || {
                    let x0 = bi * col_band;
                    let x1 = (x0 + col_band).min(w);
                    let mut out = vec![0f32; (x1 - x0) * h];
                    for x in x0..x1 {
                        let col = &mut out[(x - x0) * h..][..h];
                        let mut acc = 0f32;
                        for k in -r..=r {
                            acc += horizontal[k.clamp(0, bottom) as usize * w + x];
                        }
                        for y in 0..h as i64 {
                            col[y as usize] = acc / window;
                            let remove = (y - r).clamp(0, bottom) as usize;
                            let add = (y + r + 1).clamp(0, bottom) as usize;
                            acc += horizontal[add * w + x] - horizontal[remove * w + x];
                        }
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("blur thread")).collect()
    });
    for (bi, out) in cols.iter().enumerate() {
        let x0 = bi * col_band;
        for (ci, col) in out.chunks(h).enumerate() {
            for (y, v) in col.iter().enumerate() {
                vertical[y * w + x0 + ci] = *v;
            }
        }
    }
    vertical
}

/// `PencilSketchImageEffect.Sobel`: the gradient magnitude / 4, edges clamped, in 0..1.
fn sobel(gray: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut edges = vec![0f32; gray.len()];
    for y in 0..h {
        let y0 = y.saturating_sub(1);
        let y2 = (y + 1).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(1);
            let x2 = (x + 1).min(w - 1);
            let g = |xx: usize, yy: usize| gray[yy * w + xx];
            let (tl, tc, tr) = (g(x0, y0), g(x, y0), g(x2, y0));
            let (ml, mr) = (g(x0, y), g(x2, y));
            let (bl, bc, br) = (g(x0, y2), g(x, y2), g(x2, y2));
            let gx = (-tl + tr) + (-2.0 * ml + 2.0 * mr) + (-bl + br);
            let gy = (-tl - 2.0 * tc - tr) + (bl + 2.0 * bc + br);
            edges[y * w + x] = ((gx * gx + gy * gy).sqrt() / 4.0).clamp(0.0, 1.0);
        }
    }
    edges
}

// ---------------------------------------------------------------------------------------------------------------------
// Perlin noise

/// Ken Perlin's permutation table (`PerlinNoiseImageEffect.Perm`).
const PERM: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69, 142, 8, 99, 37, 240, 21, 10,
    23, 190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219, 203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87,
    174, 20, 125, 136, 171, 168, 68, 175, 74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211,
    133, 230, 220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76, 132, 187, 208,
    89, 18, 169, 200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173, 186, 3, 64, 52, 217, 226, 250, 124, 123, 5,
    202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206, 59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119,
    248, 152, 2, 44, 154, 163, 70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232,
    178, 185, 112, 104, 218, 246, 97, 228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162, 241, 81, 51, 145, 235, 249,
    14, 239, 107, 49, 192, 214, 31, 181, 199, 106, 157, 184, 84, 204, 176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205,
    93, 222, 114, 67, 29, 24, 72, 243, 141, 128, 195, 78, 66, 215, 61, 156, 180,
];

fn perlin(x: f32, y: f32) -> f32 {
    let xi = (x.floor() as i32 & 255) as usize;
    let yi = (y.floor() as i32 & 255) as usize;
    let xf = x - x.floor();
    let yf = y - y.floor();
    let u = fade(xf);
    let v = fade(yf);
    let p = |i: usize| PERM[i & 255] as usize;
    let aa = p(p(xi) + yi);
    let ab = p(p(xi) + yi + 1);
    let ba = p(p((xi + 1) & 255) + yi);
    let bb = p(p((xi + 1) & 255) + yi + 1);
    let grad = |hash: usize, x: f32, y: f32| match hash & 3 {
        0 => x + y,
        1 => -x + y,
        2 => x - y,
        _ => -x - y,
    };
    let g00 = grad(aa, xf, yf);
    let g10 = grad(ba, xf - 1.0, yf);
    let g01 = grad(ab, xf, yf - 1.0);
    let g11 = grad(bb, xf - 1.0, yf - 1.0);
    lerp(lerp(g00, g10, u), lerp(g01, g11, u), v)
}

fn fractal_perlin(x: f32, y: f32, octaves: i32, persistence: f32, seed: i32) -> f32 {
    let (mut value, mut amplitude, mut frequency, mut max_amplitude) = (0.0f32, 1.0f32, 1.0f32, 0.0f32);
    for i in 0..octaves {
        let ox = seed as f32 * 137.3 + i as f32 * 47.7;
        let oy = seed as f32 * 251.1 + i as f32 * 89.3;
        value += perlin(x * frequency + ox, y * frequency + oy) * amplitude;
        max_amplitude += amplitude;
        frequency *= 2.0;
        amplitude *= persistence;
    }
    if max_amplitude > 0.0 { value / max_amplitude } else { 0.0 }
}

fn perlin_noise(source: &RgbaImage, v: &Values) -> RgbaImage {
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0 {
        return source.clone();
    }
    let scale = v.f32("scale").max(1.0);
    let octaves = v.int("octaves").clamp(1, 8);
    let persistence = v.f32("persistence").clamp(0.0, 1.0);
    let monochrome = v.bool("monochrome");
    let inv_scale = 1.0 / scale;
    per_pixel(source, |x, y, src| {
        let (fx, fy) = (x as f32 * inv_scale, y as f32 * inv_scale);
        let n = |seed| (fractal_perlin(fx, fy, octaves, persistence, seed) + 1.0) * 0.5;
        let (nr, ng, nb) = if monochrome {
            let n = n(0);
            (n, n, n)
        } else {
            (n(0), n(1), n(2))
        };
        let r = lerp(src[0] as f32 / 255.0, nr, strength);
        let g = lerp(src[1] as f32 / 255.0, ng, strength);
        let b = lerp(src[2] as f32 / 255.0, nb, strength);
        [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), src[3]]
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Pixel sorting

fn pixel_sorting(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 3110;
    let (w, h) = (source.width() as usize, source.height() as usize);
    let mut low = v.f32("threshold_low").clamp(0.0, 100.0) / 100.0;
    let mut high = v.f32("threshold_high").clamp(0.0, 100.0) / 100.0;
    if high < low {
        std::mem::swap(&mut low, &mut high);
    }
    let min_span = v.int("min_span_length").clamp(2, 256) as usize;
    let max_span = v.int("max_span_length").clamp(min_span as i32, 512) as usize;
    let probability = v.f32("sort_probability").clamp(0.0, 100.0) / 100.0;
    let hue = v.choice("metric") == 1;
    let horizontal = v.choice("direction") == 0;
    let metric = move |c: Px| if hue { pixel_hue(c) } else { (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0 };
    let px = skia_pixels(source);
    // Rows (or columns) are sorted independently, so each is a line of its own: sort the lines in parallel.
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let line_of = |i: usize| -> Vec<Px> { (0..len).map(|j| if horizontal { px[i * w + j] } else { px[j * w + i] }).collect() };
    let sort_line = |i: usize| -> Vec<Px> {
        let mut line = line_of(i);
        let out_of_range = |c: Px| {
            let m = metric(c);
            m < low || m > high
        };
        let mut p = 0;
        while p < len {
            if out_of_range(line[p]) {
                p += 1;
                continue;
            }
            let start = p;
            p += 1;
            while p < len && !out_of_range(line[p]) {
                p += 1;
            }
            if p - start < min_span {
                continue;
            }
            let mut cursor = start;
            while cursor < p {
                let length = (p - cursor).min(max_span);
                if length < min_span {
                    break;
                }
                let selector = if horizontal { hash01(cursor as i32, i as i32, SEED ^ 1187) } else { hash01(i as i32, cursor as i32, SEED ^ 7723) };
                if selector <= probability {
                    let mut segment: Vec<(f32, Px)> = line[cursor..cursor + length].iter().map(|&c| (metric(c), c)).collect();
                    dotnet_sort(&mut segment, |a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                    for (d, s) in line[cursor..cursor + length].iter_mut().zip(&segment) {
                        *d = s.1;
                    }
                }
                cursor += length;
            }
        }
        line
    };
    let sorted: Vec<Vec<Px>> = parallel_map(lines, sort_line);
    let mut out = vec![TRANSPARENT; w * h];
    for (i, line) in sorted.iter().enumerate() {
        for (j, c) in line.iter().enumerate() {
            if horizontal {
                out[i * w + j] = *c;
            } else {
                out[j * w + i] = *c;
            }
        }
    }
    from_pixels(w as u32, h as u32, out)
}

/// `PixelSortingImageEffect.ComputeHue`: the hue in 0..1.
fn pixel_hue(c: Px) -> f32 {
    let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
    let max = r.max(g.max(b));
    let min = r.min(g.min(b));
    let delta = max - min;
    if delta <= 0.0001 {
        return 0.0;
    }
    let mut hue = if max == r {
        ((g - b) / delta) % 6.0
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    hue /= 6.0;
    if hue < 0.0 {
        hue += 1.0;
    }
    hue
}

/// `f(0..n)` computed over the CPU cores, in order.
fn parallel_map<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism().map_or(1, |t| t.get()).min(n.max(1));
    if threads <= 1 {
        return (0..n).map(f).collect();
    }
    let per = n.div_ceil(threads);
    let f = &f;
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads).map(|t| s.spawn(move || (t * per..((t + 1) * per).min(n)).map(f).collect::<Vec<T>>())).collect();
        handles.into_iter().flat_map(|h| h.join().expect("worker thread")).collect()
    })
}

/// .NET's `Array.Sort(T[], Comparison<T>)` (`ArraySortHelper<T>.IntrospectiveSort`): unstable, so equal keys end up
/// in the same order as the C# editor leaves them only with the same algorithm.
fn dotnet_sort<T: Copy>(keys: &mut [T], cmp: impl Fn(&T, &T) -> std::cmp::Ordering + Copy) {
    if keys.len() > 1 {
        let depth = 2 * ((keys.len() as u32).ilog2() as i32 + 1);
        intro_sort(keys, depth, cmp);
    }
}

fn intro_sort<T: Copy>(keys: &mut [T], mut depth_limit: i32, cmp: impl Fn(&T, &T) -> std::cmp::Ordering + Copy) {
    use std::cmp::Ordering::*;
    let mut size = keys.len();
    let swap_if_greater = |k: &mut [T], i: usize, j: usize| {
        if cmp(&k[i], &k[j]) == Greater {
            k.swap(i, j);
        }
    };
    while size > 1 {
        let k = &mut keys[..size];
        if size <= 16 {
            if size == 2 {
                swap_if_greater(k, 0, 1);
                return;
            }
            if size == 3 {
                swap_if_greater(k, 0, 1);
                swap_if_greater(k, 0, 2);
                swap_if_greater(k, 1, 2);
                return;
            }
            for i in 0..size - 1 {
                let t = k[i + 1];
                let mut j = i as isize;
                while j >= 0 && cmp(&t, &k[j as usize]) == Less {
                    k[j as usize + 1] = k[j as usize];
                    j -= 1;
                }
                k[(j + 1) as usize] = t;
            }
            return;
        }
        if depth_limit == 0 {
            heap_sort(k, cmp);
            return;
        }
        depth_limit -= 1;
        // PickPivotAndPartition
        let hi = size - 1;
        let middle = hi >> 1;
        swap_if_greater(k, 0, middle);
        swap_if_greater(k, 0, hi);
        swap_if_greater(k, middle, hi);
        let pivot = k[middle];
        k.swap(middle, hi - 1);
        let (mut left, mut right) = (0usize, hi - 1);
        while left < right {
            left += 1;
            while cmp(&k[left], &pivot) == Less {
                left += 1;
            }
            right -= 1;
            while cmp(&pivot, &k[right]) == Less {
                right -= 1;
            }
            if left >= right {
                break;
            }
            k.swap(left, right);
        }
        if left != hi - 1 {
            k.swap(left, hi - 1);
        }
        intro_sort(&mut k[left + 1..], depth_limit, cmp);
        size = left;
    }
}

fn heap_sort<T: Copy>(keys: &mut [T], cmp: impl Fn(&T, &T) -> std::cmp::Ordering + Copy) {
    let n = keys.len();
    let down_heap = |k: &mut [T], mut i: usize, n: usize| {
        let d = k[i - 1];
        while i <= n >> 1 {
            let mut child = 2 * i;
            if child < n && cmp(&k[child - 1], &k[child]) == std::cmp::Ordering::Less {
                child += 1;
            }
            if cmp(&d, &k[child - 1]) != std::cmp::Ordering::Less {
                break;
            }
            k[i - 1] = k[child - 1];
            i = child;
        }
        k[i - 1] = d;
    };
    for i in (1..=n >> 1).rev() {
        down_heap(keys, i, n);
    }
    for i in (2..=n).rev() {
        keys.swap(0, i - 1);
        down_heap(keys, 1, i - 1);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Pixelate

fn pixelate(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size");
    if size <= 1 {
        return source.clone();
    }
    let (w, h) = (source.width(), source.height());
    let sw = (w / size as u32).max(1);
    let sh = (h / size as u32).max(1);
    // Both draws sample the nearest pixel (SkiaSharp's default sampling), so pixelation is two nearest resamples.
    let s = Src::new(source);
    let mut small = Vec::with_capacity((sw * sh) as usize);
    for y in 0..sh as usize {
        for x in 0..sw as usize {
            small.push(s.at(nearest(x, sw, w), nearest(y, sh, h)));
        }
    }
    par_rows(w as usize, h as usize, |y, row| {
        let sy = nearest(y, h, sh);
        for (x, d) in row.iter_mut().enumerate() {
            *d = small[sy * sw as usize + nearest(x, w, sw)];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Plasma energy arcs

fn plasma_energy_arcs(source: &RgbaImage, v: &Values) -> RgbaImage {
    let energy = v.f32("energy").clamp(0.0, 100.0) / 100.0;
    let arc_density = v.f32("arc_density").clamp(0.0, 100.0) / 100.0;
    let glow = v.f32("glow").clamp(0.0, 100.0) / 100.0;
    let turbulence = v.f32("turbulence").clamp(0.0, 100.0) / 100.0;
    let thickness = v.f32("thickness").clamp(0.0, 100.0) / 100.0;
    if energy <= 0.0001 {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let inv_width = 1.0 / (w as i32 - 1).max(1) as f32;
    let inv_height = 1.0 / (h as i32 - 1).max(1) as f32;
    let px = skia_pixels(source);
    let line_width = 0.020 + (1.0 - thickness) * 0.10;
    let density_freq = 16.0 + arc_density * 18.0;
    let turbulence_freq = 2.0 + turbulence * 6.0;
    let screen = |s: f32, o: f32| 1.0 - (1.0 - s) * (1.0 - clamp01(o));
    par_rows(w, h, |y, row| {
        let vv = y as f32 * inv_height;
        for (x, d) in row.iter_mut().enumerate() {
            let src = px[y * w + x];
            let (sr, sg, sb) = (src[0] as f32 / 255.0, src[1] as f32 / 255.0, src[2] as f32 / 255.0);
            let u = x as f32 * inv_width;
            let field_a = (u * density_freq + ((vv * turbulence_freq * 2.4) + 0.7).sin() * (1.8 + turbulence * 4.5) + 0.8).sin();
            let field_b = (vv * (density_freq * 0.92) - ((u * turbulence_freq * 1.6) - 1.1).sin() * (1.4 + turbulence * 4.2) - 1.3).cos();
            let field_c = ((u + vv) * (10.0 + arc_density * 12.0) + 2.1).sin();
            let core_field = field_a * 0.46 + field_b * 0.34 + field_c * 0.20;
            let branch_field = field_a * 0.28 - field_b * 0.44 + field_c * 0.28;
            let core = 1.0 - smooth_step(line_width, line_width + 0.08, core_field.abs());
            let branch = 1.0 - smooth_step(line_width * 0.70, line_width * 0.70 + 0.09, branch_field.abs());
            let mut arc = core.max(branch * 0.72);
            // SampleEdge
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let (t, b) = (y.saturating_sub(1), (y + 1).min(h - 1));
            let edge = clamp01(
                ((luminance01(px[y * w + r]) - luminance01(px[y * w + l])).abs() + (luminance01(px[b * w + x]) - luminance01(px[t * w + x])).abs()) * 1.1,
            );
            arc *= 0.72 + edge * 0.28;
            let glow_mask = arc.max(0.0).powf(0.34) * glow;
            let core_mask = arc * energy;
            let out_r = lerp(screen(sr, core_mask * 0.20 + glow_mask * 0.10), 1.0, core_mask * 0.18);
            let out_g = lerp(screen(sg, core_mask * 0.70 + glow_mask * 0.26), 1.0, core_mask * 0.22);
            let out_b = lerp(screen(sb, core_mask * 1.00 + glow_mask * 0.34), 1.0, core_mask * 0.28);
            *d = [to_byte(out_r * 255.0), to_byte(out_g * 255.0), to_byte(out_b * 255.0), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Pointillism

fn pointillism(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    const SEED: i32 = 2026;
    let dot_size = v.int("dot_size").clamp(2, 24);
    let density = v.f32("density").clamp(10.0, 100.0) / 100.0;
    let jitter = v.f32("jitter").clamp(0.0, 100.0) / 100.0;
    let boost = v.f32("color_boost").clamp(0.0, 100.0) / 100.0;
    let background_mix = v.f32("background_mix").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (source.width(), source.height());
    let s = Src::new(source);
    let mut canvas = new_canvas(w, h);
    if background_mix > 0.0 {
        // `DrawBitmap(source, 0, 0, paint)` with white at the mix's alpha: only the alpha counts.
        canvas.draw_image_alpha(0, 0, w, &skia_pixels(source), straight_store(), to_byte(background_mix * 255.0));
    }
    let step = dot_size.max(2);
    let jitter_amount = jitter * step as f32 * 0.6;
    let boost_saturation = |c: Px| -> Px {
        let (r, g, b) = (c[0] as f32, c[1] as f32, c[2] as f32);
        let gray = (r + g + b) / 3.0;
        let factor = 1.0 + boost;
        [to_byte(gray + (r - gray) * factor), to_byte(gray + (g - gray) * factor), to_byte(gray + (b - gray) * factor), c[3]]
    };
    for gy in (0..h as i32).step_by(step as usize) {
        for gx in (0..w as i32).step_by(step as usize) {
            let (cell_x, cell_y) = (gx / step, gy / step);
            if hash01(cell_x, cell_y, SEED) > density {
                continue;
            }
            let jx = (hash01(cell_x, cell_y, SEED ^ 111) * 2.0 - 1.0) * jitter_amount;
            let jy = (hash01(cell_x, cell_y, SEED ^ 257) * 2.0 - 1.0) * jitter_amount;
            let cx = (gx as f32 + step as f32 * 0.5 + jx).clamp(0.0, w as f32 - 1.0);
            let cy = (gy as f32 + step as f32 * 0.5 + jy).clamp(0.0, h as f32 - 1.0);
            let mut sample = bilinear_skia(&s, cx, cy);
            if boost > 0.0 {
                sample = boost_saturation(sample);
            }
            let radius_jitter = 0.6 + hash01(cell_x, cell_y, SEED ^ 509) * 0.9;
            let radius = (dot_size as f32 * 0.36 * radius_jitter).max(1.0);
            let mut dot = SkPath::new();
            dot.add_circle(cx, cy, radius);
            canvas.fill_path(&dot, FillRule::Winding, sample, true);
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Polaroid frame

fn polaroid_frame(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let border = v.int("border_size").clamp(5, 100);
    let bottom = v.int("bottom_size").clamp(20, 200);
    let shadow_size = v.int("shadow_size").clamp(0, 60);
    let rotation = v.f32("rotation").clamp(-30.0, 30.0);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let polaroid_width = sw + border * 2;
    let polaroid_height = sh + border + bottom;
    let radians = rotation.abs() * std::f32::consts::PI / 180.0;
    let (cos, sin) = (radians.cos(), radians.sin());
    let rotated_width = (polaroid_width as f32 * cos + polaroid_height as f32 * sin).ceil() as i32;
    let rotated_height = (polaroid_width as f32 * sin + polaroid_height as f32 * cos).ceil() as i32;
    let canvas_width = rotated_width.max(polaroid_width) + shadow_size * 2 + 20;
    let canvas_height = rotated_height.max(polaroid_height) + shadow_size * 2 + 20;
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(canvas_width as u32, canvas_height as u32);
    let (cx, cy) = (canvas_width as f32 / 2.0, canvas_height as f32 / 2.0);
    let (pw, ph) = (polaroid_width as f32, polaroid_height as f32);
    let t = Transform::from_translate(cx, cy).pre_rotate(rotation).pre_translate(-pw / 2.0, -ph / 2.0);
    // `SkDraw::drawRect` keeps a rectangle a rectangle only while the matrix does (`rectStaysRect`); else it is a
    // path in device space.
    let rect_stays_rect = t.kx == 0.0 && t.ky == 0.0;
    let rect = |x: f32, y: f32, w: f32, h: f32| {
        let mut p = SkPath::new();
        p.add_rect(x, y, x + w, y + h, 0);
        p.transformed(t)
    };
    // A 1 px stroke of a rectangle: `SkScan::AntiFrameRect` when it stays a rectangle; under a rotation
    // `SkDrawTreatAAStrokeAsHairline` measures the width with `fast_len`, which makes it wider than a pixel, so it is
    // the stroked outline (the rectangle grown and shrunk by half the width) mapped to the device and filled.
    let frame = |canvas: &mut sharex_render::sk_canvas::Canvas, x: f32, y: f32, w: f32, h: f32, color: Px| {
        if rect_stays_rect {
            canvas_stroke_rect(canvas, x + t.tx, y + t.ty, w, h, 1.0, color);
        } else {
            let mut p = SkPath::new();
            p.add_rect(x - 0.5, y - 0.5, x + w + 0.5, y + h + 0.5, 0);
            p.add_rect(x + 0.5, y + 0.5, x + w - 0.5, y + h - 0.5, 0);
            canvas.fill_path(&p.transformed(t), FillRule::EvenOdd, color, true);
        }
    };
    if shadow_size > 0 {
        let sigma = shadow_size as f32 / 2.0;
        if rect_stays_rect {
            canvas_blurred_rect(&mut canvas, t.tx, t.ty, t.tx + pw, t.ty + ph, sigma, [0, 0, 0, 50]);
        } else {
            canvas_blurred_fill(&mut canvas, &rect(0.0, 0.0, pw, ph), sigma, [0, 0, 0, 50]);
        }
    }
    canvas.fill_path(&rect(0.0, 0.0, pw, ph), FillRule::Winding, v.color("frame_color"), true);
    frame(&mut canvas, 0.0, 0.0, pw, ph, [200, 198, 190, 255]);
    let (bx, by) = (border as f32, border as f32);
    if rect_stays_rect && (t.tx + bx).fract() == 0.0 && (t.ty + by).fract() == 0.0 {
        canvas.draw_image((t.tx + bx) as i32, (t.ty + by) as i32, source.width(), &skia_pixels(source), straight_store());
    } else {
        draw_pixmap_transformed_mut(&mut canvas_pixmap(&mut canvas), &to_pixmap(source), bx, by, t);
    }
    frame(&mut canvas, bx, by, sw as f32, sh as f32, [180, 175, 165, 100]);
    let caption = v.text("caption");
    if !caption.trim().is_empty() {
        let font_size = (bottom as f32 * 0.3).max(12.0);
        let text_y = (sh + border) as f32 + bottom as f32 / 2.0 + font_size / 3.0;
        if let Some(backend) = text_backend() {
            // `canvas.DrawText(Caption, textX, textY, SKTextAlign.Center, ...)`: centred on its advance width.
            let font = FontSpec::new("Segoe Script", font_size, false, false);
            let text_x = pw / 2.0 - backend.measure(&font, caption) / 2.0;
            let clip = canvas_clip_mask(&canvas);
            draw_text(&mut canvas_pixmap(&mut canvas), &font, caption, text_x, text_y, [60, 55, 50, 255], t, clip.as_ref());
            return from_canvas(&canvas);
        }
        let text = text_path(caption, "Segoe Script", font_size, false, false);
        let text_x = pw / 2.0 - measure_text(caption, "Segoe Script", font_size, false, false) / 2.0;
        if let Some(path) = &text.path {
            canvas_pixmap(&mut canvas).fill_path(path, &paint([60, 55, 50, 255]), FillRule::Winding, t.pre_translate(text_x, text_y - text.baseline), None);
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Pop art grid

fn pop_art_grid(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (source.width(), source.height());
    let (half_w, half_h) = (w / 2, h / 2);
    let s = (v.f32("strength") / 100.0).clamp(0.0, 1.0);
    let k = 0.33;
    let gray = color_matrix(source, &[k, k, k, 0.0, 0.0, k, k, k, 0.0, 0.0, k, k, k, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let g = Src::new(&gray);
    let tint_alpha = (255.0 * s) as u8;
    let tints = [v.color("color1"), v.color("color2"), v.color("color3"), v.color("color4")];
    par_rows(w as usize, h as usize, |y, row| {
        let y = y as u32;
        let (top, y0, ch) = if y < half_h { (true, 0, half_h) } else { (false, half_h, h - half_h) };
        for (x, d) in row.iter_mut().enumerate() {
            let x = x as u32;
            let (left, x0, cw) = if x < half_w { (true, 0, half_w) } else { (false, half_w, w - half_w) };
            let cell = match (top, left) {
                (true, true) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) => 3,
            };
            let sample = g.at(nearest((x - x0) as usize, cw, w), nearest((y - y0) as usize, ch, h));
            *d = blend_px(Blend::Modulate, with_alpha(tints[cell], tint_alpha), sample);
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Radial rainbow

fn radial_rainbow(source: &RgbaImage, v: &Values) -> RgbaImage {
    let s = (v.f32("strength") / 100.0).clamp(0.0, 1.0);
    if s <= 0.0 {
        return source.clone();
    }
    let (cx, cy) = (source.width() as f32 / 2.0, source.height() as f32 / 2.0);
    let rots = v.int("rotations").max(1) as f32;
    let pi = std::f32::consts::PI;
    per_pixel(source, |x, y, c| {
        let angle = (y as f32 - cy).atan2(x as f32 - cx);
        let hue_shift = ((angle + pi) / (2.0 * pi)) * 360.0 * rots;
        let (hue, sat, lum) = to_hsl(c);
        let mut new_hue = (hue + hue_shift * s) % 360.0;
        if new_hue < 0.0 {
            new_hue += 360.0;
        }
        from_hsl(new_hue, sat, lum, c[3])
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Rainbow border

fn rainbow_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let border = v.int("border_size").clamp(2, 300);
    let sat = v.f32("saturation").clamp(0.0, 100.0);
    let brightness = v.f32("brightness").clamp(0.0, 100.0);
    let hue_off = v.f32("hue_offset") % 360.0;
    let glow = v.f32("glow_strength").clamp(0.0, 100.0) / 100.0;
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (new_w, new_h) = (sw + border * 2, sh + border * 2);
    let perim_w = sw as f32 + border as f32 * 2.0;
    let perim_h = sh as f32 + border as f32 * 2.0;
    let total_perim = 2.0 * (perim_w + perim_h - 4.0);
    let frame = par_rows(new_w as usize, new_h as usize, |y, row| {
        let y = y as i32;
        let (top_band, bottom_band) = (y < border, y >= border + sh);
        for (x, d) in row.iter_mut().enumerate() {
            let x = x as i32;
            if !top_band && !bottom_band && x >= border && x < border + sw {
                continue;
            }
            // ComputePerimeterHue
            let clamp_x = (x as f32).clamp(0.0, (new_w - 1) as f32);
            let clamp_y = (y as f32).clamp(0.0, (new_h - 1) as f32);
            let dist_top = clamp_y;
            let dist_bottom = (new_h - 1) as f32 - clamp_y;
            let dist_left = clamp_x;
            let dist_right = (new_w - 1) as f32 - clamp_x;
            let min_dist = dist_top.min(dist_bottom).min(dist_left.min(dist_right));
            let along = if min_dist == dist_top {
                clamp_x
            } else if min_dist == dist_right {
                perim_w + clamp_y
            } else if min_dist == dist_bottom {
                perim_w + perim_h + ((new_w - 1) as f32 - clamp_x)
            } else {
                perim_w + perim_h + (new_w - 1) as f32 + ((new_h - 1) as f32 - clamp_y)
            };
            let hue = ((along / total_perim) * 360.0 + hue_off) % 360.0;
            // ComputeCrossRatio
            let cx = (x as f32).clamp(border as f32, (border + sw) as f32 - 1.0);
            let cy = (y as f32).clamp(border as f32, (border + sh) as f32 - 1.0);
            let dist_inner = ((x as f32 - cx) * (x as f32 - cx) + (y as f32 - cy) * (y as f32 - cy)).sqrt();
            let cross_ratio = (dist_inner / border as f32).clamp(0.0, 1.0);
            let scale = if glow > 0.0 { 1.0 - smooth_step(0.6, 1.0, cross_ratio) * glow * 0.5 } else { 1.0 };
            *d = from_hsv(hue, sat, brightness * scale, 255);
        }
    });
    let mut canvas = to_pixmap(&frame);
    draw_layer(&mut canvas, &to_pixmap(source), border, border, Blend::SrcOver, 1.0);
    if v.bool("inner_line") {
        let b = border as f32;
        stroke_frame(&mut canvas, b - 0.75, b - 0.75, sw as f32 + 1.5, sh as f32 + 1.5, 1.5, [255, 255, 255, 120], tiny_skia::Transform::identity());
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Rainy window

fn rainy_window(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 8723;
    let distortion_px = v.f32("distortion").clamp(0.0, 30.0);
    let streak_density = v.f32("streak_density").clamp(0.0, 100.0) / 100.0;
    let mist = v.f32("mist_amount").clamp(0.0, 100.0) / 100.0;
    let droplets = v.f32("droplet_amount").clamp(0.0, 100.0) / 100.0;
    if distortion_px <= 0.0 && streak_density <= 0.0 && mist <= 0.0 && droplets <= 0.0 {
        return source.clone();
    }
    let s = Src::new(source);
    let droplet_cell_size = (30.0 - droplets * 22.0).max(8.0);
    let two_pi = std::f32::consts::PI * 2.0;
    let blend_c = |a: Px, b: Px, t: f32| -> Px {
        let t = clamp01(t);
        std::array::from_fn(|i| to_byte(lerp(a[i] as f32, b[i] as f32, t)))
    };
    par_rows(s.w, s.h, |y, row| {
        let yf = y as f32;
        let y_wave = yf * 0.09;
        for (x, d) in row.iter_mut().enumerate() {
            let xf = x as f32;
            let column_phase = hash01(x as i32 / 8, 3, SEED) * two_pi;
            let wave_a = (yf * 0.075 + column_phase).sin();
            let wave_b = (xf * 0.022 + yf * 0.15 + column_phase * 0.5).sin();
            let offset_x = distortion_px * (0.38 * wave_a + 0.18 * wave_b);
            let offset_y = distortion_px * 0.08 * (xf * 0.08 + column_phase * 1.3).sin();
            let (sx, sy) = (xf + offset_x, yf + offset_y);
            let mut base = bilinear_skia(&s, sx, sy);
            if mist > 0.0 {
                let b0 = bilinear_skia(&s, sx - 1.25, sy);
                let b1 = bilinear_skia(&s, sx + 1.25, sy);
                let b2 = bilinear_skia(&s, sx, sy - 1.25);
                let b3 = bilinear_skia(&s, sx, sy + 1.25);
                let blur: Px = std::array::from_fn(|i| ((b0[i] as u32 + b1[i] as u32 + b2[i] as u32 + b3[i] as u32) / 4) as u8);
                base = blend_c(base, blur, mist * 0.45);
            }
            let column_noise = hash01(x as i32 / 6, 11, SEED);
            let mut streak = 0.0;
            if column_noise > 1.0 - 0.72 * streak_density {
                let signal = (y_wave + column_noise * 18.0).sin();
                streak = signal.max(0.0).powf(3.0) * streak_density;
            }
            let mut droplet_mask = 0.0;
            let cell_x = (xf / droplet_cell_size) as i32;
            let cell_y = (yf / droplet_cell_size) as i32;
            let cell_noise = hash01(cell_x, cell_y, SEED ^ 0x2A31);
            if cell_noise > 0.93 - 0.55 * droplets {
                let cx = (cell_x as f32 + hash01(cell_x, cell_y, SEED ^ 193)) * droplet_cell_size;
                let cy = (cell_y as f32 + hash01(cell_x, cell_y, SEED ^ 431)) * droplet_cell_size;
                let radius = droplet_cell_size * (0.12 + 0.24 * hash01(cell_x, cell_y, SEED ^ 997));
                let (dx, dy) = (xf - cx, yf - cy);
                let radial = (dx * dx + dy * dy).sqrt() / radius.max(0.001);
                droplet_mask = 1.0 - smooth_step(0.2, 1.0, radial);
            }
            let lum = luminance01(base);
            let fog = [186, 196, 206, base[3]];
            let mist_color = blend_c(base, fog, mist * (0.2 + (1.0 - lum) * 0.8));
            let wet_shade = 1.0 - (0.08 * mist + 0.06 * streak);
            let highlight = droplet_mask * 0.50 + streak * 0.20;
            let r = mist_color[0] as f32 * wet_shade + highlight * 88.0;
            let g = mist_color[1] as f32 * wet_shade + highlight * 96.0;
            let b = mist_color[2] as f32 * wet_shade + highlight * 116.0;
            *d = [to_byte(r), to_byte(g), to_byte(b), mist_color[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Reflection

fn reflection(source: &RgbaImage, v: &Values) -> RgbaImage {
    let percentage = v.int("percentage");
    if percentage <= 0 {
        return source.clone();
    }
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let offset = v.int("offset");
    let (skew, skew_size) = (v.bool("skew"), v.int("skew_size"));
    let reflection_height = ((sh * percentage) as f32 / 100.0) as i32;
    let new_height = sh + offset + reflection_height;
    let mut new_width = sw;
    if skew && skew_size > 0 {
        new_width += (reflection_height as f32 * (skew_size as f32 / 100.0)) as i32;
    }
    let mut canvas = tiny_skia::Pixmap::new(new_width as u32, new_height as u32).expect("non-empty size");
    let src = to_pixmap(source);
    draw_layer(&mut canvas, &src, 0, 0, Blend::SrcOver, 1.0);
    if reflection_height <= 0 {
        // `new SKBitmap(width, 0)` has no pixels: nothing is drawn below the image.
        return from_pixmap(&canvas);
    }
    // The flipped bottom rows, faded by a vertical gradient drawn with DstIn.
    let mut reflected = tiny_skia::Pixmap::new(sw as u32, reflection_height as u32).expect("non-empty size");
    {
        let flipped = &mut reflected;
        let (rw, rh) = (sw as usize, reflection_height as usize);
        let data = src.pixels();
        for (y, row) in flipped.pixels_mut().chunks_mut(rw).enumerate().take(rh) {
            let sy = sh as usize - 1 - y;
            row.copy_from_slice(&data[sy * rw..(sy + 1) * rw]);
        }
    }
    // The fade: a vertical gradient drawn over the flipped rows with DstIn, not antialiased.
    let colors = [[255, 255, 255, v.int("max_alpha") as u8], [255, 255, 255, v.int("min_alpha") as u8]];
    if let Some(shader) = SkShader::linear((0.0, 0.0), (0.0, reflection_height as f32), &colors, None, TileMode::Clamp) {
        let px = reflected.pixels().iter().map(|p| [p.red(), p.green(), p.blue(), p.alpha()]).collect();
        let mut faded = sharex_render::sk_canvas::Canvas::from_pixels(sw as u32, reflection_height as u32, px);
        faded.fill_rect_shader(0.0, 0.0, sw as f32, reflection_height as f32, &shader, SkBlend::DstIn, false);
        reflected.data_mut().copy_from_slice(faded.pixels().as_flattened());
    }
    let base = tiny_skia::Transform::from_translate(0.0, (sh + offset) as f32);
    if skew && skew_size > 0 {
        // `canvas.Translate(0, h + offset)`, `canvas.Skew(k, 0)`, `DrawBitmap(reflection, 0, 0)`: sampled nearest, edges
        // not antialiased.
        let t = base.pre_concat(tiny_skia::Transform::from_skew(skew_size as f32 / 100.0, 0.0));
        draw_affine_nearest(&mut canvas, &reflected, [t.sx, t.kx, t.tx, t.ky, t.sy, t.ty]);
    } else {
        draw_layer(&mut canvas, &reflected, 0, sh + offset, Blend::SrcOver, 1.0);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Retro sunset

fn retro_sunset(source: &RgbaImage, v: &Values) -> RgbaImage {
    let alpha = (v.f32("strength") / 100.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return source.clone();
    }
    let (w, h) = (source.width() as f32, source.height());
    let ga = (200.0 * alpha) as u8;
    let colors = [[120, 0, 180, ga], [220, 20, 80, ga], [255, 100, 0, ga], [255, 200, 0, ga]];
    let mut canvas = canvas_from_image(source);
    if let Some(shader) = SkShader::linear((0.0, 0.0), (0.0, h as f32), &colors, Some(&[0.0, 0.33, 0.66, 1.0]), TileMode::Clamp) {
        canvas.fill_rect_shader(0.0, 0.0, w, h as f32, &shader, SkBlend::Overlay, false);
    }
    if v.bool("horizontal_lines") {
        // `DrawLine(0, y, w, y)` with a 1-pixel paint that isn't antialiased: row `y`.
        let line = [0, 0, 0, (60.0 * alpha) as u8];
        let spacing = (h as i32 / 80).max(3) as usize;
        for y in (0..h).step_by(spacing) {
            canvas.fill_rect(0.0, y as f32, w, (y + 1) as f32, line, false);
        }
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// RGB split

fn rgb_split(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (source.width() as i32, source.height() as i32);
    let px = skia_pixels(source);
    let off = |k: &str| v.int(k);
    let (rx, ry, gx, gy, bx, by) = (off("offset_red_x"), off("offset_red_y"), off("offset_green_x"), off("offset_green_y"), off("offset_blue_x"), off("offset_blue_y"));
    let at = |x: i32, y: i32, dx: i32, dy: i32| px[((y - dy).clamp(0, h - 1) * w + (x - dx).clamp(0, w - 1)) as usize];
    par_rows(w as usize, h as usize, |y, row| {
        let y = y as i32;
        for (x, d) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (cr, cg, cb) = (at(x, y, rx, ry), at(x, y, gx, gy), at(x, y, bx, by));
            let red = (cr[0] as u32 * cr[3] as u32 / 255) as u8;
            let green = (cg[1] as u32 * cg[3] as u32 / 255) as u8;
            let blue = (cb[2] as u32 * cb[3] as u32 / 255) as u8;
            let alpha = ((cr[3] as u32 + cg[3] as u32 + cb[3] as u32) / 3) as u8;
            *d = [red, green, blue, alpha];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Riso print

fn riso_print(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 2026;
    let ink_strength01 = v.f32("ink_strength").clamp(0.0, 100.0) / 100.0;
    if ink_strength01 <= 0.0 {
        return source.clone();
    }
    let paper_fade01 = v.f32("paper_fade").clamp(0.0, 100.0) / 100.0;
    let dot_scale01 = v.f32("dot_scale").clamp(0.0, 100.0) / 100.0;
    let ink_noise01 = v.f32("ink_noise").clamp(0.0, 100.0) / 100.0;
    let misreg_px = v.f32("offset").clamp(-200.0, 200.0) * 0.30;
    let cell = (round_half_even(4.0 + dot_scale01 * 20.0) as i32).clamp(3, 28);
    let (ink_a, ink_b) = (v.color("ink_color_a"), v.color("ink_color_b"));
    let a_weight = (ink_a[3] as f32 / 255.0) * ink_strength01;
    let b_weight = (ink_b[3] as f32 / 255.0) * ink_strength01;
    let paper_keep = clamp01(1.0 - paper_fade01 * 0.90);
    let unit = |c: Px| (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
    let ((ar, ag, ab), (br, bg, bb)) = (unit(ink_a), unit(ink_b));
    let dot_mask = |x: i32, y: i32, coverage: f32, noise_seed: i32| -> f32 {
        let cx = (x / cell) * cell + cell / 2;
        let cy = (y / cell) * cell + cell / 2;
        let (dx, dy) = ((x - cx) as f32, (y - cy) as f32);
        let dist = (dx * dx + dy * dy).sqrt();
        let max_r = cell as f32 * 0.45;
        let mut r = max_r * coverage.max(0.0).sqrt();
        let jitter = (hash01(x, y, SEED ^ noise_seed) * 2.0 - 1.0) * ink_noise01;
        r *= 1.0 + 0.25 * jitter;
        let edge = 1.0 + 0.8 * ink_noise01;
        1.0 - smooth_step(r, r + edge, dist)
    };
    per_pixel(source, |x, y, src| {
        let (x, y) = (x as i32, y as i32);
        let lum01 = (0.2126 * src[0] as f32 + 0.7152 * src[1] as f32 + 0.0722 * src[2] as f32) / (255.0 * 1.0);
        let coverage = clamp01(1.0 - lum01);
        let dot_a = dot_mask(x, y, coverage, 0xA11);
        let x_b = round_half_even(x as f32 + misreg_px) as i32;
        let dot_b = dot_mask(x_b, y, coverage, 0xB22);
        let a = clamp01(dot_a * a_weight * paper_keep);
        let b = clamp01(dot_b * b_weight * paper_keep);
        let (mut r, mut g, mut bl) = (1.0f32, 1.0f32, 1.0f32);
        r = r * (1.0 - a) + ar * a;
        g = g * (1.0 - a) + ag * a;
        bl = bl * (1.0 - a) + ab * a;
        r = r * (1.0 - b) + br * b;
        g = g * (1.0 - b) + bg * b;
        bl = bl * (1.0 - b) + bb * b;
        if ink_noise01 > 0.001 {
            let n = hash01(x, y, SEED ^ 0x99) * 2.0 - 1.0;
            let grain = n * ink_noise01 * 0.06;
            r = (r + grain).max(0.0);
            g = (g + grain * 0.92).max(0.0);
            bl = (bl + grain * 1.06).max(0.0);
        }
        [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(bl * 255.0), src[3]]
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Rope border

fn rope_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 8271;
    let border = v.int("border_size").clamp(12, 200);
    let twist_freq = v.f32("twist_density").clamp(10.0, 100.0) / 1000.0;
    let fiber = v.f32("fiber_detail").clamp(0.0, 100.0) / 100.0;
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (new_w, new_h) = (sw + border * 2, sh + border * 2);
    let rope = v.color("rope_color");
    let bg = v.color("bg_color");
    let (r_r, r_g, r_b) = (rope[0] as f32 / 255.0, rope[1] as f32 / 255.0, rope[2] as f32 / 255.0);
    let rope_radius = border as f32 * 0.42;
    let pi = std::f32::consts::PI;
    let frame = par_rows(new_w as usize, new_h as usize, |y, row| {
        let y = y as i32;
        let (top_band, bottom_band) = (y < border, y >= border + sh);
        for (x, d) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (left_band, right_band) = (x < border, x >= border + sw);
            if !top_band && !bottom_band && !left_band && !right_band {
                continue;
            }
            let center_cross = border as f32 * 0.5;
            let (along, across, board_seed) = if top_band {
                (x as f32, y as f32 - center_cross, SEED ^ 0x1A)
            } else if bottom_band {
                (( new_w - x) as f32, -(((y - (new_h - border)) as f32) - (border as f32 - center_cross)), SEED ^ 0x2B)
            } else if left_band {
                ((new_h - y) as f32, x as f32 - center_cross, SEED ^ 0x3C)
            } else {
                (y as f32, -(((x - (new_w - border)) as f32) - (border as f32 - center_cross)), SEED ^ 0x4D)
            };
            let (mut best_dist, mut best_shade) = (f32::MAX, 0.0f32);
            for s in 0..3 {
                let phase = s as f32 * (pi * 2.0 / 3.0);
                let offset = (along * twist_freq * pi * 2.0 + phase).sin() * rope_radius * 0.45;
                let dist = (across - offset).abs();
                let strand_radius = rope_radius * 0.38;
                if dist < strand_radius && dist < best_dist {
                    best_dist = dist;
                    let n = dist / strand_radius;
                    best_shade = 1.0 - n * n;
                }
            }
            *d = if best_dist < rope_radius * 0.38 {
                let fiber_noise =
                    if fiber > 0.0 { (hash01((along * 1.5) as i32, (across * 3.0) as i32, board_seed) * 2.0 - 1.0) * fiber * 0.18 } else { 0.0 };
                let twist_highlight = (along * twist_freq * pi * 2.0).cos() * 0.08;
                let shade = best_shade * 0.35 + twist_highlight + fiber_noise;
                [to_byte((r_r + shade) * 255.0), to_byte((r_g + shade * 0.8) * 255.0), to_byte((r_b + shade * 0.5) * 255.0), 255]
            } else {
                bg
            };
        }
    });
    let mut canvas = to_pixmap(&frame);
    draw_layer(&mut canvas, &to_pixmap(source), border, border, Blend::SrcOver, 1.0);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Rust / corrosion

fn rust_corrosion(source: &RgbaImage, v: &Values) -> RgbaImage {
    let corrosion = v.f32("corrosion").clamp(0.0, 100.0) / 100.0;
    let pitting = v.f32("pitting").clamp(0.0, 100.0) / 100.0;
    let streaks = v.f32("streaks").clamp(0.0, 100.0) / 100.0;
    let dirt = v.f32("dirt").clamp(0.0, 100.0) / 100.0;
    let edge_wear = v.f32("edge_wear").clamp(0.0, 100.0) / 100.0;
    if corrosion <= 0.0001 {
        return source.clone();
    }
    let (w, h) = (source.width() as usize, source.height() as usize);
    let px = skia_pixels(source);
    par_rows(w, h, |y, row| {
        let vv = y as f32 / (h as i32 - 1).max(1) as f32;
        let yf = y as f32;
        for (x, d) in row.iter_mut().enumerate() {
            let src = px[y * w + x];
            let (mut r, mut g, mut b) = (src[0] as f32, src[1] as f32, src[2] as f32);
            let (l, rt) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let (t, bt) = (y.saturating_sub(1), (y + 1).min(h - 1));
            let lum = |c: Px| luminance(c) / 255.0;
            let edge = clamp01(((lum(px[y * w + rt]) - lum(px[y * w + l])).abs() + (lum(px[bt * w + x]) - lum(px[t * w + x])).abs()) * 1.1);
            let xf = x as f32;
            let warp_scale = 3.5 + corrosion * 12.0;
            let warp_x = (fractal_noise(xf * 0.010, yf * 0.010, 3, 2.05, 0.55, 541) * 2.0 - 1.0) * warp_scale;
            let warp_y = (fractal_noise((xf + 91.7) * 0.010, (yf - 63.4) * 0.010, 3, 2.00, 0.55, 887) * 2.0 - 1.0) * warp_scale * 0.75;
            let (sx, sy) = (xf + warp_x, yf + warp_y);
            let coarse = fractal_noise(sx * 0.016, sy * 0.016, 3, 2.00, 0.56, 701);
            let medium = fractal_noise(sx * 0.040, sy * 0.040, 3, 2.15, 0.52, 1301);
            let fine = fractal_noise(sx * 0.105, sy * 0.105, 2, 2.30, 0.60, 1907);
            let streak_source = fractal_noise(xf * 0.012 + 17.2, yf * 0.0035 + 4.1, 3, 2.00, 0.58, 2203);
            let mut streak = smooth_step(0.70 - streaks * 0.08, 0.98, streak_source) * streaks * vv;
            streak *= 0.42 + 0.58 * fractal_noise((xf - 41.3) * 0.022, (yf + 18.7) * 0.060, 2, 2.20, 0.62, 3251);
            let mut mask = coarse * 0.52 + medium * 0.32 + fine * 0.16;
            mask = smooth_step(0.48 - corrosion * 0.18, 0.94, mask);
            mask = mask.max(edge * edge_wear * 0.72);
            mask = clamp01(mask * corrosion + streak);
            if mask > 0.0001 {
                let tone = coarse * 0.56 + medium * 0.32 + fine * 0.12;
                let warmth = fractal_noise((sx + 37.1) * 0.030, (sy - 22.4) * 0.030, 2, 2.10, 0.60, 4783);
                let rust_r = lerp(126.0, 214.0, tone * 0.72 + warmth * 0.28);
                let rust_g = lerp(44.0, 108.0, tone);
                let rust_b = lerp(12.0, 40.0, tone * 0.88);
                r = lerp(r, rust_r, mask * 0.86);
                g = lerp(g, rust_g, mask * 0.82);
                b = lerp(b, rust_b, mask * 0.78);
                let pit_noise = fractal_noise(sx * 0.150, sy * 0.150, 2, 2.35, 0.58, 6121);
                let pit = smooth_step(0.72, 0.96, pit_noise) * pitting * mask;
                r *= 1.0 - pit * 0.26;
                g *= 1.0 - pit * 0.34;
                b *= 1.0 - pit * 0.38;
            }
            if dirt > 0.0001 {
                let grime = (fractal_noise(xf * 0.028, yf * 0.028, 3, 2.20, 0.55, 4021) * 2.0 - 1.0) * dirt * 14.0;
                r += grime * 0.80;
                g += grime * 0.70;
                b += grime * 0.55;
            }
            *d = [to_byte(r), to_byte(g), to_byte(b), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Scanlines

fn scanline(source: &RgbaImage, v: &Values) -> RgbaImage {
    let alpha = (v.f32("opacity") / 100.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return source.clone();
    }
    let line = [0, 0, 0, (255.0 * alpha) as u8];
    let step = v.int("spacing").max(2) as usize;
    let s = Src::new(source);
    par_rows(s.w, s.h, |y, row| {
        let src = &s.px[y * s.w..(y + 1) * s.w];
        for (d, c) in row.iter_mut().zip(src) {
            *d = if y % step == 0 { blend_px(Blend::SrcOver, line, *c) } else { *c };
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Shadow

fn shadow(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size");
    let (offset_x, offset_y) = (v.int("offset_x"), v.int("offset_y"));
    let auto_resize = v.bool("auto_resize");
    let pad = size;
    let (expand_left, expand_right, expand_top, expand_bottom) = if auto_resize {
        ((-offset_x).max(0) + pad, offset_x.max(0) + pad, (-offset_y).max(0) + pad, offset_y.max(0) + pad)
    } else {
        (0, 0, 0, 0)
    };
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let new_w = sw + expand_left + expand_right;
    let new_h = sh + expand_top + expand_bottom;
    let mut canvas = tiny_skia::Pixmap::new(new_w.max(1) as u32, new_h.max(1) as u32).expect("non-empty size");
    let (image_x, image_y) = (expand_left, expand_top);
    let (shadow_x, shadow_y) = (image_x + offset_x, image_y + offset_y);
    let c = v.color("color");
    let shadow_color = [c[0], c[1], c[2], (255.0 * v.f32("opacity") / 100.0) as u8];
    // The blur reaches past the image: blur it on a canvas grown by the blur's reach, then tint it (SrcIn).
    let sigma = size as f32 / 2.0;
    let reach = blur_reach(sigma) as i32 + 1;
    let padded = crop_rect_signed(source, -reach, -reach, (sw + reach * 2) as u32, (sh + reach * 2) as u32);
    let blurred = if sigma > 0.0 { blur(&padded, sigma, sigma) } else { padded };
    let tinted = map_pixels(&blurred, |p| blend_color_filter_px(p, shadow_color, Blend::SrcIn));
    draw_layer(&mut canvas, &to_pixmap(&tinted), shadow_x - reach, shadow_y - reach, Blend::SrcOver, 1.0);
    draw_layer(&mut canvas, &to_pixmap(source), image_x, image_y, Blend::SrcOver, 1.0);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Slice

fn slice(source: &RgbaImage, v: &Values) -> RgbaImage {
    slice_with(source, v, &mut DotNetRandom::shared())
}

fn slice_with(source: &RgbaImage, v: &Values, rand: &mut DotNetRandom) -> RgbaImage {
    let (min_height, max_height) = (v.int("min_height"), v.int("max_height"));
    if min_height <= 0 && max_height <= 0 {
        return source.clone();
    }
    let min_slice_height = min_height.min(max_height).max(1);
    let max_slice_height = min_slice_height.max(min_height.max(max_height));
    let (min_shift, max_shift) = (v.int("min_shift").abs(), v.int("max_shift").abs());
    let (min_slice_shift, max_slice_shift) = (min_shift.min(max_shift), min_shift.max(max_shift));
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let new_w = sw + max_slice_shift * 2;
    let s = Src::new(source);
    let mut out = vec![TRANSPARENT; (new_w * sh) as usize];
    let mut y = 0;
    while y < sh {
        let slice_height = rand.next_range(min_slice_height, max_slice_height + 1).min(sh - y);
        let shift = if rand.next_max(2) == 0 {
            rand.next_range(-max_slice_shift, -min_slice_shift + 1)
        } else {
            rand.next_range(min_slice_shift, max_slice_shift + 1)
        };
        let dx = max_slice_shift + shift;
        for row in y..y + slice_height {
            for x in 0..sw {
                let tx = dx + x;
                if tx >= 0 && tx < new_w {
                    out[(row * new_w + tx) as usize] = s.at(x as usize, row as usize);
                }
            }
        }
        y += slice_height;
    }
    from_pixels(new_w as u32, sh as u32, out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Smoke overlay

fn smoke_overlay(source: &RgbaImage, v: &Values) -> RgbaImage {
    let density = v.f32("density").clamp(0.0, 100.0) / 100.0;
    let scale = v.f32("scale").clamp(0.0, 100.0) / 100.0;
    let drift = v.f32("drift").clamp(-100.0, 100.0) / 100.0;
    let softness = v.f32("softness").clamp(0.0, 100.0) / 100.0;
    let contrast = v.f32("contrast").clamp(0.0, 100.0) / 100.0;
    if density <= 0.0001 {
        return source.clone();
    }
    let coarse_freq = 0.012 + (1.0 - scale) * 0.035;
    let medium_freq = coarse_freq * 2.2;
    let fine_freq = coarse_freq * 4.4;
    per_pixel(source, |x, y, src| {
        let (xf, yf) = (x as f32, y as f32);
        let drift_offset = drift * yf * 0.014;
        let (sr, sg, sb) = (src[0] as f32 / 255.0, src[1] as f32 / 255.0, src[2] as f32 / 255.0);
        let px = xf + drift_offset;
        let noise_x = px * coarse_freq;
        let noise_y = yf * coarse_freq;
        let warp_x = (fractal_noise(noise_x * 0.85 + 7.2, noise_y * 0.85 - 3.1, 3, 2.05, 0.56, 911) * 2.0 - 1.0) * (0.75 + scale * 1.45);
        let warp_y = (fractal_noise(noise_x * 0.90 - 5.4, noise_y * 0.90 + 11.8, 3, 2.00, 0.56, 1201) * 2.0 - 1.0) * (0.60 + scale * 1.15);
        let (sx, sy) = (noise_x + warp_x, noise_y + warp_y);
        let coarse = fractal_noise(sx, sy, 4, 2.00, 0.55, 1559);
        let (mr, fr) = (medium_freq / coarse_freq, fine_freq / coarse_freq);
        let medium = fractal_noise(sx * mr + 13.1, sy * mr - 7.6, 3, 2.10, 0.52, 2081);
        let fine = fractal_noise(sx * fr - 9.4, sy * fr + 4.7, 2, 2.20, 0.58, 2593);
        let flow_a = (xf * coarse_freq * 16.0 + yf * coarse_freq * 6.0 + 0.7).sin();
        let flow_b = (xf * coarse_freq * 9.0 - yf * coarse_freq * 13.0 - 1.4).cos();
        let wisps = 1.0 - (medium * 2.0 - 1.0).abs();
        let mut smoke = coarse * 0.58 + wisps * 0.24 + fine * 0.18;
        smoke = clamp01(smoke + flow_a * 0.08 + flow_b * 0.06);
        smoke = clamp01((smoke - 0.5) * (0.92 + contrast * 1.5) + 0.5);
        let threshold = 0.44 - density * 0.16;
        let mut alpha = smooth_step(threshold, 0.96, smoke);
        alpha = alpha.powf(1.55 - softness * 1.10) * density * 0.68;
        let out_r = lerp(sr, 0.82 + smoke * 0.10, alpha);
        let out_g = lerp(sg, 0.84 + smoke * 0.10, alpha);
        let out_b = lerp(sb, 0.86 + smoke * 0.12, alpha);
        [to_byte(out_r * 255.0), to_byte(out_g * 255.0), to_byte(out_b * 255.0), src[3]]
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Snowfall + depth fog

fn snowfall_depth_fog(source: &RgbaImage, v: &Values) -> RgbaImage {
    let seed = DotNetRandom::shared().next_range(1, i32::MAX);
    snowfall_depth_fog_seeded(source, v, seed)
}

fn snowfall_depth_fog_seeded(source: &RgbaImage, v: &Values, seed: i32) -> RgbaImage {
    let snow_amount = v.f32("snow_amount").clamp(0.0, 100.0) / 100.0;
    let flake_size = v.f32("flake_size").clamp(1.0, 14.0);
    let wind = v.f32("wind").clamp(-100.0, 100.0) / 100.0;
    let fog_amount = v.f32("fog_amount").clamp(0.0, 100.0) / 100.0;
    let fog_height = v.f32("fog_height").clamp(10.0, 100.0) / 100.0;
    if snow_amount <= 0.0001 && fog_amount <= 0.0001 {
        return source.clone();
    }
    let bottom = source.height() as i32 - 1;
    let inv_height = 1.0 / bottom.max(1) as f32;
    let layer_one_cell = (22.0 - flake_size * 0.9).clamp(8.0, 24.0);
    let layer_two_cell = (layer_one_cell * 0.58).max(6.0);
    let layer_one_radius = 0.9 + flake_size * 0.22;
    let layer_two_radius = 0.55 + flake_size * 0.14;
    let layer_one_density = 0.015 + snow_amount * 0.22;
    let layer_two_density = 0.04 + snow_amount * 0.30;
    let fog_start_depth = 1.0 - fog_height;
    per_pixel(source, |x, y, src| {
        let (xi, yi) = (x as i32, y as i32);
        let (xf, yf) = (x as f32, y as f32);
        let norm_y = yf * inv_height;
        let depth = 1.0 - norm_y;
        let perspective = 0.55 + norm_y * 0.45;
        let wind_offset = wind * yf * 0.38;
        let (mut r, mut g, mut b, a) = (src[0] as f32, src[1] as f32, src[2] as f32, src[3] as f32);
        if fog_amount > 0.0001 {
            let fog_mask = smooth_step(fog_start_depth, 1.0, depth);
            if fog_mask > 0.0001 {
                let coarse = hash01((xf * 0.06) as i32, (yf * 0.06) as i32, seed ^ 191);
                let broad = hash01((xf * 0.018) as i32, (yf * 0.018) as i32, seed ^ 379);
                let fog_noise = coarse * 0.65 + broad * 0.35;
                let fog = fog_amount * fog_mask * (0.75 + 0.25 * fog_noise) * (0.62 + 0.38 * depth);
                r = lerp(r, 226.0, fog);
                g = lerp(g, 236.0, fog);
                b = lerp(b, 248.0, fog);
            }
        }
        if snow_amount > 0.0001 {
            let one = flake_layer(xi, yi, layer_one_cell, layer_one_radius, layer_one_density, wind_offset, seed ^ 911);
            let two = flake_layer(xi, yi, layer_two_cell, layer_two_radius, layer_two_density, wind_offset * 1.3, seed ^ 3001);
            let sparkle = hash01(xi, yi, seed ^ 4451).powf(20.0) * snow_amount * 0.9;
            let snow = ((one * 0.72 + two * 0.48 + sparkle) * perspective).clamp(0.0, 1.0);
            if snow > 0.0001 {
                r = lerp(r, 255.0, snow);
                g = lerp(g, 255.0, snow);
                b = lerp(b, 255.0, snow);
            }
        }
        [to_byte(r), to_byte(g), to_byte(b), to_byte(a)]
    })
}

/// `SnowfallDepthFogImageEffect.SampleFlakeLayer`: the strongest flake of the 3 x 3 cells around the pixel.
fn flake_layer(x: i32, y: i32, cell_size: f32, radius: f32, density: f32, wind_offset: f32, seed: i32) -> f32 {
    let px = x as f32 + wind_offset;
    let py = y as f32;
    let cell_x = (px / cell_size).floor() as i32;
    let cell_y = (py / cell_size).floor() as i32;
    let mut strongest = 0.0f32;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let (nx, ny) = (cell_x + ox, cell_y + oy);
            if hash01(nx, ny, seed) > density {
                continue;
            }
            let cx = (nx as f32 + hash01(nx, ny, seed ^ 1777)) * cell_size;
            let cy = (ny as f32 + hash01(nx, ny, seed ^ 3907)) * cell_size;
            let (dx, dy) = (px - cx, py - cy);
            let dist_sq = dx * dx + dy * dy;
            let flake_radius = radius * (0.6 + hash01(nx, ny, seed ^ 727) * 0.9);
            if dist_sq >= flake_radius * flake_radius {
                continue;
            }
            let alpha = 1.0 - smooth_step(flake_radius * 0.3, flake_radius, dist_sq.sqrt());
            if alpha > strongest {
                strongest = alpha;
            }
        }
    }
    strongest
}

// ---------------------------------------------------------------------------------------------------------------------
// Sobel edge

fn sobel_edge(source: &RgbaImage, v: &Values) -> RgbaImage {
    let strength = v.f32("strength").clamp(0.1, 5.0);
    let threshold = v.int("threshold").clamp(0, 255);
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let luma: Vec<u8> = s
        .px
        .iter()
        .map(|&c| {
            let c = skia_px(c);
            ((c[0] as i32 * 77 + c[1] as i32 * 150 + c[2] as i32 * 29) >> 8) as u8
        })
        .collect();
    par_rows(w, h, |y, row| {
        let r0 = y.saturating_sub(1) * w;
        let r1 = y * w;
        let r2 = (y + 1).min(h - 1) * w;
        for (x, out) in row.iter_mut().enumerate() {
            let x0 = x.saturating_sub(1);
            let x2 = (x + 1).min(w - 1);
            let p = |r: usize, c: usize| luma[r + c] as i32;
            let gx = (-p(r0, x0) + p(r0, x2)) + (-2 * p(r1, x0) + 2 * p(r1, x2)) + (-p(r2, x0) + p(r2, x2));
            let gy = (-p(r0, x0) - 2 * p(r0, x) - p(r0, x2)) + (p(r2, x0) + 2 * p(r2, x) + p(r2, x2));
            let magnitude = ((gx * gx + gy * gy) as f32).sqrt() * strength;
            let edge = if magnitude >= threshold as f32 { to_byte(magnitude) } else { 0 };
            *out = [edge, edge, edge, s.px[r1 + x][3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Soft diffusion

fn soft_diffusion(source: &RgbaImage, v: &Values) -> RgbaImage {
    let amount = v.f32("amount").clamp(0.0, 100.0) / 100.0;
    let radius = v.f32("radius").clamp(0.0, 30.0);
    let bloom = v.f32("highlight_bloom").clamp(0.0, 100.0) / 100.0;
    let softness = v.f32("contrast_softening").clamp(0.0, 100.0) / 100.0;
    let warmth = v.f32("warmth").clamp(0.0, 100.0) / 100.0;
    if amount <= 0.0001 {
        return source.clone();
    }
    let blurred = blurred_clamp(source, radius.max(0.1));
    let s = Src::new(source);
    let b = Src::new(&blurred);
    let post_contrast = 1.0 - softness * 0.28;
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let src = skia_px(s.at(x, y));
            let blur = skia_px(b.at(x, y));
            let (sr, sg, sb) = (src[0] as f32 / 255.0, src[1] as f32 / 255.0, src[2] as f32 / 255.0);
            let (br, bg, bb) = (blur[0] as f32 / 255.0, blur[1] as f32 / 255.0, blur[2] as f32 / 255.0);
            let blur_lum = luminance01(blur);
            let bloom_mask = 0.45 + bloom * blur_lum.powf(1.7) * 0.85;
            let diff_r = screen(sr, br * bloom_mask * (1.02 + warmth * 0.08));
            let diff_g = screen(sg, bg * bloom_mask * 0.96);
            let diff_b = screen(sb, bb * bloom_mask * (0.92 - warmth * 0.06));
            let mut r = apply_contrast(lerp(sr, diff_r, amount), post_contrast);
            let mut g = apply_contrast(lerp(sg, diff_g, amount), post_contrast);
            let mut bl = apply_contrast(lerp(sb, diff_b, amount), post_contrast);
            if warmth > 0.0001 {
                let warm_mask = warmth * blur_lum.powf(1.35) * 0.22;
                r = screen(r, warm_mask);
                g = screen(g, warm_mask * 0.55);
                bl = lerp(bl, (bl - warm_mask * 0.12).max(0.0), warm_mask);
            }
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(bl * 255.0), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Spin blur

fn spin_blur(source: &RgbaImage, v: &Values) -> RgbaImage {
    let angle = v.f32("angle").clamp(0.0, 180.0);
    let sample_count = v.int("samples").clamp(4, 64) as usize;
    if angle <= 0.001 {
        return source.clone();
    }
    let s = Src::new(source);
    let cx = v.f32("center_x").clamp(0.0, 100.0) / 100.0 * (s.w as f32 - 1.0);
    let cy = v.f32("center_y").clamp(0.0, 100.0) / 100.0 * (s.h as f32 - 1.0);
    let max_radians = angle * (std::f32::consts::PI / 180.0);
    let half = (sample_count as f32 - 1.0) * 0.5;
    let inv_half = if half <= 0.0001 { 1.0 } else { 1.0 / half };
    let taps: Vec<(f32, f32, f32)> = (0..sample_count)
        .map(|i| {
            let t = (i as f32 - half) * inv_half;
            let theta = t * max_radians;
            (theta.sin(), theta.cos(), 1.0 - t.abs() * 0.7)
        })
        .collect();
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            if dx * dx + dy * dy < 0.25 {
                *out = s.at(x, y);
                continue;
            }
            let mut sum = [0f32; 4];
            let mut sum_w = 0f32;
            for &(sin, cos, w) in &taps {
                let sample = s.bilinear(cx + (dx * cos - dy * sin), cy + (dx * sin + dy * cos));
                for c in 0..4 {
                    sum[c] += sample[c] as f32 * w;
                }
                sum_w += w;
            }
            let inv = 1.0 / sum_w.max(0.0001);
            *out = std::array::from_fn(|c| to_byte(sum[c] * inv));
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Stained glass

const SEED: i32 = 1337;

fn sg_hash(x: u32) -> u32 {
    let mut x = x;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

fn sg_hash01(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = x as u32;
    h = h.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263) as u32);
    h ^= seed;
    h = sg_hash(h);
    (h & 0xFF_FFFF) as f32 / 16_777_215.0
}

fn clamp_int_byte(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

fn boost_saturation(c: Px, amount: f32) -> Px {
    let (r, g, b) = (c[0] as f32, c[1] as f32, c[2] as f32);
    let gray = (r + g + b) / 3.0;
    let factor = 1.0 + amount;
    let f = |v: f32| clamp_int_byte(round_half_even(gray + (v - gray) * factor) as i32);
    [f(r), f(g), f(b), c[3]]
}

fn lerp_to_black(c: Px, alpha: f32) -> Px {
    let keep = 1.0 - alpha.clamp(0.0, 1.0);
    let f = |v: u8| clamp_int_byte(round_half_even(v as f32 * keep) as i32);
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

fn stained_glass(source: &RgbaImage, v: &Values) -> RgbaImage {
    let tile = v.int("tile_size").clamp(6, 120);
    let irregularity = v.f32("irregularity").clamp(0.0, 100.0) / 100.0;
    let lead_width = v.f32("lead_width").clamp(0.0, 12.0);
    let lead_opacity = v.f32("lead_opacity").clamp(0.0, 100.0) / 100.0;
    let color_boost = v.f32("color_boost").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let (right, bottom) = (w as i32 - 1, h as i32 - 1);
    let grid_w = (w as f32 / tile as f32).ceil() as usize + 2;
    let grid_h = (h as f32 / tile as f32).ceil() as usize + 2;
    let jitter = tile as f32 * 0.5 * irregularity;
    let base_seed = (SEED as u32).wrapping_mul(2_246_822_519);
    let mut grid = Vec::with_capacity(grid_w * grid_h);
    for gy in 0..grid_h as i32 {
        for gx in 0..grid_w as i32 {
            let base_x = ((gx - 1) as f32 + 0.5) * tile as f32;
            let base_y = ((gy - 1) as f32 + 0.5) * tile as f32;
            let ox = (sg_hash01(gx, gy, base_seed ^ 0x9E37_79B9) * 2.0 - 1.0) * jitter;
            let oy = (sg_hash01(gx, gy, base_seed ^ 0x85EB_CA6B) * 2.0 - 1.0) * jitter;
            let cx = (base_x + ox).clamp(0.0, right as f32);
            let cy = (base_y + oy).clamp(0.0, bottom as f32);
            let sx = (round_half_even(cx) as i32).clamp(0, right) as usize;
            let sy = (round_half_even(cy) as i32).clamp(0, bottom) as usize;
            let mut sampled = px_at(&s, sx, sy);
            if color_boost > 0.0 {
                sampled = boost_saturation(sampled, color_boost);
            }
            grid.push((cx, cy, sampled));
        }
    }
    par_rows(w, h, |y, row| {
        let gy = y / tile as usize + 1;
        for (x, out) in row.iter_mut().enumerate() {
            let gx = x / tile as usize + 1;
            let mut nearest = f32::MAX;
            let mut second = f32::MAX;
            let mut color = px_at(&s, x, y);
            for ny in gy - 1..=gy + 1 {
                for nx in gx - 1..=gx + 1 {
                    let (cx, cy, c) = grid[ny * grid_w + nx];
                    let dx = x as f32 - cx;
                    let dy = y as f32 - cy;
                    let d2 = dx * dx + dy * dy;
                    if d2 < nearest {
                        second = nearest;
                        nearest = d2;
                        color = c;
                    } else if d2 < second {
                        second = d2;
                    }
                }
            }
            if lead_width > 0.0 && second < f32::MAX {
                let edge = (second.sqrt() - nearest.sqrt()) * 0.5;
                if edge < lead_width {
                    color = lerp_to_black(color, lead_opacity * (1.0 - edge / lead_width));
                }
            }
            *out = color;
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Stained glass border

const JEWEL_HUES: [f32; 9] = [0.0, 30.0, 60.0, 120.0, 180.0, 210.0, 270.0, 300.0, 340.0];

const LEAD: Px = [14, 10, 8, 255];

fn stained_glass_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let border = v.int("border_size").clamp(20, 300);
    let panel_w = v.f32("panel_width").clamp(10.0, 120.0);
    let lead_t = v.f32("lead_thickness").clamp(1.0, 12.0);
    let brightness = v.f32("glass_brightness").clamp(30.0, 100.0);
    let glow = v.bool("glow");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    let (b, nwf, nhf) = (border as f32, nw as f32, nh as f32);
    canvas.fill_rect(0.0, 0.0, nwf, b, LEAD, false);
    canvas.fill_rect(0.0, nhf - b, nwf, nhf, LEAD, false);
    canvas.fill_rect(0.0, b, b, b + sh as f32, LEAD, false);
    canvas.fill_rect(nwf - b, b, nwf, b + sh as f32, LEAD, false);
    let sides = [
        (0, 0, nw, border, true, 0x1A),
        (0, nh - border, nw, border, true, 0x2B),
        (0, border, border, sh, false, 0x3C),
        (nw - border, border, border, sh, false, 0x4D),
    ];
    for (rx, ry, rw, rh, horizontal, seed) in sides {
        let (rx, ry, rw, rh) = (rx as f32, ry as f32, rw as f32, rh as f32);
        // `ClipRect` of whole pixels: a rectangle clip.
        let mut clip = SkPath::new();
        clip.add_rect(rx, ry, rx + rw, ry + rh, 0);
        canvas.save();
        canvas.clip_path(&clip, FillRule::Winding);
        draw_glass_panels(&mut canvas, rx, ry, rw, rh, horizontal, panel_w, lead_t, brightness, seed, glow);
        canvas.restore();
    }
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    if v.bool("inner_line") {
        canvas_frame_rect_aliased(&mut canvas, b, b, b + sw as f32, b + sh as f32, lead_t * 1.5, LEAD);
    }
    from_canvas(&canvas)
}

#[allow(clippy::too_many_arguments)]
fn draw_glass_panels(canvas: &mut sharex_render::sk_canvas::Canvas, rx: f32, ry: f32, rw: f32, rh: f32, horizontal: bool, panel_w: f32, lead_t: f32, brightness: f32, seed: i32, glow: bool) {
    let primary = if horizontal { rw } else { rh };
    let cross = if horizontal { rh } else { rw };
    let rows = (cross / panel_w).max(1.0);
    let panel_h = cross / rows;
    let mut index: i32 = 0;
    let mut cr = 0f32;
    while cr < rows {
        let cross_start = cr * panel_h;
        let cross_end = cross_start + panel_h;
        let mut along = 0f32;
        while along < primary {
            let wid_var = hash01(index, seed, seed ^ 0x7F);
            let len = panel_w * (0.65 + wid_var * 0.75);
            let end = (along + len).min(primary);
            let hue_hash = hash01(index ^ index.wrapping_mul(7), seed ^ 0x33, seed);
            let hue = JEWEL_HUES[((hue_hash * JEWEL_HUES.len() as f32) as i32 % JEWEL_HUES.len() as i32) as usize];
            let saturation = 70.0 + hash01(index, seed ^ 0x55, seed) * 30.0;
            let half = lead_t * 0.5;
            let (x1, y1, x2, y2) = if horizontal {
                (rx + along + half, ry + cross_start + half, rx + end - half, ry + cross_end - half)
            } else {
                (rx + cross_start + half, ry + along + half, rx + cross_end - half, ry + end - half)
            };
            if x2 > x1 + 1.0 && y2 > y1 + 1.0 {
                draw_glass_panel(canvas, x1, y1, x2, y2, from_hsv(hue, saturation, brightness, 255), lead_t, glow);
            }
            along = end;
            index = index.wrapping_add(1);
        }
        cr += 1.0;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glass_panel(canvas: &mut sharex_render::sk_canvas::Canvas, x1: f32, y1: f32, x2: f32, y2: f32, base: Px, lead_t: f32, glow: bool) {
    let (w, h) = (x2 - x1, y2 - y1);
    if w < 1.0 || h < 1.0 {
        return;
    }
    if glow {
        canvas_blurred_rect(canvas, x1, y1, x1 + w, y1 + h, lead_t * 1.8, with_alpha(base, 60));
    }
    let light = with_alpha(lighten_by(base, 0.25), 245);
    let dark = with_alpha(darken_by(base, 0.15), 235);
    if let Some(shader) = SkShader::linear((x1, y1), (x2, y2), &[light, dark], None, TileMode::Clamp) {
        canvas.fill_rect_shader(x1, y1, x1 + w, y1 + h, &shader, SkBlend::SrcOver, true);
    }
    let center = (x1 + w * 0.2, y1 + h * 0.2);
    if let Some(shader) = SkShader::radial(center, w.min(h) * 0.4, &[[255, 255, 255, 90], SK_TRANSPARENT], None, TileMode::Clamp) {
        canvas.fill_rect_shader(x1, y1, x1 + w, y1 + h, &shader, SkBlend::SrcOver, true);
    }
}

fn lighten_by(c: Px, amount: f32) -> Px {
    let a = (amount * 255.0) as i32;
    [(c[0] as i32 + a).min(255) as u8, (c[1] as i32 + a).min(255) as u8, (c[2] as i32 + a).min(255) as u8, c[3]]
}

fn darken_by(c: Px, amount: f32) -> Px {
    let a = (amount * 255.0) as i32;
    [(c[0] as i32 - a).max(0) as u8, (c[1] as i32 - a).max(0) as u8, (c[2] as i32 - a).max(0) as u8, c[3]]
}

// ---------------------------------------------------------------------------------------------------------------------
// Star filter

fn star_filter(source: &RgbaImage, v: &Values) -> RgbaImage {
    let threshold = v.f32("threshold").clamp(0.0, 100.0) / 100.0;
    let length = v.f32("length").clamp(4.0, 80.0);
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    let warmth = v.f32("warmth").clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0001 {
        return source.clone();
    }
    let sample_count = (round_half_even(length / 4.0) as i32).clamp(3, 18);
    let step = (length / sample_count as f32).max(1.0);
    let base = v.f32("rotation") * (std::f32::consts::PI / 180.0);
    let pi = std::f32::consts::PI;
    let angles = [base, base + pi * 0.5, base + pi * 0.25, base + pi * 0.75];
    let weights = [1.0f32, 1.0, 0.68, 0.68];
    let dirs: Vec<(f32, f32)> = angles.iter().map(|a| (a.cos(), a.sin())).collect();
    let s = Src::new(source);
    let range = (1.0 - threshold).max(0.0001);
    // Luminance is linear in the channels, so sampling a luminance map bilinearly gives what the C# gets from the
    // luminance of a bilinear sample (to its byte rounding), at a quarter of the work: 4K went from 2.5 s to well
    // under one (measured).
    let lum: Vec<f32> = s.px.iter().map(|&c| luminance01(skia_px(c))).collect();
    let (w, h) = (s.w, s.h);
    let sample = |x: f32, y: f32| -> f32 {
        let x = x.clamp(0.0, (w - 1) as f32);
        let y = y.clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let top = lerp(lum[y0 * w + x0], lum[y0 * w + x1], tx);
        let bottom = lerp(lum[y1 * w + x0], lum[y1 * w + x1], tx);
        lerp(top, bottom, ty)
    };
    let taps: Vec<(f32, f32, f32)> = dirs
        .iter()
        .enumerate()
        .flat_map(|(d, &(dx, dy))| {
            (1..=sample_count).map(move |i| {
                let falloff = 1.0 - i as f32 / (sample_count + 1) as f32;
                let offset = i as f32 * step;
                (dx * offset, dy * offset, falloff * weights[d])
            })
        })
        .collect();
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let (fx, fy) = (x as f32, y as f32);
            let mut streak = 0f32;
            for &(ox, oy, weight) in &taps {
                let lum_a = (sample(fx + ox, fy + oy) - threshold).max(0.0) / range;
                let lum_b = (sample(fx - ox, fy - oy) - threshold).max(0.0) / range;
                streak += (lum_a * lum_a + lum_b * lum_b) * weight;
            }
            let star = strength * (streak / (sample_count as f32 * 3.6));
            let src = skia_px(s.at(x, y));
            let r = screen(src[0] as f32 / 255.0, star * (0.90 + warmth * 0.18));
            let g = screen(src[1] as f32 / 255.0, star * (0.74 + warmth * 0.08));
            let b = screen(src[2] as f32 / 255.0, star * (0.52 - warmth * 0.16));
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Starfield border

const STAR_SEED: i32 = 4207;

fn starfield_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let border = v.int("border_size").clamp(12, 300);
    let star_dens = v.f32("star_density").clamp(10.0, 100.0) / 100.0;
    let nebula_str = v.f32("nebula_intensity").clamp(0.0, 100.0) / 100.0;
    let bg = v.color("bg_color");
    let neb = v.color("nebula_color");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let scale = 0.012f32;
    let base = [bg[0] as f32 / 255.0, bg[1] as f32 / 255.0, bg[2] as f32 / 255.0];
    let tint = [neb[0] as f32 / 255.0, neb[1] as f32 / 255.0, neb[2] as f32 / 255.0];
    let star_threshold = 1.0 - star_dens * 0.015;
    let bands = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let vertical_band = y < border || y >= border + sh;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            if !vertical_band && x >= border && x < border + sw {
                continue;
            }
            let (fx, fy) = (x as f32, y as f32);
            let neb1 = fractal_noise(fx * scale, fy * scale, 4, 2.0, 0.5, STAR_SEED);
            let neb2 = fractal_noise(fx * scale * 0.7 + 300.0, fy * scale * 0.7 + 500.0, 3, 2.0, 0.5, STAR_SEED ^ 0x33);
            let mask = clamp01((neb1 + 0.3) * 0.7) * nebula_str;
            let mask2 = clamp01((neb2 + 0.2) * 0.5) * nebula_str * 0.5;
            let mut r = base[0] + tint[0] * mask + 0.1 * mask2;
            let mut g = base[1] + tint[1] * mask + 0.15 * mask2;
            let mut b = base[2] + tint[2] * mask + 0.25 * mask2;
            let star_hash = hash01(x, y, STAR_SEED ^ 0xAA);
            if star_hash > star_threshold {
                let mut bright = (star_hash - star_threshold) / (1.0 - star_threshold);
                bright *= bright;
                let hue_shift = hash01(x ^ 0x55, y ^ 0x33, STAR_SEED ^ 0xBB);
                r += bright * (0.7 + hue_shift * 0.3);
                g += bright * (0.7 + (1.0 - hue_shift) * 0.3);
                b += bright * 0.9;
            }
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), 255];
        }
    });
    // `new SKBitmap(w, h, source.ColorType, source.AlphaType) { Pixels = ... }`: opaque or transparent pixels, which
    // premultiplying leaves as they are.
    let mut canvas = new_canvas(nw as u32, nh as u32);
    canvas.pixels_mut().copy_from_slice(&skia_pixels(&bands));
    if v.bool("bright_stars") {
        let count = ((nw + nh) as f32 * 0.15 * star_dens) as i32;
        for i in 0..count {
            let sx = hash01(i, 0, STAR_SEED ^ 0xDE) * nw as f32;
            let sy = hash01(0, i, STAR_SEED ^ 0xEF) * nh as f32;
            let in_border = sx < border as f32 || sx >= (border + sw) as f32 || sy < border as f32 || sy >= (border + sh) as f32;
            if !in_border {
                continue;
            }
            let brightness = hash01(i, i, STAR_SEED ^ 0xF1);
            let size = 0.8 + brightness * 2.5;
            let temp = hash01(i ^ 0x77, i ^ 0x99, STAR_SEED ^ 0xF2);
            let sr = to_byte(200.0 + 55.0 * brightness);
            let sg = to_byte(190.0 + 55.0 * brightness * (0.9 + temp * 0.1));
            let sb = to_byte(180.0 + 75.0 * brightness * (0.5 + temp * 0.5));
            let alpha = to_byte(160.0 + 95.0 * brightness);
            let circle = |r: f32| {
                let mut p = sharex_render::sk_path::SkPath::new();
                p.add_circle(sx, sy, r);
                p
            };
            canvas_blurred_fill(&mut canvas, &circle(size * 2.5), 3.0, [sr, sg, sb, alpha / 2]);
            canvas.fill_path(&circle(size), FillRule::Winding, [sr, sg, sb, alpha], true);
        }
    }
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Stripe overlay

fn stripe_overlay(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let alpha = (v.f32("opacity") / 100.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return source.clone();
    }
    let stripe = v.int("width");
    let period = (stripe + v.int("gap")).max(4);
    let (w, h) = (source.width() as f32, source.height() as f32);
    let mut canvas = canvas_from_image(source);
    let c = v.color("color");
    let c = with_alpha(c, (c[3] as f32 * alpha) as u8);
    let diagonal = diagonal_of(source);
    let count = (diagonal / period as f32) as i32 + 2;
    // `SKCanvas.RotateDegrees(angle, px, py)`: nothing for a whole turn, else SkiaSharp's `Translate(px, py)`,
    // `RotateDegrees(angle)` (sine and cosine snapped to 0 near it) and `Translate(-px, -py)`, the last folded into
    // the matrix by `SkMatrix::preTranslate`. A rectangle drawn under a rotation is a path mapped to the device.
    let angle = v.int("angle");
    let (px, py) = (w / 2.0, h / 2.0);
    let transform = if angle % 360 == 0 {
        Transform::identity()
    } else {
        let rad = angle as f32 * (PI / 180.0);
        let snap = |x: f32| if x.abs() <= 1.0 / 65536.0 { 0.0 } else { x };
        let (sin, cos) = (snap(rad.sin()), snap(rad.cos()));
        let tx = px + (cos * -px + -sin * -py);
        let ty = py + (sin * -px + cos * -py);
        Transform::from_row(cos, sin, -sin, cos, tx, ty)
    };
    let start_x = -diagonal / 2.0 + w / 2.0;
    let start_y = -diagonal / 2.0 + h / 2.0;
    for i in 0..count {
        let x = start_x + (i * period) as f32;
        let mut r = SkPath::new();
        r.add_rect(x, start_y, x + stripe as f32, start_y + diagonal * 2.0, 0);
        canvas.fill_path(&r.transformed(transform), FillRule::Winding, c, true);
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Surface blur

fn surface_blur(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.int("radius").clamp(1, 8);
    let threshold_sum = v.int("threshold").clamp(1, 100) * 3;
    let weight_scale = 0.65 / threshold_sum.max(1) as f32;
    let s = Src::new(source);
    let px: Vec<Px> = s.px.iter().map(|&c| skia_px(c)).collect();
    let (w, h) = (s.w as i32, s.h as i32);
    let mut offsets = Vec::new();
    for ky in -radius..=radius {
        for kx in -radius..=radius {
            if kx != 0 || ky != 0 {
                offsets.push((kx, ky));
            }
        }
    }
    par_rows(s.w, s.h, |y, row| {
        let y = y as i32;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            let center = px[(y * w + x) as usize];
            let mut sum = [center[0] as f32, center[1] as f32, center[2] as f32, center[3] as f32];
            let mut sum_w = 1f32;
            for &(kx, ky) in &offsets {
                let sx = (x + kx).clamp(0, w - 1);
                let sy = (y + ky).clamp(0, h - 1);
                let c = px[(sy * w + sx) as usize];
                let delta = (c[0] as i32 - center[0] as i32).abs() + (c[1] as i32 - center[1] as i32).abs() + (c[2] as i32 - center[2] as i32).abs();
                if delta > threshold_sum {
                    continue;
                }
                let wt = 1.0 - delta as f32 * weight_scale;
                for i in 0..4 {
                    sum[i] += c[i] as f32 * wt;
                }
                sum_w += wt;
            }
            let inv = 1.0 / sum_w.max(0.0001);
            *out = std::array::from_fn(|i| to_byte(sum[i] * inv));
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Thermal vision

fn thermal_vision(source: &RgbaImage, v: &Values) -> RgbaImage {
    let levels = v.int("levels").clamp(3, 16);
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    let glow = v.f32("glow").clamp(0.0, 100.0) / 100.0;
    let blend = v.f32("blend").clamp(0.0, 100.0) / 100.0;
    let invert = v.bool("invert");
    map_pixels(source, |c| {
        let src = skia_px(c);
        let mut lum = luminance(src) / 255.0;
        lum = ((lum - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        if invert {
            lum = 1.0 - lum;
        }
        let q = round_half_even(lum * (levels - 1) as f32) / ((levels - 1) as f32).max(1.0);
        let t = thermal_gradient(q);
        let boost = glow * q.powf(2.2);
        let tr = t[0] as f32 + t[0] as f32 * boost * 0.20;
        let tg = t[1] as f32 + t[1] as f32 * boost * 0.25;
        let tb = t[2] as f32 + t[2] as f32 * boost * 0.35;
        [to_byte(lerp(src[0] as f32, tr, blend)), to_byte(lerp(src[1] as f32, tg, blend)), to_byte(lerp(src[2] as f32, tb, blend)), src[3]]
    })
}

fn thermal_gradient(t: f32) -> Px {
    let t = t.clamp(0.0, 1.0);
    let l = |a: [u8; 3], b: [u8; 3], t: f32| -> Px {
        [to_byte(lerp(a[0] as f32, b[0] as f32, t)), to_byte(lerp(a[1] as f32, b[1] as f32, t)), to_byte(lerp(a[2] as f32, b[2] as f32, t)), 255]
    };
    if t <= 0.20 {
        l([0, 0, 52], [0, 34, 170], t / 0.20)
    } else if t <= 0.40 {
        l([0, 34, 170], [0, 160, 255], (t - 0.20) / 0.20)
    } else if t <= 0.60 {
        l([0, 160, 255], [0, 255, 210], (t - 0.40) / 0.20)
    } else if t <= 0.76 {
        l([0, 255, 210], [255, 255, 0], (t - 0.60) / 0.16)
    } else if t <= 0.90 {
        l([255, 255, 0], [255, 80, 0], (t - 0.76) / 0.14)
    } else {
        l([255, 80, 0], [255, 255, 255], (t - 0.90) / 0.10)
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Tilt-shift

fn tilt_shift(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radial = v.choice("mode") == 1;
    let blur_radius = v.f32("blur_radius").clamp(0.0, 30.0);
    let focus_size = v.f32("focus_size").clamp(5.0, 90.0) / 100.0;
    let focus_x = v.f32("focus_position_x").clamp(0.0, 100.0) / 100.0;
    let focus_y = v.f32("focus_position_y").clamp(0.0, 100.0) / 100.0;
    let falloff = v.f32("falloff").clamp(1.0, 60.0) / 100.0;
    let saturation = v.f32("saturation_boost").clamp(0.0, 100.0) / 100.0;
    let blurred = if blur_radius > 0.01 { blur(source, blur_radius, blur_radius) } else { source.clone() };
    let s = Src::new(source);
    let b = Src::new(&blurred);
    let (w, h) = (s.w as f32, s.h as f32);
    let cx = focus_x * (w - 1.0);
    let cy = focus_y * (h - 1.0);
    let min_dim = w.min(h);
    let half_linear = h * focus_size * 0.5;
    let radius_radial = min_dim * focus_size * 0.5;
    let falloff_linear = (h * falloff).max(1.0);
    let falloff_radial = (min_dim * falloff).max(1.0);
    par_rows(s.w, s.h, |y, row| {
        let fy = y as f32;
        for (x, out) in row.iter_mut().enumerate() {
            let mask = if radial {
                let (dx, dy) = (x as f32 - cx, fy - cy);
                smooth_step(radius_radial, radius_radial + falloff_radial, (dx * dx + dy * dy).sqrt())
            } else {
                smooth_step(half_linear, half_linear + falloff_linear, (fy - cy).abs())
            };
            let src = px_at(&s, x, y);
            let bc = px_at(&b, x, y);
            let mut r = lerp(src[0] as f32, bc[0] as f32, mask);
            let mut g = lerp(src[1] as f32, bc[1] as f32, mask);
            let mut bl = lerp(src[2] as f32, bc[2] as f32, mask);
            let amount = saturation * (1.0 - mask * 0.7);
            if amount > 0.0 {
                let gray = (r + g + bl) / 3.0;
                let factor = 1.0 + amount;
                r = gray + (r - gray) * factor;
                g = gray + (g - gray) * factor;
                bl = gray + (bl - gray) * factor;
            }
            *out = [to_byte(r), to_byte(g), to_byte(bl), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Torn edge

fn torn_edge(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (depth, range) = (v.int("depth"), v.int("range"));
    let (top, right, bottom, left) = (v.bool("top"), v.bool("right"), v.bool("bottom"), v.bool("left"));
    if depth < 1 || range < 1 || (!top && !right && !bottom && !left) {
        return source.clone();
    }
    let (w, h) = (source.width() as i32, source.height() as i32);
    let h_count = w / range;
    let v_count = h / range;
    if h_count < 2 && v_count < 2 {
        return source.clone();
    }
    let mut rand = DotNetRandom::shared();
    let mut points: Vec<(f32, f32)> = Vec::new();
    let (has_top, has_right) = (top && h_count > 1, right && v_count > 1);
    let (has_bottom, has_left) = (bottom && h_count > 1, left && v_count > 1);
    if has_top {
        let start = if has_left { depth } else { 0 };
        let end = if has_right { w - depth } else { w };
        let mut x = start;
        while x < end {
            points.push((x as f32, rand.next_range(0, depth + 1) as f32));
            x += range;
        }
    } else {
        points.push((0.0, 0.0));
        points.push((w as f32, 0.0));
    }
    if has_right {
        let start = if has_top { depth } else { 0 };
        let end = if has_bottom { h - depth } else { h };
        let mut y = start;
        while y < end {
            points.push(((w - depth + rand.next_range(0, depth + 1)) as f32, y as f32));
            y += range;
        }
    } else {
        points.push((w as f32, 0.0));
        points.push((w as f32, h as f32));
    }
    if has_bottom {
        let start = if has_right { w - depth } else { w };
        let end = if has_left { depth } else { 0 };
        let mut x = start;
        while x >= end {
            points.push((x as f32, (h - depth + rand.next_range(0, depth + 1)) as f32));
            x -= range;
        }
    } else {
        points.push((w as f32, h as f32));
        points.push((0.0, h as f32));
    }
    if has_left {
        let start = if has_bottom { h - depth } else { h };
        let end = if has_top { depth } else { 0 };
        let mut y = start;
        while y >= end {
            points.push((rand.next_range(0, depth + 1) as f32, y as f32));
            y -= range;
        }
    } else {
        points.push((0.0, h as f32));
        points.push((0.0, 0.0));
    }
    let mut pts: Vec<(f32, f32)> = Vec::with_capacity(points.len());
    for p in points {
        if pts.last() != Some(&p) {
            pts.push(p);
        }
    }
    if pts.len() > 1 && pts.last() == pts.first() {
        pts.pop();
    }
    let mut canvas = Pixmap::new(w as u32, h as u32).expect("non-empty size");
    if pts.len() > 2 {
        let mut pb = PathBuilder::new();
        if v.bool("curved") {
            let (last, first) = (pts[pts.len() - 1], pts[0]);
            pb.move_to((last.0 + first.0) / 2.0, (last.1 + first.1) / 2.0);
            for i in 0..pts.len() {
                let cur = pts[i];
                let next = pts[(i + 1) % pts.len()];
                pb.quad_to(cur.0, cur.1, (cur.0 + next.0) / 2.0, (cur.1 + next.1) / 2.0);
            }
        } else {
            pb.move_to(pts[0].0, pts[0].1);
            for p in &pts[1..] {
                pb.line_to(p.0, p.1);
            }
        }
        pb.close();
        if let Some(path) = pb.finish() {
            let src = to_pixmap(source);
            let shader = Pattern::new(src.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, 1.0, Transform::identity());
            let paint = Paint { shader, anti_alias: true, ..Default::default() };
            canvas.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Triangle pixelate

fn triangle_pixelate(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size").max(8);
    let s = Src::new(source);
    let (w, h) = (s.w as i32, s.h as i32);
    let mut canvas = Pixmap::new(w as u32, h as u32).expect("non-empty size");
    let sizef = size as f32;
    let half = sizef / 2.0;
    let mut row = 0i32;
    while (row as f32) * half < (h + size) as f32 {
        let mut col = 0i32;
        while col * size < w + size {
            let x = (col * size) as f32;
            let y = row as f32 * half;
            let (p1, p2, p3) = if (row + col) % 2 == 0 {
                (Point::from_xy(x, y), Point::from_xy(x + sizef, y), Point::from_xy(x + sizef / 2.0, y + half))
            } else {
                (Point::from_xy(x, y + half), Point::from_xy(x + sizef, y + half), Point::from_xy(x + sizef / 2.0, y))
            };
            let cx = (p1.x + p2.x + p3.x) / 3.0;
            let cy = (p1.y + p2.y + p3.y) / 3.0;
            let sx = (cx as i32).clamp(0, w - 1);
            let sy = (cy as i32).clamp(0, h - 1);
            let mut p = paint(px_at(&s, sx as usize, sy as usize));
            p.anti_alias = false;
            let mut pb = PathBuilder::new();
            pb.move_to(p1.x, p1.y);
            pb.line_to(p2.x, p2.y);
            pb.line_to(p3.x, p3.y);
            pb.close();
            if let Some(path) = pb.finish() {
                canvas.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
            }
            col += 1;
        }
        row += 1;
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// TV static

fn tv_static(source: &RgbaImage, v: &Values) -> RgbaImage {
    let blend = (v.f32("amount") / 100.0).clamp(0.0, 1.0);
    if blend <= 0.0 {
        return source.clone();
    }
    let mut rng = DotNetRandom::new(42);
    let px: Vec<Px> = Src::new(source)
        .px
        .iter()
        .map(|&c| {
            let noise = rng.next_max(256) as u8 as f32;
            let c = skia_px(c);
            let f = |v: u8| (v as f32 + (noise - v as f32) * blend) as u8;
            [f(c[0]), f(c[1]), f(c[2]), c[3]]
        })
        .collect();
    from_pixels(source.width(), source.height(), px)
}

// ---------------------------------------------------------------------------------------------------------------------
// Unsharp mask

fn unsharp_mask(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.f32("radius").clamp(1.0, 100.0);
    let amount = v.f32("amount").clamp(0.0, 500.0) / 100.0;
    let threshold = v.int("threshold").clamp(0, 255);
    if amount <= 0.0 {
        return source.clone();
    }
    let blurred = blur(source, radius / 3.0, radius / 3.0);
    let b = Src::new(&blurred);
    let s = Src::new(source);
    let sharpen = |o: u8, bl: u8| -> u8 {
        let diff = o as i32 - bl as i32;
        if diff.abs() < threshold {
            return o;
        }
        to_byte(o as f32 + diff as f32 * amount)
    };
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let o = px_at(&s, x, y);
            let bl = px_at(&b, x, y);
            *out = [sharpen(o[0], bl[0]), sharpen(o[1], bl[1]), sharpen(o[2], bl[2]), o[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// VHS tape damage

fn vhs_tape_damage(source: &RgbaImage, v: &Values) -> RgbaImage {
    let distortion = v.f32("distortion").clamp(0.0, 100.0) / 100.0;
    let noise = v.f32("noise").clamp(0.0, 100.0) / 100.0;
    let color_bleed = v.f32("color_bleed").clamp(0.0, 100.0) / 100.0;
    let tracking = v.f32("tracking").clamp(0.0, 100.0) / 100.0;
    let scanlines = v.f32("scanlines").clamp(0.0, 100.0) / 100.0;
    if distortion <= 0.0001 && noise <= 0.0001 && color_bleed <= 0.0001 && tracking <= 0.0001 && scanlines <= 0.0001 {
        return source.clone();
    }
    let s = Src::new(source);
    par_rows(s.w, s.h, |y, row| {
        let yi = y as i32;
        let fy = y as f32;
        let row_noise = hash01(yi, 0, 1703) * 2.0 - 1.0;
        let shift = ((fy * 0.085 + 0.7).sin() * 0.55 + (fy * 0.024 - 1.6).cos() * 0.45 + row_noise * 0.65) * distortion * 10.0;
        let dropout = if hash01(yi / 3, 4, 4201) > 0.987 { 0.35 + tracking * 0.45 } else { 0.0 };
        let tracking_wave = (fy * 0.022 + 1.1).sin().max(0.0).powf(10.0) * tracking;
        let scan_mask = 1.0 - scanlines * 0.18 * (0.5 + 0.5 * (fy * std::f32::consts::PI).sin());
        for (x, out) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let bleed = 0.5 + color_bleed * 4.5;
            let sx = x as f32 + shift;
            let rs = s.bilinear(sx + bleed, fy);
            let gs = s.bilinear(sx, fy);
            let bs = s.bilinear(sx - bleed, fy);
            let (mut r, mut g, mut b, a) = (rs[0] as f32, gs[1] as f32, bs[2] as f32, gs[3] as f32);
            let line_noise = (hash01(xi, yi, 6113) * 2.0 - 1.0) * noise * 28.0;
            r += line_noise * 1.05;
            g += line_noise;
            b += line_noise * 0.95;
            if tracking_wave > 0.0001 {
                let lift = tracking_wave * 42.0;
                r = lerp(r, 255.0, tracking_wave * 0.18);
                g += lift * 0.22;
                b += lift * 0.30;
            }
            if dropout > 0.0001 && hash01(xi / 4, yi, 7001) > 0.35 {
                r *= 1.0 - dropout;
                g *= 1.0 - dropout * 0.95;
                b *= 1.0 - dropout * 0.90;
            }
            *out = [to_byte(r * scan_mask), to_byte(g * scan_mask), to_byte(b * scan_mask), to_byte(a)];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Vignette

fn vignette(source: &RgbaImage, v: &Values) -> RgbaImage {
    let strength = v.f32("strength").clamp(0.0, 1.0);
    let radius = v.f32("radius").clamp(0.05, 0.999);
    if strength <= 0.0 {
        return source.clone();
    }
    let s = Src::new(source);
    let cx = (s.w as f32 - 1.0) * 0.5;
    let cy = (s.h as f32 - 1.0) * 0.5;
    let inv_cx = if cx > 0.0 { 1.0 / cx } else { 1.0 };
    let inv_cy = if cy > 0.0 { 1.0 / cy } else { 1.0 };
    par_rows(s.w, s.h, |y, row| {
        let dy = (y as f32 - cy) * inv_cy;
        for (x, out) in row.iter_mut().enumerate() {
            let dx = (x as f32 - cx) * inv_cx;
            let d = (dx * dx + dy * dy).sqrt() * INV_SQRT2;
            let t = ((d - radius) / (1.0 - radius)).clamp(0.0, 1.0);
            let factor = 1.0 - strength * (t * t * (3.0 - 2.0 * t));
            let c = px_at(&s, x, y);
            *out = [to_byte(c[0] as f32 * factor), to_byte(c[1] as f32 * factor), to_byte(c[2] as f32 * factor), c[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Vintage print damage

const PRINT_SEED: i32 = 1947;

fn vintage_print_damage(source: &RgbaImage, v: &Values) -> RgbaImage {
    let sepia = v.f32("sepia_amount").clamp(0.0, 100.0) / 100.0;
    let fade = v.f32("fade_amount").clamp(0.0, 100.0) / 100.0;
    let grain = v.f32("grain_amount").clamp(0.0, 100.0) / 100.0;
    let scratches = v.f32("scratch_amount").clamp(0.0, 100.0) / 100.0;
    let dust = v.f32("dust_amount").clamp(0.0, 100.0) / 100.0;
    if sepia <= 0.0 && fade <= 0.0 && grain <= 0.0 && scratches <= 0.0 && dust <= 0.0 {
        return source.clone();
    }
    let s = Src::new(source);
    let cx = (s.w as f32 - 1.0) * 0.5;
    let cy = (s.h as f32 - 1.0) * 0.5;
    let inv_cx = if cx > 0.0 { 1.0 / cx } else { 1.0 };
    let inv_cy = if cy > 0.0 { 1.0 / cy } else { 1.0 };
    let dust_cell = (26.0 - dust * 18.0).max(8.0);
    let seed = PRINT_SEED;
    par_rows(s.w, s.h, |y, row| {
        let yi = y as i32;
        let fy = y as f32;
        let dy_norm = (fy - cy) * inv_cy;
        for (x, out) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let fx = x as f32;
            let src = px_at(&s, x, y);
            let (mut r, mut g, mut b) = (src[0] as f32 / 255.0, src[1] as f32 / 255.0, src[2] as f32 / 255.0);
            let sr = r * 0.393 + g * 0.769 + b * 0.189;
            let sg = r * 0.349 + g * 0.686 + b * 0.168;
            let sb = r * 0.272 + g * 0.534 + b * 0.131;
            r = lerp(r, sr, sepia);
            g = lerp(g, sg, sepia);
            b = lerp(b, sb, sepia);
            let contrast = 1.0 - fade * 0.35;
            let lift = fade * 0.045;
            r = (r - 0.5) * contrast + 0.5 + lift;
            g = (g - 0.5) * contrast + 0.5 + lift;
            b = (b - 0.5) * contrast + 0.5 + lift;
            let paper = 0.08 + fade * 0.10;
            r = lerp(r, 0.93, paper);
            g = lerp(g, 0.86, paper);
            b = lerp(b, 0.74, paper);
            if grain > 0.0 {
                let amp = grain * 0.12;
                r += (hash01(xi, yi, seed) * 2.0 - 1.0) * amp;
                g += (hash01(xi, yi, seed ^ 193) * 2.0 - 1.0) * amp;
                b += (hash01(xi, yi, seed ^ 761) * 2.0 - 1.0) * amp;
            }
            if scratches > 0.0 {
                let column = xi / 2;
                let chance = hash01(column, 0, seed ^ 71);
                if chance > 0.985 - scratches * 0.12 {
                    let center = column as f32 * 2.0
                        + (hash01(column, 1, seed ^ 97) - 0.5) * 2.0
                        + (fy * 0.03 + chance * 12.0).sin() * (0.5 + scratches * 2.0);
                    let width_px = 0.5 + hash01(column, 2, seed ^ 131) * 1.8;
                    let distance = (fx - center).abs() / width_px.max(0.001);
                    let intensity = (1.0 - smooth_step(0.1, 1.0, distance)) * scratches;
                    if hash01(column, 3, seed ^ 173) > 0.55 {
                        r += intensity * 0.25;
                        g += intensity * 0.23;
                        b += intensity * 0.20;
                    } else {
                        r -= intensity * 0.22;
                        g -= intensity * 0.22;
                        b -= intensity * 0.22;
                    }
                }
            }
            if dust > 0.0 {
                let cell_x = (fx / dust_cell) as i32;
                let cell_y = (fy / dust_cell) as i32;
                let chance = hash01(cell_x, cell_y, seed ^ 521);
                if chance > 0.988 - dust * 0.23 {
                    let spot_x = (cell_x as f32 + hash01(cell_x, cell_y, seed ^ 577)) * dust_cell;
                    let spot_y = (cell_y as f32 + hash01(cell_x, cell_y, seed ^ 653)) * dust_cell;
                    let radius = dust_cell * (0.10 + 0.24 * hash01(cell_x, cell_y, seed ^ 997));
                    let (dx, dy) = (fx - spot_x, fy - spot_y);
                    let radial = (dx * dx + dy * dy).sqrt() / radius.max(0.001);
                    let strength = (1.0 - smooth_step(0.15, 1.0, radial)) * dust;
                    if hash01(cell_x, cell_y, seed ^ 733) > 0.60 {
                        r += strength * 0.18;
                        g += strength * 0.16;
                        b += strength * 0.14;
                    } else {
                        r -= strength * 0.20;
                        g -= strength * 0.19;
                        b -= strength * 0.18;
                    }
                }
            }
            let dx_norm = (fx - cx) * inv_cx;
            let d = (dx_norm * dx_norm + dy_norm * dy_norm).sqrt() * INV_SQRT2;
            let burn = smooth_step(0.62, 1.0, d) * (0.10 + fade * 0.32 + scratches * 0.18);
            r *= 1.0 - burn;
            g *= 1.0 - burn;
            b *= 1.0 - burn;
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Voronoi Mosaic

fn voronoi_mosaic(source: &RgbaImage, v: &Values) -> RgbaImage {
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let cell_count = v.int("cell_count").clamp(2, 5000) as usize;
    let mut seeds = Vec::with_capacity(cell_count);
    let mut state = 42i32;
    for _ in 0..cell_count {
        state = xorshift(state);
        let x = (state & 0x7FFF_FFFF) as f32 / i32::MAX as f32 * w as f32;
        state = xorshift(state);
        let y = (state & 0x7FFF_FFFF) as f32 / i32::MAX as f32 * h as f32;
        seeds.push((x, y));
    }
    let cell_size = ((w * h) as f32 / cell_count as f32).sqrt() * 2.0;
    let cols = ((w as f32 / cell_size).ceil() as i32).max(1);
    let rows = ((h as f32 / cell_size).ceil() as i32).max(1);
    let mut grid: Vec<Vec<usize>> = vec![Vec::new(); (cols * rows) as usize];
    for (i, &(x, y)) in seeds.iter().enumerate() {
        let gc = ((x / cell_size) as i32).clamp(0, cols - 1);
        let gr = ((y / cell_size) as i32).clamp(0, rows - 1);
        grid[(gr * cols + gc) as usize].push(i);
    }
    // The nearest seed of each pixel, stored in the red/green/blue bytes of a scratch image so rows run in parallel.
    let assigned = par_rows(w, h, |y, row| {
        let gr = ((y as f32 / cell_size) as i32).clamp(0, rows - 1);
        for (x, out) in row.iter_mut().enumerate() {
            let gc = ((x as f32 / cell_size) as i32).clamp(0, cols - 1);
            let mut best = f32::MAX;
            let mut best_seed = 0usize;
            for r in (gr - 2).max(0)..=(gr + 2).min(rows - 1) {
                for c in (gc - 2).max(0)..=(gc + 2).min(cols - 1) {
                    for &si in &grid[(r * cols + c) as usize] {
                        let dx = x as f32 - seeds[si].0;
                        let dy = y as f32 - seeds[si].1;
                        let d = dx * dx + dy * dy;
                        if d < best {
                            best = d;
                            best_seed = si;
                        }
                    }
                }
            }
            *out = (best_seed as u32).to_le_bytes();
        }
    });
    let assignment: Vec<usize> = Src::new(&assigned).px.iter().map(|p| u32::from_le_bytes(*p) as usize).collect();
    let mut sums = vec![[0i64; 3]; cell_count];
    let mut counts = vec![0i64; cell_count];
    for (i, &a) in assignment.iter().enumerate() {
        let p = skia_px(s.px[i]);
        sums[a][0] += p[0] as i64;
        sums[a][1] += p[1] as i64;
        sums[a][2] += p[2] as i64;
        counts[a] += 1;
    }
    let colors: Vec<[u8; 3]> = sums
        .iter()
        .zip(&counts)
        .map(|(s, &n)| if n > 0 { [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8] } else { [0; 3] })
        .collect();
    let draw_edges = v.bool("draw_edges");
    let edge_color = v.color("edge_color");
    let edge_dist = ((v.f32("edge_thickness").ceil()) as i32).max(1) as usize;
    par_rows(w, h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let idx = y * w + x;
            let mine = assignment[idx];
            if draw_edges {
                let mut edge = false;
                for d in 1..=edge_dist {
                    if (x + d < w && assignment[idx + d] != mine) || (y + d < h && assignment[idx + d * w] != mine) {
                        edge = true;
                        break;
                    }
                }
                if edge {
                    *out = edge_color;
                    continue;
                }
            }
            let c = colors[mine];
            *out = [c[0], c[1], c[2], s.px[idx][3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Watercolor / Kuwahara

    /// Builds a `w` x `h` image in bands of `band` rows, the bands split over the CPU cores: `f(y0, rows)` fills the
    /// rows from `y0` on (`rows.len() / w` of them). For effects that prepare something per band.
    fn par_bands(w: usize, h: usize, band: usize, f: impl Fn(usize, &mut [Px]) + Sync) -> RgbaImage {
        let band = band.max(1);
        let mut out = vec![TRANSPARENT; w * h];
        let next = std::sync::atomic::AtomicUsize::new(0);
        let chunks: Vec<std::sync::Mutex<Option<(usize, &mut [Px])>>> =
            out.chunks_mut((band * w).max(1)).enumerate().map(|(i, c)| std::sync::Mutex::new(Some((i * band, c)))).collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(chunks.len().max(1));
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(slot) = chunks.get(i) else { break };
                    if let Some((y0, rows)) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                        f(y0, rows);
                    }
                });
            }
        });
        drop(chunks);
        from_pixels(w as u32, h as u32, out)
    }

const KUWAHARA_BAND: usize = 32;

struct Integral {
    stride: usize,
    top: usize,
    rgb: Vec<[i64; 3]>,
    l: Vec<i64>,
    l2: Vec<i128>,
}

impl Integral {
    /// The integral of source rows `top..bottom`.
    fn new(s: &Src, top: usize, bottom: usize) -> Self {
        let stride = s.w + 1;
        let rows = bottom - top;
        let mut rgb = vec![[0i64; 3]; stride * (rows + 1)];
        let mut l = vec![0i64; stride * (rows + 1)];
        let mut l2 = vec![0i128; stride * (rows + 1)];
        for ry in 1..=rows {
            let src_row = (top + ry - 1) * s.w;
            let (mut sr, mut sg, mut sb, mut sl, mut sl2) = (0i64, 0i64, 0i64, 0i64, 0i128);
            for x in 1..=s.w {
                let c = skia_px(s.px[src_row + x - 1]);
                let lum = 2126 * c[0] as i64 + 7152 * c[1] as i64 + 722 * c[2] as i64;
                sr += c[0] as i64;
                sg += c[1] as i64;
                sb += c[2] as i64;
                sl += lum;
                sl2 += (lum * lum) as i128;
                let (i, p) = (ry * stride + x, (ry - 1) * stride + x);
                rgb[i] = [rgb[p][0] + sr, rgb[p][1] + sg, rgb[p][2] + sb];
                l[i] = l[p] + sl;
                l2[i] = l2[p] + sl2;
            }
        }
        Self { stride, top, rgb, l, l2 }
    }

    /// The sums over columns `x0..x1` of source rows `y0..y1`.
    fn rect(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> ([i64; 3], i64, i128) {
        let (y0, y1) = (y0 - self.top, y1 - self.top);
        let (a, b, c, d) = (y0 * self.stride + x0, y0 * self.stride + x1, y1 * self.stride + x0, y1 * self.stride + x1);
        let rgb = std::array::from_fn(|k| self.rgb[d][k] - self.rgb[b][k] - self.rgb[c][k] + self.rgb[a][k]);
        (rgb, self.l[d] - self.l[b] - self.l[c] + self.l[a], self.l2[d] - self.l2[b] - self.l2[c] + self.l2[a])
    }
}

fn watercolor_kuwahara(source: &RgbaImage, v: &Values) -> RgbaImage {
    let radius = v.int("radius").clamp(2, 10) as i64;
    let saturation = v.f32("saturation_boost").clamp(0.0, 100.0) / 100.0;
    let detail = v.f32("detail_blend").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let (w, h) = (s.w as i64, s.h as i64);
    par_bands(s.w, s.h, KUWAHARA_BAND, |y0, rows| {
        let y1 = y0 + rows.len() / s.w;
        let top = (y0 as i64 - radius).max(0) as usize;
        let bottom = (y1 as i64 + radius).min(h) as usize;
        let integral = Integral::new(&s, top, bottom);
        for (i, out) in rows.iter_mut().enumerate() {
            let (x, y) = ((i % s.w) as i64, (y0 + i / s.w) as i64);
            let quadrants = [
                (x - radius, y - radius, x + 1, y + 1),
                (x, y - radius, x + radius + 1, y + 1),
                (x - radius, y, x + 1, y + radius + 1),
                (x, y, x + radius + 1, y + radius + 1),
            ];
            // The best quadrant: its sums, its count and its variance times count squared.
            let mut best: Option<([i64; 3], i64, i128)> = None;
            for (qx0, qy0, qx1, qy1) in quadrants {
                let (left, right) = (qx0.clamp(0, w), qx1.clamp(0, w));
                let (qtop, qbottom) = (qy0.clamp(0, h), qy1.clamp(0, h));
                if right <= left || qbottom <= qtop {
                    continue;
                }
                let n = (right - left) * (qbottom - qtop);
                let (rgb, sl, sl2) = integral.rect(left as usize, qtop as usize, right as usize, qbottom as usize);
                let var = sl2 * n as i128 - sl as i128 * sl as i128;
                let better = match best {
                    None => true,
                    Some((_, bn, bvar)) => var * (bn as i128 * bn as i128) < bvar * (n as i128 * n as i128),
                };
                if better {
                    best = Some((rgb, n, var));
                }
            }
            let (rgb, n, _) = best.expect("the pixel's own quadrant is never empty");
            let inv = 1.0 / n as f64;
            let src = px_at(&s, x as usize, y as usize);
            let mut c = [to_byte((rgb[0] as f64 * inv) as f32), to_byte((rgb[1] as f64 * inv) as f32), to_byte((rgb[2] as f64 * inv) as f32), src[3]];
            if saturation > 0.0 {
                let (r, g, b) = (c[0] as f32, c[1] as f32, c[2] as f32);
                let gray = (r + g + b) / 3.0;
                let f = 1.0 + saturation;
                c = [to_byte(gray + (r - gray) * f), to_byte(gray + (g - gray) * f), to_byte(gray + (b - gray) * f), c[3]];
            }
            if detail > 0.0 {
                c = blend(c, src, detail * 0.55);
            }
            *out = c;
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Watercolor border

fn watercolor_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let border = v.int("border_size").clamp(10, 300);
    let roughness = v.f32("edge_roughness").clamp(0.0, 100.0) / 100.0;
    let bleed = v.f32("bleed_amount").clamp(0.0, 100.0) / 100.0;
    let opacity = v.f32("opacity").clamp(10.0, 100.0) / 100.0;
    let bleed_px = (border as f32 * bleed * 0.5) as i32;
    let s = Src::new(source);
    let (sw, sh) = (s.w as i32, s.h as i32);
    let (nw, nh) = (sw + border * 2, sh + border * 2);
    let wash = v.color("wash_color");
    let (wr, wg, wb) = (wash[0] as f32 / 255.0, wash[1] as f32 / 255.0, wash[2] as f32 / 255.0);
    par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (src_x, src_y) = (x - border, y - border);
            let dist_l = (border - x + bleed_px) as f32;
            let dist_t = (border - y + bleed_px) as f32;
            let dist_r = (x - (border + sw - 1 - bleed_px)) as f32;
            let dist_b = (y - (border + sh - 1 - bleed_px)) as f32;
            let max_dist = dist_l.max(dist_t).max(dist_r.max(dist_b));
            if max_dist <= 0.0 {
                *out = px_at(&s, src_x as usize, src_y as usize);
                continue;
            }
            let cross = (max_dist / (border + bleed_px) as f32).clamp(0.0, 1.0);
            let (fx, fy) = (x as f32, y as f32);
            let noise = fractal_noise(fx * 0.015, fy * 0.015, 4, 2.0, 0.55, 37);
            let t = (cross + roughness * (noise * 2.0 - 1.0) * 0.35).clamp(0.0, 1.0);
            let mut wash_alpha = smooth_step(0.0, 0.7, t) * opacity;
            let paper = fractal_noise(fx * 0.04, fy * 0.04, 3, 2.0, 0.4, 99);
            wash_alpha *= 0.85 + paper * 0.3;
            wash_alpha = wash_alpha.clamp(0.0, 1.0);
            let inside = src_x >= 0 && src_x < sw && src_y >= 0 && src_y < sh;
            *out = if wash_alpha >= 0.999 {
                let shade = paper * 0.12 - 0.06;
                [to_byte((wr + shade) * 255.0), to_byte((wg + shade) * 255.0), to_byte((wb + shade) * 255.0), 255]
            } else if inside {
                let c = px_at(&s, src_x as usize, src_y as usize);
                let src_alpha = c[3] as f32 / 255.0 * (1.0 - wash_alpha);
                let shade = paper * 0.10 - 0.05;
                let r = lerp(c[0] as f32 / 255.0, wr + shade, wash_alpha);
                let g = lerp(c[1] as f32 / 255.0, wg + shade, wash_alpha);
                let b = lerp(c[2] as f32 / 255.0, wb + shade, wash_alpha);
                [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), to_byte((src_alpha + wash_alpha) * 255.0)]
            } else {
                let shade = paper * 0.12 - 0.06;
                [to_byte((wr + shade) * 255.0), to_byte((wg + shade) * 255.0), to_byte((wb + shade) * 255.0), to_byte(wash_alpha * 255.0)]
            };
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Wave edge

fn wave(t: i32, max: i32, depth: i32) -> f32 {
    ((1.0 - (t as f64 * std::f64::consts::PI / max as f64).cos()) * depth as f64 / 2.0) as f32
}

fn wave_edge(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (depth, range) = (v.int("depth"), v.int("range"));
    let (top, right, bottom, left) = (v.bool("top"), v.bool("right"), v.bool("bottom"), v.bool("left"));
    if depth < 1 || range < 1 || (!top && !right && !bottom && !left) {
        return source.clone();
    }
    let (w, h) = (source.width() as i32, source.height() as i32);
    let h_waves = (((w / range + 1) / 2) * 2).max(2) - 1;
    let v_waves = (((h / range + 1) / 2) * 2).max(2) - 1;
    let h_range = w / h_waves;
    let v_range = h / v_waves;
    let step = (range / depth).max(1).min(10) as usize;
    let mut points: Vec<(f32, f32)> = Vec::new();
    if top {
        let start = if left { depth } else { 0 };
        let end = if right { w - depth } else { w };
        for x in (start..end).step_by(step) {
            points.push((x as f32, wave(x, h_range, depth)));
        }
        points.push((end as f32, wave(end, h_range, depth)));
    } else {
        points.push((0.0, 0.0));
    }
    if right {
        let start = if top { depth } else { 0 };
        let end = if bottom { h - depth } else { h };
        for y in (start..end).step_by(step) {
            points.push(((w - depth) as f32 + wave(y, v_range, depth), y as f32));
        }
        points.push(((w - depth) as f32 + wave(end, v_range, depth), end as f32));
    } else {
        let last = points[points.len() - 1];
        points.push((w as f32, last.1));
    }
    if bottom {
        let start = if right { w - depth } else { w };
        let end = if left { depth } else { 0 };
        let mut x = start;
        while x >= end {
            points.push((x as f32, (h - depth) as f32 + wave(x, h_range, depth)));
            x -= step as i32;
        }
        points.push((end as f32, (h - depth) as f32 + wave(end, h_range, depth)));
    } else {
        let last = points[points.len() - 1];
        points.push((last.0, h as f32));
    }
    if left {
        let start = if bottom { h - depth } else { h };
        let end = if top { depth } else { 0 };
        let mut y = start;
        while y >= end {
            points.push((wave(y, v_range, depth), y as f32));
            y -= step as i32;
        }
        points.push((wave(end, v_range, depth), end as f32));
    } else {
        let last = points[points.len() - 1];
        points.push((0.0, last.1));
    }
    if !top {
        let last = points[points.len() - 1];
        points[0] = (last.0, 0.0);
    }
    if points.len() <= 2 {
        return source.clone();
    }
    let mut canvas = Pixmap::new(w as u32, h as u32).expect("non-empty size");
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].0, points[0].1);
    for p in &points[1..] {
        pb.line_to(p.0, p.1);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let src = to_pixmap(source);
        let shader = Pattern::new(src.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, 1.0, Transform::identity());
        let paint = Paint { shader, anti_alias: true, ..Default::default() };
        canvas.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Wet plate collodion

const PLATE_SEED: i32 = 1855;

fn wet_plate_collodion(source: &RgbaImage, v: &Values) -> RgbaImage {
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    let stains = v.f32("plate_stains").clamp(0.0, 100.0) / 100.0;
    let scratches = v.f32("scratches").clamp(0.0, 100.0) / 100.0;
    let silvering = v.f32("silvering").clamp(0.0, 100.0) / 100.0;
    let vignette = v.f32("vignette").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let (w, h) = (s.w as i32, s.h as i32);
    let cx = (w - 1) as f32 * 0.5;
    let cy = (h - 1) as f32 * 0.5;
    let max_dist = (cx * cx + cy * cy).sqrt().max(1.0);
    let shadow: Px = [20, 16, 18, 255];
    let highlight: Px = [220, 213, 202, 255];
    let edge_scale = (w.min(h) as f32 * 0.16).max(1.0);
    par_rows(s.w, s.h, |y, row| {
        let yi = y as i32;
        let fy = y as f32;
        for (x, out) in row.iter_mut().enumerate() {
            let xi = x as i32;
            let fx = x as f32;
            let src = px_at(&s, x, y);
            let lum = apply_contrast(luminance01(src), contrast);
            let tone = blend(shadow, highlight, lum.powf(0.88));
            let chem = fractal_noise(fx * 0.008, fy * 0.008, 5, 2.05, 0.52, PLATE_SEED);
            let streak = fractal_noise(fx * 0.024, fy * 0.0026, 4, 2.2, 0.48, PLATE_SEED ^ 337);
            let mut stain = smooth_step(0.54, 0.92, chem) * stains;
            stain += (streak - 0.72).max(0.0) * stains * 0.45;
            let edge_distance = xi.min(w - 1 - xi).min(yi.min(h - 1 - yi)) as f32;
            let edge01 = 1.0 - (edge_distance / edge_scale).clamp(0.0, 1.0);
            let silver = silvering * edge01 * lum.max(0.02).powf(0.55);
            let radial = ((fx - cx).powf(2.0) + (fy - cy).powf(2.0)).sqrt() / max_dist;
            let vig = clamp01(1.0 - vignette * radial.powf(1.95) * 0.78);
            let mut scratch = 0.0;
            if hash01(xi / 3, yi, PLATE_SEED ^ 173) > 0.9975 {
                scratch += scratches * 0.55;
            }
            if hash01(xi, yi / 5, PLATE_SEED ^ 811) > 0.9984 {
                scratch += scratches * 0.35;
            }
            let mut r = tone[0] as f32 / 255.0;
            let mut g = tone[1] as f32 / 255.0;
            let mut b = tone[2] as f32 / 255.0;
            r = lerp(r, 0.88, silver * 0.34);
            g = lerp(g, 0.84, silver * 0.30);
            b = lerp(b, 0.92, silver * 0.38);
            r = clamp01((r - stain * 0.10 + scratch) * vig);
            g = clamp01((g - stain * 0.08 + scratch) * vig);
            b = clamp01((b - stain * 0.06 + scratch) * vig);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Wind streaks

fn wind_streaks(source: &RgbaImage, v: &Values) -> RgbaImage {
    let len = v.int("length").max(1);
    let threshold = v.int("threshold");
    let alpha = (v.f32("opacity") / 100.0).clamp(0.0, 1.0);
    let dir: i32 = if v.choice("direction") == 1 { 1 } else { -1 };
    let s = Src::new(source);
    let w = s.w as i32;
    par_rows(s.w, s.h, |y, row| {
        let src = &s.px[y * s.w..(y + 1) * s.w];
        for (d, c) in row.iter_mut().zip(src) {
            *d = skia_px(*c);
        }
        for x in 0..w {
            let c = skia_px(src[x as usize]);
            let lum = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
            if lum < threshold as f32 {
                continue;
            }
            let streak = alpha * ((lum - threshold as f32) / (255.0 - threshold as f32));
            for step in 1..=len {
                let tx = x + step * dir;
                if tx < 0 || tx >= w {
                    break;
                }
                let blend = streak * (1.0 - step as f32 / len as f32);
                let e = row[tx as usize];
                let f = |i: usize| (e[i] as f32 + (c[i] as f32 - e[i] as f32) * blend) as u8;
                row[tx as usize] = [f(0), f(1), f(2), e[3]];
            }
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Windows 11




const TITLE_BAR_HEIGHT: i32 = 32;

const BUTTON_WIDTH: f32 = 46.0;

const BUTTON_HEIGHT: f32 = 32.0;

const WHITE: Px = [255, 255, 255, 255];

fn windows11(source: &RgbaImage, v: &Values) -> RgbaImage {
    use sharex_render::sk_path::SkPath;
    let corner = v.int("corner_radius").clamp(0, 16) as f32;
    let shadow = v.int("shadow_size").clamp(0, 60);
    let padding = v.int("padding").clamp(0, 100);
    let dark = v.bool("dark_mode");
    let (ww, wh) = (source.width() as i32, TITLE_BAR_HEIGHT + source.height() as i32);
    let (tw, th) = (ww + padding * 2 + shadow * 2, wh + padding * 2 + shadow * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(tw as u32, th as u32);
    let wx = (padding + shadow) as f32;
    let wy = (padding + shadow) as f32;
    let (wwf, whf) = (ww as f32, wh as f32);
    let mut window = SkPath::new();
    window.add_round_rect(wx, wy, wx + wwf, wy + whf, corner, corner);
    if shadow > 0 {
        // A round rectangle without radii is drawn as a rectangle (`SkCanvas::onDrawRRect`).
        if corner > 0.0 {
            canvas_blurred_fill(&mut canvas, &window, shadow as f32 / 2.5, [0, 0, 0, 40]);
        } else {
            canvas_blurred_rect(&mut canvas, wx, wy, wx + wwf, wy + whf, shadow as f32 / 2.5, [0, 0, 0, 40]);
        }
    }
    let rect = |x: f32, y: f32, w: f32, h: f32| {
        let mut p = SkPath::new();
        p.add_rect(x, y, x + w, y + h, 0);
        p
    };
    let line = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let mut p = SkPath::new();
        p.move_to(x0, y0);
        p.line_to(x1, y1);
        p
    };
    let hair = |cap: LineCap| Stroke { width: 1.0, line_cap: cap, ..Default::default() };
    canvas.save();
    canvas.clip_path(&window, FillRule::Winding);
    let title_color: Px = if dark { [32, 32, 32, 255] } else { [243, 243, 243, 255] };
    let tbh = TITLE_BAR_HEIGHT as f32;
    canvas.fill_path(&rect(wx, wy, wwf, tbh), FillRule::Winding, title_color, true);
    let border_color: Px = if dark { [50, 50, 50, 255] } else { [229, 229, 229, 255] };
    canvas.stroke_path(&line(wx, wy + tbh, wx + wwf, wy + tbh), &hair(LineCap::Butt), border_color, true);
    let icon_color: Px = if dark { [200, 200, 200, 255] } else { [90, 90, 90, 255] };
    let right = wx + wwf;
    let buttons: [(f32, Px, Px, u8); 3] = [
        (right - BUTTON_WIDTH, [196, 43, 28, 255], WHITE, 0),
        (right - BUTTON_WIDTH * 2.0, title_color, icon_color, 1),
        (right - BUTTON_WIDTH * 3.0, title_color, icon_color, 2),
    ];
    for (x, bg, icon, kind) in buttons {
        canvas.fill_path(&rect(x, wy, BUTTON_WIDTH, BUTTON_HEIGHT), FillRule::Winding, bg, true);
        let (cx, cy, half) = (x + BUTTON_WIDTH / 2.0, wy + BUTTON_HEIGHT / 2.0, 5.0);
        match kind {
            0 => {
                canvas.stroke_path(&line(cx - half, cy - half, cx + half, cy + half), &hair(LineCap::Round), WHITE, true);
                canvas.stroke_path(&line(cx + half, cy - half, cx - half, cy + half), &hair(LineCap::Round), WHITE, true);
            }
            1 => canvas_stroke_rect(&mut canvas, cx - half, cy - half, 10.0, 10.0, 1.0, icon),
            _ => canvas.stroke_path(&line(cx - half, cy, cx + half, cy), &hair(LineCap::Round), icon, true),
        }
    }
    let title = v.text("title");
    if !title.trim().is_empty() {
        let text_color: Px = if dark { [220, 220, 220, 255] } else { [50, 50, 50, 255] };
        let (x, y) = (wx + 12.0, wy + tbh / 2.0 + 12.0 / 3.0);
        let mask = canvas_clip_mask(&canvas);
        let font = FontSpec::new("Segoe UI", 12.0, false, false);
        draw_text(&mut canvas_pixmap(&mut canvas), &font, title, x, y, text_color, Transform::identity(), mask.as_ref());
    }
    canvas.draw_image(wx as i32, (wy + tbh) as i32, source.width(), &skia_pixels(source), straight_store());
    canvas.restore();
    let window_border: Px = if dark { [60, 60, 60, 160] } else { [200, 200, 200, 160] };
    if corner > 0.0 {
        canvas.stroke_path(&window, &hair(LineCap::Butt), window_border, true);
    } else {
        // A round rectangle without radii is drawn as a rectangle (`SkDraw::drawRRect`).
        canvas_stroke_rect(&mut canvas, wx, wy, wwf, whf, 1.0, window_border);
    }
    if !dark {
        // The mica-like highlight along the top, inside the window's outline.
        if let Some(shader) = SkShader::linear((wx, wy), (wx, wy + 2.0), &[[255, 255, 255, 80], [255, 255, 255, 0]], None, TileMode::Clamp) {
            canvas.save();
            canvas.clip_path(&window, FillRule::Winding);
            canvas.fill_rect_shader(wx, wy, wx + wwf, wy + 2.0, &shader, SkBlend::SrcOver, true);
            canvas.restore();
        }
    }
    from_canvas(&canvas)
}


// ---------------------------------------------------------------------------------------------------------------------
// Woodcut Print

fn woodcut_print(source: &RgbaImage, v: &Values) -> RgbaImage {
    let threshold = v.f32("threshold").clamp(0.0, 100.0) / 100.0;
    let edge_weight = v.f32("edge_strength").clamp(0.0, 100.0) / 100.0;
    let grain_weight = v.f32("grain_amount").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let lum: Vec<f32> = s
        .px
        .iter()
        .map(|&c| {
            let c = skia_px(c);
            (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32) / 255.0
        })
        .collect();
    let phases: Option<Vec<f32>> = (grain_weight > 0.001).then(|| {
        let mut rng = 7919i32;
        (0..h)
            .map(|_| {
                rng = xorshift(rng);
                (rng & 0x7FFF_FFFF) as f32 / i32::MAX as f32 * std::f32::consts::PI * 2.0
            })
            .collect()
    });
    let ink = v.color("ink_color");
    let paper = v.color("paper_color");
    let ink = [ink[0] as f32 / 255.0, ink[1] as f32 / 255.0, ink[2] as f32 / 255.0];
    let paper = [paper[0] as f32 / 255.0, paper[1] as f32 / 255.0, paper[2] as f32 / 255.0];
    par_rows(w, h, |y, row| {
        let fy = y as f32;
        for (x, out) in row.iter_mut().enumerate() {
            let l = lum[y * w + x];
            let e = if y >= 1 && y + 1 < h && x >= 1 && x + 1 < w {
                let p = |dx: usize, dy: usize| lum[(y + dy - 1) * w + (x + dx - 1)];
                let gx = -p(0, 0) + p(2, 0) - 2.0 * p(0, 1) + 2.0 * p(2, 1) - p(0, 2) + p(2, 2);
                let gy = -p(0, 0) - 2.0 * p(1, 0) - p(2, 0) + p(0, 2) + 2.0 * p(1, 2) + p(2, 2);
                (gx * gx + gy * gy).sqrt()
            } else {
                0.0
            };
            let g = match &phases {
                Some(ph) => {
                    let phase = ph[y];
                    let wave = (x as f32 * 0.08 + phase).sin() * 0.5 + 0.5;
                    let fine = (x as f32 * 0.3 + fy * 0.15 + phase * 2.0).sin() * 0.5 + 0.5;
                    wave * 0.6 + fine * 0.4
                }
                None => 0.0,
            };
            let local = threshold + (g - 0.5) * grain_weight * 0.4;
            let score = l - e * edge_weight;
            let is_ink = if score < local - 0.05 {
                1.0
            } else if score > local + 0.05 {
                0.0
            } else {
                1.0 - (score - (local - 0.05)) / 0.1
            };
            let ch = |i: usize| round_half_even((ink[i] * is_ink + paper[i] * (1.0 - is_ink)).clamp(0.0, 1.0) * 255.0) as u8;
            *out = [ch(0), ch(1), ch(2), s.px[y * w + x][3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Wooden frame

const WOOD_SEED: i32 = 1649;

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

fn wooden_frame(source: &RgbaImage, v: &Values) -> RgbaImage {
    let fw = v.int("frame_width").clamp(2, 300);
    let grain_strength = v.f32("grain_strength").clamp(0.0, 100.0) / 100.0;
    let bevel_strength = v.f32("bevel_strength").clamp(0.0, 100.0) / 100.0;
    let wood = v.color("wood_color");
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (sw + fw * 2, sh + fw * 2);
    let frame = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let (top_band, bottom_band) = (y < fw, y >= fw + sh);
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (left_band, right_band) = (x < fw, x >= fw + sw);
            if !top_band && !bottom_band && !left_band && !right_band {
                continue;
            }
            let (side, along, across, outer, inner, board) = if top_band {
                (Side::Top, x, y, y, (fw - 1) - y, WOOD_SEED ^ 0x1C3)
            } else if bottom_band {
                (Side::Bottom, x, y - (fw + sh), (nh - 1) - y, y - (fw + sh), WOOD_SEED ^ 0x29B)
            } else if left_band {
                (Side::Left, y, x, x, (fw - 1) - x, WOOD_SEED ^ 0x35F)
            } else {
                (Side::Right, y, x - (fw + sw), (nw - 1) - x, x - (fw + sw), WOOD_SEED ^ 0x41D)
            };
            let (along, across) = (along as f32, across as f32);
            let span = (fw as f32 - 1.0).max(1.0);
            let across_ratio = across / span;
            let variation = (hash01(board, fw, WOOD_SEED) * 2.0 - 1.0) * 0.06;
            let grain = wood_grain(along, across, grain_strength, board);
            let mut shade = variation + bevel_shade(side, across_ratio, outer as f32, inner as f32, fw, bevel_strength);
            shade -= miter_seam_shade(x, y, nw, nh, fw);
            let r = wood[0] as f32 * (1.0 + grain + shade + 0.03);
            let g = wood[1] as f32 * (1.0 + grain * 0.82 + shade);
            let b = wood[2] as f32 * (1.0 + grain * 0.48 + shade - 0.03);
            *out = [to_byte(r), to_byte(g), to_byte(b), 255];
        }
    });
    let mut canvas = to_pixmap(&frame);
    draw_layer(&mut canvas, &to_pixmap(source), fw, fw, Blend::SrcOver, 1.0);
    from_pixmap(&canvas)
}

fn wood_grain(along: f32, across: f32, strength: f32, seed: i32) -> f32 {
    let coarse = hash01((along * 0.20) as i32, (across * 0.08) as i32, seed) * 2.0 - 1.0;
    let medium = hash01((along * 0.55) as i32, (across * 0.16) as i32, seed ^ 0x57) * 2.0 - 1.0;
    let fine = hash01((along * 1.30) as i32, (across * 0.42) as i32, seed ^ 0xA1) * 2.0 - 1.0;
    let wave1 = (along * 0.075 + coarse * 5.6 + across * 0.028).sin();
    let wave2 = (along * 0.19 - medium * 3.1 + across * 0.012).sin();
    // MathF.Sign: -1, 0 or 1 (Rust's signum gives 1 for +0).
    let sign = if wave1 > 0.0 { 1.0 } else if wave1 < 0.0 { -1.0 } else { 0.0 };
    let ridge = sign * wave1.abs().powf(1.75);
    let pore = fine * 0.12;
    let cross_tint = (across * 0.55 + coarse * 2.2).sin() * 0.04;
    (ridge * 0.20 + wave2 * 0.08 + pore + cross_tint) * strength
}

fn bevel_shade(side: Side, across_ratio: f32, outer: f32, inner: f32, fw: i32, strength: f32) -> f32 {
    let span = (fw as f32 * (0.16 + 0.10 * strength)).max(2.0);
    let outer_mask = 1.0 - smooth_step(0.0, span, outer);
    let inner_mask = 1.0 - smooth_step(0.0, span, inner);
    let slope = 0.5 - across_ratio;
    let shade = match side {
        Side::Top => outer_mask * 0.24 - inner_mask * 0.28 + slope * 0.12,
        Side::Left => outer_mask * 0.18 - inner_mask * 0.22 + slope * 0.10,
        Side::Right => -(outer_mask * 0.20) + inner_mask * 0.08 - slope * 0.08,
        Side::Bottom => -(outer_mask * 0.26) + inner_mask * 0.10 - slope * 0.12,
    };
    shade * strength
}

fn miter_seam_shade(x: i32, y: i32, w: i32, h: i32, fw: i32) -> f32 {
    let seam = (fw as f32 * 0.08).max(1.5);
    let f = |diagonal: f32| (1.0 - smooth_step(0.0, seam, diagonal.abs())) * 0.10;
    let fw1 = fw as f32 - 1.0;
    if x < fw && y < fw {
        f((x + y) as f32 - fw1)
    } else if x >= w - fw && y < fw {
        f(((w - 1 - x) + y) as f32 - fw1)
    } else if x < fw && y >= h - fw {
        f((x + (h - 1 - y)) as f32 - fw1)
    } else if x >= w - fw && y >= h - fw {
        f(((w - 1 - x) + (h - 1 - y)) as f32 - fw1)
    } else {
        0.0
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// X-ray scan

fn x_ray_scan(source: &RgbaImage, v: &Values) -> RgbaImage {
    let contrast = v.f32("contrast").clamp(0.0, 100.0) / 100.0;
    let glow = v.f32("glow").clamp(0.0, 100.0) / 100.0;
    let edge_boost = v.f32("edge_boost").clamp(0.0, 100.0) / 100.0;
    let scanlines = v.f32("scanlines").clamp(0.0, 100.0) / 100.0;
    let noise = v.f32("noise").clamp(0.0, 100.0) / 100.0;
    let s = Src::new(source);
    let (w, h) = (s.w, s.h);
    let lum = |x: usize, y: usize| luminance(px_at(&s, x, y)) / 255.0;
    par_rows(w, h, |y, row| {
        let scan = 1.0 - scanlines * 0.16 * (0.5 + 0.5 * (y as f32 * std::f32::consts::PI).sin());
        for (x, out) in row.iter_mut().enumerate() {
            let src = px_at(&s, x, y);
            let l = luminance(src) / 255.0;
            let left = lum(x.saturating_sub(1), y);
            let right = lum((x + 1).min(w - 1), y);
            let top = lum(x, y.saturating_sub(1));
            let bottom = lum(x, (y + 1).min(h - 1));
            let edge = clamp01(((right - left).abs() + (bottom - top).abs()) * (0.85 + edge_boost * 1.45));
            let density = clamp01(1.0 - l).powf(1.85 - contrast * 1.25);
            let energy = clamp01(density * 0.48 + edge * 0.92);
            let glow_mask = clamp01(edge * (0.25 + glow * 0.95) + energy * glow * 0.18);
            let grain = (hash01(x as i32, y as i32, 8849) * 2.0 - 1.0) * noise * 0.08;
            let r = clamp01((energy * 0.14 + glow_mask * 0.08 + grain * 0.30) * scan);
            let g = clamp01((energy * 0.72 + glow_mask * 0.16 + grain * 0.40) * scan);
            let b = clamp01((energy * 1.00 + glow_mask * 0.26 + grain * 0.48) * scan);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), src[3]];
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Zigzag border

fn zigzag_path(cw: i32, ch: i32, border: i32, tw: f32, th: f32) -> Option<tiny_skia::Path> {
    let (l, t) = (border as f32, border as f32);
    let (r, b) = ((cw - border) as f32, (ch - border) as f32);
    let mut pb = PathBuilder::new();
    pb.move_to(l, t);
    let mut x = l;
    while x < r {
        let next = (x + tw).min(r);
        let mid = x + tw * 0.5;
        if mid < r {
            pb.line_to(mid, t + th);
        }
        pb.line_to(next, t);
        x = next;
    }
    let mut y = t;
    while y < b {
        let next = (y + tw).min(b);
        let mid = y + tw * 0.5;
        if mid < b {
            pb.line_to(r - th, mid);
        }
        pb.line_to(r, next);
        y = next;
    }
    x = r;
    while x > l {
        let next = (x - tw).max(l);
        let mid = x - tw * 0.5;
        if mid > l {
            pb.line_to(mid, b - th);
        }
        pb.line_to(next, b);
        x = next;
    }
    y = b;
    while y > t {
        let next = (y - tw).max(t);
        let mid = y - tw * 0.5;
        if mid > t {
            pb.line_to(l + th, mid);
        }
        pb.line_to(l, next);
        y = next;
    }
    pb.close();
    pb.finish()
}

fn zigzag_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let border = v.int("border_size").clamp(8, 200);
    let th = v.f32("teeth_height").clamp(5.0, 80.0);
    let tw = v.f32("teeth_width").clamp(4.0, 80.0);
    let (nw, nh) = (source.width() as i32 + border * 2, source.height() as i32 + border * 2);
    // `new SKBitmap(w, h)`: premultiplied whatever the source.
    let mut canvas = sharex_render::sk_canvas::Canvas::new(nw as u32, nh as u32);
    canvas.clear(v.color("frame_color"));
    let Some(path) = zigzag_path(nw, nh, border, tw, th) else { return from_canvas(&canvas) };
    let path = sharex_render::sk_path::SkPath::from_path(&path);
    canvas.save();
    canvas.clip_path(&path, FillRule::Winding);
    canvas.draw_image(border, border, source.width(), &skia_pixels(source), straight_store());
    canvas.restore();
    if v.bool("accent_stripe") {
        let stroke = Stroke { width: (border as f32 * 0.1).max(2.0), ..Default::default() };
        canvas.stroke_path(&path, &stroke, v.color("accent_color"), true);
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Zoom blur

fn zoom_blur(source: &RgbaImage, v: &Values) -> RgbaImage {
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    let count = v.int("samples").clamp(4, 64) as usize;
    if strength <= 0.0001 {
        return source.clone();
    }
    let s = Src::new(source);
    let cx = v.f32("center_x").clamp(0.0, 100.0) / 100.0 * (s.w as f32 - 1.0);
    let cy = v.f32("center_y").clamp(0.0, 100.0) / 100.0 * (s.h as f32 - 1.0);
    let inv = if count <= 1 { 1.0 } else { 1.0 / (count - 1) as f32 };
    let taps: Vec<(f32, f32)> = (0..count)
        .map(|i| {
            let t = i as f32 * inv;
            (1.0 - t * strength, 1.0 - t * 0.6)
        })
        .collect();
    par_rows(s.w, s.h, |y, row| {
        let dy = y as f32 - cy;
        for (x, out) in row.iter_mut().enumerate() {
            let dx = x as f32 - cx;
            let mut sum = [0f32; 4];
            let mut sum_w = 0f32;
            for &(factor, w) in &taps {
                let p = s.bilinear(cx + dx * factor, cy + dy * factor);
                for c in 0..4 {
                    sum[c] += p[c] as f32 * w;
                }
                sum_w += w;
            }
            let inv = 1.0 / sum_w.max(0.0001);
            *out = std::array::from_fn(|c| to_byte(sum[c] * inv));
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// Shared by several of these effects


fn round_stroke(width: f32) -> tiny_skia::Stroke {
    tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() }
}

/// `SKCanvas.DrawPath(path, paint)` (and `DrawRoundRect`, `DrawRect`) with a fill paint whose mask filter is
/// `SKMaskFilter.CreateBlur(Normal, sigma)`: the path's coverage, blurred, then `color` drawn through it.
fn canvas_blurred_fill(canvas: &mut sharex_render::sk_canvas::Canvas, path: &sharex_render::sk_path::SkPath, sigma: f32, color: Px) {
    let Some(b) = path.to_path().map(|p| p.bounds()) else { return };
    let reach = blur_reach(sigma) as i32 + 1;
    let (mx0, my0) = (b.left().floor() as i32 - reach, b.top().floor() as i32 - reach);
    let (mw, mh) = ((b.right().ceil() as i32 + reach - mx0).max(1) as u32, (b.bottom().ceil() as i32 + reach - my0).max(1) as u32);
    let mut mask = sharex_render::scan::fill_sk_path_mask(&path.translated(-mx0 as f32, -my0 as f32), FillRule::Winding, false, true, mw, mh);
    blur_alpha(&mut mask, mw as usize, mh as usize, sigma, sigma);
    canvas.fill_mask(mx0, my0, mw, &mask, color);
}

/// [`canvas_blurred_fill`] of the rectangle `l`, `t`, `r`, `b` (device space): Skia's analytic rectangle blur where it
/// takes it, else the general one.
fn canvas_blurred_rect(canvas: &mut sharex_render::sk_canvas::Canvas, l: f32, t: f32, r: f32, b: f32, sigma: f32, color: Px) {
    if !canvas.fill_rect_blurred(l, t, r, b, sigma, color) {
        let mut p = sharex_render::sk_path::SkPath::new();
        p.add_rect(l, t, r, b, 0);
        canvas_blurred_fill(canvas, &p, sigma, color);
    }
}

/// The canvas's clip as a tiny-skia mask, for what is drawn on its pixels with tiny-skia ([`canvas_pixmap`]); none
/// when the clip covers the whole canvas.
fn canvas_clip_mask(canvas: &sharex_render::sk_canvas::Canvas) -> Option<Mask> {
    let coverage = canvas.clip_coverage();
    if coverage.iter().all(|&c| c == 255) {
        return None;
    }
    Mask::from_vec(coverage, tiny_skia::IntSize::from_wh(canvas.width(), canvas.height())?)
}

/// `SKCanvas.DrawRect(x, y, w, h, paint)` on a canvas with an antialiased stroke paint of `width` and miter joins
/// (`SkScan::AntiFrameRect`).
fn canvas_stroke_rect(canvas: &mut sharex_render::sk_canvas::Canvas, x: f32, y: f32, w: f32, h: f32, width: f32, color: Px) {
    canvas.frame_rect(x, y, x + w, y + h, width, color);
}

/// `SKCanvas.DrawRect(rect, paint)` on a canvas with a stroke paint of `width`, miter joins and no antialiasing,
/// the rectangle `l`, `t`, `r`, `b` in device space: `SkScan::FrameRect`, four rectangles each rounded to whole
/// pixels (`SkScan::FillRect`), or the outer one when the stroke covers the inside.
#[allow(clippy::too_many_arguments)]
fn canvas_frame_rect_aliased(canvas: &mut sharex_render::sk_canvas::Canvas, l: f32, t: f32, r: f32, b: f32, width: f32, color: Px) {
    if width.is_nan() || width < 0.0 {
        return;
    }
    let half = width * 0.5;
    let (ol, ot, or, ob) = (l - half, t - half, r + half, b + half);
    if r - l <= width || b - t <= width {
        canvas.fill_rect(ol, ot, or, ob, color, false);
        return;
    }
    canvas.fill_rect(ol, ot, or, ot + width, color, false);
    canvas.fill_rect(ol, ob - width, or, ob, color, false);
    canvas.fill_rect(ol, ot + width, ol + width, ob - width, color, false);
    canvas.fill_rect(or - width, ot + width, or, ob - width, color, false);
}

/// A [`Src`] over a pixel vector.
fn src_of(px: &[Px], w: usize, h: usize) -> Src<'_> {
    Src { px, w, h }
}

fn noise_hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

fn darken(c: Px, factor: f32) -> Px {
    [byte(c[0] as f32 * (1.0 - factor)), byte(c[1] as f32 * (1.0 - factor)), byte(c[2] as f32 * (1.0 - factor)), c[3]]
}

fn lighten(c: Px, factor: f32) -> Px {
    let l = |v: u8| byte((v as f32 + (255 - v) as f32 * factor).min(255.0));
    [l(c[0]), l(c[1]), l(c[2]), c[3]]
}

/// `source.Pixels`: the straight pixels as SkiaSharp hands them out from its premultiplied bitmap: no color under
/// zero alpha, and the colors of a translucent pixel as premultiplying and unpremultiplying them leaves them.
fn pixels(src: &RgbaImage) -> Vec<Px> {
    Src::new(src).px.iter().map(|&c| skia_round_trip(c)).collect()
}

/// `new SKColor(r, g, b, a)` from float channels cast with `(byte)`: truncated (values are in range).
fn byte(v: f32) -> u8 {
    v as u8
}

/// `canvas.DrawLine(x0, y0, x1, y1, paint)` with the paint's stroke.
fn draw_line(pm: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, stroke: &Stroke, paint: &Paint) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, paint, stroke, Transform::identity(), None);
    }
}

/// `new SKColor(r, g, b, a)` from 0..1 floats through `ClampToByte(v * 255)`.
fn rgb01(r: f32, g: f32, b: f32, a: u8) -> Px {
    [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), a]
}

/// `HolographicFoilShimmerImageEffect.HsvToRgb`.
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    if s <= 0.0001 {
        return (v, v, v);
    }
    let scaled = h * 6.0;
    let sector = scaled.floor() as i32;
    let frac = scaled - sector as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * frac);
    let t = v * (1.0 - s * (1.0 - frac));
    match sector {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

/// A path filled (or stroked) with an antialiased solid color through `SKMaskFilter.CreateBlur(Normal, sigma)`:
/// the coverage mask is blurred in a layer around the shape, then the color is drawn through it.
fn fill_blurred(canvas: &mut Pixmap, path: &tiny_skia::Path, stroke: Option<&tiny_skia::Stroke>, color: Px, sigma: f32) {
    if color[3] == 0 {
        return;
    }
    let pad = stroke.map_or(0.0, |s| s.width) + blur_reach(sigma) as f32 + 2.0;
    let b = path.bounds();
    let (x0, y0) = ((b.left() - pad).floor() as i32, (b.top() - pad).floor() as i32);
    let (x1, y1) = ((b.right() + pad).ceil() as i32, (b.bottom() + pad).ceil() as i32);
    // Only the part that can reach the canvas matters.
    let reach = blur_reach(sigma) as i32 + 1;
    let (cx0, cy0) = (x0.max(-reach), y0.max(-reach));
    let (cx1, cy1) = (x1.min(canvas.width() as i32 + reach), y1.min(canvas.height() as i32 + reach));
    if cx1 <= cx0 || cy1 <= cy0 {
        return;
    }
    let Some(mut layer) = Pixmap::new((cx1 - cx0) as u32, (cy1 - cy0) as u32) else { return };
    let mut white = paint([255, 255, 255, 255]);
    white.anti_alias = true;
    let t = Transform::from_translate(-cx0 as f32, -cy0 as f32);
    match stroke {
        Some(s) => layer.stroke_path(path, &white, s, t, None),
        None => layer.fill_path(path, &white, tiny_skia::FillRule::Winding, t, None),
    }
    blur_pixmap(&mut layer, sigma, sigma);
    for p in layer.pixels_mut() {
        let cov = p.alpha() as u32;
        let a = ((color[3] as u32 * cov + 127) / 255) as u8;
        *p = tiny_skia::ColorU8::from_rgba(color[0], color[1], color[2], a).premultiply();
    }
    draw_layer(canvas, &layer, cx0, cy0, Blend::SrcOver, 1.0);
}

/// A `Parallel.For` over the rows of an output of the source's size, `f` given each source pixel as `Pixels` has it.
fn per_pixel(src: &RgbaImage, f: impl Fn(usize, usize, Px) -> Px + Sync) -> RgbaImage {
    let s = Src::new(src);
    par_rows(s.w, s.h, |y, row| {
        for (x, d) in row.iter_mut().enumerate() {
            *d = f(x, y, skia_px(s.px[y * s.w + x]));
        }
    })
}

/// The source index a nearest-pixel resample of `src_len` pixels onto `dst_len` reads for destination pixel `i`: the
/// pixel under the destination pixel's center, mapped back, nudged down a hair as Skia's fixed-point mapper does, so
/// a center that lands exactly between two pixels takes the lower one (measured against SkiaSharp).
fn nearest(i: usize, dst_len: u32, src_len: u32) -> usize {
    let num = (2 * i as u64 + 1) * src_len as u64;
    let den = 2 * dst_len as u64;
    let mut p = num / den;
    if num.is_multiple_of(den) && p > 0 {
        p -= 1;
    }
    (p as usize).min(src_len as usize - 1)
}

/// `ProceduralEffectHelper.BilinearSample` over the pixels as `SKBitmap.Pixels` gives them (no color under zero alpha).
fn bilinear_skia(s: &Src, x: f32, y: f32) -> Px {
    let right = (s.w - 1) as f32;
    let bottom = (s.h - 1) as f32;
    let x = x.clamp(0.0, right);
    let y = y.clamp(0.0, bottom);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = if x0 < s.w - 1 { x0 + 1 } else { s.w - 1 };
    let y1 = if y0 < s.h - 1 { y0 + 1 } else { s.h - 1 };
    let (tx, ty) = (x - x0 as f32, y - y0 as f32);
    let (c00, c10, c01, c11) = (skia_px(s.at(x0, y0)), skia_px(s.at(x1, y0)), skia_px(s.at(x0, y1)), skia_px(s.at(x1, y1)));
    std::array::from_fn(|i| {
        let top = lerp(c00[i] as f32, c10[i] as f32, tx);
        let bot = lerp(c01[i] as f32, c11[i] as f32, tx);
        to_byte(lerp(top, bot, ty))
    })
}



/// `SKCanvas.DrawRect` stroked with an antialiased `width` line of `color` and miter joins: Skia draws it as the
/// frame between the rectangle grown and shrunk by half the width (`SkScan::AntiFrameRect`), filled here the same way
/// (tiny-skia's stroker left the outer corner pixels out).
fn stroke_frame(canvas: &mut tiny_skia::Pixmap, x: f32, y: f32, w: f32, h: f32, width: f32, color: Px, transform: tiny_skia::Transform) {
    let r = width / 2.0;
    let mut pb = tiny_skia::PathBuilder::new();
    if let Some(outer) = tiny_skia::Rect::from_xywh(x - r, y - r, w + width, h + width) {
        pb.push_rect(outer);
    }
    if let Some(inner) = tiny_skia::Rect::from_xywh(x + r, y + r, w - width, h - width) {
        pb.push_rect(inner);
    }
    if let Some(path) = pb.finish() {
        canvas.fill_path(&path, &paint(color), tiny_skia::FillRule::EvenOdd, transform, None);
    }
}

/// `SKCanvas.DrawBitmap(bitmap, x, y)` under `transform` onto a pixmap view (a canvas's pixels, [`canvas_pixmap`]):
/// the default (nearest) sampling, no antialiasing.
fn draw_pixmap_transformed_mut(canvas: &mut tiny_skia::PixmapMut, src: &tiny_skia::Pixmap, x: f32, y: f32, transform: tiny_skia::Transform) {
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Nearest, ..Default::default() };
    canvas.draw_pixmap(0, 0, src.as_ref(), &paint, transform.pre_translate(x, y), None);
}

/// The `w` x `h` window of `src` whose top-left is at (`x`, `y`) in `src`, transparent outside.
fn crop_rect_signed(src: &RgbaImage, x: i32, y: i32, w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |cx, cy| {
        let (sx, sy) = (x + cx as i32, y + cy as i32);
        if sx >= 0 && sy >= 0 && (sx as u32) < src.width() && (sy as u32) < src.height() {
            *src.get_pixel(sx as u32, sy as u32)
        } else {
            image::Rgba(TRANSPARENT)
        }
    })
}

    /// The xorshift step the Voronoi mosaic and woodcut print effects draw their pseudo-random numbers with (C#
    /// `int` shifts: arithmetic right shift, bits shifted out on the left dropped).
    fn xorshift(mut state: i32) -> i32 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    }

    /// The source pixel as C# reads it from `SKBitmap.Pixels`: no color under zero alpha.
    #[inline]
    fn px_at(s: &Src, x: usize, y: usize) -> Px {
        skia_px(s.at(x, y))
    }

const INV_SQRT2: f32 = std::f32::consts::FRAC_1_SQRT_2;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::test_util::run;
    use crate::effects::Value;

    /// The effects that add a border, a frame, a shadow or a reflection around the image: they make it bigger.
    const GROWS: &[&str] = &["art_deco_border", "brick_wall_border", "celtic_knot_border", "chain_link_border", "chrome_metallic_border", "circuit_board_border", "crimson_border", "film_strip_frame", "frost_ice_border", "glow", "golden_border", "gradient_fade_border", "lava_molten_border", "macos_window", "marble_border", "minecraft_grass", "mosaic_tile_border", "neon_glow_border", "ornate_scroll_border", "outline", "polaroid_frame", "rainbow_border", "reflection", "rope_border", "shadow", "slice", "stained_glass_border", "starfield_border", "watercolor_border", "windows11_window", "wooden_frame", "zigzag_border"];

    #[test]
    fn every_effect_runs_at_its_defaults_and_keeps_the_size_unless_it_adds_around_the_image() {
        for d in definitions() {
            for (w, h) in [(1, 1), (2, 3), (40, 30)] {
                let src = RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 37 % 256) as u8, (y * 53 % 256) as u8, 90, if x + y == 1 { 128 } else { 255 }]));
                let out = d.apply(&src, &d.defaults());
                if GROWS.contains(&d.id) {
                    assert!(out.width() >= w && out.height() >= h, "{} on {w}x{h}", d.id);
                } else {
                    assert_eq!(out.dimensions(), (w, h), "{} on {w}x{h}", d.id);
                }
            }
        }
    }
    use image::{Rgba, RgbaImage};

    #[test]
    fn character_set_drops_duplicates_and_pads_one_glyph() {
        assert_eq!(normalize_character_set("aab"), vec!['a', 'b']);
        assert_eq!(normalize_character_set("x"), vec!['x', ' ']);
        assert_eq!(normalize_character_set("").len(), DEFAULT_CHARSET.len());
    }

    #[test]
    fn a_white_image_is_background_only_and_opaque() {
        let d = crate::effects::find("ascii_art").expect("effect");
        let src = RgbaImage::from_pixel(32, 16, image::Rgba([255, 255, 255, 255]));
        // White maps to the last character, a space: nothing is drawn.
        let out = d.apply(&src, &d.defaults());
        assert!(out.pixels().all(|p| p.0 == [12, 12, 12, 255]));
    }

    #[test]
    fn art_deco_adds_the_border_and_keeps_the_image_inside() {
        let d = crate::effects::find("art_deco_border").expect("effect");
        let src = RgbaImage::from_pixel(10, 8, image::Rgba([1, 2, 3, 255]));
        let out = d.apply(&src, &d.defaults());
        assert_eq!((out.width(), out.height()), (10 + 128, 8 + 128));
        assert_eq!(out.get_pixel(64 + 5, 64 + 4).0, [1, 2, 3, 255]);
    }

    #[test]
    fn brick_wall_starts_with_a_mortar_row() {
        let d = crate::effects::find("brick_wall_border").expect("effect");
        let src = RgbaImage::from_pixel(10, 8, image::Rgba([1, 2, 3, 255]));
        let out = d.apply(&src, &d.defaults());
        assert_eq!((out.width(), out.height()), (122, 120));
        assert_eq!(out.get_pixel(30, 0).0, [195, 188, 175, 255]);
        assert_eq!(out.get_pixel(61, 60).0, [1, 2, 3, 255]);
    }

    #[test]
    fn blueprint_is_blue_and_keeps_alpha() {
        let d = crate::effects::find("blueprint_drawing").expect("effect");
        let src = RgbaImage::from_pixel(20, 10, image::Rgba([128, 128, 128, 200]));
        let out = blueprint_drawing(&src, &d.defaults(), 7);
        assert!(out.pixels().all(|p| p[3] == 200 && p[2] > p[0]));
    }

    #[test]
    fn blood_splash_is_the_same_for_the_same_seed() {
        let d = crate::effects::find("blood_splash").expect("effect");
        let src = RgbaImage::from_pixel(60, 40, image::Rgba([200, 200, 200, 255]));
        let a = blood_splash(&src, &d.defaults(), 1234);
        assert_eq!(a, blood_splash(&src, &d.defaults(), 1234));
        assert!(a.pixels().any(|p| p[0] > p[1] + 40), "some red splash at the defaults");
    }

    #[test]
    fn bloom_channel_screens_and_overdrives() {
        assert_eq!(bloom_channel(0, 0, 1.0), 0);
        assert_eq!(bloom_channel(128, 255, 1.0), 255);
        assert_eq!(bloom_channel(0, 255, 0.5), 128);
    }

    #[test]
    fn block_glitch_is_deterministic() {
        let d = crate::effects::find("block_glitch").expect("effect");
        let src = RgbaImage::from_fn(80, 60, |x, y| image::Rgba([(x * 3) as u8, (y * 4) as u8, 50, 255]));
        assert_eq!(d.apply(&src, &d.defaults()), d.apply(&src, &d.defaults()));
    }

    #[test]
    fn halftone_of_white_is_white_and_of_black_is_dark() {
        let d = crate::effects::find("color_halftone").expect("effect");
        let white = RgbaImage::from_pixel(20, 20, image::Rgba([255, 255, 255, 255]));
        assert!(d.apply(&white, &d.defaults()).pixels().all(|p| p.0 == [255, 255, 255, 255]));
        let black = RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        let out = d.apply(&black, &d.defaults());
        assert_eq!(out.get_pixel(8, 8).0, [0, 0, 0, 255]);
    }

    #[test]
    fn noise_hash_matches_the_csharp_constants() {
        // Hash(0) is 0 for this integer hash; Hash(1) worked by hand from the C# steps.
        assert_eq!(noise_hash(0), 0);
        let mut x = 1u32;
        x ^= x >> 16;
        x = x.wrapping_mul(0x7FEB_352D);
        x ^= x >> 15;
        x = x.wrapping_mul(0x846C_A68B);
        x ^= x >> 16;
        assert_eq!(noise_hash(1), x);
    }

    #[test]
    fn anaglyph_without_separation_keeps_the_image() {
        let d = crate::effects::find("anaglyph_3d").expect("effect");
        let src = RgbaImage::from_fn(6, 4, |x, y| image::Rgba([(x * 40) as u8, (y * 50) as u8, 9, 255]));
        let mut v = d.defaults();
        v.set_key("separation_x", Value::Number(0.0));
        assert_eq!(d.apply(&src, &v), src);
    }

    #[test]
    fn anime_lines_keep_alpha() {
        let d = crate::effects::find("anime_speed_lines").expect("effect");
        let src = RgbaImage::from_pixel(9, 9, image::Rgba([100, 120, 140, 77]));
        assert!(d.apply(&src, &d.defaults()).pixels().all(|p| p[3] == 77));
    }


    fn sample(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            Rgba([(x * 255 / w.max(1)) as u8, (y * 255 / h.max(1)) as u8, ((x + y) * 7 % 256) as u8, if x > w * 3 / 4 { 128 } else { 255 }])
        })
    }

    fn def(id: &str) -> &'static EffectDefinition {
        crate::effects::find(id).expect("effect")
    }

    #[test]
    fn border_effects_keep_the_image_in_the_middle() {
        let src = RgbaImage::from_pixel(20, 10, Rgba([200, 40, 90, 255]));
        for (id, border) in [("lava_molten_border", 56u32), ("marble_border", 50), ("mosaic_tile_border", 48)] {
            let out = run(id, &src, &[]);
            assert_eq!(out.get_pixel(border + 10, border + 5).0, [200, 40, 90, 255], "{id}");
        }
    }

    #[test]
    fn effects_without_strength_return_the_source() {
        let src = sample(16, 12);
        // As C#'s `source.Copy()` of a premultiplied bitmap hands it back.
        let held = premultiplied_round_trip(&src).unwrap_or_else(|| src.clone());
        assert_eq!(run("hologram_scan", &src, &[("scanline_strength", Value::Number(0.0)), ("glitch_amount", Value::Number(0.0)), ("chroma_shift", Value::Number(0.0)), ("glow_amount", Value::Number(0.0))]), held);
        assert_eq!(run("holographic_foil_shimmer", &src, &[("intensity", Value::Number(0.0))]), held);
        assert_eq!(run("motion_blur", &src, &[("distance", Value::Number(1.0))]), held);
        assert_eq!(run("light_leak", &src, &[("intensity", Value::Number(0.0))]), held);
        assert_eq!(run("inner_shadow", &src, &[("opacity", Value::Number(0.0))]), held);
        assert_eq!(run("night_vision", &src, &[("intensity", Value::Number(0.0))]), held);
    }

    #[test]
    fn motion_blur_averages_the_nearest_pixels_along_the_line() {
        let src = from_pixels(4, 1, vec![[0, 0, 0, 255], [0, 0, 0, 255], [255, 0, 0, 255], [255, 0, 0, 255]]);
        let out = run("motion_blur", &src, &[("distance", Value::Number(3.0))]);
        // x = 1 averages x = 0, 1, 2 with integer division: 255 / 3 = 85.
        assert_eq!(out.get_pixel(1, 0).0, [85, 0, 0, 255]);
        assert_eq!(out.get_pixel(2, 0).0, [170, 0, 0, 255]);
    }

    #[test]
    fn median_filter_removes_a_lone_outlier() {
        let mut src = RgbaImage::from_pixel(5, 5, Rgba([50, 60, 70, 255]));
        src.put_pixel(2, 2, Rgba([255, 255, 255, 255]));
        assert_eq!(run("median_filter", &src, &[]).get_pixel(2, 2).0, [50, 60, 70, 255]);
    }

    #[test]
    fn oil_paint_and_mean_removal_keep_a_flat_image() {
        let src = RgbaImage::from_pixel(9, 9, Rgba([120, 130, 140, 255]));
        assert_eq!(run("oil_paint", &src, &[]), src);
        // 9 x center - 8 neighbours = center; the edges read transparent outside, as Skia's convolution does.
        assert_eq!(run("mean_removal", &src, &[]).get_pixel(4, 4).0, [120, 130, 140, 255]);
    }

    #[test]
    fn jpeg_artifact_quantizes_a_flat_gray() {
        // Y = 128 quantized by 1 + 0.62 * 22 and Cb = Cr = 128 by 2 + 0.62 * 38: (131.76, 127.8, 127.8) back to RGB.
        let src = RgbaImage::from_pixel(8, 8, Rgba([128, 128, 128, 255]));
        let out = run("jpeg_artifact", &src, &[("ringing", Value::Number(0.0))]);
        assert_eq!(out.get_pixel(3, 3).0, [131, 132, 131, 255]);
    }

    #[test]
    fn inner_shadow_darkens_the_edges_only() {
        let src = RgbaImage::from_pixel(60, 60, Rgba([200, 200, 200, 255]));
        let out = run("inner_shadow", &src, &[]);
        assert_eq!(out.get_pixel(30, 30).0, [200, 200, 200, 255]);
        assert!(out.get_pixel(0, 30)[0] < 150);
    }

    #[test]
    fn light_leak_fades_out_by_the_far_corner() {
        let src = RgbaImage::from_pixel(40, 30, Rgba([20, 20, 20, 255]));
        let out = run("light_leak", &src, &[]);
        assert!(out.get_pixel(39, 0)[0] > 100, "bright at the top right");
        assert_eq!(out.get_pixel(0, 29).0, [20, 20, 20, 255], "past the gradient radius");
    }

    #[test]
    fn ink_splatter_is_repeatable_for_a_seed() {
        let src = sample(40, 40);
        let d = def("ink_splatter_drips");
        let v: Values = d.defaults();
        assert_eq!(ink_splatter_drips_seeded(&src, &v, 77), ink_splatter_drips_seeded(&src, &v, 77));
    }

    #[test]
    fn minecraft_grass_on_top_moves_the_image_down() {
        let src = RgbaImage::from_pixel(32, 20, Rgba([1, 2, 3, 255]));
        let out = run("minecraft_grass", &src, &[("top_edge", Value::Bool(true)), ("overlap", Value::Number(0.0))]);
        assert_eq!(out.dimensions(), (32, 20 + 96));
        assert_eq!(out.get_pixel(5, 96 + 10).0, [1, 2, 3, 255]);
    }

    #[test]
    fn sobel_edge_finds_a_vertical_edge_and_keeps_flat_areas_black() {
        let src = RgbaImage::from_fn(6, 4, |x, _| if x < 3 { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([255, 255, 255, 255]) });
        let d = crate::effects::find("sobel_edge").unwrap();
        let out = d.apply(&src, &d.defaults());
        assert_eq!(out.get_pixel(0, 1).0, [0, 0, 0, 255]);
        // Luma of white is (255*256)>>8 = 255; gx = 4 * 255, magnitude 1020 * 1.2 clamps to 255.
        assert_eq!(out.get_pixel(2, 1).0, [255, 255, 255, 255]);
    }
}
