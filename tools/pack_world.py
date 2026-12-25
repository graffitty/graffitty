# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Pack a Lua world folder into the files a world host serves.

    uv run tools/pack_world.py harbor-src --output dist/harbor
    uv run tools/pack_world.py bistro --output dist/bistro \\
        --base-url https://example.com/worlds/bistro --archive-name bistro-world.zip \
        --archive-url https://downloads.example.com/bistro/v1.0.0/bistro-world.zip

The folder needs `world.json`, `init.lua` and `<id>.mesh`. `--output` gets:

    <id>.zip       one `<id>-<version>/` folder holding the world. Its own
                   world.json has no `dist`, and `thumbnail` is a file beside it.
    world.json     the same metadata for hosts: `thumbnail` and `dist.url`
                   point at the files below, relative by default or under
                   `--base-url`. `dist` also gives the ZIP's size and SHA-256.
                   `--archive-url` sets `dist.url` alone, for a ZIP hosted
                   apart from the metadata.
    <thumbnail>    a copy of the world's thumbnail, if it has one.

`world.json` may list `presets`, each `{"id", "name", "entry"}`; the first is
the default. Each `entry` is a lowercase `.lua` file beside `init.lua`, which
stays required.

`settings` may declare what the world reads from `[worlds.<id>]`, each
`{"type", "default"}` with optional `min`, `max` and `choices`.

