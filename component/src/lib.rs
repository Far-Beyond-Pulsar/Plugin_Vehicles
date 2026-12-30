//! Vehicles (`pulsar.vehicles`): the component crate.
//!
//! - [`component`]: what a level holds and a script drives.
//! - [`driver`]: `vehicles_sim` inside the physics steps, for every vehicle
//!   of a session, on the simulation's thread.
//! - [`session`]: the game thread's side of it: it reads files
//!   ([`files`]), hands over the pedals ([`wish`]) and shows what came out
//!   (wheels: [`wheels`], happenings: [`events`]).
//! - [`input`]: the player's actions.
//! - `npc`: NPCs that drive (`npcs_api`), by [`autopilot`].
//! - `online`: who drives in a multiplayer game, and what the others see.
//! - `course`: a vehicle that its player's machine simulates besides the server.
//! - [`problems`]: what the Problems panel says; [`settings`]: the project's.
//!
//! Bodies, colliders and rays are physics' (`physics_api`), meshes the meshes
//! plugin's, sounds audio's and actions input's: this crate only tells them
//! what a vehicle does. The plugin's root crate (`vehicles_plugin`) registers
//! what is here.
//!
//! What a vehicle sounds like is told to audio's voices (`sound`): the engine
//! by speed and open throttle, skids, gears, landings and hits.

pub mod autopilot;
pub mod component;
mod course;
pub mod debug;
pub mod driver;
pub mod events;
pub mod files;
pub mod input;
mod npc;
mod online;
pub mod problems;
pub mod session;
pub mod settings;
mod sound;
pub mod wheels;
pub mod wish;

pub use component::{
    EngineFilePath, MEMBERS, SimulationDetail, VEHICLE_CLASS_NAME, VehicleComponent,
    VehicleFilePath, VehicleWheelComponent, WHEEL_CLASS_NAME, WheelFilePath,
};
