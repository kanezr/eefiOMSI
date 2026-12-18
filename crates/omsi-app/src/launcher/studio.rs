use glam::{Mat4, Vec3};
use omsi_livery::{
    bake::{Bake, BusGeom, MeshIn, Outside, Zones},
    model::{self, Doc, History, Kind, PathNode, Place, Project, Side, StripeTemplate, Stroke},
    paint::{self, Canvas, Context, Worker},
    shapes::Raster,
};
use omsi_render::{MaterialId, Renderer, Scene, TextureId};
use omsi_sim::{VehicleInstance, VehicleType};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{mpsc::Receiver, Arc},
};

struct Binding {
    texture: TextureId,
    instance: usize,
    slot: usize,
    material: MaterialId,
}

struct Target {
    index: u8,
    label: String,
    file: String,
    width: u32,
    height: u32,
    base: PathBuf,
    slots: Vec<(usize, String)>,
    template: Option<[PathBuf; 2]>,
    textures: Vec<TextureId>,
    bindings: Vec<Binding>,
}

struct PartSource {
    ctc: Option<PathBuf>,
    setvars: Vec<(String, f32)>,
}

struct ExportTask {
    rx: Receiver<omsi_livery::export::Msg>,
    message: String,
    progress: f32,
    finished: bool,
    error: Option<String>,
}

pub(crate) struct Studio {
    project: Project,
    recovered: bool,
    history: History<Doc>,
    live_preview: Option<Doc>,
    live_preview_since: Option<u64>,
    live_brush_stroke: Option<(String, usize)>,
    live_pen_layer: Option<String>,
    geom: Arc<BusGeom>,
    outside: Arc<Outside>,
    canvases: Arc<Vec<Canvas>>,
    targets: Vec<Target>,
    parts: Vec<PartSource>,
    pictures: Arc<HashMap<String, Arc<Raster>>>,
    context: Context,
    worker: Worker,
    sequence: u64,
    pending: bool,
    root: PathBuf,
    project_dir: PathBuf,
    export: Option<ExportTask>,
}