The ZIP is reproducible: sorted entries, fixed times and Unix modes.
It never holds symlinks, special files, hidden files or names that
another platform cannot unpack. `.DS_Store` files are left out.
"""

import argparse
import hashlib
import io
import json
import math
import os
import re
import shutil
import stat
import sys
import tarfile
import tempfile
import unicodedata
import zipfile
from pathlib import Path
from urllib.parse import quote, urlsplit

# The installer's limits (crates/world-installer).
MANIFEST_LIMIT = 64 * 1024
THUMBNAIL_LIMIT = 4 << 20
MAX_ID = 48
MAX_PRESETS = 32
PRESET_KEYS = {"id", "name", "entry"}
MAX_SETTINGS = 64
MAX_CHOICES = 64
MAX_SETTING_KEY = 128
MAX_SETTING_TEXT = 1024
SETTING_KEY = re.compile(r"[a-z][a-z0-9_]*(?:\.[a-z][a-z0-9_]*)*")
# Keys Graffitty reads from every world's table.
RESERVED_SETTINGS = {
    "terminal", "terminal_window", "tab_switch", "session_switch", "backdrop", "render_scale", "motion_render_scale",
    "backdrop_dof", "sheet", "window", "weather", "lighting", "surface_order",
}
ENTRY = re.compile(r"[a-z0-9][a-z0-9_.-]*\.lua")
MAX_ENTRIES = 10_000
MAX_PATH = 1024
MAX_PART = 255
THUMBNAIL_TYPES = (".jpg", ".jpeg", ".png", ".webp")
# Characters Windows refuses in file names, plus the zip path separators.
RESERVED_CHARS = set('\\/:*?"<>|')
DEVICES = {"con", "prn", "aux", "nul", *(f"com{n}" for n in range(10)), *(f"lpt{n}" for n in range(10))}
SKIPPED = {".DS_Store"}
ID = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,46}[a-z0-9])?")
# Semantic version 2.0.0, in its canonical form.
NUMBER = r"(?:0|[1-9]\d*)"
IDENT = r"(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-{IDENT}(?:\.{IDENT})*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?")
# 1980-01-01, the earliest zip time.
EPOCH = (1980, 1, 1, 0, 0, 0)


class PackError(Exception):
    """The folder or arguments cannot make a world package."""


def safe_part(part):
    """A file or folder name every supported platform unpacks unchanged."""
    return (
        bool(part)
        and len(part.encode()) <= MAX_PART
        and not part.startswith((".", " "))
        and not part.endswith((".", " "))
        and not any(unicodedata.category(c) == "Cc" or c in RESERVED_CHARS for c in part)
        and part.split(".")[0].rstrip().lower() not in DEVICES
    )


def safe_basename(name, suffixes):
    return safe_part(name) and name.lower().endswith(suffixes)


def display_name(name):
    return isinstance(name, str) and bool(name.strip()) and not any(unicodedata.category(c) == "Cc" for c in name)


def world_id_shape(value):
    return isinstance(value, str) and len(value) <= MAX_ID and bool(ID.fullmatch(value))


def check_presets(presets):
    """The optional `presets` list: 1 to 32 `{id, name, entry}`, first is the default."""
    if not isinstance(presets, list) or not 1 <= len(presets) <= MAX_PRESETS:
        raise PackError(f"world.json presets must be a list of 1 to {MAX_PRESETS} presets")
    seen = set()
    for index, preset in enumerate(presets):
        where = f"world.json presets[{index}]"
        if not isinstance(preset, dict) or set(preset) != PRESET_KEYS:
            raise PackError(f"{where} must have exactly id, name and entry")
        if not world_id_shape(preset["id"]):
            raise PackError(f"{where} id must be 1 to {MAX_ID} lowercase letters, digits and inner hyphens")
        if preset["id"] in seen:
            raise PackError(f"{where} repeats the preset id {preset['id']}")
        seen.add(preset["id"])
        if not display_name(preset["name"]):
            raise PackError(f"{where} has an invalid name")
        entry = preset["entry"]
        if not isinstance(entry, str) or not ENTRY.fullmatch(entry) or not safe_part(entry):
            raise PackError(f"{where} entry must be a lowercase .lua file name beside init.lua")


def is_number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def setting_error(setting, value):
    """Why `value` does not fit `setting`, or None."""
    kind = setting["type"]
    fits = {
        "boolean": isinstance(value, bool),
        "integer": isinstance(value, int) and not isinstance(value, bool) and -(2**63) <= value < 2**63,
        "number": is_number(value),
        "string": isinstance(value, str) and len(value.encode()) <= MAX_SETTING_TEXT,
    }[kind]
    if not fits:
        return f"is not a valid {kind}"
    if kind in ("integer", "number"):
        if setting.get("min") is not None and value < setting["min"]:
            return f"is below min {setting['min']}"
        if setting.get("max") is not None and value > setting["max"]:
            return f"is above max {setting['max']}"
    if setting.get("choices") and value not in setting["choices"]:
        return "is not one of the choices"
    return None


def check_settings(settings):
    """The optional `settings` map: dotted key to `{type, default, min?, max?, choices?}`."""
    if not isinstance(settings, dict) or len(settings) > MAX_SETTINGS:
        raise PackError(f"world.json settings must be an object of at most {MAX_SETTINGS} settings")
    for key, setting in settings.items():
        where = f"world.json setting {key!r}"
        if len(key) > MAX_SETTING_KEY or not SETTING_KEY.fullmatch(key):
            raise PackError(f'{where} must be a dotted lowercase key such as "fog.density"')
        if key.split(".")[0] in RESERVED_SETTINGS:
            raise PackError(f"{where} uses a name Graffitty reads itself")
        if any(other.startswith(key + ".") for other in settings):
            raise PackError(f"{where} is also a table of settings")
        if (not isinstance(setting, dict) or not {"type", "default"} <= set(setting)
                or set(setting) - {"type", "default", "min", "max", "choices"}):
            raise PackError(f"{where} needs type and default, and may have min, max and choices")
        if setting["type"] not in ("boolean", "integer", "number", "string"):
            raise PackError(f"{where} type must be boolean, integer, number or string")
        limits = [setting[name] for name in ("min", "max") if setting.get(name) is not None]
        if limits and setting["type"] not in ("integer", "number"):
            raise PackError(f"{where} min and max need a number or integer")
        if not all(map(is_number, limits)):
            raise PackError(f"{where} min and max must be numbers")
        if len(limits) == 2 and limits[0] > limits[1]:
            raise PackError(f"{where} min is above max")
        choices = setting.get("choices", [])
        if not isinstance(choices, list) or len(choices) > MAX_CHOICES:
            raise PackError(f"{where} choices must be a list of at most {MAX_CHOICES}")
        for value in [*choices, setting["default"]]:
            if error := setting_error(setting, value):
                raise PackError(f"{where}: {value!r} {error}")


def read_manifest(folder):
    path = folder / "world.json"
    if not path.is_file() or path.is_symlink():
        raise PackError(f"{folder} has no regular world.json")
    raw = path.read_bytes()
    if len(raw) > MANIFEST_LIMIT:
        raise PackError("world.json exceeds 64 KiB")
    try:
        data = json.loads(raw)
    except ValueError as error:
        raise PackError(f"invalid world.json: {error}") from error
    if not isinstance(data, dict):
        raise PackError("world.json must be an object")
    world_id, name, version = data.get("id"), data.get("name"), data.get("version")
    if not world_id_shape(world_id):
        raise PackError(f"world.json id must be 1 to {MAX_ID} lowercase letters, digits and inner hyphens")
    if not display_name(name):
        raise PackError("invalid world.json name")
    if not isinstance(version, str) or not VERSION.fullmatch(version):
        raise PackError("world.json version must be a semantic version such as 1.0.0")
    engines = data.get("engines")
    if not isinstance(engines, dict) or not isinstance(engines.get("graffitty"), str) or not engines["graffitty"].strip():
        raise PackError("world.json needs an engines.graffitty version range")
    thumbnail = data.get("thumbnail", "thumbnail.jpg")
    if not isinstance(thumbnail, str) or not safe_basename(thumbnail, THUMBNAIL_TYPES):
        raise PackError("world.json thumbnail must name a JPG, PNG or WebP beside world.json")
    if "presets" in data:
        check_presets(data["presets"])
    if "settings" in data:
        check_settings(data["settings"])
    return data, thumbnail


def collect(folder):
    """Every file and folder to pack, as sorted relative POSIX paths."""
    entries, seen = [], {}
    for root, dirs, files in os.walk(folder, followlinks=False):
        here = Path(root)
        for name in sorted(dirs + files):
            path = here / name
            relative = path.relative_to(folder).as_posix()
            mode = path.lstat().st_mode
            if stat.S_ISLNK(mode):
                raise PackError(f"{relative} is a symlink")
            if name in SKIPPED and stat.S_ISREG(mode):
                continue
            if not (stat.S_ISREG(mode) or stat.S_ISDIR(mode)):
                raise PackError(f"{relative} is not a plain file or folder")
            if not safe_part(name):
                raise PackError(f"unsafe name in world: {relative!r}")
            # Case-insensitive file systems (iOS, macOS, Windows) would merge these.
            key = unicodedata.normalize("NFC", relative).lower()
            if key in seen:
                raise PackError(f"{relative} and {seen[key]} differ only in case")
            seen[key] = relative
            entries.append((relative, stat.S_ISDIR(mode)))
        dirs[:] = [d for d in dirs if not (here / d).is_symlink()]
    if len(entries) + 1 > MAX_ENTRIES:
        raise PackError("the world has too many files")
    return sorted(entries)


def base_url(value):
    if value is None:
        return None
    parts = urlsplit(value)
    if parts.scheme != "https" or not parts.hostname or parts.username or parts.password or parts.query or parts.fragment:
        raise PackError("--base-url must be a plain https:// address")
    return value.rstrip("/") + "/"


def archive_url(value):
    """An absolute https:// address of the ZIP itself, for split hosting."""
    if value is None:
        return None
    parts = urlsplit(value)
    if (parts.scheme != "https" or not parts.hostname or parts.username or parts.password
            or parts.fragment or not parts.path.strip("/") or parts.path.endswith("/")
            or any(c.isspace() or unicodedata.category(c) == "Cc" for c in value)):
        raise PackError("--archive-url must be an https:// address of the ZIP file")
    return value


