//! Character (`pulsar.character`): a character as one component.
//!
//! A [`CharacterComponent`] is what a user places and a script drives: one
//! card in the inspector, one entry in the component tree, one component in
//! scripts (`Presentation::Facade`). Placing it places the classes it is
//! built from, each its own component instance nested under it, each its
//! own plugin's: a `SkeletalMeshComponent` (meshes), an `AnimationComponent`
//! (animation), a `CharacterControllerComponent` (physics) and, when the
//! input plugin is enabled, a `PlayerInputComponent`. The plugin links none
//! of their crates: it requires their `class` contracts
//! (`pulsar-plugin.toml`), and drives the controller through physics' api
//! (`physics_api::character`).
//!
//! Each frame its system [`MOVE`] turns the character's `move_input` and
//! `jump` into the controller's desired velocity and vertical speed: after
//! the player's input is read (`pulsar.input.devices`), before physics steps
//! (`pulsar.physics.step`). A character gets to its speed at `acceleration`,
//! and tells an animation that asks (`motion::Course`) where it goes. One that
//! a player controls over the network does as they ask, on their machine at
//! once and on the server when it hears of it (`pulsar_scene_model::piloted`).
//!
//! Its yaw, its pitch and where it walks are as if it stood level. Where it
//! does not, on a planet, its controller says how it stands (`motion::Stance`),
//! and its body, its way and its camera are turned by that.
//!
//! With the plugin disabled, a level holding characters loads them as
//! unresolved components with their data kept; the members stay their own
//! plugins' live components.
//!
//! This crate is the plugin's root: [`build`] registers everything.

use engine_backend::scene::game_hooks::{ControlRotationRegistration, ViewTurn};
use engine_backend::scene::{ClassSpec, ComponentsBuilder, Transform};
use engine_class_derive::{engine_class, world_component};
use glam::{EulerRot, Quat, Vec3};
use helio_component::components::CameraComponent;
use physics_api::character::CharacterController;
use pulsar_events::EventHub;
use pulsar_scenedb::{component_id, Entity, World};
use pulsar_solids::Crossing;
use pulsar_world_registry::pulsar_scene_model::attachments::{self, ComponentOwner};
use pulsar_world_registry::pulsar_scene_model::hierarchy_transform::{
    local_for_entity, world_transform_of,
};
use pulsar_world_registry::pulsar_scene_model::motion::{Course, Drawn, Mirrored, Posture, Stance};
use pulsar_world_registry::pulsar_scene_model::piloted::{self, speed_toward, Ask, Held, Piloted};
use pulsar_world_registry::pulsar_scene_model::{SceneWorldExt, TransformValue};
use pulsar_world_registry::systems::COMPONENTS;
use pulsar_world_registry::{Presentation, System, SystemContext};

pulsar_plugins::installed!("pulsar-plugin.toml", build);

/// The class name scripts and level files use.
pub const CHARACTER_CLASS_NAME: &str = "CharacterComponent";

/// The classes a character is built from, placed with it.
pub const MEMBERS: &[&str] = &[
    "SkeletalMeshComponent",
    "AnimationComponent",
    "CharacterControllerComponent",
    "PlayerInputComponent",
];

/// The controller a character drives (its object's first).
#[derive(Clone, Copy)]
struct Controller {
    of: CharacterController,
    at: Entity,
}

impl Controller {
    fn swims(self, world: &World) -> bool {
        self.of.swimming.get(world, self.at) == Some(&true)
    }

    fn is_grounded(self, world: &World) -> bool {
        self.of.grounded.get(world, self.at) == Some(&true)
    }
}

/// A character: what moves it, as the player or a script asks.
#[engine_class(category = "Gameplay", clone, debug, serialize, deserialize)]
#[category("Character", category_color = "#F4A261")]
#[category("Crouch", category_color = "#C0A060")]
#[category("Swim", category_color = "#4A90D9")]
#[category("Control Rotation", category_color = "#40C080")]
#[category("Rotation", category_color = "#5AA0E0")]
#[serde(default)]
pub struct CharacterComponent {
    /// Walking speed, metres per second, at full input.
    #[property(min = 0.0, max = 100.0, step = 0.1, category = "Character")]
    pub walk_speed: f32,
    /// How fast it gets to that speed, to a stop and to another direction,
    /// metres per second squared.
    #[property(min = 0.1, max = 1000.0, step = 0.5, category = "Character")]
    pub acceleration: f32,
    /// Its speed over the ground as it was last asked to walk, x and z as if
    /// it stood level. Not saved.
    #[serde(skip)]
    pub velocity: [f32; 2],
    /// How it stood when its body was last turned (`motion::Stance`). Not
    /// saved.
    #[serde(skip)]
    pub stance: Quat,
    /// Walk at `sprint_speed` while this is set: the player's sprint action
    /// or a script sets it. A crouched character does not sprint. Over a
    /// network this is how a player goes faster: their machine cannot say
    /// how fast that is.
    #[property(category = "Character")]
    pub sprint: bool,
    /// Walking speed while `sprint` is set, metres per second, at full input.
    #[property(min = 0.0, max = 100.0, step = 0.1, category = "Character")]
    pub sprint_speed: f32,
    /// Upward speed a jump starts with, metres per second.
    #[property(min = 0.0, max = 100.0, step = 0.1, category = "Character")]
    pub jump_speed: f32,
    /// Where to walk this frame, in the character's plane (x right, y
    /// forward), each in -1..1: the player's move action or a script sets
    /// it.
    #[property(category = "Character")]
    pub move_input: [f32; 2],
    /// Jump on the next frame the controller is grounded; cleared when it
    /// does. A crouched character does not jump: the ask is dropped. A swimming
    /// one makes a stroke up, which at the surface takes it out of the water.
    #[property(category = "Character")]
    pub jump: bool,
    /// A direction to walk in the world (not the character's own), added by
    /// `add_movement_input` and cleared once the movement system has used it.
    #[property(category = "Character")]
    pub world_input: [f32; 3],
    /// Crouch while this is set. Once it is cleared the character stands up
    /// where there is room for it, and stays crouched until there is.
    #[property(category = "Crouch")]
    pub crouch: bool,
    /// The controller's height while crouched, metres.
    #[property(min = 0.0, max = 100.0, step = 0.01, category = "Crouch")]
    pub crouch_height: f32,
    /// Walking speed while crouched, metres per second, at full input;
    /// `walk_speed` or `sprint_speed` applies again standing.
    #[property(min = 0.0, max = 100.0, step = 0.1, category = "Crouch")]
    pub crouch_speed: f32,
    /// Whether it is crouched: it asked for it, or there is no room to stand.
    /// Not to be set. Over a network the other players' machines have it from
    /// the server.
    #[property(replicated, category = "Crouch")]
    pub crouching: bool,
    /// What crouching changed, to undo it. Not saved.
    #[serde(skip)]
    pub crouched: Crouched,
    /// Swimming speed, metres per second, at full input. It swims where water
    /// reaches its chest: forward is where it looks, down and up too, `jump`
    /// goes up and `crouch` down.
    #[property(min = 0.0, max = 100.0, step = 0.1, category = "Swim")]
    pub swim_speed: f32,
    /// Whether it swims. Not to be set.
    #[property(category = "Swim")]
    pub swimming: bool,