impl Studio {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        scene: &Scene,
        vehicle: &VehicleInstance,
        render: &omsi_scene::VehicleRender,
        trailer_renders: &[omsi_scene::VehicleRender],
        scheme: Option<usize>,
        root: &Path,
        bus: &str,
        paint: &str,
        project_id: Option<&str>,
    ) -> Result<Studio, String> {
        let mut part_transforms = Vec::with_capacity(vehicle.trailers.len() + 1);
        let mut part_visibility = Vec::with_capacity(vehicle.trailers.len() + 1);
        let mut part_types = Vec::with_capacity(vehicle.trailers.len() + 1);
        let mut part_schemes = Vec::with_capacity(vehicle.trailers.len() + 1);
        let mut part_renders = Vec::with_capacity(vehicle.trailers.len() + 1);

        part_types.push(vehicle.ty.as_ref());
        part_schemes.push(scheme);
        part_renders.push(render);
        part_transforms.push(
            (0..vehicle.mesh_props.len())
                .map(|i| vehicle.mesh_local_transform(i))
                .collect::<Vec<_>>(),
        );
        part_visibility.push(vehicle.mesh_props.iter().map(|p| p.visible).collect::<Vec<_>>());

        for (i, trailer) in vehicle.trailers.iter().enumerate() {
            let Some(trailer_render) = trailer_renders.get(i) else {
                continue;
            };
            part_types.push(trailer.ty.as_ref());
            part_schemes.push(scheme.filter(|s| *s < trailer.ty.paint_schemes.len()));
            part_renders.push(trailer_render);
            let offset = Mat4::from_translation((trailer.position - vehicle.position).as_vec3());
            part_transforms.push(
                (0..trailer.mesh_props.len())
                    .map(|mesh| offset * trailer.mesh_local_transform(mesh))
                    .collect(),
            );
            part_visibility.push(trailer.mesh_props.iter().map(|p| p.visible).collect());
        }

        let parts: Vec<omsi_livery::PartIn<'_>> = (0..part_types.len())
            .map(|i| omsi_livery::PartIn {
                ty: part_types[i],
                scheme: part_schemes[i],
                visible: part_visibility[i].clone(),
                xf: part_transforms[i].clone(),
            })
            .collect();
        let (paint_textures, meshes, kept) = omsi_livery::bus_meshes(&parts);
        if paint_textures.is_empty() || meshes.is_empty() {
            return Err("This bus has no paintable CTC body textures.".into());
        }
        if paint_textures.len() > u8::MAX as usize {
            return Err("This bus has too many paintable textures for the livery studio.".into());
        }

        let geom_meshes: Vec<MeshIn<'_>> = meshes
            .iter()
            .map(|(_, _, mesh)| MeshIn {
                positions: mesh.positions,
                normals: mesh.normals,
                uvs: mesh.uvs,
                indices: mesh.indices,
                ranges: mesh.ranges,
                slots: mesh.slots.clone(),
                transform: mesh.transform,
            })
            .collect();
        let geom = Arc::new(BusGeom::build(&geom_meshes));
        if geom.tris.is_empty() {
            return Err("The bus has no visible paintable mesh triangles.".into());
        }
        let outside = Arc::new(Outside::build(&geom.tris));
        let mut targets: Vec<Target> = Vec::with_capacity(paint_textures.len());
        let mut canvases = Vec::with_capacity(paint_textures.len());

        for (target_index, texture) in paint_textures.into_iter().enumerate() {
            let base_path = resolve_base(root, &part_types, &part_schemes, &texture)?;
            let image = omsi_texture::decode_file(&base_path)
                .map_err(|error| format!("Could not open {}: {error}", base_path.display()))?;
            let (width, height) = model::edit_size(image.width, image.height);
            let rgba = if (width, height) == (image.width, image.height) {
                image.rgba
            } else {
                omsi_texture::bc::resize(&image.rgba, image.width, image.height, width, height)
            };
            let preview = omsi_texture::Image { width, height, rgba, has_alpha: image.has_alpha };
            let index = target_index as u8;
            let bake = Bake::build(&geom.tris, index, width, height, 0, height, &outside);
            let zones = Zones::of(&paint::outside_colours(&bake, &preview.rgba));
            let template_paths = omsi_livery::find_template(root, &texture.file);
            let template = template_paths.as_ref().and_then(|paths| {
                let [ma, mu] = omsi_livery::template_pictures(paths, width, height)?;
                Some(paint::Template::rows(&ma, &mu, width, 0, height))
            });
            let canvas = Canvas::with(bake, &preview.rgba, &zones).with_template(template);
            canvases.push(canvas);

            let mut target = Target {
                index,
                label: texture.file.clone(),
                file: texture.file,
                width,
                height,
                base: base_path,
                slots: texture.slots,
                template: template_paths,
                textures: Vec::new(),
                bindings: Vec::new(),
            };
            for (part_index, mesh_index, mesh) in &meshes {
                let Some(instance) = part_renders.get(*part_index).and_then(|r| r.instances.get(*mesh_index)).copied() else {
                    continue;
                };
                for (slot, paint_slot) in mesh.slots.iter().enumerate() {
                    if paint_slot.target != Some(index) {
                        continue;
                    }
                    let Some(material) = scene.instances.get(instance).and_then(|i| i.materials.get(slot)).copied() else {
                        continue;
                    };
                    let Some(texture_id) = scene.materials.get(material).and_then(|m| m.texture) else {
                        continue;
                    };
                    if !target.textures.contains(&texture_id) {
                        target.textures.push(texture_id);
                    }
                    if !target.bindings.iter().any(|b| b.instance == instance && b.slot == slot && b.texture == texture_id) {
                        target.bindings.push(Binding { texture: texture_id, instance, slot, material });
                    }
                }
            }
            if target.textures.is_empty() {
                log::warn!("Livery Studio: no displayed GPU texture was found for '{}'", target.file);
            }
            targets.push(target);
        }
        if targets.iter().all(|target| target.textures.is_empty()) {
            return Err("The bus's paint textures could not be attached to its showroom materials.".into());
        }
        if !kept.is_empty() {
            log::info!("Livery Studio: kept non-paintable bus meshes: {}", kept.join(", "));
        }

        let parts = part_types
            .iter()
            .zip(&part_schemes)
            .map(|(ty, scheme)| {
                let ctc = ty.model.ctc.first().map(|c| omsi_cfg::resolve_path(ty.def.dir(), &c.path));
                let setvars = scheme
                    .and_then(|i| ty.paint_schemes.get(i))
                    .map(|s| s.set_vars.clone())
                    .unwrap_or_default();
                PartSource { ctc, setvars }
            })
            .collect();

        let recovered_project = project_id
            .and_then(|id| {
                omsi_livery::projects()
                    .into_iter()
                    .find(|project| project.id == id && project.bus.eq_ignore_ascii_case(bus))
                    .and_then(|project| {
                        project_dir(&project.id)
                            .ok()
                            .and_then(|dir| omsi_livery::load_project(&dir))
                            .or(Some((project, false)))
                    })
            })
            .or_else(|| matching_project(bus, paint));
        let (project, recovered) = match recovered_project {
            Some(project) => project,
            None => {
                let start_paint = (!paint.trim().is_empty()).then(|| paint.to_string());
                (Project::new(model::new_id("project"), bus.to_string(), start_paint, omsi_livery::now_text()), false)
            }
        };
        let project_dir = project_dir(&project.id)?;
        let pictures = Arc::new(load_project_pictures(&project_dir, &project)?);
        let mirror = project.mirror.on.then_some(project.mirror.plane_x.unwrap_or(geom.dims.middle_x()));
        if canvases.is_empty() {
            return Err("No paintable texture canvas could be created.".into());
        }
        let first_target = targets.first().ok_or_else(|| "No paintable texture target could be created.".to_string())?;
        let density = omsi_livery::export::density_of(&geom, first_target.index, first_target.width, first_target.height);
        let context = Context { pictures: pictures.clone(), mirror, density, max_px: 512 };
        let canvases = Arc::new(canvases);
        let worker = Worker::start(canvases.clone(), geom.dims.clone())?;
        let mut studio = Studio {
            project,
            recovered,
            history: History::default(),
            live_preview: None,
            live_preview_since: None,
            live_brush_stroke: None,
            live_pen_layer: None,
            geom,
            outside,
            canvases,
            targets,
            parts,
            pictures,
            context,
            worker,
            sequence: 0,
            pending: true,
            root: root.to_path_buf(),
            project_dir,
            export: None,
        };
        studio.queue()?;
        Ok(studio)
    }

    pub(crate) fn targets(&self) -> Vec<Value> {
        self.targets
            .iter()
            .map(|target| {
                json!({
                    "id": target.index.to_string(),
                    "label": target.label,
                    "file": target.file,
                    "width": target.width,
                    "height": target.height
                })
            })
            .collect()
    }

    pub(crate) fn painting(&self) -> bool {
        self.pending
    }

    pub(crate) fn guide_bounds(&self) -> model::BusDims {
        self.geom.dims
    }

    pub(crate) fn hit(&self, origin: Vec3, direction: Vec3) -> Option<(Vec3, Vec3)> {
        let (index, point, normal, _) = self.geom.hit(origin, direction)?;
        let triangle = self.geom.tris.get(index)?;
        (triangle.target.is_some() && !triangle.keep && !triangle.glass).then_some((point, normal))
    }

    pub(crate) fn state(&self) -> Value {
        json!({
            "project": self.project,
            "targets": self.targets(),
            "canUndo": self.history.can_undo(),
            "canRedo": self.history.can_redo(),
            "recovered": self.recovered,
            "fonts": omsi_livery::shapes::font_names(),
            "shapes": omsi_livery::shapes::SHAPES,
            "export": self.export.as_ref().map(|task| json!({
                "message": task.message,
                "progress": task.progress,
                "finished": task.finished,
                "error": task.error
            }))
        })
    }

    pub(crate) fn action(
        &mut self,
        renderer: &Renderer,
        scene: &mut Scene,
        action: &str,
        data: &Value,
    ) -> Result<Value, String> {
        if action == "preview_layer" {
            return self.preview_layer(data);
        }
        if action == "commit_preview" {
            self.finish_live_preview()?;
            self.recovered = false;
            let _ = (renderer, scene);
            return Ok(self.state());
        }
        self.finish_live_preview()?;
        let before = self.project.doc();
        match action {
            "undo" => {
                let mut doc = self.project.doc();
                if self.history.undo(&mut doc) {
                    self.project.set_doc(doc);
                }
            }
            "redo" => {
                let mut doc = self.project.doc();
                if self.history.redo(&mut doc) {
                    self.project.set_doc(doc);
                }
            }
            "add_fill" => {
                self.require_layer_capacity()?;
                let colour = validated_colour(data)?;
                self.project.layers.push(model::layer("Colour fill", model::base_colour(&colour)));
            }
            "add_stripe" => {
                self.require_layer_capacity()?;
                let colour = validated_colour(data)?;
                let template = match data.get("template") {
                    Some(value) => serde_json::from_value::<StripeTemplate>(value.clone()).map_err(|_| "Choose a supported stripe template.".to_string())?,
                    None => StripeTemplate::Skirt,
                };
                let kind = model::stripe(template, &colour, &self.geom.dims);
                self.project.layers.push(model::layer(template.label(), kind));
            }
            "add_text" => {
                self.require_layer_capacity()?;
                let text = string(data, "text")?.trim();
                if text.chars().count() > 256 {
                    return Err("Text layers must contain 1 to 256 characters.".into());
                }
                let font = data.get("font").and_then(Value::as_str).unwrap_or(omsi_livery::shapes::DEFAULT_FONT);
                if !omsi_livery::shapes::font_names().iter().any(|name| name == font) {
                    return Err(format!("The font '{font}' is not installed."));
                }
                let height_cm = number(data, "heightCm", 30.0)?.clamp(2.0, 150.0);
                let side = side(data)?;
                let colour = validated_colour(data)?;
                let width = (omsi_livery::shapes::text_width(text, font) * height_cm / 100.0).clamp(0.1, 8.0);
                let place = self.default_place(side, width);
                let kind = Kind::Text {
                    text: text.to_string(),
                    font: font.to_string(),
                    height_cm,
                    colour,
                    outline: None,
                    spacing: 0.0,
                    gradient: None,
                    place,
                };
                self.project.layers.push(model::layer("Text", kind));
            }
            "add_shape" => {
                self.require_layer_capacity()?;
                let shape = data.get("shape").and_then(Value::as_str).unwrap_or("rechthoek");
                if !omsi_livery::shapes::SHAPES.iter().any(|(key, _)| *key == shape) {
                    return Err("Choose a supported shape.".into());
                }
                let colour = validated_colour(data)?;
                let side = side(data)?;
                let mut place = self.default_place(side, 0.8);
                place.height_m = Some(0.5);
                place.keep_ratio = false;
                let kind = Kind::Shape { shape: shape.to_string(), colour, outline: None, gradient: None, place };
                self.project.layers.push(model::layer("Shape", kind));
            }
            "add_brush" => {
                self.require_layer_capacity()?;
                let colour = validated_colour(data)?;
                self.project.layers.push(model::layer("Brush", Kind::Brush { colour, strokes: Vec::new() }));
            }
            "add_image" => self.add_image(data)?,
            "pen_path" => {
                self.require_layer_capacity()?;
                let hits = surface_hits(data)?;
                if hits.len() < 3 {
                    return Err("Draw at least three points on the bus to finish a pen path.".into());
                }
                let colour = validated_colour(data)?;
                let (place, nodes) = path_from_hits(&hits);
                self.project.layers.push(model::layer("Pen path", Kind::Path { nodes, colour, outline: None, gradient: None, place }));
            }
            "brush_stroke" => {
                let id = string(data, "id")?;
                let hits = surface_hits(data)?;
                if hits.is_empty() {
                    return Err("The brush stroke did not hit a paintable bus surface.".into());
                }
                let radius_cm = number(data, "radiusCm", 8.0)?.clamp(0.1, 100.0);
                let hardness = number(data, "hardness", 0.5)?.clamp(0.0, 1.0);
                let opacity = number(data, "opacity", 1.0)?.clamp(0.0, 1.0);
                let layer = self.project.layer_mut(id).ok_or_else(|| "Select a brush layer first.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before painting.".into());
                }
                let Kind::Brush { strokes, .. } = &mut layer.kind else {
                    return Err("Select a brush layer before painting.".into());
                };
                strokes.push(Stroke {
                    points: hits.iter().map(|(point, _)| point.to_array()).collect(),
                    normals: hits.iter().map(|(_, normal)| normal.to_array()).collect(),
                    radius_cm,
                    hardness,
                    opacity,
                    erase: false,
                });
            }
            "set_text" => {
                let id = string(data, "id")?;
                let text = string(data, "text")?.trim();
                if text.is_empty() || text.chars().count() > 256 {
                    return Err("Text layers must contain 1 to 256 characters.".into());
                }
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                let Kind::Text { text: current, .. } = &mut layer.kind else {
                    return Err("Select a text layer to edit its text.".into());
                };
                *current = text.to_string();
            }
            "set_font" => {
                let id = string(data, "id")?;
                let font = string(data, "font")?;
                if !omsi_livery::shapes::font_names().iter().any(|name| name == font) {
                    return Err(format!("The font '{font}' is not installed."));
                }
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                let Kind::Text { font: current, .. } = &mut layer.kind else {
                    return Err("Select a text layer to change its font.".into());
                };
                *current = font.to_string();
            }
            "set_shape" => {
                let id = string(data, "id")?;
                let shape = string(data, "shape")?;
                if !omsi_livery::shapes::SHAPES.iter().any(|(key, _)| *key == shape) {
                    return Err("Choose a supported shape.".into());
                }
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                let Kind::Shape { shape: current, .. } = &mut layer.kind else {
                    return Err("Select a shape layer to change its shape.".into());
                };
                *current = shape.to_string();
            }
            "set_stripe_template" => {
                let id = string(data, "id")?;
                let template = serde_json::from_value::<StripeTemplate>(Value::String(string(data, "template")?.to_string()))
                    .map_err(|_| "Choose a supported stripe template.".to_string())?;
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                let Kind::Stripe { colour, .. } = &layer.kind else {
                    return Err("Select a stripe layer to change its template.".into());
                };
                let colour = colour.clone();
                layer.kind = model::stripe(template, &colour, &self.geom.dims);
            }
            "image_white_clear" => {
                let id = string(data, "id")?;
                let white_clear = data.get("enabled").and_then(Value::as_bool).ok_or_else(|| "Invalid white-background setting.".to_string())?;
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                let Kind::Image { white_clear: current, .. } = &mut layer.kind else {
                    return Err("Select an image layer to change this setting.".into());
                };
                *current = white_clear;
            }
            "set_mirror" => {
                self.project.mirror.on = data.get("enabled").and_then(Value::as_bool).ok_or_else(|| "Invalid mirror setting.".to_string())?;
                self.context.mirror = self.project.mirror.on.then_some(self.project.mirror.plane_x.unwrap_or(self.geom.dims.middle_x()));
            }
            "transform" => {
                let id = string(data, "id")?;
                let side = side(data)?;
                let x = number(data, "x", 0.0)?;
                let y = number(data, "y", 0.0)?;
                let z = number(data, "z", 0.0)?;
                let width = number(data, "width", 1.0)?.clamp(0.02, 20.0);
                let height = number(data, "height", width)?.clamp(0.02, 20.0);
                let rotation = number(data, "rotation", 0.0)?.rem_euclid(360.0);
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                let place = layer.kind.place_mut().ok_or_else(|| "This layer has no surface transform.".to_string())?;
                place.side = side;
                place.centre = Vec3::new(x, y, z);
                place.width_m = width;
                place.height_m = Some(height);
                place.keep_ratio = false;
                place.rotation = rotation;
            }
            "move_surface" => {
                let id = string(data, "id")?;
                let (point, normal) = surface_hits(data)?.into_iter().next().ok_or_else(|| "The move did not hit a paintable bus surface.".to_string())?;
                let centre = surface_centre(point, normal, data, self.geom.dims)?;
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before moving it.".into());
                }
                let place = layer.kind.place_mut().ok_or_else(|| "This layer has no surface transform.".to_string())?;
                place.side = Side::of_normal(normal);
                place.centre = centre;
            }
            "set_colour" => {
                let id = string(data, "id")?;
                let colour = validated_colour(data)?;
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                if layer.kind.colour().is_none() {
                    return Err("This layer does not have an editable colour.".into());
                }
                layer.kind.set_colour(colour);
            }
            "toggle" | "lock" => {
                let id = string(data, "id")?;
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if action == "toggle" {
                    layer.visible = !layer.visible;
                } else {
                    layer.locked = !layer.locked;
                }
            }
            "rename_layer" => {
                let id = string(data, "id")?;
                let name = string(data, "name")?.trim();
                if name.is_empty() || name.len() > 64 {
                    return Err("Layer names must be between 1 and 64 characters.".into());
                }
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                layer.name = name.to_string();
            }
            "set_opacity" => {
                let id = string(data, "id")?;
                let opacity = data.get("opacity").and_then(Value::as_f64).ok_or_else(|| "Invalid layer opacity.".to_string())? as f32;
                if !opacity.is_finite() {
                    return Err("Layer opacity must be a finite number.".into());
                }
                let layer = self.project.layer_mut(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if layer.locked {
                    return Err("Unlock this layer before editing it.".into());
                }
                layer.opacity = opacity.clamp(0.0, 1.0);
            }
            "delete" => {
                let id = string(data, "id")?;
                let index = self.project.index_of(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if self.project.layers[index].locked {
                    return Err("Unlock this layer before deleting it.".into());
                }
                self.project.layers.remove(index);
            }
            "reorder" => {
                let id = string(data, "id")?;
                let to = data.get("to").and_then(Value::as_u64).ok_or_else(|| "Invalid layer position.".to_string())? as usize;
                let from = self.project.index_of(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
                if self.project.layers[from].locked {
                    return Err("Unlock this layer before moving it.".into());
                }
                model::reorder(&mut self.project.layers, from, to);
            }
            "rename_project" => {
                let name = string(data, "name")?.trim();
                if name.len() > model::NAME_MAX {
                    return Err(format!("Livery names may contain at most {} characters.", model::NAME_MAX));
                }
                self.project.name = name.to_string();
            }
            _ => return Err(format!("Unknown livery action: {action}")),
        }
        self.context.mirror = self.project.mirror.on.then_some(self.project.mirror.plane_x.unwrap_or(self.geom.dims.middle_x()));
        let changed = before != self.project.doc();
        if changed {
            commit_history_change(&mut self.history, action, before, &self.project.doc());
            self.queue()?;
        }
        self.persist()?;
        self.recovered = false;
        let _ = (renderer, scene);
        Ok(self.state())
    }

    fn default_place(&self, side: Side, width: f32) -> Place {
        let dims = self.geom.dims;
        let mut centre = (dims.min + dims.max) * 0.5;
        match side {
            Side::L => centre.x = dims.min.x,
            Side::R => centre.x = dims.max.x,
            Side::V => centre.y = dims.max.y,
            Side::A => centre.y = dims.min.y,
            Side::D => centre.z = dims.max.z,
        }
        let (_, _, normal) = side.axes();
        Place::new(side, centre + normal * 0.01, width)
    }

    fn add_image(&mut self, data: &Value) -> Result<(), String> {
        self.require_layer_capacity()?;
        let side = side(data)?;
        let source = data.get("path").and_then(Value::as_str).map(PathBuf::from);
        let name = data
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| source.as_ref().and_then(|path| path.file_name()).and_then(|name| name.to_str()).map(str::to_string))
            .ok_or_else(|| "Choose an image file.".to_string())?;
        let extension = Path::new(&name).extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "tga" | "dds" | "svg") {
            return Err("Choose a PNG, JPG, BMP, TGA, DDS, or SVG image.".into());
        }
        let bytes = if let Some(source) = source {
            let metadata = std::fs::metadata(&source).map_err(|error| format!("{}: {error}", source.display()))?;
            if metadata.len() > 20 * 1024 * 1024 {
                return Err("Images must be 20 MB or smaller.".into());
            }
            std::fs::read(&source).map_err(|error| format!("{}: {error}", source.display()))?
        } else {
            let encoded = string(data, "base64")?;
            if encoded.len() > 28 * 1024 * 1024 {
                return Err("Images must be 20 MB or smaller.".into());
            }
            omsi_plugin::api::json::unbase64(encoded).ok_or_else(|| "The selected image data is invalid.".to_string())?
        };
        if bytes.len() > 20 * 1024 * 1024 {
            return Err("Images must be 20 MB or smaller.".into());
        }
        let raster = omsi_livery::shapes::decode_image(&bytes, &name)?;
        let key = format!("{}.{}", model::new_id("image"), extension);
        let image_dir = self.project_dir.join("beelden");
        std::fs::create_dir_all(&image_dir).map_err(|error| format!("{}: {error}", image_dir.display()))?;
        std::fs::write(image_dir.join(&key), &bytes).map_err(|error| format!("Could not save the image asset: {error}"))?;

        let mut pictures = (*self.pictures).clone();
        pictures.insert(key.clone(), Arc::new(raster.clone()));
        self.pictures = Arc::new(pictures);
        self.context.pictures = self.pictures.clone();

        let width = 1.2;
        let mut place = self.default_place(side, width);
        place.height_m = Some(width * raster.h as f32 / raster.w.max(1) as f32);
        let kind = Kind::Image { image: key, white_clear: false, aspect: Some(raster.h as f32 / raster.w.max(1) as f32), place };
        self.project.layers.push(model::layer(Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("Image"), kind));
        Ok(())
    }

    pub(crate) fn save(&mut self) -> Result<Value, String> {
        self.finish_live_preview()?;
        self.persist()?;
        self.recovered = false;
        Ok(self.state())
    }

    pub(crate) fn start_export(&mut self) -> Result<Value, String> {
        self.finish_live_preview()?;
        if self.export.as_ref().is_some_and(|task| !task.finished) {
            return Err("A livery export is already running.".into());
        }
        if let Some(error) = model::name_error(&self.project.name, []) {
            return Err(error.message());
        }
        let content = omsi_launcher_lib::content_dir().ok_or_else(|| "Choose a game installation before exporting a livery.".to_string())?;
        let mut parts = Vec::with_capacity(self.parts.len());
        let mut output_dirs = Vec::new();
        for source in &self.parts {
            let part = match &source.ctc {
                Some(ctc) => {
                    let ctc_dir = export_ctc_dir(ctc, &self.root, &content)?;
                    output_dirs.push(ctc_dir.clone());
                    Some(omsi_livery::export::Part { ctc_dir, setvars: source.setvars.clone() })
                }
                None => None,
            };
            parts.push(part);
        }
        let Some(first_dir) = output_dirs.first() else {
            return Err("This bus has no CTC folder, so the game cannot offer an exported livery.".into());
        };
        for dir in &output_dirs {
            std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        }
        let number = self.project.placed.as_ref().map(|placed| placed.nnnn).unwrap_or_else(|| {
            let source = self.parts.iter().find_map(|p| p.ctc.as_deref()).map(omsi_livery::export::next_number).unwrap_or(1);
            source.max(omsi_livery::export::next_number(first_dir))
        });
        let targets = self.targets.iter().map(|target| omsi_livery::export::Target {
            index: target.index,
            default: target.file.clone(),
            slots: target.slots.clone(),
            base: target.base.clone(),
            template: target.template.clone(),
        }).collect();
        let zones = self.canvases.iter().map(|canvas| canvas.zones.clone()).collect();
        let job = omsi_livery::export::Job {
            name: self.project.name.clone(),
            nnnn: number,
            date: omsi_livery::today(),
            content,
            parts,
            targets,
            geom: self.geom.clone(),
            outside: self.outside.clone(),
            zones: Arc::new(zones),
            layers: self.project.layers.clone(),
            pictures: self.pictures.clone(),
            mirror: self.context.mirror,
            old: self.project.placed.as_ref().map(|placed| placed.files.clone()).unwrap_or_default(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("livery export".into())
            .spawn(move || omsi_livery::export::run(job, tx))
            .map_err(|error| format!("Could not start the livery export: {error}"))?;
        self.export = Some(ExportTask { rx, message: "Preparing export".into(), progress: 0.0, finished: false, error: None });
        Ok(self.state())
    }

    pub(crate) fn poll_export(&mut self) -> Result<Value, String> {
        let completed = self.export.as_mut().is_some_and(|task| collect_export(task, &mut self.project));
        if completed {
            self.persist()?;
        }
        Ok(self.state())
    }

    pub(crate) fn apply_completed(&mut self, renderer: &Renderer, scene: &mut Scene) -> Result<bool, String> {
        let mut changed = false;
        loop {
            match self.worker.rx.try_recv() {
                Ok(done) => {
                    let current = done.seq == self.sequence;
                    let active_preview = self.live_preview_since.is_some_and(|start| done.seq >= start);
                    if !current && !active_preview {
                        continue;
                    }
                    if current {
                        self.pending = false;
                    }
                    for (i, rgba) in done.pictures.into_iter().enumerate() {
                        let Some(target) = self.targets.get_mut(i) else {
                            continue;
                        };
                        let Some(canvas) = self.canvases.get(i) else {
                            continue;
                        };
                        let image = omsi_texture::Image {
                            width: target.width,
                            height: target.height,
                            rgba,
                            has_alpha: canvas.alpha,
                        };
                        for &texture in &target.textures {
                            let recreated = renderer.update_texture_mips(scene, texture, &image);
                            if recreated {
                                for binding in target.bindings.iter().filter(|b| b.texture == texture) {
                                    let material = renderer
                                        .add_material_retextured(scene, binding.material, Some(texture))
                                        .ok_or_else(|| format!("Could not refresh the material for '{}'.", target.file))?;
                                    renderer.set_material(scene, binding.instance, binding.slot, material);
                                }
                            }
                        }
                        changed = true;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err("The livery painter stopped unexpectedly.".into()),
            }
        }
        Ok(changed)
    }

    fn queue(&mut self) -> Result<(), String> {
        self.queue_with(None)
    }

    fn queue_with(&mut self, moving: Option<(usize, u64)>) -> Result<(), String> {
        self.sequence = self.sequence.wrapping_add(1);
        self.worker.send(paint::Job {
            seq: self.sequence,
            layers: self.project.layers.clone(),
            cx: self.context.clone(),
            moving,
        })?;
        self.pending = true;
        Ok(())
    }

    fn preview_layer(&mut self, data: &Value) -> Result<Value, String> {
        let property = string(data, "property")?;
        if property == "pen_path" {
            return self.preview_pen_path(data);
        }
        let id = string(data, "id")?;
        let layer_index = self.project.index_of(id).ok_or_else(|| "That layer no longer exists.".to_string())?;
        let starting = self.live_preview.is_none();
        let before = starting.then(|| self.project.doc());
        let existing_stroke = self.live_brush_stroke.as_ref().filter(|(layer_id, _)| layer_id == id).map(|(_, index)| *index);
        let mut active_stroke_index = None;
        let changed = {
            let layer = self.project.layers.get_mut(layer_index).ok_or_else(|| "That layer no longer exists.".to_string())?;
            if layer.locked {
                return Err("Unlock this layer before editing it.".into());
            }
            match property {
                "opacity" => {
                    let opacity = number(data, "opacity", 1.0)?.clamp(0.0, 1.0);
                    let changed = layer.opacity != opacity;
                    layer.opacity = opacity;
                    changed
                }
                "colour" => {
                    let colour = validated_colour(data)?;
                    if layer.kind.colour().is_none() {
                        return Err("This layer does not have an editable colour.".into());
                    }
                    let changed = layer.kind.colour() != Some(colour.as_str());
                    layer.kind.set_colour(colour);
                    changed
                }
                "text" => {
                    let text = string(data, "text")?.trim();
                    if text.chars().count() > 256 {
                        return Err("Text layers may contain at most 256 characters.".into());
                    }
                    let Kind::Text { text: current, .. } = &mut layer.kind else {
                        return Err("Select a text layer to edit its text.".into());
                    };
                    let changed = current != text;
                    *current = text.to_string();
                    changed
                }
                "transform" => {
                    let side = side(data)?;
                    let x = number(data, "x", 0.0)?;
                    let y = number(data, "y", 0.0)?;
                    let z = number(data, "z", 0.0)?;
                    let width = number(data, "width", 1.0)?.clamp(0.02, 20.0);
                    let height = number(data, "height", width)?.clamp(0.02, 20.0);
                    let rotation = number(data, "rotation", 0.0)?.rem_euclid(360.0);
                    let place = layer.kind.place_mut().ok_or_else(|| "This layer has no surface transform.".to_string())?;
                    let centre = Vec3::new(x, y, z);
                    let changed = place.side != side
                        || place.centre != centre
                        || place.width_m != width
                        || place.height_m != Some(height)
                        || place.rotation != rotation;
                    place.side = side;
                    place.centre = centre;
                    place.width_m = width;
                    place.height_m = Some(height);
                    place.keep_ratio = false;
                    place.rotation = rotation;
                    changed
                }
                "brush_stroke" => {
                    let hits = surface_hits(data)?;
                    if hits.is_empty() {
                        return Err("The brush stroke did not hit a paintable bus surface.".into());
                    }
                    let stroke = Stroke {
                        points: hits.iter().map(|(point, _)| point.to_array()).collect(),
                        normals: hits.iter().map(|(_, normal)| normal.to_array()).collect(),
                        radius_cm: number(data, "radiusCm", 8.0)?.clamp(0.1, 100.0),
                        hardness: number(data, "hardness", 0.5)?.clamp(0.0, 1.0),
                        opacity: number(data, "opacity", 1.0)?.clamp(0.0, 1.0),
                        erase: false,
                    };
                    let Kind::Brush { strokes, .. } = &mut layer.kind else {
                        return Err("Select a brush layer before painting.".into());
                    };
                    let (index, changed) = update_preview_stroke(strokes, existing_stroke, stroke);
                    active_stroke_index = Some(index);
                    changed
                }
                "move_surface" => {
                    let (point, normal) = surface_hits(data)?.into_iter().next().ok_or_else(|| "The move did not hit a paintable bus surface.".to_string())?;
                    let place = layer.kind.place_mut().ok_or_else(|| "This layer has no surface transform.".to_string())?;
                    let side = Side::of_normal(normal);
                    let centre = surface_centre(point, normal, data, self.geom.dims)?;
                    let changed = place.side != side || place.centre != centre;
                    place.side = side;
                    place.centre = centre;
                    changed
                }
                _ => return Err(format!("Unknown live layer property: {property}")),
            }
        };
        if let Some(index) = active_stroke_index {
            self.live_brush_stroke = Some((id.to_string(), index));
        }
        if !changed {
            return Ok(json!({ "previewing": false }));
        }
        if let Some(before) = before {
            self.live_preview = Some(before);
        }
        let mut key = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut key);
        self.queue_with(Some((layer_index, key.finish())))?;
        if starting {
            self.live_preview_since = Some(self.sequence);
        }
        Ok(json!({ "previewing": true }))
    }

    fn preview_pen_path(&mut self, data: &Value) -> Result<Value, String> {
        let hits = surface_hits(data)?;
        if hits.len() < 3 {
            return Ok(json!({ "previewing": false }));
        }
        let colour = validated_colour(data)?;
        let (place, nodes) = path_from_hits(&hits);
        let starting = self.live_preview.is_none();
        let before = starting.then(|| self.project.doc());
        let (layer_index, id, changed) = if let Some(id) = self.live_pen_layer.clone() {
            let layer_index = self.project.index_of(&id).ok_or_else(|| "The live pen layer no longer exists.".to_string())?;
            let layer = self.project.layers.get_mut(layer_index).ok_or_else(|| "The live pen layer no longer exists.".to_string())?;
            if layer.locked {
                return Err("Unlock this layer before editing it.".into());
            }
            let Kind::Path { nodes: current_nodes, colour: current_colour, place: current_place, .. } = &mut layer.kind else {
                return Err("The live pen layer is no longer a path.".into());
            };
            let changed = *current_nodes != nodes || *current_colour != colour || *current_place != place;
            *current_nodes = nodes;
            *current_colour = colour;
            *current_place = place;
            (layer_index, id, changed)
        } else {
            self.require_layer_capacity()?;
            let layer = model::layer("Pen path", Kind::Path { nodes, colour, outline: None, gradient: None, place });
            let id = layer.id.clone();
            self.project.layers.push(layer);
            self.live_pen_layer = Some(id.clone());
            (self.project.layers.len() - 1, id, true)
        };
        if !changed {
            return Ok(json!({ "previewing": false }));
        }
        if let Some(before) = before {
            self.live_preview = Some(before);
        }
        let mut key = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut key);
        self.queue_with(Some((layer_index, key.finish())))?;
        if starting {
            self.live_preview_since = Some(self.sequence);
        }
        Ok(json!({ "previewing": true }))
    }

    fn finish_live_preview(&mut self) -> Result<(), String> {
        let Some(before) = self.live_preview.take() else {
            self.live_preview_since = None;
            self.live_brush_stroke = None;
            self.live_pen_layer = None;
            return Ok(());
        };
        self.live_preview_since = None;
        self.live_brush_stroke = None;
        self.live_pen_layer = None;
        let after = self.project.doc();
        if before != after {
            self.history.commit(before, &after);
            self.persist()?;
        }
        Ok(())
    }

    fn persist(&mut self) -> Result<(), String> {
        self.project.saved = omsi_livery::now_text();
        let dir = project_dir(&self.project.id)?;
        std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        omsi_livery::write_project(&dir, &self.project).map_err(|error| format!("{}: {error}", dir.display()))
    }

    fn require_layer_capacity(&self) -> Result<(), String> {
        if self.project.layers.len() >= 128 {
            Err("A project can contain at most 128 layers.".into())
        } else {
            Ok(())
        }
    }

}

fn collect_export(task: &mut ExportTask, project: &mut Project) -> bool {
    loop {
        match task.rx.try_recv() {
            Ok(omsi_livery::export::Msg::Progress(message, progress)) => {
                task.message = message;
                task.progress = progress.clamp(0.0, 1.0);
            }
            Ok(omsi_livery::export::Msg::Done(files)) => {
                project.placed = Some(omsi_livery::placed_after(project, files));
                task.message = "Export complete".into();
                task.progress = 1.0;
                task.finished = true;
                return true;
            }
            Ok(omsi_livery::export::Msg::Failed(error)) => {
                task.message = "Export failed".into();
                task.finished = true;
                task.error = Some(error);
                return false;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if !task.finished {
                    task.finished = true;
                    task.error = Some("The livery export stopped without returning a result.".into());
                }
                return false;
            }
        }
    }
}

fn export_ctc_dir(ctc: &Path, root: &Path, content: &Path) -> Result<PathBuf, String> {
    let ctc_dir = if omsi_livery::export::relative_to(ctc, content).is_some() {
        ctc.to_path_buf()
    } else {
        let relative = omsi_livery::export::relative_to(ctc, root).ok_or_else(|| {
            format!("The bus's CTC folder is outside both the game installation and the writable content directory: {}", ctc.display())
        })?;
        content.join(relative)
    };
    if !omsi_livery::export::inside(&ctc_dir, content) {
        return Err("The bus's CTC folder resolves outside the writable content directory.".into());
    }
    Ok(ctc_dir)
}

fn commit_history_change<T: Clone + PartialEq>(history: &mut History<T>, action: &str, before: T, after: &T) {
    if !matches!(action, "undo" | "redo") {
        history.commit(before, after);
    }
}

fn resolve_base(
    root: &Path,
    parts: &[&VehicleType],
    schemes: &[Option<usize>],
    texture: &omsi_livery::PaintTexture,
) -> Result<PathBuf, String> {
    let part = texture.slots.first().map(|(part, _)| *part).unwrap_or(0);
    let ty = parts.get(part).ok_or_else(|| format!("The texture '{}' belongs to an unknown bus part.", texture.file))?;
    let scheme = schemes.get(part).copied().flatten();
    let substitutions = scheme
        .map(|index| ty.scheme_substitutions(index, omsi_texture::find_texture).0)
        .unwrap_or_else(|| ty.default_substitutions(root));
    let name = substitutions.get(&texture.file.to_ascii_lowercase()).map(String::as_str).unwrap_or(&texture.file);
    let dirs = ty.texture_dirs(root);
    let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    omsi_texture::find_texture(name, &dirs).ok_or_else(|| format!("The bus texture '{}' could not be found.", name))
}

fn load_project_pictures(dir: &Path, project: &Project) -> Result<HashMap<String, Arc<Raster>>, String> {
    let mut pictures = HashMap::new();
    for layer in &project.layers {
        let Kind::Image { image, .. } = &layer.kind else {
            continue;
        };
        if image.is_empty() || !image.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
            return Err("The project contains an invalid image asset name.".into());
        }
        let path = dir.join("beelden").join(image);
        let bytes = std::fs::read(&path).map_err(|error| format!("Could not restore project image {}: {error}", path.display()))?;
        let raster = omsi_livery::shapes::decode_image(&bytes, &path.to_string_lossy())?;
        pictures.insert(image.clone(), Arc::new(raster));
    }
    Ok(pictures)
}

