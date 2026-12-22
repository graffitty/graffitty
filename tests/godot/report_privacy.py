"""Remove machine-specific paths from published test evidence."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]

# A `~/...` path, as shells and tab titles print it. It ends at whitespace,
# quotes, JSON escapes, HTML entities or markup, and shell separators.
TILDE_PATH = re.compile(r"(?<![\w/~.])~/[^\s\"'`\\<>&;,|()\[\]{}]*")


def public_text(text: str) -> str:
    # Replace the more specific path first, including JSON-escaped Windows paths.
    for path, replacement in [(ROOT, '${REPO}'), (Path.home(), '${HOME}')]:
        value = str(path)
        text = text.replace(value.replace('\\', '\\\\'), replacement)
        text = text.replace(value, replacement)
    return TILDE_PATH.sub(_public_tilde, text)


def _public_tilde(match: re.Match) -> str:
    # This checkout keeps its repository-relative part; any other home path
    # (an older checkout, a private project) hides its directory layout.
    path = match.group(0)
    try:
        repo = '~/' + ROOT.relative_to(Path.home()).as_posix()
    except ValueError:
        repo = None
    if repo and (path == repo or path.startswith(repo + '/')):
        return '${REPO}' + path[len(repo):]
    return '${HOME}/...'