    /// The controller's view direction: yaw in degrees (counter-clockwise seen
    /// from above, as an object's rotation about Y), driven by the look input
    /// (`add_control_yaw`). The camera follows it, movement is walked relative
    /// to its yaw, and the body follows it or not by the options below.
    #[property(category = "Control Rotation")]
    pub control_yaw: f32,
    /// Control pitch in degrees, positive looks up; `add_control_pitch` holds it
    /// between `view_pitch_min` and `view_pitch_max`. Looking up or down never
    /// tilts the walk direction.
    #[property(category = "Control Rotation")]
    pub control_pitch: f32,
    /// Control roll in degrees (0 unless a script sets it).
    #[property(category = "Control Rotation")]
    pub control_roll: f32,
    /// The input action whose value turns the control rotation (`add_look`): the
    /// frame's late look reads the player's mouse through it.
    #[property(category = "Control Rotation")]
    pub look_action: String,
    /// Degrees of yaw (positive turns left) and of pitch (positive looks up) one
    /// unit of the look action's value turns the view by (`add_look`); a negative
    /// pitch inverts.
    #[property(category = "Control Rotation")]
    pub look_degrees_per_unit: [f32; 2],
    /// A graph has turned the control rotation with `add_look`, so the look
    /// action's value is known to turn it by `look_degrees_per_unit` and nothing
    /// else: only then does the frame apply the newest mouse motion ahead of the
    /// tick (`pending_view_turn`). Not saved.
    #[serde(skip)]
    pub look_driven: bool,
    /// Lowest control pitch, degrees (looking down).
    #[property(min = -89.0, max = 0.0, step = 0.5, category = "Control Rotation")]
    pub view_pitch_min: f32,
    /// Highest control pitch, degrees (looking up).
    #[property(min = 0.0, max = 89.0, step = 0.5, category = "Control Rotation")]
    pub view_pitch_max: f32,
    /// The body's yaw is the control yaw: it turns with the camera and faces
    /// where it looks (first-person and strafing games).
    #[property(category = "Rotation")]
    pub use_controller_rotation_yaw: bool,
    /// The body's pitch is the control pitch.
    #[property(category = "Rotation")]
    pub use_controller_rotation_pitch: bool,
    /// The body's roll is the control roll.
    #[property(category = "Rotation")]
    pub use_controller_rotation_roll: bool,
    /// The body turns, at `rotation_rate`, to face the way it is walking while the
    /// camera keeps the control rotation (third-person free camera). Ignored on
    /// the yaw axis while `use_controller_rotation_yaw` is on.
    #[property(category = "Rotation")]
    pub orient_rotation_to_movement: bool,
    /// How fast the body turns toward its movement, degrees per second.
    #[property(min = 0.0, max = 3600.0, step = 10.0, category = "Rotation")]
    pub rotation_rate: f32,
}

impl Default for CharacterComponent {
    fn default() -> Self {
        Self {
            walk_speed: 4.0,
            acceleration: 20.0,
            velocity: [0.0; 2],
            stance: Quat::IDENTITY,
            sprint: false,
            sprint_speed: 7.0,
            jump_speed: 5.0,
            move_input: [0.0, 0.0],
            jump: false,
            world_input: [0.0; 3],
            crouch: false,
            crouch_height: 1.2,
            crouch_speed: 2.0,
            crouching: false,
            crouched: Crouched::default(),
            swim_speed: 2.0,
            swimming: false,
            control_yaw: 0.0,
            control_pitch: 0.0,
            control_roll: 0.0,
            look_action: "IA_Look".to_string(),
            look_degrees_per_unit: [-1.0, 1.0],
            look_driven: false,
            view_pitch_min: -80.0,
            view_pitch_max: 80.0,
            use_controller_rotation_yaw: false,
            use_controller_rotation_pitch: false,
            use_controller_rotation_roll: false,
            orient_rotation_to_movement: true,
            rotation_rate: 540.0,
        }
    }
}

/// What a crouch took from the character's controller and camera.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Crouched {
    /// The controller's height standing, while the character is crouched (or
    /// is still too low to stand).
    pub standing_height: Option<f32>,
    /// How far the camera's eye has been lowered, metres.
    pub eye_drop: f32,
}

/// How far ahead the end of its way is told, seconds: it does not stop before.
const FAR: f64 = 10.0;

/// A smaller turn of a body that does not stand level is none, radians: its
/// angles are not exact.
const LEAST_TURN: f32 = 1.0e-3;

/// How fast the eye follows the capsule down and up, metres per second.
const EYE_SPEED: f32 = 4.0;

/// A `World` class; [`build`] registers it.
#[world_component]
impl CharacterComponent {}