fn path_from_hits(hits: &[(Vec3, Vec3)]) -> (Place, Vec<PathNode>) {
    let side = Side::of_normal(hits.iter().map(|(_, normal)| *normal).sum::<Vec3>().normalize_or(Vec3::Z));
    let (u, v, n) = side.axes();
    let points: Vec<(f32, f32, f32)> = hits.iter().map(|(point, _)| (point.dot(u), point.dot(v), point.dot(n))).collect();
    let min_u = points.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let max_u = points.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let min_v = points.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let max_v = points.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
    let width = (max_u - min_u).max(0.08);
    let height = (max_v - min_v).max(0.08);
    let depth = points.iter().map(|p| p.2).sum::<f32>() / points.len() as f32 + 0.01;
    let centre = u * ((min_u + max_u) * 0.5) + v * ((min_v + max_v) * 0.5) + n * depth;
    let nodes = points
        .iter()
        .map(|p| PathNode {
            p: [((p.0 - min_u) / width).clamp(0.0, 1.0), (1.0 - (p.1 - min_v) / height).clamp(0.0, 1.0)],
            c1: None,
            c2: None,
        })
        .collect();
    let mut place = Place::new(side, centre, width);
    place.height_m = Some(height);
    place.keep_ratio = false;
    (place, nodes)
}