def reference(base, name):
    return quote(name) if base is None else base + quote(name)


def write_zip(target, folder, wrapper, entries, manifest):
    def info(name, directory):
        item = zipfile.ZipInfo(name, EPOCH)
        item.create_system = 3
        item.external_attr = ((0o40755 if directory else 0o100644) << 16) | (0x10 if directory else 0)
        item.compress_type = zipfile.ZIP_STORED if directory else zipfile.ZIP_DEFLATED
        return item

    with zipfile.ZipFile(target, "w", allowZip64=False) as archive:
        archive.writestr(info(f"{wrapper}/", True), b"")
        for relative, directory in entries:
            name = f"{wrapper}/{relative}" + ("/" if directory else "")
            if len(name.encode()) > MAX_PATH:
                raise PackError(f"{relative} has too long a path")
            if directory:
                archive.writestr(info(name, True), b"")
            elif relative == "world.json":
                archive.writestr(info(name, False), manifest, compresslevel=9)
            else:
                with open(folder / relative, "rb") as source, archive.open(info(name, False), "w") as out:
                    shutil.copyfileobj(source, out, 1 << 20)


def write_tar_zst(target, folder, wrapper, entries, manifest):
    if sys.version_info < (3, 14):
        raise PackError("tar.zst requires Python 3.14 or newer")
    try:
        archive = tarfile.open(target, "w:zst", format=tarfile.GNU_FORMAT)
    except tarfile.CompressionError as error:
        raise PackError("Python needs Zstandard support for tar.zst") from error
    with archive:
        for relative, directory in [("", True), *entries]:
            name = f"{wrapper}/{relative}"
            if len(name.encode()) + int(directory) > MAX_PATH:
                raise PackError(f"{relative} has too long a path")
            item = tarfile.TarInfo(name)
            item.mode = 0o755 if directory else 0o644
            if directory:
                item.type = tarfile.DIRTYPE
                archive.addfile(item)
            elif relative == "world.json":
                item.size = len(manifest)
                archive.addfile(item, io.BytesIO(manifest))
            else:
                with open(folder / relative, "rb") as source:
                    item.size = os.fstat(source.fileno()).st_size
                    archive.addfile(item, source)