/// The character's Blueprint and script surface: the controls a graph drives it
/// with (the properties `move_input` is a pair of numbers, which scripts cannot
/// set directly).
#[pulsar_scenedb::component_methods]
impl CharacterComponent {
    /// Walk this way: `x` right and `y` forward, each from -1 to 1 (a stick or
    /// the keys), until it is set again. `0, 0` stands still.
    #[reflect_method(category = "Character")]
    fn set_move(&mut self, x: f32, y: f32) {
        self.move_input = [x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)];
    }

    /// Jump on the next frame the controller is grounded.
    #[reflect_method(category = "Character")]
    fn request_jump(&mut self) {
        self.jump = true;
    }

    /// Turn the control rotation by `degrees` of yaw (positive turns left).
    #[reflect_method(category = "Control Rotation")]
    fn add_control_yaw(&mut self, degrees: f32) {
        if degrees.is_finite() {
            self.control_yaw = wrap_degrees(self.control_yaw + degrees);
        }
    }

    /// Look up (positive) or down by `degrees`, between `view_pitch_min` and
    /// `view_pitch_max`.
    #[reflect_method(category = "Control Rotation")]
    fn add_control_pitch(&mut self, degrees: f32) {
        if degrees.is_finite() {
            let (low, high) = self.pitch_limits();
            self.control_pitch = (self.control_pitch + degrees).clamp(low, high);
        }
    }

    /// Turn the control rotation by one look input: `x` and `y` are the look action's
    /// value (the mouse or the stick), each unit turning the view by
    /// `look_degrees_per_unit`, the pitch held between its limits. The shipped
    /// `IA_Look` handler calls this and nothing else.
    #[reflect_method(category = "Control Rotation")]
    fn add_look(&mut self, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            let turn = self.view_turn([x, y]);
            self.look_driven = true;
            self.control_yaw = wrap_degrees(self.control_yaw + turn.yaw_degrees);
            self.control_pitch = turn.pitched(self.control_pitch);
        }
    }

    /// Set how fast the look input turns the view, in degrees for one unit of the
    /// look action's value, and whether pushing up looks down. For a game's look
    /// sensitivity and invert settings. A speed that is not over 0 changes nothing.
    #[reflect_method(category = "Control Rotation")]
    fn set_look_speed(&mut self, degrees: f32, invert_y: bool) {
        if degrees.is_finite() && degrees > 0.0 {
            // Negative yaw: moving the mouse right turns right.
            self.look_degrees_per_unit = [-degrees, if invert_y { -degrees } else { degrees }];
        }
    }

    /// The control rotation, degrees: x pitch (positive looks up), y yaw
    /// (positive turns left), z roll, as an object's rotation is.
    #[reflect_method(side_effect_free, category = "Control Rotation")]
    fn get_control_rotation(&self) -> Vec3 {
        Vec3::new(self.control_pitch, self.control_yaw, self.control_roll)
    }

    /// The way it walks forward, 1 long, in the world: where the control
    /// rotation looks, held to the ground it stands on.
    #[reflect_method(side_effect_free, category = "Control Rotation")]
    fn get_forward_vector(&self) -> Vec3 {
        self.stance * Vec3::from(movement_direction(self.control_yaw, [0.0, 1.0]))
    }

    /// The way it walks to the right, 1 long, in the world.
    #[reflect_method(side_effect_free, category = "Control Rotation")]
    fn get_right_vector(&self) -> Vec3 {
        self.stance * Vec3::from(movement_direction(self.control_yaw, [1.0, 0.0]))
    }

    /// The way it looks, 1 long, in the world: the forward vector tilted by the
    /// control pitch. This is what to aim or trace along.
    #[reflect_method(side_effect_free, category = "Control Rotation")]
    fn get_view_vector(&self) -> Vec3 {
        let look = Quat::from_euler(
            EulerRot::YXZ,
            self.control_yaw.to_radians(),
            self.control_pitch.to_radians(),
            0.0,
        );
        self.stance * (look * Vec3::NEG_Z)
    }

    /// Walk toward a direction of the world (x east, y up, z south) by `scale`:
    /// added to this frame's movement, whatever the character faces. What of it
    /// goes up or down from where the character stands is ignored. `set_move` is the relative one (right and forward of the view).
    #[reflect_method(category = "Character")]
    fn add_movement_input(&mut self, x: f32, y: f32, z: f32, scale: f32) {
        if [x, y, z, scale].iter().all(|v| v.is_finite()) {
            self.world_input[0] += x * scale;
            self.world_input[1] += y * scale;
            self.world_input[2] += z * scale;
        }
    }
}

impl CharacterComponent {
    /// What a look action value turns the view by, and the limits it holds: the
    /// one rule `add_look` (the tick) and the frame's late look share.
    pub fn view_turn(&self, look: [f32; 2]) -> ViewTurn {
        let (pitch_min, pitch_max) = self.pitch_limits();
        let [yaw_rate, pitch_rate] = self.look_degrees_per_unit;
        ViewTurn {
            yaw_degrees: look[0] * yaw_rate,
            pitch_degrees: look[1] * pitch_rate,
            pitch_min,
            pitch_max,
        }
    }

    /// The view pitch limits, degrees, finite, inside +-89 and ordered.
    pub fn pitch_limits(&self) -> (f32, f32) {
        let clean = |v: f32, fallback: f32| {
            if v.is_finite() {
                v.clamp(-89.0, 89.0)
            } else {
                fallback
            }
        };
        let low = clean(self.view_pitch_min, -80.0);
        let high = clean(self.view_pitch_max, 80.0);
        (low.min(high), high.max(low))
    }
}

/// Degrees in (-180, 180].
pub fn wrap_degrees(degrees: f32) -> f32 {
    let wrapped = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == -180.0 {
        180.0
    } else {
        wrapped
    }
}

/// The ground-plane direction of `input` (x right, y forward) for a view whose
/// yaw is `yaw_deg`: only the yaw counts, so looking up or down never tilts it.
/// Yaw 0 looks along -Z with +X to the right, as a camera does, and a positive
/// yaw turns left (about +Y). The length is the input's, at most 1.
pub fn movement_direction(yaw_deg: f32, input: [f32; 2]) -> [f32; 3] {
    let yaw = yaw_deg.to_radians();
    let (sin, cos) = yaw.sin_cos();
    let forward = [-sin, -cos];
    let right = [cos, -sin];
    let [x, y] = input;
    let length = (x * x + y * y).sqrt().max(1.0);
    [
        (right[0] * x + forward[0] * y) / length,
        0.0,
        (right[1] * x + forward[1] * y) / length,
    ]
}

/// Looking down or up by less than this share of straight down, it swims level:
/// a player rarely looks quite level.
const LEVEL_SWIM: f32 = 0.25;

/// Where a character swims, metres per second: x, up and z as if it stood level.
/// `direction` is over the ground, 1 long at full input, and what of it goes
/// where it looks goes up and down as that does. Holding crouch it goes down.
pub fn swim_velocity(
    direction: [f32; 3],
    yaw_deg: f32,
    pitch_deg: f32,
    down: bool,
    speed: f32,
) -> [f32; 3] {
    let ahead = Vec3::from(movement_direction(yaw_deg, [0.0, 1.0]));
    let direction = Vec3::from(direction);
    let forward = direction.dot(ahead);
    let looks = pitch_deg.to_radians().sin();
    let steep = ((looks.abs() - LEVEL_SWIM) / (1.0 - LEVEL_SWIM)).max(0.0);
    let steep = steep.copysign(looks);
    let level = direction + ahead * forward * ((1.0 - steep * steep).sqrt() - 1.0);
    let rise = if down { -1.0 } else { forward * steep };
    (Vec3::new(level.x, rise, level.z).clamp_length_max(1.0) * speed).to_array()
}

/// The yaw (degrees) that faces along ground direction `direction` (the view
/// convention of [`movement_direction`]).
pub fn yaw_facing(direction: [f32; 3]) -> f32 {
    (-direction[0]).atan2(-direction[2]).to_degrees()
}