fn surface_hits(data: &Value) -> Result<Vec<(Vec3, Vec3)>, String> {
    let hits = data.get("hits").and_then(Value::as_array).ok_or_else(|| "No paintable surface points were provided.".to_string())?;
    hits.iter()
        .map(|hit| {
            let point: [f32; 3] = serde_json::from_value(hit.get("point").cloned().unwrap_or(Value::Null)).map_err(|_| "Invalid surface position.".to_string())?;
            let normal: [f32; 3] = serde_json::from_value(hit.get("normal").cloned().unwrap_or(Value::Null)).map_err(|_| "Invalid surface normal.".to_string())?;
            let (point, normal) = (Vec3::from_array(point), Vec3::from_array(normal));
            if !point.is_finite() || !normal.is_finite() || normal.length_squared() < 0.5 {
                return Err("Invalid surface point.".into());
            }
            Ok((point, normal.normalize()))
        })
        .collect()
}

fn update_preview_stroke(strokes: &mut Vec<Stroke>, current: Option<usize>, stroke: Stroke) -> (usize, bool) {
    let index = current.filter(|index| *index < strokes.len()).unwrap_or(strokes.len());
    if index == strokes.len() {
        strokes.push(stroke);
        (index, true)
    } else if strokes[index] != stroke {
        strokes[index] = stroke;
        (index, true)
    } else {
        (index, false)
    }
}

