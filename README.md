# Vehicles

`pulsar.vehicles` puts cars, trucks and trailers into a [Pulsar](https://github.com/Far-Beyond-Pulsar/Pulsar-Native)
level. A vehicle is a physics body with tires, suspension, an engine, a gearbox and brakes simulated on top of it. It is
described by three small JSON files, driven by a player, a script or an NPC, and tuned in two editors that test-drive the
car after every change.

An NPC (`pulsar.npcs`) whose object is a vehicle drives it: its Move To, Follow and Patrol set the same throttle, brake
and steering. It finds its way over the navmesh of its body type, or goes straight (**Mover Path** on its Nav Agent).

![The example car on the road of the Vehicle Yard level, driven from the keyboard](docs/images/driving.png)

*The `vehicle_yard` example level while playing. The plugin ships no meshes. The level now brings its own car and
wheel; this picture is from before it did, with boxes and cylinders.*

**State:** young. It drives, and there are editors for vehicles, wheels and engines. Its sounds are computed stand-ins so far, and most of it has only been exercised by its tests and the one example level. The full list is under
[What does not work yet](#what-does-not-work-yet).

## Running it

There is no standalone program: the plugin is a library the engine loads. You run it in one of two ways, both from a
checkout of Pulsar-Native with its submodules.

### Play in the editor

The editor needs the plugins, so build it with them linked in:

```bash
git clone --recursive https://github.com/Far-Beyond-Pulsar/Pulsar-Native
cd Pulsar-Native
just run-linked --project-path assets/examples/vehicle_yard
```

Press **Play in Editor**, then click the game view so it receives input. The first Play waits while the render pipeline
is built; the car is already simulating during that wait, so leave the controls alone until the picture appears.

| | Keyboard | Gamepad |
|---|---|---|
| Accelerate | W, Up | right trigger |
| Brake, and back up from standing | S, Down | left trigger |
| Steer | A and D, Left and Right | left stick |
| Handbrake | Space | bottom button |
| Shift by hand | E up, Q down | shoulders |
| Back on its wheels | R | top button |

The level has a ramp with crates behind it straight ahead, sleepers and a kerb to the right, grass, sand and ice to the
left, and a hill behind.

![The example level in the editor viewport](docs/images/yard.png)

### A packaged game

This is the closest thing to a standalone version: `just package` cooks a project and builds it as its own executable.

```bash
just package assets/examples/vehicle_yard out/vehicle_yard
```

![The example level running as a packaged game](docs/images/packaged-game.png)

It builds the whole game from source in the project's `target` folder, so expect a long first build and many gigabytes
of disk. If the packager was built outside the checkout (a shared `CARGO_TARGET_DIR`), set `PULSAR_SDK` to the
checkout; if `CARGO_TARGET_DIR` is set while it builds the game, the game is built there instead.

The packaged game was built and run on Windows: it draws the level and the car drives. Keyboard and gamepad input were
only tried in the editor, not in the packaged game.

## A car in a level

1. Give an object a `VehicleComponent`. The rigid body, mesh, audio source, player input it is built from come with it.
2. Pick a `.vehicle` file as **Vehicle Asset**. Five come with the plugin, in `plugins/Vehicles/examples/`.
3. Add a child object for each wheel, named as the file says (`Wheel_FL`, ...) or carrying a `VehicleWheelComponent`.
   Its mesh turns about the car's left-right axis. Give it no collider. A skinned mesh can name bones instead.
4. To drive it from the keyboard or a gamepad, set the **Mapping** of its Player Input to
   `plugins/Vehicles/input/mappings/IMC_Vehicle.inputmap`.

![The VehicleComponent in the inspector](docs/images/component-inspector.png)

The component has the files it uses (with optional engine and wheel files that replace the vehicle's own), the driving
inputs (throttle, brake, steer, handbrake, clutch, automatic, engine on) and, while playing, readouts: speed, engine
speed, gear, wheels on the ground, and forward and sideways g. **Simulation Detail** set to Simple uses a cheaper contact
for distant or unimportant vehicles.

**Scripts** set the same inputs (`set_drive`, `set_throttle`, `set_steer`, `set_handbrake`, `shift_up`, `set_gear`,
`set_engine_on`, `reset_upright`), read per-wheel slip, load, surface and contact point, and receive the events
`gear_changed`, `engine_started`, `engine_stalled`, `wheel_landed`, `wheel_left_ground`, `skid_started` and
`skid_ended`. While playing, the editor's **Events** list shows them:

![The Events list during play, with gear changes and input actions](docs/images/play-events.png)

A vehicle, wheel or engine file saved while the game runs is used at once. A missing file, component, wheel object or
bone is reported in the Problems panel with the object's name. Saved games keep a vehicle's engine, gear and wheel state.

## Help for the driver

All of it is off unless the `.vehicle` file asks for it:

```json
"assists": { "drift": 1.0, "grip_steering": 1.0, "speed_limit": 90 }
```

| Field | What it does |
|---|---|
| `drift` (0 to 1) | Reads that the driver wants to slide (the handbrake, then counter-steering with the throttle open) and helps to start and hold it: looser rear to begin with, more steering lock that follows where the front goes, and past about 40° more rear grip, less throttle to a rear-only drive and a damped turn |
| `grip_steering` (0 to 1) | Keeps the steering angle to what the tires can hold at this speed on this ground, and a vehicle that would tip before it slides (a bus, a truck) below where it tips. Steering against a slide is not taken away |
| `speed_limit` (km/h) | No throttle past this speed. It does not brake, so a descent can pass it |

The **Drift** test in the editors measures the first two: the furthest slide, how long it is held, and whether the
car spins.

**Where the wheels roll** is told to `pulsar_treads` after each physics run: for every wheel on the ground its place,
how far it went, the size of its contact, the load on it and how fast it slides. Ground that keeps ruts reads it. While
nothing in the level does, none of it is made.

**Smooth Motion** (on the component, on by default) shows the body between physics steps, so the car and a camera
behind it move evenly at frame rates other than the physics rate. It is shown up to one step late.

**Project Settings > Vehicles > Debug > Draw Wheel Forces** draws, in the editor viewport while a level plays, each
wheel's ray (green on the ground, red in the air), its contact, the load on it (blue) and the tire's force (magenta).
A force as large as the vehicle's weight is 3 m long. Packaged games do not draw them.

## In a multiplayer game

The server simulates every vehicle, and the player who owns its object ("Set Owner", decided on the server) drives it:
their pedals, steering, clutch and gears of every physics step are sent to it. Nobody's vehicle is driven by the
server's scripts and NPCs. When a player stops owning one, it brakes to a stand; when they are not heard for a quarter
of a second, the pedals are let go. The key (**Engine On**) and the files are the server's.

The driver does not wait for the server. Their own machine simulates the vehicle too, with the same pedals in the same
steps, and the server answers with how the vehicle stood before each. Where that differs, the vehicle is moved by most
of the difference within about 0.1 s, or by all of it at once when it is more than 3 m off. A vehicle that a joint
holds (one with a trailer) or that is in a physics grid (aboard a ship) is not predicted: its driver sees it with the
delay of the network. `course.rs` has the rules.

Players near a vehicle see it without a component that says so. Their machines move the body where the server has it and
run the simulation under it without pushing anything, so wheels, treads, sounds and readouts are there while only the
pedals and the gear are sent. **Pedals** and **Handbrake Pull** say on every machine what drives it. `online.rs` has
the rules.

## Sound

The engine loop of the `.vengine` file plays higher as the engine turns faster, as loud as its `sound.volume` curve says
for the open throttle. The wheel's `skid_asset` loops while a tire is dragged over the ground, the gearbox's
`shift_asset` plays as a gear goes in and the vehicle's `impact_asset` when it lands hard or loses or gains speed at once.

## The editors

Double-click a `.vehicle`, `.vwheel` or `.vengine` file. All have undo, save and revert, and a strip along the bottom that drives a
test car (the vehicle named at the top right) through six tests and describes the result in a sentence: **Corner**
(25 m radius), **Jump** (a ramp at 60 km/h), **Brake** (from 100 km/h), **0 to 100**, **Hill** (35 %) and **Drift** (a handbrake turn at 70 km/h, then holding the slide). Change a value
and the current test runs again, showing before and after. A dot on a tab means that test has found a problem.

### Vehicle editor

**Layout** shows the vehicle from above and from the side, nose to the left. Drag a wheel, the centre of mass, a seat or
a collision shape to where it belongs; an axle stays straight, and with **Mirror** on the wheel on the other side moves
with it. The inspector has the same places as numbers, and the body, the springs and differential of one axle at a time,
steering, brakes, seats, shapes and, under **Advanced**, inertia, air and driver help. **Start from** replaces the values
with a hatchback, sports car, off-roader, six-wheel truck, electric car or trailer; a new `.vehicle` file starts as the
hatchback. **3D** shows the meshes, or plain cylinders, with the shapes as lines. The strip along the bottom drives the
vehicle itself.

### Wheel editor

The tire's grip curves, cornering and drive/brake, with the peak and the sliding grip as handles to drag. In the
cornering view, marks show where the front and rear tires sit in the corner test. Surfaces scale grip by the name of the
physics material under the wheel.

![Wheel editor: cornering grip, after raising it, with the corner test before and after](docs/images/wheel-cornering.png)

**Size** shows the wheel in 3D, with a plain cylinder when the file names no mesh. Below it here is the jump test, with
rear suspension travel against the bump stop.

![Wheel editor: size view and the jump test](docs/images/wheel-size.png)

### Engine editor

**Torque** shows the torque and power curves, the red line and the shift points; drag the points, or paste a curve.

![Engine editor: torque and power curves with the 0 to 100 test](docs/images/engine-torque.png)

**Pull per gear** shows the force at the wheels in every gear against the drag on the flat and on a 35 % grade, and the
top speed. Drag the end of a gear to change its ratio.

![Engine editor: pull per gear with the braking test](docs/images/engine-gears.png)

## Tune a vehicle from an assistant

An assistant that is connected to the editor's Model Context Protocol (MCP) server can work with the three file types.
The editor's tools for asset files describe each format, read and check a file, and write one. A file with a value that
cannot be used is refused, and the answer names the value. So is a vehicle that the game cannot make, for example one
whose wheel file is missing. Everything else that is wrong is a warning. When the file is open in its editor, a write is
one step to undo.

The tool `vehicle_bench` drives a vehicle, or a vehicle with a given engine or wheel, through the same six tests as the
editors and returns the numbers. The tool changes nothing. To compare a change with the saved file before writing it,
pass the changed text as `text`. The tests of one call stop after 20 seconds, or after the `seconds` you give, up to 60.

## The files

All three are JSON with `"version": 1`. A file from a newer version is refused, fields the plugin does not know are kept
when saving, and unusable values are repaired and reported. Files refer to each other by id, with a path as a hint.

| File | Holds |
|---|---|
| `.vehicle` | Mass, centre of mass, collision shapes (box, sphere, capsule), axles (steering, drive, brake and handbrake share, suspension, anti-roll bar, differential), each wheel's mount and the object or bone that shows it, centre differential, steering (lock against speed, rate, Ackermann, counter-steer), brakes (torque, ABS, traction control, auto hold), drag and lift, seats, and which engine and wheels |
| `.vwheel` | Radius, width, mass, contact shape (cylinder or ray), tire (grip, peak slip and angle, sliding grip, load sensitivity, relaxation, rolling resistance), per-surface factors, mesh |
| `.vengine` | Combustion or electric, torque curve, engine braking, inertia, idle, red line, stall, clutch, gearbox (automatic, sequential or manual; ratios, reverse, efficiency, shift time and points), sound |

A `.vehicle` with `"engine": null` is a trailer. Differentials are open, limited slip or locked.

Examples in [`examples_assets/examples`](examples_assets/examples):

- **Vehicles:** hatchback (front drive), sports car (rear drive), off-roader (four-wheel drive), six-wheel truck,
  electric car.
- **Wheels:** `road16`, `sport18`, `all_terrain17`, `low_rolling17`, `truck22`.
- **Engines:** `small_petrol`, `sport_petrol`, `offroad_diesel`, `truck_diesel`, `electric_motor`.

They name no meshes, and their sounds are computed stand-ins. Units are SI unless a field says otherwise (RPM, degrees). +Y is up, a vehicle looks
along -Z and +X is its right.

In snow, mud or sand that lies on the ground (`pulsar_treads::soft`), a wheel stands on what is solid under it, holds
less, and is held back by what it has to press down ahead of it: 0.5 sqrt(depth it sinks / its diameter) of its load.
In a rut that is almost nothing. A wheel file that has a surface called `snow`, `mud` or `sand` says how the tire grips
there; `rolling` and `drag` are not used then.

On a wet road, in a puddle and on ice, which the same contract tells of, it does not sink, so it only holds less: 0.7,
0.6 and 0.12 of what it holds on that road dry. Surfaces called `water` and `ice` in a wheel file say otherwise.

## What it builds on

The plugin requires these plugins ([`pulsar-plugin.toml`](pulsar-plugin.toml)). With one disabled, so is this one, and
the Extensions window says which is missing.

| Plugin | What it does for vehicles |
|---|---|
| Physics | Moves the body, casts the wheel contacts, supplies the surface under each wheel. The vehicle is driven *inside* the physics steps, through `physics_api::drive` |
| Meshes | Draws the body and the wheels |
| Input | The player's actions (throttle, brake, steer, handbrake, shift, reset) and the mapping that ships with this plugin |
| Audio | The engine, skids, gears and hits are told to its voices (`audio_api`); the vehicle's Audio Source sets their bus, distances, volume and pitch |

## Settings

**Project Settings > Vehicles**: best wheel contact (cylinder or ray), simulation rate inside a physics step (240 to
960 Hz, default 480), how many vehicles before they are stepped in parallel (default 8), the distance beyond which wheels
are no longer turned on screen (default 200 m), and km/h or mph in the editors. Vehicles use the collision layer
"Vehicle" if the project has a layer table with it, and the default layer otherwise.

## Code

| Crate | Path | What |
|---|---|---|
| `vehicles_sim` | `sim/` | Tires, suspension, driveline, assists and the test bench. No engine crate; a step allocates nothing and is deterministic |
| `vehicles_assets` | `assets/` | The three file formats and the vehicle they make together. No engine crate. Also the input actions and mapping |
| `vehicles_component` | `component/` | `VehicleComponent`, `VehicleWheelComponent`, events, and the driver physics calls before each step |
| `vehicles_editor` | `editor/` | The vehicle, wheel and engine editors, and what an assistant uses: the three file formats and `vehicle_bench` |
| `vehicles_plugin` | `.` | The root crate: every registration, settings, and the served `plugins/Vehicles/` folder |

In Pulsar-Native:

```bash
cargo test -p vehicles_sim -p vehicles_assets -p vehicles_component -p vehicles_editor -p vehicles_plugin
cargo test -p installed_plugins --test integration vehicles
```

## What does not work yet

- **Simple sound.** The engine is one loop played higher and lower, so it sounds thin far from the speed it was
  recorded at. NPCs do not hear vehicles.
- **The `.vehicle` editor is new** and has not been tried by hand. Collision shapes cannot be rotated in it.
- **Little art.** The example files name no meshes, and their sounds are stand-ins. The Vehicle Yard level has a
  plain car and wheel of its own.
- **Some drivers on another machine feel the network.** A vehicle with a trailer or aboard a ship is not predicted there:
  it answers after the way to the server and back, plus the 0.1 s that everything is shown late.
- **What a predicted vehicle hits is not predicted.** Its driver's machine has other cars where they were a moment ago,
  so a crash between two moving cars looks different there at first and is then put right.
- **Lightly verified.** Both component types are marked `unverified` in [`ledger.toml`](ledger.toml). In a running
  editor, the hatchback was driven from the keyboard with the throttle and the two editors above were opened and used.
  Gamepad driving, the other four vehicles, bone wheels, trailers and saved games were not tried by hand.
- **Vehicles in a world on several servers** were not tried: one that drives from one server's part to the next.

## License

MPL 2.0, see [LICENSE](LICENSE).
