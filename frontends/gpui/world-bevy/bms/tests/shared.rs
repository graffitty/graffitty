//! LuaJIT entity scripts dispatched through standard BMS messages.
//!
//! Each script is a real BMS entity attachment (`ScriptComponent`). Callbacks
//! go through `ScriptCallbackMessage` and `event_handler`. A callback reaches
//! only the entity it names, and each entity keeps its own Lua state.

use std::collections::VecDeque;

use bevy_app::{App, Update};
use bevy_asset::{AssetPlugin, Assets, Handle};
use bevy_ecs::{entity::Entity, message::Messages, world::World};
use bevy_mod_scripting_asset::ScriptAsset;
use bevy_mod_scripting_bindings::{
    DynamicScriptFunction, FunctionCallContext, InteropError, ScriptValue, WorldExtensions,
};
use bevy_mod_scripting_core::{
    BMSScriptingInfrastructurePlugin, IntoScriptPluginParams,
    event::{CallbackLabel, ScriptCallbackMessage, ScriptCallbackResponseMessage, ScriptErrorMessage},
    handler::event_handler,
    script::{ScriptComponent, ScriptContexts},
};
use bevy_mod_scripting_script::ScriptAttachment;
use bevy_transform::components::Transform;
use graffitty_world_bms::{LuaScriptingPlugin, WorldBindingsPlugin};

bevy_mod_scripting_core::callback_labels!(OnUpdate => "on_update", Engine => "engine");

/// Frames allowed for the loading pipeline to load every script.
const LOAD_FRAMES: usize = 16;

/// Moves by a host binding and by `world.translate`, both on the caller's entity.
const MOVER: &str = "function on_update(move) move(3.5) import_namespace('world').translate(1.25, 0, 0) end";

/// Keeps a per-context counter and reports the engine it runs on.
const COUNTER: &str = r#"
local total = 0
function on_update(dx)
  total = total + dx
  import_namespace("world").translate(dx, 0, 0)
  return total
end
function engine() return jit and jit.version or _VERSION end
"#;

/// The shared Rust binding: `move(dx)` shifts the calling script's entity along x.
fn move_binding() -> DynamicScriptFunction {
    DynamicScriptFunction::from(
        |context: FunctionCallContext, args: VecDeque<ScriptValue>| -> ScriptValue {
            match move_attached(context, args) {
                Ok(()) => ScriptValue::Unit,
                Err(error) => ScriptValue::Error(error),
            }
        },
    )
}

fn move_attached(context: FunctionCallContext, args: VecDeque<ScriptValue>) -> Result<(), InteropError> {
    let dx = number(args.front()).ok_or_else(|| InteropError::string(format!("move expects one number, got {args:?}")))?;
    let world = context.world()?;
    let entity = world
        .current_attachment()
        .0
        .and_then(|attachment| attachment.entity())
        .ok_or_else(|| InteropError::string("move must be called by an entity script".into()))?;
    world.with_component_mut::<Transform, _, _>(entity, |transform| {
        transform
            .map(|mut transform| transform.translation.x += dx as f32)
            .ok_or_else(|| InteropError::string("attached entity has no Transform".into()))
    })?
}

/// LuaJIT numbers are doubles; BMS may report whole ones as integers.
fn number(value: Option<&ScriptValue>) -> Option<f64> {
    match value? {
        ScriptValue::Float(value) => Some(*value),
        ScriptValue::Integer(value) => Some(*value as f64),
        _ => None,
    }
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins(AssetPlugin::default());
    if !app.is_plugin_added::<BMSScriptingInfrastructurePlugin>() {
        app.add_plugins(BMSScriptingInfrastructurePlugin::default());
    }
    app.add_plugins((LuaScriptingPlugin::default(), WorldBindingsPlugin));
    app.add_systems(
        Update,
        (event_handler::<OnUpdate, LuaScriptingPlugin>, event_handler::<Engine, LuaScriptingPlugin>),
    );
    app.finish();
    app.cleanup();
    app
}

fn script(world: &mut World, source: &str) -> Handle<ScriptAsset> {
    world.resource_mut::<Assets<ScriptAsset>>().add(ScriptAsset {
        content: source.as_bytes().into(),
        language: LuaScriptingPlugin::LANGUAGE,
    })
}

/// Attaches `script` to a new entity at the origin.
fn attach(world: &mut World, script: &Handle<ScriptAsset>) -> Entity {
    world.spawn((Transform::default(), ScriptComponent::new([script.clone()]))).id()
}

fn loaded(world: &World, attachment: &ScriptAttachment) -> bool {
    world
        .resource::<ScriptContexts<LuaScriptingPlugin>>()
        .read()
        .get_context(attachment)
        .is_some_and(|context| context.as_loaded().is_some())
}

