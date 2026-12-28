//! The character plugin's contract: asking a `CharacterComponent` to walk,
//! without depending on the plugin.

pulsar_world_registry::component_api! {
    /// The characters of a level, one object at a time.
    pub struct Character for "CharacterComponent" {
        /// Walking speed, metres per second, at full input.
        pub walk_speed: f32,
        /// The same where it swims.
        pub swim_speed: f32,
        /// A direction of the world to walk in, 1 long at full input. The
        /// character clears it once it has used it, every frame.
        pub world_input: [f32; 3],
    }
}
