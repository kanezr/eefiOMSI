//! `[htmltexture]` pages and `[navigatortexture]` screens share script-texture slots.

use super::*;

pub const NAVIGATOR_TEXTURE_MAX: i32 = 4096;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NavigatorTextureDef {
    pub script_index: usize,
    pub width: i32,
    pub height: i32,
    pub power_var: Option<String>,
}

impl NavigatorTextureDef {
    pub fn is_on(&self, var: impl Fn(&str) -> Option<f32>) -> bool {
        self.power_var
            .as_deref()
            .and_then(var)
            .is_none_or(|v| v != 0.0)
    }
}

impl Model {
    pub(super) fn reserve_script_texture(&mut self, width: i32, height: i32) -> usize {
        self.script_textures.push((width, height));
        self.script_textures.len() - 1
    }

    pub(super) fn bind_script_texture(&mut self, script_index: Option<usize>) {
        if let (Some(m), Some(i)) = (self.cur_matl(), script_index) {
            m.use_script_texture = Some(i as i32);
        }
    }

    pub(super) fn parse_navigator_texture(&mut self, r: &mut CfgReader<'_>) {
        let width = r.i32().clamp(1, NAVIGATOR_TEXTURE_MAX);
        let height = r.i32().clamp(1, NAVIGATOR_TEXTURE_MAX);
        let power_var = Self::take_optional_word(r);
        let script_index = self.reserve_script_texture(width, height);
        self.navigator_textures.push(NavigatorTextureDef {
            script_index,
            width,
            height,
            power_var,
        });
    }

    pub(super) fn parse_use_navigator_texture(&mut self, r: &mut CfgReader<'_>) {
        let index = usize::try_from(r.i32())
            .ok()
            .and_then(|n| self.navigator_textures.get(n))
            .map(|d| d.script_index);
        self.bind_script_texture(index);
    }

    fn take_optional_word(r: &mut CfgReader<'_>) -> Option<String> {
        let mut ahead = r.clone();
        let word = ahead.param_line().trim();
        (!word.is_empty()).then(|| {
            *r = ahead;
            word.to_string()
        })
    }

    pub fn navigator_screen(&self, script_index: usize) -> Option<&NavigatorTextureDef> {
        self.navigator_textures
            .iter()
            .find(|n| n.script_index == script_index)
    }

    pub fn script_texture_drawn_by_game(&self, script_index: usize) -> bool {
        self.navigator_screen(script_index).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Model {
        Model::parse(&CfgFile::from_str("model.cfg", text))
    }

    #[test]
    fn navigator_screens_share_script_texture_slots_and_bind_to_materials() {
        let m = parse("[scripttexture]\n64\n32\n\n[navigatortexture]\n800\n480\n\n[mesh]\nx.o3d\n\n[matl]\ngps.dds\n0\n[useNavigatorTexture]\n0\n");
        assert_eq!(m.script_textures, vec![(64, 32), (800, 480)]);
        assert_eq!(
            m.navigator_textures,
            vec![NavigatorTextureDef {
                script_index: 1,
                width: 800,
                height: 480,
                power_var: None
            }]
        );
        assert_eq!(m.meshes[0].materials[0].use_script_texture, Some(1));
        assert!(m.script_texture_drawn_by_game(1));
        assert!(!m.script_texture_drawn_by_game(0));
    }

    #[test]
    fn optional_power_variable_does_not_consume_the_next_keyword() {
        let m = parse("[navigatortexture]\n400\n240\nelec_busbar_av\n[mesh]\nx.o3d\n");
        assert_eq!(
            m.navigator_textures[0].power_var.as_deref(),
            Some("elec_busbar_av")
        );
        assert_eq!(m.meshes.len(), 1);
        let m = parse("[navigatortexture]\n400\n240\n[mesh]\nx.o3d\n");
        assert_eq!(m.navigator_textures[0].power_var, None);
        assert_eq!(m.meshes.len(), 1);
    }

    #[test]
    fn screen_dimensions_are_clamped_and_invalid_bindings_are_ignored() {
        let m = parse("[navigatortexture]\n99999\n0\n[mesh]\nx.o3d\n[matl]\ngps.dds\n0\n[useNavigatorTexture]\n1\n");
        assert_eq!(
            (
                m.navigator_textures[0].width,
                m.navigator_textures[0].height
            ),
            (NAVIGATOR_TEXTURE_MAX, 1)
        );
        assert_eq!(m.script_textures, vec![(NAVIGATOR_TEXTURE_MAX, 1)]);
        assert_eq!(m.meshes[0].materials[0].use_script_texture, None);
    }

    #[test]
    fn power_is_on_when_missing_or_when_variable_is_nonzero() {
        let always = NavigatorTextureDef::default();
        assert!(always.is_on(|_| Some(0.0)));
        let powered = NavigatorTextureDef {
            power_var: Some("power".into()),
            ..Default::default()
        };
        assert!(!powered.is_on(|_| Some(0.0)));
        assert!(powered.is_on(|_| Some(1.0)));
        assert!(powered.is_on(|_| None));
    }
}