/// `current` turned toward `target` (degrees) by at most `max_step`, the short way.
pub fn turn_toward(current: f32, target: f32, max_step: f32) -> f32 {
    let difference = wrap_degrees(target - current);
    if difference.abs() <= max_step {
        wrap_degrees(target)
    } else {
        wrap_degrees(current + max_step.copysign(difference))
    }
}

/// The character's movement system.
pub const MOVE: System = System::new("pulsar.character.move", drive)
    .after(&["pulsar.input.devices", COMPONENTS])
    .before(&["pulsar.physics.step"]);

/// Everything the plugin registers: its class (a facade over what it
/// places, with its movement system) and, in the editor, the Create menu's
/// character.
pub fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // The icon the editor shows beside this plugin (Extensions window).
    #[cfg(feature = "editor")]
    p.add(pulsar_plugins::PluginIcon {
        origin: p.origin(),
        format: pulsar_plugins::IconFormat::Png,
        bytes: include_bytes!("../icon.png"),
    });
    p.components().class::<CharacterComponent>(ClassSpec {
        requires: MEMBERS,
        systems: &[MOVE],
        presentation: Presentation::Facade,
        ..ClassSpec::default()
    });
    // Through a portal it goes on looking and walking the way it came out.
    p.add(pulsar_solids::CrossingRegistration {
        origin: p.origin(),
        name: "character.turn",
        crossed: went_through,
    });
    // The frame's late look: the newest mouse motion turns the view ahead of the
    // tick that will apply it (`engine_backend::scene::game_hooks`).
    p.add(ControlRotationRegistration {
        origin: p.origin(),
        name: "character.control_rotation",
        look_action: driven_look_action,
        turn: driven_turn,
    });
    #[cfg(feature = "editor")]
    editor::build(p);
}

/// The character of `crossing`'s traveller went through a passage: its view,
/// the body, what it walks by and its camera turn with it, at once.
fn went_through(world: &mut World, _: &EventHub, crossing: &Crossing) {
    let owner = crossing.traveller;
    let Some(instance) = world
        .query::<(&CharacterComponent, &ComponentOwner)>()
        .find(|(_, (_, link))| link.entity() == owner && link.is_enabled())
        .map(|(instance, _)| instance)
    else {
        return;
    };
    let stance = Stance::of(world, owner);
    let turn = crossing.passage.turn().as_quat();
    let Some(mut character) = world.get_mut::<CharacterComponent>(instance) else {
        return;
    };
    // As the character sees it: as if it stood level.
    let level = stance.inverse() * turn * stance;
    let turned_yaw = turned_yaw(character.control_yaw, level);
    let by = wrap_degrees(turned_yaw - character.control_yaw);
    let [x, z] = character.velocity;
    let velocity = level * Vec3::new(x, 0.0, z);
    character.velocity = [velocity.x, velocity.z];
    character.world_input = (turn * Vec3::from(character.world_input)).to_array();
    character.control_yaw = turned_yaw;
    drop(character);
    if stance == Quat::IDENTITY {
        if let Some(mut transform) = world.get_mut::<Transform>(owner) {
            let rotation = &mut transform.get_mut().rotation;
            rotation[1] = wrap_degrees(rotation[1] + by);
        }
    }
    if let Some(mut camera) =
        camera_of(world, owner).and_then(|camera| world.get_mut::<CameraComponent>(camera))
    {
        camera.control_yaw_deg = turned_yaw;
    }
}

/// The yaw (degrees) a view of `yaw` has once `turn` turned it. One that would
/// look straight up or down keeps its own.
pub fn turned_yaw(yaw: f32, turn: Quat) -> f32 {
    let ahead = turn * Vec3::from(movement_direction(yaw, [0.0, 1.0]));
    if ahead.x.hypot(ahead.z) < 0.1 {
        return yaw;
    }
    yaw_facing(ahead.to_array())
}

/// The look action of `pawn`'s character, once a graph drives its control rotation with it.
fn driven_look_action(world: &World, pawn: Entity) -> Option<String> {
    let character = character_of(world, pawn)?;
    (character.look_driven && !character.look_action.is_empty())
        .then(|| character.look_action.clone())
}

fn driven_turn(world: &World, pawn: Entity, look: [f32; 2]) -> Option<ViewTurn> {
    Some(character_of(world, pawn)?.view_turn(look))
}

/// The enabled character component of `pawn`.
fn character_of(world: &World, pawn: Entity) -> Option<&CharacterComponent> {
    world
        .query::<(&CharacterComponent, &ComponentOwner)>()
        .find(|(_, (_, link))| link.entity() == pawn && link.is_enabled())
        .map(|(_, (character, _))| character)
}

/// One character's step, read before writing (the world is borrowed by the
/// query while reading).
struct Step {
    owner: Entity,
    instance: Entity,
    jump: Option<f32>,
    jump_speed: f32,
    crouch: bool,
    crouching: bool,
    crouch_height: f32,
    crouch_speed: f32,
    walk_speed: f32,
    sprint: bool,
    sprint_speed: f32,
    acceleration: f32,
    velocity: [f32; 2],
    crouched: Crouched,
    swim_speed: f32,
    swimming: bool,
    /// The ground direction walked this frame (unit or shorter), as if it
    /// stood level.
    direction: [f32; 3],
    /// How it stands ([`Stance`]), and how it did when its body was last
    /// turned.
    stance: Quat,
    stood: Quat,
    control: [f32; 3],
    pitch_yaw_roll_follow: [bool; 3],
    orient: bool,
    rate: f32,
}

impl Step {
    fn read(instance: Entity, owner: Entity, character: &CharacterComponent, stance: Quat) -> Self {
        // Right and forward of the view's yaw, plus what was asked of the world.
        let mut direction = movement_direction(character.control_yaw, character.move_input);
        let world_input = stance.inverse() * Vec3::from(character.world_input);
        direction[0] += world_input.x;
        direction[2] += world_input.z;
        let length = direction[0].hypot(direction[2]).max(1.0);
        direction = [direction[0] / length, 0.0, direction[2] / length];
        Self {
            owner,
            instance,
            jump: character.jump.then_some(character.jump_speed),
            jump_speed: character.jump_speed,
            crouch: character.crouch,
            crouching: character.crouching,
            crouch_height: character.crouch_height,
            crouch_speed: character.crouch_speed,
            walk_speed: character.walk_speed,
            sprint: character.sprint,
            sprint_speed: character.sprint_speed,
            acceleration: character.acceleration.max(0.1),
            velocity: character.velocity,
            crouched: character.crouched,
            swim_speed: character.swim_speed,
            swimming: character.swimming,
            direction,
            stance,
            stood: character.stance,
            control: [
                character.control_pitch,
                character.control_yaw,
                character.control_roll,
            ],
            pitch_yaw_roll_follow: [
                character.use_controller_rotation_pitch,
                character.use_controller_rotation_yaw,
                character.use_controller_rotation_roll,
            ],
            orient: character.orient_rotation_to_movement,
            rate: character.rotation_rate.max(0.0),
        }
    }

