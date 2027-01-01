//! Local graphics preferences. No network state is changed by this menu.
use super::*;
use bevy::camera::RenderTarget;
use bevy::post_process::effect_stack::{ChromaticAberration, Vignette};
use bevy::render::view::Msaa;
use bevy::window::{
    Monitor, MonitorSelection, PresentMode, PrimaryMonitor, PrimaryWindow, WindowMode, WindowRef,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const RESOLUTIONS: [(u32, u32); 4] = [(960, 540), (1280, 720), (1600, 900), (1920, 1080)];

#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphicsSettings {
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub vsync: bool,
    pub msaa: u32,
    pub shadows: u32,
    pub dust: u32,
    pub effects: bool,
    pub shafts: bool,
    pub fps: bool,
    pub gesture_preview: bool,
    pub culling: bool,
    pub potato: bool,
}
impl Default for GraphicsSettings {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fullscreen: false,
            vsync: false,
            msaa: 4,
            shadows: 18,
            dust: 320,
            effects: true,
            shafts: true,
            fps: true,
            gesture_preview: true,
            culling: true,
            potato: false,
        }
    }
}
impl GraphicsSettings {
    pub fn load() -> Self {
        let path = config_path();
        let mut settings: Self = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        settings.normalize();
        settings
    }
    fn normalize(&mut self) {
        if !RESOLUTIONS.contains(&(self.width, self.height)) {
            (self.width, self.height) = (1280, 720);
        }
        if ![1, 2, 4].contains(&self.msaa) {
            self.msaa = 4;
        }
        if ![0, 6, 12, 18].contains(&self.shadows) {
            self.shadows = 18;
        }
        if ![0, 80, 160, 320].contains(&self.dust) {
            self.dust = 320;
        }
    }
    fn preset(&mut self, value: &str) {
        if matches!(value, "potato" | "low" | "medium" | "high") {
            self.potato = value == "potato";
        }
        match value {
            "potato" | "low" => {
                self.msaa = 1;
                self.shadows = 0;
                self.dust = 0;
                self.effects = false;
                self.shafts = false;
                if value == "potato" {
                    self.culling = true;
                    self.vsync = false;
                }
            }
            "medium" => {
                self.msaa = 2;
                self.shadows = 6;
                self.dust = 80;
                self.effects = false;
                self.shafts = true;
            }
            "high" => {
                self.msaa = 4;
                self.shadows = 18;
                self.dust = 320;
                self.effects = true;
                self.shafts = true;
            }
            _ => {}
        }
    }
    fn profile(self) -> &'static str {
        for name in ["potato", "low", "medium", "high"] {
            let mut s = self;
            s.preset(name);
            if s == self {
                return name;
            }
        }
        "custom"
    }
    // Return true only if a validated choice really changed a preference.
    fn change(&mut self, field: &str, value: &str) -> bool {
        let before = *self;
        let boolean = || value.parse::<bool>().ok();
        let integer = || value.parse::<u32>().ok();
        match field {
            "preset" => {
                self.preset(value);
                if value == "potato" && !self.fullscreen {
                    self.width = 960;
                    self.height = 540;
                }
            }
            "resolution" => {
                if let Some((w, h)) = value.split_once('x')
                    && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
                    && RESOLUTIONS.contains(&(w, h))
                {
                    (self.width, self.height) = (w, h);
                }
            }
            "fullscreen" => {
                if let Some(v) = boolean() {
                    self.fullscreen = v;
                }
            }
            "vsync" => {
                if let Some(v) = boolean() {
                    self.vsync = v;
                }
            }
            "msaa" => {
                if let Some(v) = integer().filter(|v| [1, 2, 4].contains(v)) {
                    self.msaa = v;
                }
            }
            "shadows" => {
                if let Some(v) = integer().filter(|v| [0, 6, 12, 18].contains(v)) {
                    self.shadows = v;
                }
            }
            "dust" => {
                if let Some(v) = integer().filter(|v| [0, 80, 160, 320].contains(v)) {
                    self.dust = v;
                }
            }
            "effects" => {
                if let Some(v) = boolean() {
                    self.effects = v;
                }
            }
            "shafts" => {
                if let Some(v) = boolean() {
                    self.shafts = v;
                }
            }
            "culling" => {
                if let Some(v) = boolean() {
                    self.culling = v;
                }
            }
            "gesture_preview" => {
                if let Some(v) = boolean() {
                    self.gesture_preview = v;
                }
            }
            "fps" => {
                if let Some(v) = boolean() {
                    self.fps = v;
                }
            }
            _ => {}
        }
        before != *self
    }
    pub fn apply_window(self, window: &mut Window, geometry: bool) {
        window.present_mode = if self.vsync {
            PresentMode::AutoVsync
        } else {
            PresentMode::AutoNoVsync
        };
        if geometry {
            window.resolution.set_scale_factor_override(Some(1.0));
            window.mode = if self.fullscreen {
                WindowMode::BorderlessFullscreen(MonitorSelection::Primary)
            } else {
                WindowMode::Windowed
            };
            if !self.fullscreen {
                window
                    .resolution
                    .set_physical_resolution(self.width, self.height);
            }
        }
    }
    fn save(self) -> std::io::Result<()> {
        let path = config_path();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(&self)?)
    }
}
fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("DOPPELY_GRAPHICS_CONFIG") {
        return p.into();
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Doppely").join("graphics.json")
}