fn side(data: &Value) -> Result<Side, String> {
    data.get("side")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| "Choose a valid bus side.".to_string())
        .map(|side: Option<Side>| side.unwrap_or(Side::L))
}

fn number(data: &Value, key: &str, default: f32) -> Result<f32, String> {
    let value = match data.get(key) {
        Some(value) => value.as_f64().ok_or_else(|| format!("{key} must be a number."))? as f32,
        None => default,
    };
    value.is_finite().then_some(value).ok_or_else(|| format!("{key} must be a finite number."))
}

fn matching_project(bus: &str, paint: &str) -> Option<(Project, bool)> {
    let candidate = omsi_livery::projects()
        .into_iter()
        .find(|project| project.bus.eq_ignore_ascii_case(bus) && project.start_paint.as_deref().unwrap_or("").eq_ignore_ascii_case(paint))?;
    let dir = project_dir(&candidate.id).ok()?;
    omsi_livery::load_project(&dir).or(Some((candidate, false)))
}

fn project_dir(id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("The project ID contains invalid path characters.".into());
    }
    Ok(omsi_livery::projects_dir().join(id))
}

fn string<'a>(data: &'a Value, key: &str) -> Result<&'a str, String> {
    data.get(key).and_then(Value::as_str).ok_or_else(|| format!("Missing or invalid {key}."))
}