    /// Metres per second at full input, not crouched.
    fn standing_speed(&self, sprint: bool) -> f32 {
        if sprint {
            self.sprint_speed
        } else {
            self.walk_speed
        }
    }
}

/// [`MOVE`]: every enabled character sets its controller's desired velocity
/// from `move_input` (in the owner's facing plane, `walk_speed` at full
/// input, `sprint_speed` sprinting, `crouch_speed` crouched), crouches or stands it, and starts a jump
/// when asked and grounded. One that a player controls over the network does
/// as they ask ([`Piloted`]), and one that a server moves is left to it
/// ([`Mirrored`]).
fn drive(ctx: &mut SystemContext<'_>) {
    let world = &mut *ctx.world;
    let seconds = ctx.delta_seconds;
    let controllers = CharacterController::resolve();
    let steps: Vec<Step> = world
        .query::<(&CharacterComponent, &ComponentOwner)>()
        .filter(|(_, (_, link))| link.is_enabled())
        .map(|(instance, (character, link))| {
            let stance = Stance::of(world, link.entity());
            Step::read(instance, link.entity(), character, stance)
        })
        .collect();
    for mut step in steps {
        let controller = controllers.and_then(|of| {
            let at = of.on(world, step.owner)?;
            Some(Controller { of, at })
        });
        if let Some(mirrored) = world.get::<Mirrored>(step.owner).copied() {
            show(world, step, controller, mirrored, seconds);
            continue;
        }
        let piloted = world.get::<Piloted>(step.owner).is_some();
        let played = piloted
            .then(|| follow(world, &step, controller, seconds))
            .flatten();
        if let Some(ask) = played {
            step.direction = ask.direction();
            step.control[..2].copy_from_slice(&[ask.pitch(), ask.yaw()]);
            step.crouch = ask.crouch();
            step.sprint = ask.sprint();
            step.jump = None;
        }
        turn_body(world, &step, seconds);
        aim_camera(world, &step);
        if let Some(mut character) = world.get_mut::<CharacterComponent>(step.instance) {
            character.world_input = [0.0; 3];
            character.stance = step.stance;
            if played.is_some() {
                // What scripts and the camera see is what the player does.
                [character.control_pitch, character.control_yaw, _] = step.control;
                character.crouch = step.crouch;
                character.sprint = step.sprint;
                character.jump = false;
            }
        }
        let Some(controller) = controller else {
            continue;
        };
        let swimming = controller.swims(world);
        let [pitch, yaw, _] = step.control;
        let down = step.crouch;
        // Swimming it goes down where walking it crouches.
        step.crouch &= !swimming;
        let crouched = crouch(world, &step, controller, seconds);
        step.crouch = down;
        let speed = if swimming {
            step.swim_speed
        } else if crouched {
            step.crouch_speed
        } else {
            step.standing_speed(step.sprint)
        };
        let [x, rise, z] = if swimming {
            swim_velocity(step.direction, yaw, pitch, down, speed)
        } else {
            step.direction.map(|axis| axis * speed)
        };
        let stand = world.get::<Piloted>(step.owner).and_then(Piloted::stand);
        let velocity = match stand {
            Some((_, stand)) => stand.velocity,
            None => speed_toward(step.velocity, [x, z], step.acceleration * seconds),
        };
        if (velocity, crouched, swimming) != (step.velocity, step.crouching, step.swimming) {
            if let Some(mut character) = world.get_mut::<CharacterComponent>(step.instance) {
                character.velocity = velocity;
                character.crouching = crouched;
                character.swimming = swimming;
            }
        }
        let desired = step.stance * Vec3::new(velocity[0], rise, velocity[1]);
        let Controller { of, at } = controller;
        of.desired_velocity.set(world, at, desired.to_array());
        say_course(world, &step, speed);
        say_posture(world, step.owner, controller, crouched, swimming);
        let jump = step.jump.filter(|_| !crouched);
        let jumps = jump.filter(|_| swimming || controller.is_grounded(world));
        let mut heard = jump.is_none() || jumps.is_some();
        if piloted && played.is_none() {
            heard &= ask(world, &step, controller, jumps.is_some(), seconds);
        } else if let Some(speed) = jumps {
            of.vertical_velocity.set(world, at, speed);
        }
        if heard && step.jump.is_some() {
            if let Some(mut character) = world.get_mut::<CharacterComponent>(step.instance) {
                character.jump = false;
            }
        }
    }
}

/// A character that the server moves, on a player's machine: it crouches as the
/// server says, and its animation hears how it goes.
fn show(
    world: &mut World,
    mut step: Step,
    controller: Option<Controller>,
    mirrored: Mirrored,
    seconds: f32,
) {
    step.crouch = step.crouching;
    let mut swimming = false;
    if let Some(controller) = controller {
        swimming = controller.swims(world);
        let crouched = crouch(world, &step, controller, seconds);
        say_posture(world, step.owner, controller, crouched, swimming);
    }
    // What it stands in may carry it (the inside of a ship): it does not walk that.
    let [x, _, z] = (step.stance.inverse() * Vec3::from(mirrored.own_velocity())).into();
    if (step.velocity, step.stood, step.swimming) != ([x, z], step.stance, swimming) {
        if let Some(mut character) = world.get_mut::<CharacterComponent>(step.instance) {
            character.velocity = [x, z];
            character.stance = step.stance;
            character.swimming = swimming;
        }
    }
    let speed = x.hypot(z);
    step.direction = if speed > 0.01 {
        [x / speed, 0.0, z / speed]
    } else {
        [0.0; 3]
    };
    // Where it looks is not said, but its body is turned as the server has it.
    step.orient &= !step.pitch_yaw_roll_follow[1];
    step.pitch_yaw_roll_follow = [false; 3];
    say_course(world, &step, speed);
}

/// On the server: has the controller play what the player asked since the last
/// frame, and says what that was. `None` on the player's own machine.
fn follow(
    world: &mut World,
    step: &Step,
    controller: Option<Controller>,
    seconds: f32,
) -> Option<Ask> {
    let standing = standing_height(world, step, controller);
    let mut piloted = world.get_mut::<Piloted>(step.owner)?;
    if piloted.is_ahead() {
        return None;
    }
    let asks = piloted.next_asks(seconds, Ask::default());
    let played = piloted.played();
    drop(piloted);
    take_steps(world, step, standing, asks);
    Some(played)
}

