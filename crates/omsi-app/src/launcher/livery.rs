use omsi_render::{MaterialId, Renderer, Scene, TextureId};
use omsi_scene::VehicleRender;
use omsi_sim::VehicleType;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct PaintLayers {
    pub fill: Option<[u8; 3]>,
    pub stripe: Option<StripeLayer>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct StripeLayer {
    pub color: [u8; 3],
    pub width: f32,
    pub spacing: f32,
    pub angle: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct PaintTarget {
    pub id: String,
    pub label: String,
    texture: TextureId,
    base: omsi_texture::Image,
    layers: PaintLayers,
    bindings: Vec<(usize, usize, MaterialId)>,
}

impl PaintTarget {
    pub fn apply(
        &mut self,
        renderer: &Renderer,
        scene: &mut Scene,
        layers: PaintLayers,
    ) -> Result<(), String> {
        let image = composite(&self.base, &layers);
        if renderer.update_texture_mips(scene, self.texture, &image) {
            for &(instance, slot, base_material) in &self.bindings {
                let material = renderer
                    .add_material_retextured(scene, base_material, Some(self.texture))
                    .ok_or_else(|| "Could not refresh a painted material.".to_string())?;
                renderer.set_material(scene, instance, slot, material);
            }
        }
        self.layers = layers;
        Ok(())
    }
}

pub(crate) fn attach_targets(
    renderer: &Renderer,
    scene: &mut Scene,
    vehicle_type: &VehicleType,
    render: &VehicleRender,
    scheme: Option<usize>,
    root: &Path,
) -> Vec<PaintTarget> {
    let substitutions = scheme
        .map(|index| {
            vehicle_type
                .scheme_substitutions(index, omsi_texture::find_texture)
                .0
        })
        .unwrap_or_else(|| vehicle_type.default_substitutions(root));
    let dirs = vehicle_type.texture_dirs(root);
    let dirs_ref: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    let mut by_texture = HashMap::<TextureId, usize>::new();
    let mut targets = Vec::new();

    for (mesh_index, mesh) in vehicle_type.meshes.iter().enumerate() {
        let Some(&instance) = render.instances.get(mesh_index) else {
            continue;
        };
        for (slot, material_def) in mesh.materials.iter().enumerate() {
            let Some((ctc_name, default_texture)) =
                vehicle_type.model.ctc_textures.iter().find(|(_, texture)| {
                    texture
                        .trim()
                        .eq_ignore_ascii_case(material_def.texture.trim())
                })
            else {
                continue;
            };
            let Some(material_id) = scene
                .instances
                .get(instance)
                .and_then(|scene_instance| scene_instance.materials.get(slot))
                .copied()
            else {
                continue;
            };
            let Some((Some(base_texture_id), paintable)) =
                scene.materials.get(material_id).map(|material| {
                    (
                        material.texture,
                        material.alpha == omsi_render::AlphaMode::Opaque
                            && material.transmap.is_none()
                            && material.lightmap.is_none()
                            && material.nightmap.is_none(),
                    )
                })
            else {
                continue;
            };
            if !paintable
                || mesh.overrides.iter().any(|o| {
                    omsi_sim::vehicle::override_slot(&mesh.materials, o) == Some(slot)
                        && (o.transmap.is_some()
                            || o.use_script_texture.is_some()
                            || o.use_text_texture.is_some())
                })
            {
                continue;
            }

            let target_index = if let Some(&index) = by_texture.get(&base_texture_id) {
                index
            } else {
                let texture_name = substitutions
                    .get(&default_texture.to_ascii_lowercase())
                    .map(String::as_str)
                    .unwrap_or(default_texture);
                let Some(path) = omsi_texture::find_texture(texture_name, &dirs_ref) else {
                    log::warn!(
                        "Livery Studio: CTC texture '{ctc_name}' could not be found ({texture_name})"
                    );
                    continue;
                };
                let image = match omsi_texture::decode_file(&path) {
                    Ok(image) => image,
                    Err(error) => {
                        log::warn!(
                            "Livery Studio: could not decode CTC texture '{}' at {}: {error}",
                            ctc_name,
                            path.display()
                        );
                        continue;
                    }
                };
                if image.width < 2 || image.height < 2 {
                    log::warn!(
                        "Livery Studio: CTC texture '{}' is too small to edit",
                        ctc_name
                    );
                    continue;
                }
                let texture = renderer.add_texture(scene, &image, true);
                let index = targets.len();
                targets.push(PaintTarget {
                    id: index.to_string(),
                    label: format!(
                        "{ctc_name} · {}",
                        mesh.file.file_stem().unwrap_or_default().to_string_lossy()
                    ),
                    texture,
                    base: image,
                    layers: PaintLayers::default(),
                    bindings: Vec::new(),
                });
                by_texture.insert(base_texture_id, index);
                index
            };

            let Some(target) = targets.get(target_index) else {
                continue;
            };
            let Some(new_material) =
                renderer.add_material_retextured(scene, material_id, Some(target.texture))
            else {
                log::warn!("Livery Studio: could not create a paint material for '{ctc_name}'");
                continue;
            };
            renderer.set_material(scene, instance, slot, new_material);
            if let Some(target) = targets.get_mut(target_index) {
                target.bindings.push((instance, slot, material_id));
            }
        }
    }
    targets
}

pub(crate) fn composite(base: &omsi_texture::Image, layers: &PaintLayers) -> omsi_texture::Image {
    let mut rgba = base.rgba.clone();
    let stripe = layers.stripe.as_ref().map(StripeLayer::sanitized);
    let (sin, cos) = stripe
        .as_ref()
        .map(|s| s.angle.to_radians().sin_cos())
        .unwrap_or((0.0, 1.0));

    for y in 0..base.height {
        for x in 0..base.width {
            let offset = ((y * base.width + x) * 4) as usize;
            let original = [rgba[offset], rgba[offset + 1], rgba[offset + 2]];
            let mut color = original;
            if let Some(fill) = layers.fill {
                let luminance = (original[0] as f32 * 0.2126
                    + original[1] as f32 * 0.7152
                    + original[2] as f32 * 0.0722)
                    / 255.0;
                let shade = 0.28 + luminance * 0.72;
                for channel in 0..3 {
                    color[channel] = (color[channel] as f32 * 0.2
                        + fill[channel] as f32 * shade * 0.8)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
            if let Some(s) = &stripe {
                let u = (x as f32 + 0.5) / base.width as f32;
                let v = (y as f32 + 0.5) / base.height as f32;
                let phase = (u * cos + v * sin).rem_euclid(s.spacing);
                if phase < s.width {
                    for channel in 0..3 {
                        color[channel] = (color[channel] as f32 * 0.12
                            + s.color[channel] as f32 * 0.88)
                            .round() as u8;
                    }
                }
            }
            rgba[offset..offset + 3].copy_from_slice(&color);
        }
    }
    omsi_texture::Image {
        rgba,
        ..base.clone()
    }
}

impl StripeLayer {
    fn sanitized(&self) -> StripeLayer {
        let finite = |value: f32, fallback: f32| if value.is_finite() { value } else { fallback };
        StripeLayer {
            color: self.color,
            width: finite(self.width, 0.06).clamp(0.005, 0.45),
            spacing: finite(self.spacing, 0.25).clamp(0.02, 1.0),
            angle: finite(self.angle, 0.0).rem_euclid(360.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> omsi_texture::Image {
        omsi_texture::Image {
            width: 8,
            height: 8,
            rgba: vec![100, 100, 100, 173].repeat(64),
            has_alpha: true,
        }
    }

    #[test]
    fn empty_layers_preserve_the_base_exactly() {
        let image = sample();
        assert_eq!(composite(&image, &PaintLayers::default()).rgba, image.rgba);
    }

    #[test]
    fn fill_and_stripes_keep_alpha_and_change_uv_pixels() {
        let base = sample();
        let painted = composite(
            &base,
            &PaintLayers {
                fill: Some([220, 20, 30]),
                stripe: Some(StripeLayer {
                    color: [20, 40, 240],
                    width: 0.12,
                    spacing: 0.25,
                    angle: 0.0,
                }),
            },
        );
        assert!(
            painted
                .rgba
                .chunks_exact(4)
                .any(|p| p[0] > 100 && p[2] < 100)
        );
        assert!(painted.rgba.chunks_exact(4).any(|p| p[2] > 150));
        assert!(painted.rgba.chunks_exact(4).all(|p| p[3] == 173));
    }

    #[test]
    fn invalid_stripe_numbers_are_safely_bounded() {
        let stripe = StripeLayer {
            color: [0; 3],
            width: f32::NAN,
            spacing: 0.0,
            angle: f32::INFINITY,
        }
        .sanitized();
        assert_eq!(
            (stripe.width, stripe.spacing, stripe.angle),
            (0.06, 0.02, 0.0)
        );
    }
}
