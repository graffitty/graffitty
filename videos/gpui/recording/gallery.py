"""Build a local side-by-side review of validated application captures."""
import json
import re
from pathlib import Path
import subprocess

from gpui_movie import check_encoder, probe_av1

WORLD_ID = re.compile(r"[a-zA-Z0-9_-]+")


def gallery(folder: Path, *, title="Session flights", effect="Fly Away and In"):
    entries = []
    for movie in sorted(folder.glob("*.mp4")):
        if not movie.is_file() or not WORLD_ID.fullmatch(movie.stem):
            continue
        scene = movie.stem.replace("-", " ").replace("_", " ").title()
        _, stream = probe_av1(movie)
        count = int(stream["nb_read_frames"])
        if stream["avg_frame_rate"] != "60/1":
            raise ValueError(f"Expected 60 fps in {movie}")
        poster = movie.with_suffix(".jpg")
        subprocess.run([check_encoder(), "-loglevel", "error", "-y", "-i", str(movie),
                        "-frames:v", "1", "-vf", "scale=960:-2", "-q:v", "2", str(poster)], check=True)
        entries.append(dict(title=scene, file=movie.name, poster=poster.name, frames=count,
                            width=stream["width"], height=stream["height"], fps=60))
    if not entries:
        raise ValueError("No recordings in the output directory")
    cards = "".join(f"""<article><h2>{e['title']}</h2>
<video data-frames="{e['frames']}" controls muted playsinline preload="metadata" poster="{e['poster']}" src="{e['file']}"></video>
<p>{e['width']} × {e['height']} · {e['frames']} frames · {e['frames']/60:.2f} s
<a href="{e['file']}">Open MP4</a></p></article>""" for e in entries)
    page = Path(__file__).with_name("gallery.html").read_text().replace("<!-- clips -->", cards)
    page = page.replace("<!-- title -->", title).replace("<!-- effect -->", effect)
    (folder / "index.html").write_text(page)
    (folder / "index.json").write_text(json.dumps(entries, indent=2) + "\n")
    return folder / "index.html"
