//! Read world-local JSON on request. Lua chooses the filename and schema.
use mlua::{Error, Lua, LuaSerdeExt, Result, Table};
use std::{
    fs,
    io::Read,
    path::{Component, Path},
};

const MAX_JSON: u64 = 1024 * 1024;

fn read(root: &Path, name: &str) -> Result<serde_json::Value> {
    let invalid = || Error::runtime("expected a relative JSON file inside this world");
    if !name.ends_with(".json") || name.contains(['\\', ':', '\0']) {
        return Err(invalid());
    }
    let mut file = root.to_path_buf();
    for part in Path::new(name).components() {
        let Component::Normal(part) = part else {
            return Err(invalid());
        };
        file.push(part);
        if file.symlink_metadata()?.is_symlink() {
            return Err(invalid());
        }
    }
    if !file.is_file() || !file.canonicalize()?.starts_with(root) {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(MAX_JSON + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JSON {
        return Err(Error::runtime("world JSON exceeds 1 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(Error::external)
}

pub(super) fn install(lua: &Lua, env: &Table, root: &Path) -> Result<()> {
    let root = root.canonicalize()?;
    env.get::<Table>("world")?.set(
        "read_json",
        lua.create_function(move |lua, name: String| {
            let data = read(&root, &name)
                .map_err(|e| Error::runtime(format!("reading {name:.160}: {e}")))?;
            lua.to_value(&data)
        })?,
    )
}

pub(super) fn embedded(lua: &Lua, env: &Table, read: fn(&str) -> Option<Vec<u8>>) -> Result<()> {
    env.get::<Table>("world")?.set(
        "read_json",
        lua.create_function(move |lua, name: String| {
            let bytes = read(&name).ok_or_else(|| Error::runtime("missing embedded JSON asset"))?;
            let data: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(Error::external)?;
            lua.to_value(&data)
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_world_data_but_refuses_external_files() -> Result<()> {
        let root = std::env::temp_dir()
            .canonicalize()?
            .join(format!("world-files-{}", std::process::id()));
        fs::create_dir(&root)?;
        fs::create_dir(root.join("data"))?;
        fs::write(root.join("data/a.json"), r#"{"x":[7]}"#)?;
        let script = r#"
            local info = world.read_json("data/a.json")
            assert(info.x[1] == 7)
            function update() end
        "#;
        crate::WorldScript::from_imported_source(script, &root, &crate::Device::default())?;
        for bad in [
            "../a.json",
            "/a.json",
            "data/a.lua",
            "C:/a.json",
            "data\\a.json",
        ] {
            assert!(read(&root, bad).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("data"), root.join("link"))?;
            assert!(read(&root, "link/a.json").is_err());
        }
        fs::write(root.join("large.json"), vec![b' '; MAX_JSON as usize + 1])?;
        assert!(
            read(&root, "large.json")
                .unwrap_err()
                .to_string()
                .contains("1 MiB")
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
