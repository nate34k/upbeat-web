"""Fix known bugs in the installed tidal-dl-ng package (r3ferrei/tidal-dl-ng-1 fork).

Run with the interpreter of the virtualenv that holds tidal-dl-ng:

    <venv>/bin/python -I tidal_patch.py

Idempotent: every fix checks whether it is still needed. Prints one line per
file changed. Used by the Docker build, the in-app installer, and before each
tidal-dl-ng command run from upbeat-web.
"""

import importlib.util
import pathlib
import re
import sys

MARKER = "# upbeat-web: robust cover download"

# Download.cover_data(): if requests.get() raises (DNS hiccup, timeout), the
# `finally: response.close()` hits an unbound `response` and the resulting
# UnboundLocalError discards the whole, already downloaded, track. Retry a few
# times and fall back to "no cover" instead.
COVER_OLD = re.compile(
    r"(?P<i>[ \t]+)if url:\n"
    r"(?P=i)[ \t]+try:\n"
    r"[ \t]+response: requests\.Response = requests\.get\(url, timeout=REQUESTS_TIMEOUT_SEC\)\n"
    r"[ \t]+result = response\.content\n"
    r"[ \t]+except Exception as e:\n"
    r"(?:[ \t]+#[^\n]*\n)?"
    r"[ \t]+print\(e\)\n"
    r"[ \t]+finally:\n"
    r"[ \t]+response\.close\(\)\n"
)


def cover_new(i: str) -> str:
    s = "    "
    return (
        f"{i}if url:\n"
        f"{i}{s}{MARKER}\n"
        f"{i}{s}for attempt in range(3):\n"
        f"{i}{s}{s}response = None\n"
        f"{i}{s}{s}try:\n"
        f"{i}{s}{s}{s}response = requests.get(url, timeout=REQUESTS_TIMEOUT_SEC)\n"
        f"{i}{s}{s}{s}response.raise_for_status()\n"
        f"{i}{s}{s}{s}result = response.content\n"
        f"{i}{s}{s}{s}break\n"
        f"{i}{s}{s}except Exception as e:\n"
        f'{i}{s}{s}{s}print(f"Cover download failed (attempt {{attempt + 1}}/3): {{e}}")\n'
        f"{i}{s}{s}{s}if attempt < 2:\n"
        f"{i}{s}{s}{s}{s}time.sleep(2 * (attempt + 1))\n"
        f"{i}{s}{s}finally:\n"
        f"{i}{s}{s}{s}if response is not None:\n"
        f"{i}{s}{s}{s}{s}response.close()\n"
    )


def main() -> int:
    spec = importlib.util.find_spec("tidal_dl_ng")
    if spec is None or not spec.submodule_search_locations:
        print("tidal_dl_ng is not installed in this environment", file=sys.stderr)
        return 1
    pkg = pathlib.Path(list(spec.submodule_search_locations)[0])
    changed = 0

    # 1. `from config import …` only works from a source checkout.
    for py in sorted(pkg.glob("*.py")):
        src = py.read_text(encoding="utf-8")
        fixed = re.sub(r"^from config import ", "from tidal_dl_ng.config import ", src, flags=re.M)
        if fixed != src:
            py.write_text(fixed, encoding="utf-8")
            print(f"patched bare config import: {py.name}")
            changed += 1

    # 2. Crash on a failed cover download.
    dl = pkg / "download.py"
    if dl.is_file():
        src = dl.read_text(encoding="utf-8")
        if MARKER not in src:
            fixed, n = COVER_OLD.subn(lambda m: cover_new(m.group("i")), src, count=1)
            if n:
                dl.write_text(fixed, encoding="utf-8")
                print("patched cover download crash: download.py")
                changed += 1

    print(f"tidal-dl-ng patch: {changed} change(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