fn surface_centre(point: Vec3, normal: Vec3, data: &Value, dims: model::BusDims) -> Result<Vec3, String> {
    let centre = point + normal * 0.01;
    if !data.get("snap").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(centre);
    }
    let tolerance = number(data, "snapTolerance", 0.12)?.clamp(0.01, 0.5);
    Ok(snap_surface_point(centre, normal, dims, tolerance))
}

fn snap_surface_point(mut point: Vec3, normal: Vec3, dims: model::BusDims, tolerance: f32) -> Vec3 {
    let middle = (dims.min + dims.max) * 0.5;
    let x_guides = [dims.min.x, middle.x, dims.max.x, f32::NAN];
    let y_guides = [dims.min.y, middle.y, dims.max.y, f32::NAN];
    let z_guides = [dims.min.z, middle.z, dims.max.z, dims.window.unwrap_or(f32::NAN)];
    let abs = normal.abs();
    if abs.x >= abs.y && abs.x >= abs.z {
        point.y = snap_axis(point.y, y_guides, tolerance);
        point.z = snap_axis(point.z, z_guides, tolerance);
    } else if abs.y >= abs.z {
        point.x = snap_axis(point.x, x_guides, tolerance);
        point.z = snap_axis(point.z, z_guides, tolerance);
    } else {
        point.x = snap_axis(point.x, x_guides, tolerance);
        point.y = snap_axis(point.y, y_guides, tolerance);
    }
    point
}