/// On the player's machine: asks for what `step` does, and has the controller
/// play it at once. `false`: no step of the controller is due in this frame,
/// so a jump has to be asked for in the next.
fn ask(world: &mut World, step: &Step, controller: Controller, jump: bool, seconds: f32) -> bool {
    let standing = standing_height(world, step, Some(controller));
    let Some(mut piloted) = world.get_mut::<Piloted>(step.owner) else {
        return true;
    };
    let [pitch, yaw, _] = step.control;
    let held = Held {
        jump,
        crouch: step.crouch,
        sprint: step.sprint,
    };
    let ask = Ask::new(step.direction, yaw, pitch, held);
    let asks = piloted.next_asks(seconds, ask);
    let due = !asks.is_empty();
    drop(piloted);
    take_steps(world, step, standing, asks);
    due
}

/// Make steps of `asks`, sharing out among them how far the animation has
/// taken the character since the last ones.
fn take_steps(world: &mut World, step: &Step, standing: f32, asks: Vec<(u32, Ask)>) {
    if asks.is_empty() {
        return;
    }
    let drawn = world
        .get_mut::<Drawn>(step.owner)
        .map_or(Vec3::ZERO, |mut drawn| drawn.take());
    let drawn = (step.stance.inverse() * drawn) / asks.len() as f32;
    if let Some(mut piloted) = world.get_mut::<Piloted>(step.owner) {
        for (number, ask) in asks {
            piloted.step(piloted::Step {
                drawn: drawn.to_array(),
                ..piloted_step(step, standing, number, ask)
            });
        }
    }
}

/// What both machines make of the same ask.
fn piloted_step(step: &Step, standing: f32, number: u32, ask: Ask) -> piloted::Step {
    let [x, _, z] = ask.direction();
    piloted::Step {
        number,
        direction: [x, z],
        speed: step.standing_speed(ask.sprint()),
        crouched_speed: step.crouch_speed,
        acceleration: step.acceleration,
        jump: if ask.jump() { step.jump_speed } else { 0.0 },
        crouch: ask.crouch(),
        height: if ask.crouch() {
            step.crouch_height.min(standing)
        } else {
            standing
        },
        swim: swim_velocity(
            ask.direction(),
            ask.yaw(),
            ask.pitch(),
            ask.crouch(),
            step.swim_speed,
        ),
        standing_height: standing,
        drawn: [0.0; 3],
    }
}

/// The height of the character's controller when it stands.
fn standing_height(world: &World, step: &Step, controller: Option<Controller>) -> f32 {
    let height = || {
        let Controller { of, at } = controller?;
        of.height.get(world, at).copied()
    };
    (step.crouched.standing_height).unwrap_or_else(|| height().unwrap_or_default())
}

/// A rotation as objects have it: pitch, yaw and roll in degrees.
fn turned([pitch, yaw, roll]: [f32; 3]) -> Quat {
    let [pitch, yaw, roll] = [pitch, yaw, roll].map(f32::to_radians);
    Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll)
}

/// Pitch, yaw and roll in degrees of `rotation` ([`turned`]).
fn angles(rotation: Quat) -> [f32; 3] {
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    [pitch, yaw, roll].map(f32::to_degrees)
}

/// The body's own rotation: it follows the control rotation on the axes that
/// ask, and turns toward its movement otherwise. Where it does not stand level
/// it stands as its controller does. All of that is said in the world, whatever
/// its object is under.
fn turn_body(world: &mut World, step: &Step, seconds: f32) {
    // Read first and write only a change: a write marks the transform
    // moved, and the physics step would take the body's position from it.
    let Some(shown) = world_transform_of(world, step.owner) else {
        return;
    };
    let current = shown.rotation;
    let is_under = world.parent_of(step.owner).is_some();
    let level = [step.stance, step.stood] == [Quat::IDENTITY; 2];
    let [mut pitch, mut yaw, mut roll] = if level {
        current
    } else {
        // Upright, ahead as it was before the ground turned under it.
        [0.0, angles(step.stood.inverse() * turned(current))[1], 0.0]
    };
    let [follow_pitch, follow_yaw, follow_roll] = step.pitch_yaw_roll_follow;
    if follow_pitch {
        pitch = step.control[0];
    }
    if follow_roll {
        roll = step.control[2];
    }
    if follow_yaw {
        yaw = step.control[1];
    } else if step.orient && step.direction[0].hypot(step.direction[2]) > 0.01 {
        yaw = turn_toward(yaw, yaw_facing(step.direction), step.rate * seconds);
    }
    let stands = [pitch, yaw, roll];
    let (stands, changed) = if level {
        // Seen from the world, what an object is under rounds it.
        let changed = if is_under {
            turned(stands).angle_between(turned(current)) > LEAST_TURN
        } else {
            stands != current
        };
        (stands, changed)
    } else {
        let stands = step.stance * turned(stands);
        // The same turn has more than one set of angles.
        let changed = stands.angle_between(turned(current)) > LEAST_TURN;
        (angles(stands), changed)
    };
    if changed {
        let shown = TransformValue {
            rotation: stands,
            ..shown
        };
        let rotation = local_for_entity(world, step.owner, shown).rotation;
        if let Some(mut transform) = world.get_mut::<Transform>(step.owner) {
            transform.get_mut().rotation = rotation;
        }
    }
}

/// The first camera of `owner`.
fn camera_of(world: &World, owner: Entity) -> Option<Entity> {
    attachments::holder_of(world, owner, component_id::<CameraComponent>())
}

/// The camera of the character's object follows the control rotation.
fn aim_camera(world: &mut World, step: &Step) {
    let Some(mut camera) =
        camera_of(world, step.owner).and_then(|camera| world.get_mut::<CameraComponent>(camera))
    else {
        return;
    };
    let [pitch, yaw, _] = step.control;
    let turned = camera.control_yaw_deg != yaw;
    let tilted = camera.use_pawn_control_rotation && camera.pitch_deg != pitch;
    // Writing it, even the same, tells everyone that it changed.
    if turned {
        camera.control_yaw_deg = yaw;
    }
    if tilted {
        camera.pitch_deg = pitch;
    }
}

/// Tells whoever wants to know (its animation) how the character holds itself.
fn say_posture(
    world: &mut World,
    owner: Entity,
    controller: Controller,
    crouching: bool,
    swimming: bool,
) {
    Posture {
        crouching,
        swimming,
        falling: !swimming && !controller.is_grounded(world),
    }
    .say(world, owner);
}

