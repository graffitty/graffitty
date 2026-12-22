//! LuaJIT world scripts on Bevy Mod Scripting.
//!
//! - Scripts run in the standard BMS Lua plugin ([`LuaScriptingPlugin`]),
//!   built on vendored LuaJIT. World scripts are trusted.
//! - Install order: `AssetPlugin`, `BMSScriptingInfrastructurePlugin`,
//!   [`LuaScriptingPlugin`], then [`WorldBindingsPlugin`] once.
//! - Scripts move only their own entity: `import_namespace("world").translate(x, y, z)`.
use bevy_app::{App, Plugin};
use bevy_mod_scripting_bindings::{InteropError, function::script_function::FunctionCallContext};

pub use bevy_mod_scripting_lua::LuaScriptingPlugin;

/// Bind movement to the entity that owns the script. Static scripts have no
/// transform, and scripts never supply a raw entity id.
pub struct WorldBindingsPlugin;

impl Plugin for WorldBindingsPlugin {
    fn build(&self, app: &mut App) {
        use bevy_mod_scripting_bindings::function::namespace::NamespaceBuilder;
        NamespaceBuilder::in_namespace(app.world_mut(), "world").register("translate", translate);
    }
}

fn translate(context: FunctionCallContext, x: f32, y: f32, z: f32) -> Result<(), InteropError> {
    use bevy_mod_scripting_bindings::WorldExtensions;
    use bevy_transform::components::Transform;
    let world = context.world()?;
    let entity = world
        .current_attachment()
        .0
        .and_then(|key| key.entity())
        .ok_or_else(|| InteropError::str("translate needs an attached entity"))?;
    world.with_component_mut::<Transform, _, _>(entity, |transform| {
        let mut transform = transform.ok_or_else(|| InteropError::str("Missing Transform"))?;
        let mut next = transform.translation;
        next.x += x;
        next.y += y;
        next.z += z;
        if !next.is_finite() {
            return Err(InteropError::str("Position must be finite"));
        }
        transform.translation = next;
        Ok(())
    })?
}