#[derive(Resource, Default)]
pub struct GraphicsMenu(pub bool);

#[react_message(name = "graphics.change")]
struct GraphicsChange {
    field: String,
    value: String,
}
#[react_event(name = "graphics.state")]
struct GraphicsState {
    resolution: String,
    fullscreen: bool,
    vsync: bool,
    msaa: u32,
    shadows: u32,
    dust: u32,
    effects: bool,
    shafts: bool,
    fps: bool,
    gesture_preview: bool,
    culling: bool,
    preset: String,
    saved: bool,
}
pub fn register_react_bindings(app: &mut App) {
    app.add_react_handler(change_settings);
    app.add_react_event::<GraphicsState>();
}
fn change_settings(
    request: On<GraphicsChange>,
    mut settings: ResMut<GraphicsSettings>,
    mut menu: ResMut<GraphicsMenu>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    events: ReactEvents,
) {
    let r = request.event();
    let mut saved = true;
    if r.field == "menu" {
        menu.0 = r.value == "open";
    } else {
        let before = *settings;
        let reapply_resolution =
            r.field == "resolution" && r.value == format!("{}x{}", settings.width, settings.height);
        if settings.change(&r.field, &r.value) || reapply_resolution {
            let geometry = before.width != settings.width
                || before.height != settings.height
                || before.fullscreen != settings.fullscreen
                || reapply_resolution;
            if let Ok(mut window) = windows.single_mut() {
                settings.apply_window(&mut window, geometry);
            }
            if let Err(error) = settings.save() {
                saved = false;
                warn!("Graphics settings not saved: {error}");
            }
            if doppely::perf::enabled() {
                println!("GRAPHICS settings {:?}", *settings);
            }
        }
    }
    events.send(&GraphicsState {
        resolution: format!("{}x{}", settings.width, settings.height),
        fullscreen: settings.fullscreen,
        vsync: settings.vsync,
        msaa: settings.msaa,
        shadows: settings.shadows,
        dust: settings.dust,
        effects: settings.effects,
        shafts: settings.shafts,
        fps: settings.fps,
        gesture_preview: settings.gesture_preview,
        culling: settings.culling,
        preset: settings.profile().into(),
        saved,
    });
}

pub struct GraphicsPlugin;
impl Plugin for GraphicsPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(GraphicsSettings::load())
            .init_resource::<GraphicsMenu>()
            .add_systems(Update, sync_fullscreen_resolution)
            .add_systems(
                PostUpdate,
                (apply_cameras, display_diagnostic, potato_surfaces),
            );
    }
}
// Winit changes the window mode separately from its stored physical size.
// Keep the render target aligned to the primary monitor, even during a live switch.
fn sync_fullscreen_resolution(
    monitors: Query<&Monitor, With<PrimaryMonitor>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let (Ok(monitor), Ok(mut window)) = (monitors.single(), windows.single_mut()) else {
        return;
    };
    if matches!(window.mode, WindowMode::BorderlessFullscreen(_)) {
        let w = monitor.physical_width;
        let h = monitor.physical_height;
        if window.resolution.physical_width() != w || window.resolution.physical_height() != h {
            window.resolution.set_physical_resolution(w, h);
            if doppely::perf::enabled() {
                println!("GRAPHICS borderless target {}x{}", w, h);
            }
        }
    }
}

// Explicit diagnostic only, never writes screenshots during ordinary play.
fn display_diagnostic(keys: Res<ButtonInput<KeyCode>>, mut commands: Commands) {
    if !doppely::perf::enabled() || !keys.just_pressed(KeyCode::F12) {
        return;
    }
    if let Some(path) = std::env::args_os()
        .skip_while(|a| a != "--perf-display-shot")
        .nth(1)
    {
        use bevy::render::view::screenshot::{Screenshot, save_to_disk};
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(PathBuf::from(path)));
    }
}