fn snap_axis(value: f32, guides: [f32; 4], tolerance: f32) -> f32 {
    guides
        .into_iter()
        .filter(|guide| guide.is_finite())
        .min_by(|a, b| (value - a).abs().total_cmp(&(value - b).abs()))
        .filter(|guide| (value - guide).abs() <= tolerance)
        .unwrap_or(value)
}

fn validated_colour(data: &Value) -> Result<String, String> {
    let colour = string(data, "colour")?;
    let rgb = model::parse_hex(colour).ok_or_else(|| "Choose a valid six-digit hex colour.".to_string())?;
    Ok(model::hex(rgb))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pen_path_keeps_surface_dimensions_and_normalized_nodes() {
        let hits = [
            (Vec3::new(-1.0, -3.0, 1.0), Vec3::NEG_X),
            (Vec3::new(-1.0, -1.0, 1.0), Vec3::NEG_X),
            (Vec3::new(-1.0, -1.0, 2.0), Vec3::NEG_X),
            (Vec3::new(-1.0, -3.0, 2.0), Vec3::NEG_X),
        ];

        let (place, nodes) = path_from_hits(&hits);

        assert_eq!(place.side, Side::L);
        assert_eq!(place.width_m, 2.0);
        assert_eq!(place.height_m, Some(1.0));
        assert_eq!(nodes.len(), hits.len());
        assert!(nodes.iter().all(|node| node.p.iter().all(|coordinate| (0.0..=1.0).contains(coordinate))));
        assert_eq!(nodes.first().unwrap().p, [1.0, 1.0]);
    }

    #[test]
    fn numeric_inputs_reject_strings_without_changing_optional_defaults() {
        assert_eq!(number(&json!({}), "width", 2.0).unwrap(), 2.0);
        assert_eq!(number(&json!({"width": 1.5}), "width", 2.0).unwrap(), 1.5);
        assert!(number(&json!({"width": "1.5"}), "width", 2.0).is_err());
    }

    #[test]
    fn surface_snapping_uses_bus_level_guides_within_tolerance() {
        let dims = model::BusDims { min: Vec3::new(-1.0, -5.0, 0.0), max: Vec3::new(1.0, 5.0, 4.0), window: Some(2.5) };
        let point = Vec3::new(-1.0, 1.05, 2.42);
        let snapped = snap_surface_point(point, Vec3::NEG_X, dims, 0.12);
        assert_eq!(snapped, Vec3::new(-1.0, 1.05, 2.5));
        assert_eq!(snap_surface_point(point, Vec3::NEG_X, dims, 0.02), point);
    }

    #[test]
    fn a_closed_export_channel_does_not_replace_its_success_result() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(omsi_livery::export::Msg::Done(vec!["Vehicles/Bus/Texture/~LiveryStudio_0003_test.cti".into()])).unwrap();
        drop(tx);
        let mut task = ExportTask { rx, message: "Exporting".into(), progress: 0.9, finished: false, error: None };
        let mut project = Project::new("project".into(), "Vehicles/Bus/bus.bus".into(), None, "now".into());

        assert!(collect_export(&mut task, &mut project));
        assert_eq!(task.message, "Export complete");
        assert!(task.finished);
        assert!(task.error.is_none());
        assert_eq!(project.placed.as_ref().map(|placed| placed.nnnn), Some(3));
    }

    #[test]
    fn reexport_uses_a_ctc_folder_already_resolved_inside_content() {
        let root = Path::new("C:\\OMSI 2");
        let content = Path::new("C:\\Users\\User\\Documents\\OMSI 2");
        let ctc = content.join("Vehicles\\Bus\\Texture");
        assert_eq!(export_ctc_dir(&ctc, root, content).unwrap(), ctc);
    }

    #[test]
    fn first_export_rebases_a_game_ctc_folder_into_content() {
        let root = Path::new("C:\\OMSI 2");
        let content = Path::new("C:\\Users\\User\\Documents\\OMSI 2");
        let ctc = root.join("Vehicles\\Bus\\Texture");
        assert_eq!(export_ctc_dir(&ctc, root, content).unwrap(), content.join("Vehicles\\Bus\\Texture"));
    }

    #[test]
    fn export_rejects_a_ctc_folder_outside_game_and_content_roots() {
        let root = Path::new("game");
        let content = Path::new("content");
        assert!(export_ctc_dir(Path::new("other/Vehicles/Bus/Texture"), root, content).is_err());
    }

    #[test]
    fn live_brush_updates_replace_the_active_stroke_instead_of_adding_another() {
        let stroke = |x| Stroke {
            points: vec![[x, 0.0, 0.0]],
            normals: vec![[1.0, 0.0, 0.0]],
            radius_cm: 8.0,
            hardness: 0.6,
            opacity: 1.0,
            erase: false,
        };
        let mut strokes = Vec::new();
        let (index, changed) = update_preview_stroke(&mut strokes, None, stroke(0.0));
        assert!(changed);
        assert_eq!(strokes.len(), 1);

        let (same_index, changed) = update_preview_stroke(&mut strokes, Some(index), stroke(1.0));
        assert!(changed);
        assert_eq!(same_index, index);
        assert_eq!(strokes.len(), 1);
        assert_eq!(strokes[0].points[0], [1.0, 0.0, 0.0]);

        let (_, changed) = update_preview_stroke(&mut strokes, Some(index), stroke(1.0));
        assert!(!changed);
    }

    #[test]
    fn undo_and_redo_navigation_does_not_create_new_history_edits() {
        let mut history: History<Vec<i32>> = History::default();
        let mut doc = vec![1];
        let before = doc.clone();
        doc.push(2);
        commit_history_change(&mut history, "add_layer", before, &doc);

        assert!(history.undo(&mut doc));
        commit_history_change(&mut history, "undo", vec![1, 2], &doc);
        assert_eq!(doc, vec![1]);
        assert!(!history.can_undo());
        assert!(history.can_redo());

        assert!(history.redo(&mut doc));
        commit_history_change(&mut history, "redo", vec![1], &doc);
        assert_eq!(doc, vec![1, 2]);
        assert!(history.can_undo());
        assert!(!history.can_redo());
    }
}
