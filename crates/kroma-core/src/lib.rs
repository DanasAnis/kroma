//! `kroma-core` — The stable, UI-independent Frame of Kroma.

pub mod adjustments;
pub mod color;
pub mod colorchecker;
pub mod exif;
pub mod history;
pub mod icc;
pub mod image;
pub mod kinema_fx;
pub mod module;
pub mod recipes;

pub use adjustments::{
    apply_adjustment_rgb, apply_spatial_filter_rgba, apply_white_balance_matrix, bake_curve_lut,
    eval_curve_nodes, eval_fill_rgba, gaussian_blur_rgba_f32, lens_blur_rgba_f32,
    sample_curve_lut, solve_white_balance_from_rgb, white_balance_bradford_matrix,
    white_balance_kelvin, AdjustmentSpec, BokehShape, DodgeBurnRange, FileLayerSpec, FillSpec,
    GradientKind, LayerKind, SelectionOp,
};
pub use kinema_fx::{KinemaFlareTint, KinemaNeonMood};
pub use recipes::{
    apply_style_recipe, compute_scopes_metrics, delete_style_recipe, extract_style_recipe,
    list_style_recipes, load_style_recipe_by_name, recipes_dir, save_style_recipe,
    RecipeLayerStep, ScopesMetrics, StyleRecipe,
};
pub use color::{
    cmyk_to_soft_proof_srgb, convert_gamut_rgb, is_out_of_cmyk_gamut, linear_srgb_to_oklab,
    oklab_to_linear_srgb, soft_gamut_compress_linear_srgb, soft_proof_cmyk_srgb, srgb_to_cmyk_gcr,
    working_to_display_srgb, ColorGamut,
};
pub use colorchecker::{
    apply_ccm_srgb, blend_ccm_with_identity, calibrate_colorchecker,
    load_color_calibration_presets, perceptual_delta_e_linear, project_colorchecker_24_centers,
    save_color_calibration_presets, ColorCalibrationPreset, ColorCalibrationResult,
    ColorCheckerChart,
};
pub use exif::{normalize_raw_exif, parse_exif_summary, ExifSummary, ImageMetadata};
pub use icc::{
    detect_os_monitor_icc, load_display_icc_config, save_display_icc_config, DisplayIccConfig,
    MonitorIccProfile,
};
pub use history::History;
pub use image::{
    bilinear_mask, box_blur_1ch, linear_to_srgb, srgb_to_linear, BlendMode, CanvasAnchor,
    CanvasFill, ColorDepth, Document, GammaSpace, Layer, LayerMask, ResizeFilter, RgbaImage,
};
pub use module::{
    BrushParams, BrushTipKind, FilterModule, ModuleMeta, ModuleRegistry, ParamKind, ParamSpec,
    ParamValues, ToolKind, ToolModule, ToolSection,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_layers_mask_and_history_work() {
        let mut doc = Document::from_image("Test", RgbaImage::new_solid(32, 32, [200, 200, 200, 255]));
        let mut hist = History::new(16);

        // Snapshot before adding a red top layer
        hist.push("Add red layer", &doc);
        doc.add_layer("Red", RgbaImage::new_solid(32, 32, [255, 0, 0, 255]));
        assert_eq!(doc.layers.len(), 2);

        // Composited pixel should be red
        let c1 = doc.composite();
        assert_eq!(&c1.data[0..4], &[255, 0, 0, 255]);

        // Attach a black mask -> hides the red layer, revealing gray underneath
        doc.active_layer_mut().unwrap().mask = Some(LayerMask::hide_all(32, 32));
        let c2 = doc.composite();
        assert_eq!(&c2.data[0..4], &[200, 200, 200, 255]);

        // Undo restores original single layer; Redo brings it back
        assert!(hist.undo(&mut doc).is_some());
        assert_eq!(doc.layers.len(), 1);
        assert!(hist.redo(&mut doc).is_some());
        assert_eq!(doc.layers.len(), 2);
    }

    #[test]
    fn blend_modes_groups_and_multiselect_work() {
        let mut doc = Document::from_image("Base", RgbaImage::new_solid(16, 16, [100, 120, 140, 255]));
        doc.add_layer("Add", RgbaImage::new_solid(16, 16, [50, 40, 30, 255]));
        doc.active_layer_mut().unwrap().blend = BlendMode::Addition;
        let c_add = doc.composite();
        assert_eq!(&c_add.data[0..3], &[150, 160, 170]);

        // Erase mode punches out alpha
        doc.active_layer_mut().unwrap().blend = BlendMode::Erase;
        doc.active_layer_mut().unwrap().opacity = 1.0;
        let c_erase = doc.composite();
        assert_eq!(c_erase.data[3], 0);

        // Restore Addition, add a second layer, multi-select both, and group them
        doc.active_layer_mut().unwrap().blend = BlendMode::Addition;
        doc.add_layer("Tint", RgbaImage::new_solid(16, 16, [255, 255, 255, 255]));
        doc.active_layer_mut().unwrap().blend = BlendMode::Multiply;
        doc.select_single(1);
        doc.toggle_select(2);
        assert_eq!(doc.selected_layers.len(), 2);

        let gidx = doc.group_selected("Retouch Group").expect("should create group");
        let gid = doc.layers[gidx].id;
        assert!(doc.layers[gidx].is_group);
        let children_count = doc.layers.iter().filter(|l| l.parent_group == Some(gid)).count();
        assert_eq!(children_count, 2);

        // Hiding the group hides all children inside it -> reveals Base cleanly
        doc.layers[gidx].visible = false;
        let c_hidden = doc.composite();
        assert_eq!(&c_hidden.data[0..4], &[100, 120, 140, 255]);

        // Ungroup restores children as top-level layers
        assert!(doc.ungroup_active());
        assert!(!doc.layers.iter().any(|l| l.is_group));
        assert_eq!(doc.layers.len(), 3);

        // Multi-select + merge_selected_or_down collapses selected layers into 1
        doc.select_single(1);
        doc.select_range_to(2);
        assert!(doc.merge_selected_or_down());
        assert_eq!(doc.layers.len(), 2);

        // Move Up / Down + Drag-and-Drop Reorder + Merge Group
        doc.add_layer("Top", RgbaImage::new_solid(16, 16, [10, 20, 30, 255]));
        doc.select_single(1);
        doc.toggle_select(2);
        let g2 = doc.group_selected("Skin Group").unwrap();
        let g2_id = doc.layers[g2].id;
        // Move the entire group down past Base (index 0) and back up!
        assert!(doc.move_active_down());
        assert!(doc.layers[doc.active_layer].id == g2_id);
        assert!(doc.move_active_up());
        assert!(doc.layers[doc.active_layer].id == g2_id);
        // Drag Original Photo layer directly into Skin Group, then Merge Group into 1 flat layer!
        let base_idx = doc.layers.iter().position(|l| l.name == "Original Photo").unwrap();
        let grp_idx = doc.layers.iter().position(|l| l.id == g2_id).unwrap();
        assert!(doc.reorder_layer(base_idx, grp_idx, false, Some(g2_id)));
        assert_eq!(doc.layers[doc.active_layer].parent_group, Some(g2_id));
        let grp_idx2 = doc.layers.iter().position(|l| l.id == g2_id).unwrap();
        doc.select_single(grp_idx2);
        assert!(doc.merge_selected_or_down());
        assert_eq!(doc.layers.len(), 1);
        assert!(!doc.layers[0].is_group);
    }

    #[test]
    fn crop_selection_gradient_adjustments_and_dirty_rect_work() {
        let mut doc = Document::from_image("Studio", RgbaImage::new_solid(64, 48, [100, 100, 100, 255]));

        // Non-destructive Exposure +1.0 EV Adjustment Layer doubles midtone brightness cleanly
        doc.add_adjustment_layer(
            "Brighten",
            AdjustmentSpec::ExposureContrast { exposure: 1.0, contrast: 0.0, highlights: 0.0, shadows: 0.0 },
        );
        let c1 = doc.composite();
        assert!(c1.data[0] > 180, "Expected Exposure +1 EV to brighten 100 -> ~200, got {}", c1.data[0]);

        // Arbitrary user-defined Curves nodes: 2-node identity + 3-node midtone boost
        assert!((eval_curve_nodes(&[[0.0, 0.0], [1.0, 1.0]], 0.5) - 0.5).abs() < 1e-4);
        assert!(eval_curve_nodes(&[[0.0, 0.0], [0.5, 0.75], [1.0, 1.0]], 0.5) > 0.74);

        // Dirty-rect partial compositing matches full composite bit-for-bit!
        let mut partial_buf = vec![0u8; 64 * 48 * 4];
        let patch = doc.composite_rect_into_u8(8, 8, 24, 24, &mut partial_buf).unwrap();
        assert_eq!((patch.0, patch.1, patch.2, patch.3), (8, 8, 16, 16));
        assert_eq!(partial_buf[(10 * 64 + 10) * 4], c1.data[(10 * 64 + 10) * 4]);

        // Solid Fill Layer + Selection -> Transparency Mask
        doc.set_selection_rect(0.0, 0.0, 32.0, 48.0, SelectionOp::Replace);
        doc.add_fill_layer("Tint", FillSpec::Solid { color: [255, 0, 0, 255] });
        let c2 = doc.composite();
        assert_eq!(c2.data[(10 * 64 + 5) * 4], 255); // Inside selection mask -> red
        assert!(c2.data[(10 * 64 + 50) * 4 + 1] > 150); // Outside selection mask -> unaffected green channel!

        // Interactive Gradient on Paint layer
        doc.clear_selection();
        doc.add_layer("Grad", RgbaImage::new_transparent(64, 48));
        assert!(doc.apply_gradient_to_active(
            GradientKind::Linear,
            [0.0, 0.0],
            [63.0, 0.0],
            [0, 0, 255, 255],
            [255, 255, 255, 255],
            false,
            1.0
        ));
        assert!(doc.active_layer_ref().unwrap().pixels.data[2] > 240);

        // Document Crop crops all layers & masks cleanly
        assert!(doc.crop(10, 8, 32, 24));
        assert_eq!((doc.width, doc.height), (32, 24));
        assert_eq!(doc.layers[0].pixels.width, 32);
        assert_eq!(doc.layers[0].pixels.height, 24);
    }

    #[test]
    fn lanczos_bicubic_canvas_resize_and_color_gamuts_work() {
        // 1. Lanczos3 & Bicubic resize preserve dimensions and clean values
        let src = RgbaImage::new_solid(64, 48, [120, 180, 210, 255]);
        let l3 = src.resize_with_filter(32, 24, ResizeFilter::Lanczos3);
        let bc = src.resize_with_filter(96, 72, ResizeFilter::Bicubic);
        assert_eq!((l3.width, l3.height), (32, 24));
        assert_eq!((bc.width, bc.height), (96, 72));
        assert!((l3.data[0] as i32 - 120).abs() <= 2);
        assert!((bc.data[1] as i32 - 180).abs() <= 2);

        // 2. Canvas Size repositions image cleanly at 9-point anchor without scaling!
        let mut doc = Document::from_image("CanvasTest", RgbaImage::new_solid(20, 20, [200, 50, 50, 255]));
        assert!(doc.resize_canvas(40, 40, CanvasAnchor::Center, [255, 255, 255, 255]));
        assert_eq!((doc.width, doc.height), (40, 40));
        // Corner pixel should be white fill, center pixel should still be original red!
        assert_eq!(&doc.layers[0].pixels.data[0..4], &[255, 255, 255, 255]);
        let center_p = (20 * 40 + 20) * 4;
        assert_eq!(&doc.layers[0].pixels.data[center_p..center_p + 4], &[200, 50, 50, 255]);

        // 3. Professional Color Gamut roundtrips (sRGB <-> AdobeRGB <-> ProPhoto) & CMYK Soft-Proof!
        let skin = [0.76, 0.56, 0.45];
        let in_adobe = convert_gamut_rgb(ColorGamut::Srgb, ColorGamut::AdobeRgb, skin);
        let back_from_adobe = convert_gamut_rgb(ColorGamut::AdobeRgb, ColorGamut::Srgb, in_adobe);
        for c in 0..3 {
            assert!((skin[c] - back_from_adobe[c]).abs() < 0.004, "AdobeRGB roundtrip drift on ch {c}");
        }
        let in_pro = convert_gamut_rgb(ColorGamut::Srgb, ColorGamut::ProPhotoRgb, skin);
        let back_from_pro = convert_gamut_rgb(ColorGamut::ProPhotoRgb, ColorGamut::Srgb, in_pro);
        for c in 0..3 {
            assert!((skin[c] - back_from_pro[c]).abs() < 0.004, "ProPhoto roundtrip drift on ch {c}");
        }
        // Electric neon blue is out of CMYK press gamut, neutral grey is cleanly in gamut!
        assert!(is_out_of_cmyk_gamut([0.05, 0.15, 1.0]));
        assert!(!is_out_of_cmyk_gamut([0.5, 0.5, 0.5]));
    }

    #[test]
    fn dodge_burn_blur_lens_blur_filters_and_proxy_work() {
        // 1. Dodge brightens midtones, Burn deepens midtones
        let mid = [0.5, 0.5, 0.5];
        let dodged = apply_adjustment_rgb(
            &AdjustmentSpec::Dodge { range: DodgeBurnRange::Midtones, exposure: 0.5, preserve_color: false },
            mid,
        );
        let burned = apply_adjustment_rgb(
            &AdjustmentSpec::Burn { range: DodgeBurnRange::Midtones, exposure: 0.5, preserve_color: false },
            mid,
        );
        assert!(dodged[0] > 0.70, "Expected Dodge to brighten 0.5 -> >0.70, got {}", dodged[0]);
        assert!(burned[0] < 0.30, "Expected Burn to darken 0.5 -> <0.30, got {}", burned[0]);

        // 2. Non-destructive Gaussian Blur & Lens Blur Filter Layers work in BOTH full composite & dirty-rect!
        let mut img = RgbaImage::new_solid(48, 48, [20, 20, 20, 255]);
        // Bright studio specular highlight dot in center
        for y in 22..26 {
            for x in 22..26 {
                let p = (y * 48 + x) * 4;
                img.data[p..p + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let mut doc = Document::from_image("Bokeh", img);
        doc.add_adjustment_layer("Lens Blur", AdjustmentSpec::default_lens_blur());
        let full = doc.composite();
        // Neighboring pixel 5px away from bright dot should now have bokeh glow > 30!
        assert!(full.data[(24 * 48 + 29) * 4] > 30, "Expected Lens Blur bokeh halo around highlight!");
        let mut rect_buf = vec![0u8; 48 * 48 * 4];
        let patch = doc.composite_rect_into_u8(16, 16, 36, 36, &mut rect_buf).unwrap();
        assert_eq!((patch.2, patch.3), (20, 20));
        assert!(rect_buf[(24 * 48 + 29) * 4] > 30);

        // 3. Interactive fast proxy builds cleanly & syncs metadata in O(1)
        let (mut proxy, sc) = doc.build_fast_proxy(32);
        assert!(sc < 1.0 && proxy.width <= 32);
        assert!(proxy.sync_proxy_metadata_from(&doc, sc));

        // 4. Non-Destructive Liquify Filter Layer warps pixels cleanly without altering base paint layer!
        let mut limg = RgbaImage::new_solid(32, 32, [10, 10, 10, 255]);
        for y in 0..32 {
            for x in 0..16 {
                let p = (y * 32 + x) * 4;
                limg.data[p..p + 4].copy_from_slice(&[240, 240, 240, 255]);
            }
        }
        let mut ldoc = Document::from_image("LiquifyND", limg);
        // Uniform inverse shift left by -0.25 -> pixels at x=20 sample x=12 (white 240)!
        let mut disp = vec![[0.0f32, 0.0f32]; 8 * 8];
        for d in &mut disp {
            *d = [-0.25, 0.0];
        }
        ldoc.add_adjustment_layer("Liquify Warp", AdjustmentSpec::liquify_from_mesh(8, 8, disp));
        let warped = ldoc.composite();
        assert!(warped.data[(16 * 32 + 20) * 4] > 200, "Expected Liquify Filter Layer to pull bright half rightwards");
        // Base paint layer pixel at x=20 must remain untouched (10)!
        assert_eq!(ldoc.layers[0].pixels.data[(16 * 32 + 20) * 4], 10);
    }

    #[test]
    fn duplicate_group_and_all_29_blend_modes_work() {
        let mut doc = Document::from_image("Base", RgbaImage::new_solid(16, 16, [120, 90, 60, 255]));
        doc.add_layer("Skin", RgbaImage::new_solid(16, 16, [180, 140, 110, 255]));
        doc.add_adjustment_layer("Dodge", AdjustmentSpec::default_dodge());
        doc.active_layer_mut().unwrap().mask = Some(LayerMask::hide_all(16, 16));
        doc.select_single(1);
        doc.toggle_select(2);
        let gidx = doc.group_selected("Portrait Grade").unwrap();
        let orig_gid = doc.layers[gidx].id;
        doc.select_single(gidx);

        // Duplicating a Group clones the Group + ALL children + masks with brand-new IDs!
        let dup_idx = doc.duplicate_active_layer().expect("should duplicate group");
        let dup_gid = doc.layers[dup_idx].id;
        assert_ne!(dup_gid, orig_gid);
        assert!(doc.layers[dup_idx].is_group);
        assert_eq!(doc.layers.iter().filter(|l| l.parent_group == Some(orig_gid)).count(), 2);
        assert_eq!(doc.layers.iter().filter(|l| l.parent_group == Some(dup_gid)).count(), 2);
        assert!(doc.layers.iter().any(|l| l.parent_group == Some(dup_gid) && l.is_adjustment() && l.mask.is_some()));

        // Exercise all 29 BlendModes cleanly without NaN / panic
        assert_eq!(BlendMode::ALL.len(), 29);
        let mut bdoc = Document::from_image("B", RgbaImage::new_solid(8, 8, [110, 140, 170, 255]));
        bdoc.add_layer("T", RgbaImage::new_solid(8, 8, [200, 80, 50, 255]));
        for mode in BlendMode::ALL {
            bdoc.active_layer_mut().unwrap().blend = mode;
            let comp = bdoc.composite();
            assert_eq!(comp.data.len(), 8 * 8 * 4);
        }

        // Invert active paint layer RGB (preserving alpha) + Invert active Transparency Mask
        let mut idoc = Document::from_image("Inv", RgbaImage::new_solid(8, 8, [50, 100, 200, 255]));
        assert_eq!(idoc.invert_active(), Some("Inverted Layer Colors"));
        assert_eq!(&idoc.layers[0].pixels.data[0..4], &[205, 155, 55, 255]);
        idoc.layers[0].mask = Some(LayerMask::reveal_all(8, 8));
        idoc.editing_mask = true;
        assert_eq!(idoc.invert_active(), Some("Inverted Transparency Mask"));
        assert_eq!(idoc.layers[0].mask.as_ref().unwrap().data[0], 0);
    }

    #[test]
    fn vibrance_filter_and_isolate_layer_work() {
        // 1. Vibrance boosts muted blue more than skin tones when protect_skin = true!
        let muted_blue = apply_adjustment_rgb(
            &AdjustmentSpec::Vibrance { vibrance: 0.7, saturation: 0.0, protect_skin: true },
            [0.35, 0.40, 0.55],
        );
        let orig_blue_sat = 0.55 - 0.35;
        let new_blue_sat = muted_blue[2] - muted_blue[0];
        assert!(new_blue_sat > orig_blue_sat * 1.35, "Expected muted blue to gain strong vibrance");

        let skin = [0.76, 0.56, 0.44];
        let skin_prot = apply_adjustment_rgb(
            &AdjustmentSpec::Vibrance { vibrance: 0.7, saturation: 0.0, protect_skin: true },
            skin,
        );
        let skin_unprot = apply_adjustment_rgb(
            &AdjustmentSpec::Vibrance { vibrance: 0.7, saturation: 0.0, protect_skin: false },
            skin,
        );
        assert!(
            (skin_prot[0] - skin_prot[2]) < (skin_unprot[0] - skin_unprot[2]),
            "Expected protect_skin to gently restrain skin chroma boost"
        );

        // 2. Non-destructive Isolate Layer View shows ONLY isolated layer without altering visible flags!
        let mut doc = Document::from_image("Base", RgbaImage::new_solid(8, 8, [20, 40, 200, 255]));
        doc.add_layer("TopRed", RgbaImage::new_solid(8, 8, [220, 30, 30, 255]));
        let base_id = doc.layers[0].id;
        assert_eq!(doc.composite().data[0], 220); // TopRed covers Base normally
        assert!(doc.toggle_isolate_layer(base_id).is_some());
        assert_eq!(doc.composite().data[2], 200); // Only Base is visible while isolated!
        assert!(doc.layers[1].visible); // TopRed's own visible flag was NEVER mutated!
        assert!(doc.toggle_isolate_layer(base_id).is_some());
        assert_eq!(doc.composite().data[0], 220); // Restored cleanly!

        // 3. AgX Filmic Tone Mapping rolls bright highlights cleanly without NaN or clipping inversion!
        let agx = AdjustmentSpec::default_agx_filmic();
        let dark = apply_adjustment_rgb(&agx, [0.15, 0.12, 0.10]);
        let mid = apply_adjustment_rgb(&agx, [0.55, 0.45, 0.38]);
        let hi = apply_adjustment_rgb(&agx, [0.95, 0.85, 0.72]);
        assert!(dark[0] < mid[0] && mid[0] < hi[0] && hi[0] <= 1.0);

        // 4. 8-Hue Perceptual Color Mixer targets Blue without shifting Orange/Skin!
        let mut bands = [[0.0; 3]; 8];
        bands[5] = [0.0, 0.6, -0.3]; // Boost Blue saturation, darken Blue sky luminance
        let mixer = AdjustmentSpec::ColorMixer { bands };
        let sky_before = [0.22, 0.45, 0.82];
        let sky_after = apply_adjustment_rgb(&mixer, sky_before);
        assert!(sky_after[2] > sky_after[0] && sky_after[1] < sky_before[1]);
        let skin_before = [0.78, 0.58, 0.46];
        let skin_after = apply_adjustment_rgb(&mixer, skin_before);
        assert!((skin_after[0] - skin_before[0]).abs() < 0.02, "Blue band must NOT disturb portrait skin!");

        // 5. White Balance & Tint (Bradford Linear-Light Adaptation + Neutral Gray Eyedropper Solver!)
        let wb_id = AdjustmentSpec::default_white_balance();
        let gray = [0.55, 0.55, 0.55];
        let gray_id = apply_adjustment_rgb(&wb_id, gray);
        assert!((gray_id[0] - gray[0]).abs() < 1e-4 && (gray_id[1] - gray[1]).abs() < 1e-4 && (gray_id[2] - gray[2]).abs() < 1e-4);

        let wb_warm = AdjustmentSpec::WhiteBalance { temperature: 45.0, tint: 0.0, preserve_luma: true };
        let warmed = apply_adjustment_rgb(&wb_warm, gray);
        assert!(warmed[0] > warmed[2] + 0.08, "Positive temperature must warm neutral gray (R > B)");

        let wb_cool = AdjustmentSpec::WhiteBalance { temperature: -45.0, tint: 0.0, preserve_luma: true };
        let cooled = apply_adjustment_rgb(&wb_cool, gray);
        assert!(cooled[2] > cooled[0] + 0.08, "Negative temperature must cool neutral gray (B > R)");

        let wb_mag = AdjustmentSpec::WhiteBalance { temperature: 0.0, tint: 50.0, preserve_luma: true };
        let magenta = apply_adjustment_rgb(&wb_mag, gray);
        assert!(magenta[0] > magenta[1] && magenta[2] > magenta[1], "Positive tint must shift toward Magenta");

        // Neutral Eyedropper solver: neutralize a warm tungsten-cast gray card `[0.76, 0.65, 0.50]`!
        let cast = [0.76, 0.65, 0.50];
        let (stemp, stint) = solve_white_balance_from_rgb(cast);
        assert!(stemp < -10.0, "Warm tungsten cast must solve to negative (cooling) temperature, got {stemp}");
        let fixed = apply_adjustment_rgb(
            &AdjustmentSpec::WhiteBalance { temperature: stemp, tint: stint, preserve_luma: true },
            cast,
        );
        assert!(
            (fixed[0] - fixed[1]).abs() < 0.015 && (fixed[1] - fixed[2]).abs() < 0.015,
            "Neutral eyedropper must neutralize cast to gray, got {fixed:?}"
        );
    }

    #[test]
    fn kinema_native_adjustment_layers_render_and_serialize_cleanly() {
        // Synthetic portrait scene with warm skin patch + bright specular highlight + dark shadow
        let mut img = RgbaImage::new_solid(64, 64, [40, 48, 62, 255]);
        for y in 16..48 {
            for x in 16..48 {
                let p = (y * 64 + x) * 4;
                img.data[p] = 205;
                img.data[p + 1] = 158;
                img.data[p + 2] = 116;
                img.data[p + 3] = 255;
            }
        }
        // Bright specular lamp in upper-right corner for Kinema Neon anamorphic flare pickup
        for y in 6..12 {
            for x in 50..56 {
                let p = (y * 64 + x) * 4;
                img.data[p] = 255;
                img.data[p + 1] = 250;
                img.data[p + 2] = 240;
                img.data[p + 3] = 255;
            }
        }

        let mut doc = Document::from_image("Kinema Test", img);
        doc.add_adjustment_layer("Kinema Color Punch", AdjustmentSpec::default_kinema_color_punch());
        doc.add_adjustment_layer("Kinema Skin Perfector", AdjustmentSpec::default_kinema_skin_perfector());
        doc.add_adjustment_layer("Kinema Neon", AdjustmentSpec::default_kinema_neon());

        let comp = doc.composite();
        assert_eq!(comp.width, 64);
        assert_eq!(comp.height, 64);
        assert_eq!(comp.data.len(), 64 * 64 * 4);
        // Verify Anamorphic Cobalt flare brightened horizontal neighbors of the specular lamp (y=9, x=36)
        let flare_px = &comp.data[(9 * 64 + 36) * 4..(9 * 64 + 36) * 4 + 4];
        assert!(flare_px[2] > 62, "Expected Cobalt anamorphic flare streak to lift blue channel, got {flare_px:?}");

        // Verify serde JSON roundtrip (used by .kra sidecar persistence!)
        for layer in &doc.layers {
            if let LayerKind::Adjustment(ref spec) = layer.kind {
                let json = serde_json::to_string(spec).expect("serialize Kinema AdjustmentSpec");
                let back: AdjustmentSpec = serde_json::from_str(&json).expect("deserialize Kinema AdjustmentSpec");
                assert_eq!(*spec, back);
            }
        }
    }
}