/// Keep the same baked lighting and mesh, but skip sampling the environment atlas in Potato.
/// Game objects, serials, signs and MИД retain their textures and stay readable.
fn potato_surfaces(
    settings: Res<GraphicsSettings>,
    scene: Option<Res<super::scene::SceneAssets>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut original: Local<std::collections::HashMap<AssetId<StandardMaterial>, Handle<Image>>>,
) {
    if settings.potato {
        if let Some(scene) = scene {
            for (handle, _) in scene.lit() {
                if materials
                    .get(handle)
                    .is_some_and(|m| m.base_color_texture.is_some())
                {
                    if let Some(mut m) = materials.get_mut(handle) {
                        if let Some(texture) = m.base_color_texture.take() {
                            original.insert(handle.id(), texture);
                        }
                    }
                }
            }
        }
    } else {
        for (id, tex) in original.drain() {
            if let Some(mut m) = materials.get_mut(id) {
                m.base_color_texture = Some(tex);
            }
        }
    }
}

fn apply_cameras(
    settings: Res<GraphicsSettings>,
    primary: Query<Entity, With<PrimaryWindow>>,
    mut cameras: Query<(&RenderTarget, &mut Msaa), With<Camera>>,
    mut contacts: Query<&mut super::contact::ContactShadows>,
    mut world: Query<
        (Entity, Has<ChromaticAberration>, Has<Vignette>),
        With<super::scene::WorldCamera>,
    >,
    mut fps: Query<&mut Visibility, With<super::FpsCounter>>,
    mut commands: Commands,
) {
    let primary = primary.single().ok();
    let msaa = Msaa::from_samples(settings.msaa);
    // All cameras sharing the window, including HUD and MID, must keep identical
    // sample counts. Offscreen React surface cameras retain their own settings.
    for (target, mut current) in &mut cameras {
        let on_primary = match target {
            RenderTarget::Window(WindowRef::Primary) => true,
            RenderTarget::Window(WindowRef::Entity(entity)) => Some(*entity) == primary,
            _ => false,
        };
        if on_primary {
            current.set_if_neq(msaa);
        }
    }
    for mut shadow in &mut contacts {
        let count = settings.shadows;
        if shadow.samples != count {
            shadow.samples = count;
        }
    }
    for (entity, chromatic, vignette) in &mut world {
        if settings.effects {
            if !chromatic || !vignette {
                commands.entity(entity).insert(super::air::effects());
            }
        } else if chromatic || vignette {
            commands
                .entity(entity)
                .remove::<(ChromaticAberration, Vignette)>();
        }
    }
    for mut visible in &mut fps {
        visible.set_if_neq(if settings.fps {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_preserve_display_preferences_and_restore_original_high() {
        let mut s = GraphicsSettings::default();
        s.width = 1920;
        s.height = 1080;
        s.fullscreen = true;
        s.vsync = true;
        s.fps = false;
        s.culling = false;
        assert!(s.change("preset", "low"));
        assert_eq!((s.msaa, s.shadows, s.dust), (1, 0, 0));
        assert_eq!(s.profile(), "low");
        s.change("preset", "medium");
        assert_eq!((s.msaa, s.shadows, s.dust), (2, 6, 80));
        s.change("preset", "high");
        assert_eq!((s.msaa, s.shadows, s.dust), (4, 18, 320));
        assert!(s.effects && s.shafts && s.fullscreen && s.vsync && !s.fps && !s.culling);
        assert_eq!((s.width, s.height), (1920, 1080));
    }
    #[test]
    fn potato_is_explicit_and_high_restores_textured_quality() {
        let mut s = GraphicsSettings::default();
        assert!(s.change("preset", "potato"));
        assert!(s.potato && s.culling && !s.effects && !s.shafts);
        assert_eq!(
            (s.shadows, s.dust, s.msaa, s.width, s.height),
            (0, 0, 1, 960, 540)
        );
        assert_eq!(s.profile(), "potato");
        s.change("preset", "high");
        assert!(!s.potato);
        assert_eq!((s.shadows, s.dust, s.msaa), (18, 320, 4));
    }
    #[test]
    fn gesture_preview_is_optional_and_independent_of_quality() {
        let mut settings: GraphicsSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.gesture_preview);
        assert!(settings.change("gesture_preview", "false"));
        assert!(!settings.change("gesture_preview", "invalid"));
        for preset in ["potato", "low", "medium", "high"] {
            settings.change("preset", preset);
            assert!(!settings.gesture_preview);
        }
        let restored: GraphicsSettings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(!restored.gesture_preview);
        assert!(settings.change("gesture_preview", "true"));
    }

    #[test]
    fn rejects_invalid_choices_and_saves_valid_preferences() {
        let mut s = GraphicsSettings::default();
        assert!(!s.change("msaa", "128"));
        assert!(!s.change("resolution", "1x1"));
        assert!(!s.change("shadows", "99"));
        assert!(!s.change("dust", "-1"));
        assert!(s.change("resolution", "1920x1080"));
        assert!(s.change("shadows", "12"));
        assert!(s.change("culling", "false"));
        let restored: GraphicsSettings =
            serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(restored, s);
        assert_eq!(restored.profile(), "custom");
    }
}