/// Tells whoever wants to know (its animation) where the character goes: on in
/// the direction it is asked to walk, for as long as it is.
fn say_course(world: &mut World, step: &Step, speed: f32) {
    if world.get::<Course>(step.owner).is_none() {
        return;
    }
    let Some(at) = world_transform_of(world, step.owner) else {
        return;
    };
    let way = step.stance * Vec3::from(step.direction) * speed;
    let walks = (way != Vec3::ZERO).then(|| glam::DVec3::from(at.position) + way.as_dvec3() * FAR);
    let forward = |yaw: f32| step.stance * Vec3::from(movement_direction(yaw, [0.0, 1.0]));
    let faces = if step.pitch_yaw_roll_follow[1] {
        Some(forward(step.control[1]))
    } else {
        (!step.orient).then(|| turned(at.rotation) * Vec3::NEG_Z)
    };
    if let Some(mut course) = world.get_mut::<Course>(step.owner) {
        let speed = speed * step.direction[0].hypot(step.direction[2]);
        course.say(walks, speed, step.acceleration, faces);
    }
}

/// Crouches or stands the character of `step` and lowers or raises its eye with
/// it; answers whether it is crouched. The controller's `height` is what is asked
/// of it and `capsule_height` what it has: it grows back only where there is room,
/// so a character that let go under a ceiling is crouched until it is out.
fn crouch(world: &mut World, step: &Step, controller: Controller, seconds: f32) -> bool {
    let mut state = step.crouched;
    if !step.crouch && state == Crouched::default() {
        return false;
    }
    let Controller { of, at } = controller;
    let height = of.height.get(world, at).copied();
    let now = of.capsule_height.get(world, at).copied();
    let (Some(height), Some(now)) = (height, now) else {
        return false;
    };
    if step.crouch {
        let standing = *state.standing_height.get_or_insert(height);
        // Never taller than it stands.
        of.height.set(world, at, step.crouch_height.min(standing));
    } else if let Some(standing) = state.standing_height {
        of.height.set(world, at, standing);
        if now >= standing {
            state.standing_height = None;
        }
    }
    // The eye keeps its distance to the capsule's top. It arrives at once when
    // it has less to go than a frame's worth.
    let drop = state
        .standing_height
        .map_or(0.0, |standing| (standing - now).max(0.0));
    let travel = (drop - state.eye_drop).clamp(-EYE_SPEED * seconds, EYE_SPEED * seconds);
    if travel != 0.0 {
        if lower_eye(world, step.owner, travel) {
            // The last step lands on the value, so the eye ends where it began.
            state.eye_drop = if (drop - state.eye_drop).abs() <= EYE_SPEED * seconds {
                drop
            } else {
                state.eye_drop + travel
            };
        } else {
            state.eye_drop = drop;
        }
    }
    if state != step.crouched {
        if let Some(mut character) = world.get_mut::<CharacterComponent>(step.instance) {
            character.crouched = state;
        }
    }
    state.standing_height.is_some()
}

/// Lowers the eye of the owner's camera by `metres`; `false` without a camera.
fn lower_eye(world: &mut World, owner: Entity, metres: f32) -> bool {
    let Some(mut camera) =
        camera_of(world, owner).and_then(|camera| world.get_mut::<CameraComponent>(camera))
    else {
        return false;
    };
    camera.eye_offset[1] -= metres;
    true
}

#[cfg(feature = "editor")]
rust_i18n::i18n!("locales", fallback = "en");

#[cfg(feature = "editor")]
mod editor {
    use ui_level_editor::commands::{CommandResult, TypedComponent};
    use ui_level_editor::extend::{add_object, CreateEntry};
    use ui_level_editor::scene_edit::{ObjectType, Transform};
    use ui_level_editor::LevelEditorState;

    /// The Create menu's character: an object with a character, which brings
    /// its skeletal mesh, animator, controller and input with it.
    fn add_character(state: &mut LevelEditorState) -> CommandResult {
        add_object(
            state,
            "Character",
            ObjectType::Empty,
            Transform::default(),
            vec![TypedComponent::new(super::CharacterComponent::default())],
        )
    }

    pub(super) fn build(p: &mut pulsar_plugins::PluginBuilder) {
        // The property categories of the component, translated where shown.
        pulsar_plugins::translations!(p);
        p.add(CreateEntry {
            origin: p.origin(),
            id: "character",
            menu_label: Some(|| rust_i18n::t!("LevelEditor.Create.Character").to_string()),
            environment_label: None,
            quick_add: None,
            order: 50,
            offered: None,
            create: add_character,
        });
    }
}