def pack(folder, output, base=None, archive_name=None, archive_address=None):
    """Write the package of `folder` into `output`; returns the host world.json data."""
    folder, output = Path(folder), Path(output)
    if folder.is_symlink() or not folder.is_dir():
        raise PackError(f"{folder} is not a folder")
    folder = folder.resolve(strict=True)
    resolved_output = output.resolve()
    if resolved_output == folder or resolved_output.is_relative_to(folder):
        raise PackError("--output must be outside the world folder")
    data, thumbnail = read_manifest(folder)
    world_id, version = data["id"], data["version"]
    for required in ("init.lua", f"{world_id}.mesh"):
        path = folder / required
        if path.is_symlink() or not path.is_file():
            raise PackError(f"the world needs {required}")
    for preset in data.get("presets", []):
        path = folder / preset["entry"]
        if path.is_symlink() or not path.is_file():
            raise PackError(f"preset {preset['id']} needs {preset['entry']}")
    entries = collect(folder)
    archive_name = archive_name or f"{world_id}.zip"
    if not safe_basename(archive_name, (".zip", ".tar.zst")):
        raise PackError("--archive-name must be a plain file name ending in .zip or .tar.zst")
    base = base_url(base)
    archive_address = archive_url(archive_address)
    thumbnail_path = folder / thumbnail
    has_thumbnail = thumbnail_path.is_file() and not thumbnail_path.is_symlink()
    if "thumbnail" in data and not has_thumbnail:
        raise PackError(f"world.json names {thumbnail}, which is missing")
    if has_thumbnail and thumbnail_path.stat().st_size > THUMBNAIL_LIMIT:
        raise PackError(f"{thumbnail} is larger than 4 MiB")
    names = {"world.json", archive_name} | ({thumbnail} if has_thumbnail else set())
    if len({name.lower() for name in names}) != len(names):
        raise PackError("--archive-name must differ from world.json and the thumbnail")

    internal = {key: value for key, value in data.items() if key != "dist"}
    if has_thumbnail:
        internal["thumbnail"] = thumbnail
    manifest = (json.dumps(internal, indent=2, ensure_ascii=False) + "\n").encode()
    if len(manifest) > MANIFEST_LIMIT:
        raise PackError("world.json exceeds 64 KiB")

    output.mkdir(parents=True, exist_ok=True)
    staging = Path(tempfile.mkdtemp(prefix=".pack-world-", dir=output))
    try:
        archive = staging / archive_name
        try:
            write = write_tar_zst if archive_name.lower().endswith(".tar.zst") else write_zip
            write(archive, folder, f"{world_id}-{version}", entries, manifest)
        # zipfile raises RuntimeError for a single member past 4 GiB.
        except (zipfile.LargeZipFile, RuntimeError) as error:
            raise PackError("the world is too large for a ZIP without zip64") from error
        digest = hashlib.sha256()
        with open(archive, "rb") as file:
            for chunk in iter(lambda: file.read(1 << 20), b""):
                digest.update(chunk)
        external = {key: value for key, value in internal.items() if key != "thumbnail"}
        if has_thumbnail:
            external["thumbnail"] = reference(base, thumbnail)
            shutil.copyfile(thumbnail_path, staging / thumbnail)
        external["dist"] = {
            "url": archive_address or reference(base, archive_name),
            "size": archive.stat().st_size,
            "sha256": digest.hexdigest(),
        }
        (staging / "world.json").write_text(json.dumps(external, indent=2, ensure_ascii=False) + "\n")
        for name in sorted(names):
            os.replace(staging / name, output / name)
    finally:
        shutil.rmtree(staging, ignore_errors=True)
    return external


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("folder", type=Path, help="world folder holding world.json, init.lua and <id>.mesh")
    parser.add_argument("--output", type=Path, required=True, help="folder for the archive, world.json and thumbnail")
    parser.add_argument("--base-url", help="https:// address the files will be served from")
    parser.add_argument("--archive-name", help="ZIP or tar.zst file name (default <id>.zip)")
    parser.add_argument("--archive-url", help="https:// address of the archive when it is hosted apart (sets dist.url only)")
    args = parser.parse_args(argv)
    try:
        external = pack(args.folder, args.output, args.base_url, args.archive_name, args.archive_url)
    except (PackError, OSError) as error:
        print(f"pack_world: {error}", file=sys.stderr)
        return 1
    print(f"Packed {external['id']} {external['version']}: {args.output / 'world.json'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
