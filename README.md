# Character

Put a walking, jumping, crouching and swimming character in a level as one object. It brings together a skeletal mesh, its animation, a character controller and the player's input.

## Getting started

Open the **Create** menu of the level editor and choose **Character**.

A script drives it through `CharacterComponent`: which way to move, jumping, crouching and sprinting.

## What you need

Pulsar. The plugin comes with the engine and is on by default, so there is nothing to install. A project can turn it off in its `Pulsar.toml`:

```toml
[plugins]
"pulsar.character" = false
```

- The Meshes, Animation and Physics plugins, which also come with Pulsar. If one is off, this plugin is off too.
- The Input plugin, if a player is to control the character.

## For developers

`pulsar.character` ("Character") is a plugin of
[Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native), the engine and editor that renders with
[Helio](https://github.com/Far-Beyond-Pulsar/Helio). Pulsar-Native vendors this repository as a git submodule
at `plugins/vendor/character`.

### What it owns

Every object kind is a plugin. A plugin owns its SceneDB components (their
data and scriptable methods; the editor calls the same methods scripts do),
the contracts other kinds read, its file formats and its editor UI. Other
plugins meet this one only through contracts, and this one meets them the
same way.

| Crate | Path | What |
|---|---|---|
| `character_api` | `api/` | What other plugins use of a character every frame, without this plugin's crates: how fast it walks and the way it is asked to go (`Character`) |
| `character_plugin` | `.` | Character (`pulsar.character`): the plugin's root crate. It holds the `CharacterComponent` class, its movement system `pulsar.character.move`, and the level editor's Create entry (with `editor`) |

`CharacterComponent` is what a user places and a script drives. In the
inspector it is one card, in the component tree one entry, and in scripts one
component (`Presentation::Facade`). Placing it also places the classes it is
built from (`ClassSpec.requires`). Each of those is its own component
instance nested under it, owned by its own plugin:

- `SkeletalMeshComponent` (meshes)
- `AnimationComponent` (animation)
- `CharacterControllerComponent` (physics)
- `PlayerInputComponent` (input), when that plugin is enabled

The plugin links none of their crates. It requires their `class` contracts to
place them, and drives the controller through physics' `CharacterController`
(`physics_api::character`): typed properties, with no names looked up in a frame.

Each frame the `pulsar.character.move` system turns the character's
`move_input` and `jump` into the controller's desired velocity and vertical
speed. It gets to its speed, and to a stop, at `acceleration`, and an animation
that picks poses by where the character goes hears it here
(`pulsar_scene_model::motion::Course`). While `crouch` is set it asks the controller for `crouch_height`, walks
at `crouch_speed` (while `sprint` is set, at `sprint_speed`) and brings the object's camera down with the capsule; cleared,
the character stands up once the controller has room to. Where water carries the controller it swims (`swimming`) at
`swim_speed`, where it looks: along the surface when it looks about level, down with a look down or with `crouch`, and up
with a look up. `jump` is a stroke up, and takes it out onto a quay or a boat it swims against. It runs after the player's input is read (`pulsar.input.devices`) and
before physics steps (`pulsar.physics.step`).

`control_yaw`, `control_pitch` and `move_input` are as on level ground. The
way the ground stands is the controller's (`pulsar_scene_model::motion::Stance`):
on a planet the body, the walk and the course are turned with it, so a character
walks around one upright and scripts need no other numbers there.

A character that a player controls over a network walks by numbered steps
instead (`pulsar_scene_model::piloted`): on the player's machine each step is
made from what they ask now, on the server from the same asks as they arrive,
so both controllers do the same. The server knows a player's direction, view,
jump, crouch and sprint. It does not learn of a speed that a script changed only
on the player's machine: use `sprint`, or change it in an event that runs on
the server. `crouching` says whether it is crouched, on every machine. Another
player's character is left where the server has it, and its animation hears how
it goes.

With the plugin disabled, a level holding characters still loads. Each
character is kept as an unresolved component with its data intact, and its
member components stay live under their own plugins.

- **Runtime module** (what a game built for a project links): `character_plugin`.
- **Editor module** (what the editor links in addition): `character_plugin` with its
  `editor` feature (the Create menu's "Character").
- **Requires**: the class contracts `pulsar.meshes.classes`,
  `pulsar.animation.classes` and `pulsar.physics.classes`, and
  `pulsar.physics.api`, plus
  `pulsar.input.classes` (optional). The descriptor is `pulsar-plugin.toml`.
  If a required provider is absent or disabled, activation names it and
  disables this plugin.
- **Provides**: `pulsar.character.classes` (`CharacterComponent`) and
  `pulsar.character.api` (`character_api`).

### Building and testing

Like [Plugin_Physics](https://github.com/Far-Beyond-Pulsar/Plugin_Physics), this plugin's crate is a member
of Pulsar-Native's workspace. Its dependencies are `workspace = true`, so it
builds only inside a Pulsar-Native checkout:

```bash
git clone --recursive https://github.com/Far-Beyond-Pulsar/Pulsar-Native
cd Pulsar-Native
cargo check -p character_plugin --features character_plugin/editor --tests
cargo test -p installed_plugins --test character
```

The character's tests compose it with the plugins it is built from, so they
live in Pulsar-Native's installed set (`plugins/installed/tests/character.rs`):
placing it, absent input, a refused member, walking in a game, and reloading
with the plugin removed. This repository's CI checks the plugin inside a
Pulsar-Native checkout: rustfmt, clippy and the `ci` profile's tests.

A change that spans this plugin and Pulsar-Native merges dependency-first:
merge here, re-pin `plugins/vendor/character` in Pulsar-Native to this
repository's `main`, then merge the Pulsar-Native PR (Pulsar-Native's
`.agents/CRATES.md`, "Submodule pins").

### Architecture

- [Every object kind is a plugin](https://github.com/Far-Beyond-Pulsar/Helio/blob/main/docs/architecture/plugin-migration.md): the
  rule, the plugin table and the "As built" notes of each phase.
- [The `helio-architecture` skill](https://github.com/Far-Beyond-Pulsar/Helio/blob/main/.agents/skills/helio-architecture/SKILL.md): required reading for any change
  here (see `AGENTS.md`).
- Pulsar-Native's `.agents/PLUGIN_SYSTEM.md` ("Contracts", "Component
  classes") and `.agents/PLUGIN_API_REFACTOR_PLAN.md` section 14: plugin
  descriptors, class specs, systems and facades.

The plugin was written in Pulsar-Native's p22 batch (Pulsar-Native#1608
phase 5) and moved here before that batch merged.

### License

MPL-2.0 (`LICENSE`).