// The plugin as a library of its own, loaded by the editor from `plugins/editor`
// (`cargo build -p <this package> --release --features dll`).
#[cfg(feature = "dll")]
plugin_editor_api::export_library_plugin!();

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3]) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-5, "{a:?} vs {b:?}");
        }
    }

    /// What other plugins use of a character is there, with the types they were
    /// told.
    #[test]
    fn the_look_speed_and_invert_setting_turn_the_view() {
        let mut character = CharacterComponent::default();
        character.set_look_speed(2.0, false);
        character.add_look(1.0, 1.0);
        assert_eq!((character.control_yaw, character.control_pitch), (-2.0, 2.0));
        character.set_look_speed(1.0, true);
        character.add_look(0.0, 3.0);
        assert_eq!(character.control_pitch, -1.0);
        character.set_look_speed(f32::NAN, false);
        character.set_look_speed(0.0, false);
        assert_eq!(character.look_degrees_per_unit, [-1.0, -1.0]);
    }

    #[test]
    fn the_character_api_resolves() {
        assert!(character_api::Character::resolve().is_some());
    }

    #[test]
    fn the_direction_vectors_follow_the_control_rotation() {
        let character = CharacterComponent {
            control_yaw: 90.0,
            control_pitch: 30.0,
            ..CharacterComponent::default()
        };
        near(
            character.get_control_rotation().to_array(),
            [30.0, 90.0, 0.0],
        );
        near(character.get_forward_vector().to_array(), [-1.0, 0.0, 0.0]);
        near(character.get_right_vector().to_array(), [0.0, 0.0, -1.0]);
        let (sin, cos) = 30f32.to_radians().sin_cos();
        near(character.get_view_vector().to_array(), [-cos, sin, 0.0]);
    }

    /// The frame's late look and the tick's `add_look` are one rule: the view the
    /// frame shows ahead of a tick (control rotation plus the pending turn) is the
    /// view the tick writes when it applies the same look, in every case that
    /// matters: yaw across the wrap, pitch against each limit, an inverted pitch.
    #[test]
    fn the_late_look_and_the_tick_reach_the_same_view() {
        let cases: [([f32; 2], f32, f32, [f32; 2]); 5] = [
            ([3.0, 2.0], 10.0, 0.0, [-1.0, 1.0]),
            ([-40.0, 0.5], 170.0, 75.0, [-1.0, 1.0]),
            ([25.0, 400.0], -175.0, 60.0, [-0.5, 1.0]),
            ([5.0, 90.0], 0.0, -70.0, [-1.0, -1.0]),
            ([0.0, 0.0], 33.0, 12.0, [-1.0, 1.0]),
        ];
        for (look, yaw, pitch, rates) in cases {
            let mut character = CharacterComponent {
                control_yaw: yaw,
                control_pitch: pitch,
                look_degrees_per_unit: rates,
                ..CharacterComponent::default()
            };
            let turn = character.view_turn(look);
            // What the frame shows: the tick's last view and the pending turn.
            let late_yaw = wrap_degrees(character.control_yaw + turn.yaw_degrees);
            let late_pitch = turn.pitched(character.control_pitch);
            // What the tick then writes.
            character.add_look(look[0], look[1]);
            assert!(
                wrap_degrees(character.control_yaw - late_yaw).abs() < 1e-4,
                "{look:?}: yaw {} vs {late_yaw}",
                character.control_yaw
            );
            assert_eq!(character.control_pitch, late_pitch, "{look:?}");
        }
    }

    /// Splitting a motion between two frames and a tick changes nothing: the
    /// pending turn of a part plus the tick's turn of the rest is the whole.
    #[test]
    fn a_motion_split_across_a_tick_turns_the_view_once() {
        let mut ticked = CharacterComponent::default();
        let mut late = CharacterComponent::default();
        let motion = [[1.5, 0.5], [2.5, -0.25], [-0.75, 1.0], [4.0, 0.0]];
        // Tick path: each sample applied as it is taken.
        for look in motion {
            ticked.add_look(look[0], look[1]);
        }
        // Late path: the first two applied by a tick, the last two shown ahead and
        // then applied by the next.
        late.add_look(motion[0][0], motion[0][1]);
        late.add_look(motion[1][0], motion[1][1]);
        let pending = [motion[2][0] + motion[3][0], motion[2][1] + motion[3][1]];
        let turn = late.view_turn(pending);
        let shown = (
            wrap_degrees(late.control_yaw + turn.yaw_degrees),
            turn.pitched(late.control_pitch),
        );
        late.add_look(motion[2][0], motion[2][1]);
        late.add_look(motion[3][0], motion[3][1]);
        assert!(wrap_degrees(shown.0 - late.control_yaw).abs() < 1e-4);
        assert!((shown.1 - late.control_pitch).abs() < 1e-4);
        assert!(wrap_degrees(ticked.control_yaw - late.control_yaw).abs() < 1e-4);
        assert!((ticked.control_pitch - late.control_pitch).abs() < 1e-4);
    }

    #[test]
    fn a_character_is_late_looked_only_once_a_graph_drives_it_with_add_look() {
        let mut character = CharacterComponent::default();
        assert!(!character.look_driven, "nothing drove the view yet");
        character.add_control_yaw(5.0);
        assert!(
            !character.look_driven,
            "the control methods alone do not say how a look maps"
        );
        character.add_look(1.0, 0.0);
        assert!(character.look_driven);
        assert_eq!(
            character.control_yaw, 4.0,
            "a unit turns the view by the rate: -1 degree, plus 5"
        );
    }

    #[test]
    fn a_passage_turns_the_view_by_its_yaw() {
        let left = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!((turned_yaw(10.0, left) - 100.0).abs() < 0.01);
        // Out of a portal in the floor, what was ahead is straight up.
        let up = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        assert_eq!(turned_yaw(0.0, up), 0.0);
    }

    #[test]
    fn forward_follows_the_yaw_and_right_is_beside_it() {
        near(movement_direction(0.0, [0.0, 1.0]), [0.0, 0.0, -1.0]);
        near(movement_direction(0.0, [1.0, 0.0]), [1.0, 0.0, 0.0]);
        // A quarter turn left: forward is -X, right is -Z.
        near(movement_direction(90.0, [0.0, 1.0]), [-1.0, 0.0, 0.0]);
        near(movement_direction(90.0, [1.0, 0.0]), [0.0, 0.0, -1.0]);
        near(movement_direction(180.0, [0.0, 1.0]), [0.0, 0.0, 1.0]);
        near(movement_direction(-90.0, [0.0, 1.0]), [1.0, 0.0, 0.0]);
        // A diagonal is not faster than straight.
        let d = movement_direction(30.0, [1.0, 1.0]);
        assert!((d[0].hypot(d[2]) - 1.0).abs() < 1e-5);
        // Less than full input walks less.
        let half = movement_direction(30.0, [0.0, 0.5]);
        assert!((half[0].hypot(half[2]) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn facing_a_direction_is_the_yaw_that_walks_it() {
        for yaw in [-170.0_f32, -90.0, -10.0, 0.0, 45.0, 135.0] {
            let walked = movement_direction(yaw, [0.0, 1.0]);
            assert!(
                wrap_degrees(yaw_facing(walked) - yaw).abs() < 1e-3,
                "yaw {yaw}"
            );
        }
    }

    #[test]
    fn turning_toward_goes_the_short_way_at_the_rate() {
        assert_eq!(turn_toward(0.0, 90.0, 10.0), 10.0);
        assert_eq!(turn_toward(0.0, -90.0, 10.0), -10.0);
        assert_eq!(
            turn_toward(170.0, -170.0, 10.0),
            180.0,
            "across the seam, 20 degrees apart"
        );
        assert_eq!(
            turn_toward(0.0, 5.0, 10.0),
            5.0,
            "arrives without overshooting"
        );
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-180.0), 180.0);
    }

    #[test]
    fn control_pitch_holds_its_limits_and_yaw_wraps() {
        let mut c = CharacterComponent::default();
        c.add_control_pitch(500.0);
        assert_eq!(c.control_pitch, 80.0);
        c.add_control_pitch(-1000.0);
        assert_eq!(c.control_pitch, -80.0);
        c.view_pitch_max = 30.0;
        c.add_control_pitch(500.0);
        assert_eq!(c.control_pitch, 30.0);
        c.add_control_yaw(200.0);
        c.add_control_yaw(200.0);
        assert_eq!(c.control_yaw, wrap_degrees(400.0));
        c.add_movement_input(1.0, 0.0, 0.0, 0.5);
        c.add_movement_input(1.0, 0.0, 0.0, 0.5);
        assert_eq!(c.world_input, [1.0, 0.0, 0.0]);
    }
}