/// Runs frames until every entity's script context has loaded.
fn load(app: &mut App, script: &Handle<ScriptAsset>, entities: &[Entity]) {
    let attachments: Vec<_> =
        entities.iter().map(|entity| ScriptAttachment::EntityScript(*entity, script.clone())).collect();
    for _ in 0..LOAD_FRAMES {
        if attachments.iter().all(|attachment| loaded(app.world(), attachment)) {
            break;
        }
        app.update();
    }
    for attachment in &attachments {
        assert!(loaded(app.world(), attachment), "{attachment} did not load");
    }
    app.world_mut().resource_mut::<Messages<ScriptErrorMessage>>().drain().for_each(drop);
}

/// Sends `label` to one entity's script and returns every response, by entity.
fn dispatch(
    app: &mut App,
    label: impl Into<CallbackLabel>,
    args: Vec<ScriptValue>,
    script: &Handle<ScriptAsset>,
    entity: Entity,
) -> Vec<(Option<Entity>, ScriptValue)> {
    let message = ScriptCallbackMessage::new_for_script_entity(label, args, script.clone(), entity).with_response();
    app.world_mut().write_message(message);
    app.update();
    let world = app.world_mut();
    let errors: Vec<_> = world
        .resource_mut::<Messages<ScriptErrorMessage>>()
        .drain()
        .map(|message| format!("{:?}", message.error))
        .collect();
    assert!(errors.is_empty(), "script errors: {errors:#?}");
    world
        .resource_mut::<Messages<ScriptCallbackResponseMessage>>()
        .drain()
        .map(|response| {
            let (label, entity) = (response.label.clone(), response.source_entity());
            let value = response.response.unwrap_or_else(|error| panic!("{} failed: {error:?}", label.as_ref()));
            (entity, value)
        })
        .collect()
}

fn x(app: &App, entity: Entity) -> f32 {
    app.world().get::<Transform>(entity).unwrap().translation.x
}

#[test]
fn an_entity_callback_moves_only_its_own_entity() {
    let mut app = app();
    let mover = script(app.world_mut(), MOVER);
    let first = attach(app.world_mut(), &mover);
    let second = attach(app.world_mut(), &mover);
    load(&mut app, &mover, &[first, second]);

    let binding = || vec![ScriptValue::Function(move_binding())];
    let responses = dispatch(&mut app, OnUpdate, binding(), &mover, first);
    assert_eq!(responses.iter().map(|(entity, _)| *entity).collect::<Vec<_>>(), [Some(first)]);
    assert_eq!((x(&app, first), x(&app, second)), (4.75, 0.0), "only the named entity moved");

    let responses = dispatch(&mut app, OnUpdate, binding(), &mover, second);
    assert_eq!(responses.iter().map(|(entity, _)| *entity).collect::<Vec<_>>(), [Some(second)]);
    assert_eq!((x(&app, first), x(&app, second)), (4.75, 4.75), "each script moved its own entity once");
}

#[test]
fn entity_scripts_keep_separate_luajit_state() {
    let mut app = app();
    let counter = script(app.world_mut(), COUNTER);
    let first = attach(app.world_mut(), &counter);
    let second = attach(app.world_mut(), &counter);
    load(&mut app, &counter, &[first, second]);

    let responses = dispatch(&mut app, Engine, vec![], &counter, first);
    let [(_, engine)] = &responses[..] else { panic!("one engine response, got {responses:?}") };
    assert!(matches!(engine, ScriptValue::String(version) if version.starts_with("LuaJIT")), "{engine:?}");

    let mut step = |entity, dx| {
        let responses = dispatch(&mut app, OnUpdate, vec![ScriptValue::Float(dx)], &counter, entity);
        let [(source, total)] = &responses[..] else { panic!("one response, got {responses:?}") };
        assert_eq!(*source, Some(entity));
        number(Some(total)).unwrap()
    };
    assert_eq!(step(first, 1.0), 1.0);
    assert_eq!(step(first, 2.0), 3.0);
    assert_eq!(step(second, 0.5), 0.5, "the second entity starts from its own total");
    assert_eq!(step(first, 0.25), 3.25, "the first entity kept its total");
    assert_eq!((x(&app, first), x(&app, second)), (3.25, 0.5));
}

#[test]
fn syntax_error_on_reload_preserves_the_lua_callback_and_its_upvalues() {
    let app = app();
    let id = app.world().id();
    let key = ScriptAttachment::StaticScript(Default::default());
    let source = b"local n = 0; function step() n = n + 1; return n end";
    let mut context = LuaScriptingPlugin::context_loader()(&key, source, id).unwrap();
    let step = |context: &mut _| {
        let value = LuaScriptingPlugin::handler()(vec![], &key, &"step".into(), context, id).unwrap();
        number(Some(&value)).unwrap()
    };
    assert_eq!(step(&mut context), 1.);
    let reload = LuaScriptingPlugin::context_reloader();
    assert!(reload(&key, b"function step(", &mut context, id).is_err());
    assert_eq!(step(&mut context), 2.);
    reload(&key, b"function step() return 42 end", &mut context, id).unwrap();
    assert_eq!(step(&mut context), 42.);
}
