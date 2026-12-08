"""Checks the shape of the code under src/, as Rune and Hex check theirs:
  - a source file holds at most 700 lines, not counting a `#[cfg(test)] mod tests` block at
    its end; a test file (tests.rs, *_tests.rs) at most 1,000;
  - `x.rs` beside two or more `x_*.rs`, or three or more `x_*.rs` alone, belong in `x/`;
  - a folder holds at most 60 source files;
  - no `static mut`, and no `static` whose type holds state (Mutex, RwLock, Atomic*, *Cell,
    *Lazy*, Once*): clippy.toml bans those types by name, and this catches them behind a path
    or an alias.
Prints each file or folder over, and exits 1. Usage: python3 -I scripts/code-shape.py [folders under the app, default src]"""

import re
import sys
from collections import defaultdict
from pathlib import Path

SOURCE, TESTS, FOLDER = 700, 1000, 60
app = Path(__file__).resolve().parent.parent
roots = [app / name for name in (sys.argv[1:] or ["src"])]
bad = []
STATIC = re.compile(r"^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?static[ \t]+(mut[ \t]+)?(\w+)[ \t]*:([^=;]*)", re.M)
STATEFUL = re.compile(r"Mutex|RwLock|Atomic|Cell|Lazy|Once")


def is_test(path):
    return path.name == "tests.rs" or path.name.endswith("_tests.rs")


def code_lines(path):
    lines = path.read_text().splitlines()
    for i, line in enumerate(lines):
        if line.startswith("#[cfg(test)]") and i + 1 < len(lines) and re.match(r"mod \w+ \{", lines[i + 1]):
            return i
    return len(lines)


folders = defaultdict(list)
for path in sorted(p for root in roots for p in root.rglob("*.rs")):
    folders[path.parent].append(path)
    rel = path.relative_to(app)
    text = path.read_text()
    for match in STATIC.finditer(text):
        line = text.count("\n", 0, match.start()) + 1
        if match.group(1):
            bad.append(f"{rel}:{line}: `static mut {match.group(2)}`; keep state in the window's or the library's struct")
        elif STATEFUL.search(match.group(3)):
            bad.append(f"{rel}:{line}: `static {match.group(2)}` holds state ({match.group(3).strip()}); keep it in the window's or the library's struct")
    if is_test(path):
        n = len(path.read_text().splitlines())
        if n > TESTS:
            bad.append(f"{rel}: {n} lines; a test file holds at most {TESTS}")
    else:
        n = code_lines(path)
        if n > SOURCE:
            bad.append(f"{rel}: {n} lines of code; at most {SOURCE}. Make it a folder, one file per part (mod.rs keeps the state and `pub use`s each part)")

for folder, paths in folders.items():
    sources = [p for p in paths if not is_test(p)]
    if len(sources) > FOLDER:
        bad.append(f"{folder.relative_to(app)}/: {len(sources)} source files; at most {FOLDER}")
    stems = {p.stem for p in sources}
    family = defaultdict(list)
    for p in sources:
        if "_" in p.stem:
            family[p.stem.split("_")[0]].append(p.name)
    for base, members in family.items():
        if len(members) >= 3 or (len(members) >= 2 and (base in stems or (folder / base).is_dir())):
            bad.append(f"{folder.relative_to(app)}/: {', '.join(sorted(members))} belong in {base}/")

for line in bad:
    print(line)
sys.exit(1 if bad else 0)
