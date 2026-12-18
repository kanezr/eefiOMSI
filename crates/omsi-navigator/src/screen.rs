//! A model-declared navigator display in the player's bus.

use super::panel::PanelLook;
use super::*;

const SCREEN_POINTS_HIGH: f32 = 300.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub texture: TextureId,
    pub size: (u32, u32),
    pub on: bool,
}

impl Screen {
    pub fn find(
        model: &omsi_model::Model,
        textures: &[Option<TextureId>],
        var: impl Fn(&str) -> Option<f32>,
    ) -> Option<Screen> {
        let def = model.navigator_textures.first()?;
        let texture = textures.get(def.script_index).copied().flatten()?;
        Some(Screen {
            texture,
            size: (def.width.max(1) as u32, def.height.max(1) as u32),
            on: def.is_on(var),
        })
    }

    pub fn of_vehicle(
        vehicle: &omsi_sim::VehicleInstance,
        render: &omsi_scene::VehicleRender,
    ) -> Option<Screen> {
        Self::find(&vehicle.ty.model, &render.script_textures, |name| {
            vehicle.var(name)
        })
    }

    fn map_height(&self, below: f32) -> f32 {
        let height = self.size.1 as f32;
        (height - below).max(height * 0.5).round()
    }
}

#[derive(Default)]
pub(super) struct ScreenState {
    shown: Option<Screen>,
    frames_since_drawn: u32,
    attachments: Option<omsi_ui::Attachments>,
}

impl Navigator {
    pub fn set_screen(&mut self, screen: Option<Screen>) {
        self.screen = screen;
    }

    pub(super) fn screen_wants_frame(&self) -> bool {
        self.screen.is_some_and(|screen| screen.on) || self.screen != self.screen_state.shown
    }

    pub(super) fn frame_screen(&mut self, renderer: &Renderer, scene: &Scene, frame: &NavFrame) {
        let Some(screen) = self.screen.filter(|screen| screen.on) else {
            let changed = self.screen_state.shown != self.screen;
            if let Some(previous) = self.screen_state.shown.filter(|previous| previous.on) {
                if self.screen.map(|screen| screen.texture) != Some(previous.texture) {
                    renderer.clear_texture(scene, previous.texture, wgpu::Color::BLACK);
                }
            }
            if let Some(off) = self.screen.filter(|screen| !screen.on).filter(|_| changed) {
                renderer.clear_texture(scene, off.texture, wgpu::Color::BLACK);
            }
            self.screen_state.shown = self.screen;
            self.screen_state.attachments = None;
            return;
        };

        let changed = self.screen_state.shown != Some(screen);
        if changed {
            if let Some(previous) = self
                .screen_state
                .shown
                .filter(|previous| previous.texture != screen.texture)
            {
                renderer.clear_texture(scene, previous.texture, wgpu::Color::BLACK);
            }
        }
        let state = &mut self.screen_state;
        state.frames_since_drawn = state.frames_since_drawn.saturating_add(1);
        if !changed && (self.city.open || state.frames_since_drawn < self.draw_every) {
            return;
        }

        let (Some(view), Some((width, height, _))) = (
            renderer.texture_view(scene, screen.texture),
            renderer.texture_levels(scene, screen.texture),
        ) else {
            return;
        };
        state.frames_since_drawn = 0;
        let mut attachments = state.attachments.take().unwrap_or_default();
        let drawn = Screen {
            size: (width, height),
            ..screen
        };
        let look = PanelLook::screen(drawn.size, SCREEN_POINTS_HIGH);
        let map_height =
            drawn.map_height(self.below_map(look.scale, frame.stops.len(), look.schedule));
        self.ensure_gpu(renderer);
        self.draw(
            renderer,
            &view,
            drawn.size,
            map_height,
            &look,
            Some(&mut attachments),
            frame,
        );
        self.screen_state.attachments = Some(attachments);
        self.screen_state.shown = Some(screen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_model(text: &str) -> omsi_model::Model {
        omsi_model::Model::parse(&omsi_cfg::CfgFile::from_str("model.cfg", text))
    }

    #[test]
    fn screen_selects_first_declaration_and_its_script_texture() {
        let model = parse_model("[scripttexture]\n64\n32\n[navigatortexture]\n800\n480\npower\n[navigatortexture]\n10\n10\n");
        let textures = [Some(7), Some(9), Some(11)];
        assert_eq!(
            Screen::find(&model, &textures, |_| Some(1.0)),
            Some(Screen {
                texture: 9,
                size: (800, 480),
                on: true
            })
        );
        assert_eq!(
            Screen::find(&model, &textures, |_| Some(0.0)).unwrap().on,
            false
        );
        assert!(Screen::find(&model, &[Some(7), None], |_| None).is_none());
        assert!(
            Screen::find(&parse_model("[scripttexture]\n64\n32\n"), &textures, |_| {
                None
            })
            .is_none()
        );
    }

    #[test]
    fn map_keeps_a_place_row_without_using_more_than_half_the_screen() {
        let screen = Screen {
            texture: 0,
            size: (800, 480),
            on: true,
        };
        assert_eq!(screen.map_height(40.0), 440.0);
        assert_eq!(screen.map_height(400.0), 240.0);
    }

    #[test]
    fn screen_layout_scales_to_its_shorter_dimension() {
        let wide = PanelLook::screen((800, 240), SCREEN_POINTS_HIGH);
        let tall = PanelLook::screen((360, 1000), SCREEN_POINTS_HIGH);
        assert!((wide.scale - 0.8).abs() < 1e-6);
        assert!((tall.scale - 1.0).abs() < 1e-6);
        assert_eq!(
            (
                tall.radius,
                tall.fade,
                tall.backdrop,
                tall.grip,
                tall.schedule
            ),
            (0.0, 1.0, 1.0, false, false)
        );
    }
}
