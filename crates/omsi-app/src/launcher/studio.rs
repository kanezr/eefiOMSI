use glam::Mat4;
use omsi_livery::{
    bake::{Bake, BusGeom, MeshIn, Outside, Zones},
    model::{self, Doc, History, Project, StripeTemplate},
    paint::{self, Canvas, Context, Worker},
    shapes::Raster,
};
use omsi_render::{MaterialId, Renderer, Scene, TextureId};
use omsi_sim::{VehicleInstance, VehicleType};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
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

        let recovered_project = matching_project(bus, paint);
        let (project, recovered) = match recovered_project {
            Some(project) => project,
            None => {
                let start_paint = (!paint.trim().is_empty()).then(|| paint.to_string());
                (Project::new(model::new_id("project"), bus.to_string(), start_paint, omsi_livery::now_text()), false)
            }
        };
        let pictures = Arc::new(HashMap::new());
        let mirror = project.mirror.on.then_some(project.mirror.plane_x.unwrap_or(geom.dims.middle_x()));
        if canvases.is_empty() {
            return Err("No paintable texture canvas could be created.".into());
        }
        let first_target = targets.first().ok_or_else(|| "No paintable texture target could be created.".to_string())?;
        let density = omsi_livery::export::density_of(&geom, first_target.index, first_target.width, first_target.height);
        let context = Context { pictures: pictures.clone(), mirror, density, max_px: 1024 };
        let canvases = Arc::new(canvases);
        let worker = Worker::start(canvases.clone(), geom.dims.clone())?;
        let mut studio = Studio {
            project,
            recovered,
            history: History::default(),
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

    pub(crate) fn state(&self) -> Value {
        json!({
            "project": self.project,
            "targets": self.targets(),
            "canUndo": self.history.can_undo(),
            "canRedo": self.history.can_redo(),
            "recovered": self.recovered,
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
                let template = data.get("template").cloned().and_then(|v| serde_json::from_value::<StripeTemplate>(v).ok()).unwrap_or(StripeTemplate::Skirt);
                let kind = model::stripe(template, &colour, &self.geom.dims);
                self.project.layers.push(model::layer(template.label(), kind));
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
        let changed = before != self.project.doc();
        if changed {
            self.history.commit(before, &self.project.doc());
            self.queue()?;
        }
        self.persist()?;
        self.recovered = false;
        let _ = (renderer, scene);
        Ok(self.state())
    }

    pub(crate) fn save(&mut self) -> Result<Value, String> {
        self.persist()?;
        self.recovered = false;
        Ok(self.state())
    }

    pub(crate) fn start_export(&mut self) -> Result<Value, String> {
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
                    let relative = ctc.strip_prefix(&self.root).map_err(|_| format!("The bus's CTC folder is outside the game installation: {}", ctc.display()))?;
                    let ctc_dir = content.join(relative);
                    if !omsi_livery::export::inside(&ctc_dir, &content) {
                        return Err("The bus's CTC folder resolves outside the writable content directory.".into());
                    }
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
        let mut completed = false;
        if let Some(task) = &mut self.export {
            loop {
                match task.rx.try_recv() {
                    Ok(omsi_livery::export::Msg::Progress(message, progress)) => {
                        task.message = message;
                        task.progress = progress.clamp(0.0, 1.0);
                    }
                    Ok(omsi_livery::export::Msg::Done(files)) => {
                        self.project.placed = Some(omsi_livery::placed_after(&self.project, files));
                        task.message = "Export complete".into();
                        task.progress = 1.0;
                        task.finished = true;
                        completed = true;
                    }
                    Ok(omsi_livery::export::Msg::Failed(error)) => {
                        task.message = "Export failed".into();
                        task.finished = true;
                        task.error = Some(error);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        task.finished = true;
                        task.error = Some("The livery export stopped without returning a result.".into());
                        break;
                    }
                }
            }
        }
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
                    if done.seq != self.sequence {
                        continue;
                    }
                    self.pending = false;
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
        self.sequence = self.sequence.wrapping_add(1);
        self.worker.send(paint::Job {
            seq: self.sequence,
            layers: self.project.layers.clone(),
            cx: self.context.clone(),
            moving: None,
        })?;
        self.pending = true;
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

fn validated_colour(data: &Value) -> Result<String, String> {
    let colour = string(data, "colour")?;
    let rgb = model::parse_hex(colour).ok_or_else(|| "Choose a valid six-digit hex colour.".to_string())?;
    Ok(model::hex(rgb))
}
