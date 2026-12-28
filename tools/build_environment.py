"""Environment for Cargo builds."""
import os
from pathlib import Path


def native_build_environment():
    """Keep equivalent native library search paths from invalidating Cargo's cache."""
    env = os.environ.copy()
    if "PKG_CONFIG_PATH" in env:
        env["PKG_CONFIG_PATH"] = os.pathsep.join(dict.fromkeys(env["PKG_CONFIG_PATH"].split(os.pathsep)))
    return env


def release_environment(env, target):
    """Keep this computer's home folder out of the programs.

    Rust names the source file of every possible panic, and C that of every
    assertion. macOS and Windows desktop releases set these flags by hand; see
    docs/developers/build-and-run/packaging.md.
    """
    home = str(Path.home())
    flags = env.get("RUSTFLAGS", "").split() + [f"--remap-path-prefix={home}=~"]
    env = {key: value for key, value in env.items() if key != "RUSTFLAGS"}
    # This form keeps a space inside a folder's name.
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    for name in ("CFLAGS_", "CXXFLAGS_"):
        name += target.replace("-", "_")
        env[name] = f"{env.get(name, '')} -ffile-prefix-map={home}=~".strip()
    return env
