#!/usr/bin/env python3
"""Holds every screen to the shared design.

The shared files are copies: each one must match its line in design.sha256 and carry the
stamp of the others, so a local edit or a half update fails here, without the checkout they
come from. Our own stylesheets and components take colour, time and type size from the
tokens; an accessible name nobody sees comes from one list. `just design` updates the copies.
"""

import argparse
import hashlib
import re
import sys
from pathlib import Path

COPIES = [
    "web/desk/src/design/stack.css",
    "web/desk/src/design/Icon.tsx",
    "web/selfcare/public/stack.css",
    "web/selfcare/public/tokens.css",
    "web/selfcare/public/icons.svg",
]
LOCK = "design.sha256"
STYLES = ["web/desk/src/design/tokens.css", "web/selfcare/public/selfcare.css", "web/selfcare/public/page.css"]
STAMP = re.compile(r"\b(?:stack\.css|tokens\.css|Icon\.tsx|icons\.svg) ([0-9a-f]{12}):")
COLOUR = r"#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch|oklab|lab|lch)\("
NAMED = r"(?:colou?r|background(?:-color)?|border(?:-[a-z]+)?|fill|stroke|outline)\s*:[^;]*\b(?:white|black|gr[ae]y|red|green|blue|orange)\b"
RAW_TIME = r"\b\d+(?:\.\d+)?m?s\b"
IN_STYLES = [
    (COLOUR, "a raw colour; use a colour token"),
    (NAMED, "a named colour; use a colour token"),
    (RAW_TIME, "a raw duration; use --dur-fade or --dur-move"),
    (r"font-size:(?!\s*(?:var\(|100%))", "a raw font size; use a size token"),
]
IN_COMPONENTS = [
    (COLOUR, "a raw colour; use a colour token"),
    (r"\b(?:text|bg|border|fill|stroke|outline)-(?:white|black|\w+-\d{2,3})\b", "a palette colour; use a colour token"),
    (r"\bduration-(?:\d|\[)|\b\d+ms\b(?=[^`]*\")", "a raw duration; use --dur-fade or --dur-move"),
    (r"\btext-\[\d|\btext-(?:xs|sm|base|lg|xl|\dxl)\b|fontSize", "a size outside the type ramp"),
    (r"\bfont-(?:thin|light|medium|bold|black)\b", "a weight outside regular and semibold"),
    (r"aria-label=(?:\{\s*)?[\"'`]", "an accessible name written in the component; take it from ui/names.ts"),
]
# Tailwind drops a class it does not know without a word: `divide-line`, its token long gone,
# is a black line. So a class that can only be a colour has to name a defined token.
CLASS = re.compile(
    r"(?<![\w-])(?:bg|text|decoration|fill|stroke|caret|placeholder|(?:border|divide|outline|ring|accent)(?:-[trblxyse])?)-([a-z][a-z0-9-]*)"
)
NOT_COLOURS = set(
    "transparent current none t r b l x y s e left right center start end auto dashed solid dotted wrap nowrap balance pretty ellipsis clip collapse separate".split()
)
# The customer kit sits in an operator's page: it takes the tokens alone and styles only itself.
KIT = "web/selfcare/public/selfcare.css"
# The one delay the guide gives in words: loading shows nothing for its first 300 ms.
ALLOWED = {("web/desk/src/design/tokens.css", "300ms both")}


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def without_comments(text: str) -> str:
    """Comments blanked, line numbers kept."""
    blank = lambda m: re.sub(r"[^\n]", " ", m[0])
    text = re.sub(r"/\*.*?\*/", blank, text, flags=re.S)
    return re.sub(r"(?m)(?<!:)//.*$", blank, text)


def lint(root: Path, name: str, rules, tokens: set[str]) -> list[str]:
    found = []
    for number, line in enumerate(without_comments((root / name).read_text()).splitlines(), 1):
        own = re.match(r"\s*(--[\w-]+)\s*:", line)
        if name.endswith(".css") and own:
            if own[1] in tokens:
                found.append(f"{name}:{number}: redefines the shared token {own[1]}")
            continue  # our own token is where a raw value belongs
        if any(name == file and text in line for file, text in ALLOWED):
            continue
        found += [f"{name}:{number}: {why}" for rule, why in rules if re.search(rule, line)]
    return found


def unknown_colours(root: Path, name: str, known: set[str]) -> list[str]:
    found = []
    for number, line in enumerate(without_comments((root / name).read_text()).splitlines(), 1):
        for literal in re.findall(r"\"[^\"]*\"|`[^`]*`|^[^\"`]*$", line):
            for m in CLASS.finditer(literal):
                if m[1] not in known | NOT_COLOURS and not re.match(r"(?:offset|opacity|spacing|[trblxyse])-", m[1]):
                    found.append(f"{name}:{number}: {m[0]} names no token, so it paints nothing")
    return found


def embedded(root: Path) -> list[str]:
    """The kit loads tokens.css, never stack.css, and styles nothing of the host page."""
    text = without_comments((root / KIT).read_text())
    found = [] if re.search(r'@import\s+url\("tokens\.css"\)', text) else [f"{KIT}: does not load tokens.css"]
    for number, line in enumerate(text.splitlines(), 1):
        if "stack.css" in line:
            found.append(f"{KIT}:{number}: loads stack.css, whose base styles change the operator's page; load tokens.css")
        for selector in re.findall(r"^([^{}@]*)\{", line):
            if re.search(r"(?<![\w.-])(?:html|body)(?![\w-])", selector):
                found.append(f"{KIT}:{number}: styles the operator's page ({selector.strip()}); style the kit only")
    return found


def check(root: Path) -> list[str]:
    problems, stamps = [], {}
    lock = root / LOCK
    locked = dict(reversed(l.split(maxsplit=1)) for l in lock.read_text().splitlines()) if lock.exists() else {}
    for name in COPIES:
        path = root / name
        if not path.exists():
            problems.append(f"{name}: missing; run just design")
            continue
        if locked.get(name) != digest(path):
            problems.append(f"{name}: differs from {LOCK}; copies are never edited, run just design")
        stamp = STAMP.search(path.read_text()[:400])
        if stamp:
            stamps[name] = stamp[1]
        else:
            problems.append(f"{name}: carries no stamp")
    if len(set(stamps.values())) > 1:
        problems.append("the copies come from different versions: " + ", ".join(f"{n} {s}" for n, s in stamps.items()))
    shared = root / COPIES[0]
    tokens = set(re.findall(r"(?m)^\s*(--[\w-]+)\s*:", shared.read_text())) if shared.exists() else set()
    for name in STYLES:
        problems += lint(root, name, IN_STYLES, tokens)
    problems += embedded(root)
    source = root / "web/desk/src"
    themes = [p.read_text() for p in (shared, root / STYLES[0]) if p.exists()]
    known = {t for text in themes for t in re.findall(r"--(?:color|text)-([a-z][a-z0-9-]*?)(?:--[\w-]+)?\s*:", text)}
    for path in sorted(source.rglob("*.ts*")):
        name = path.relative_to(root).as_posix()
        if "/test/" in name or name.endswith(".gen.ts") or name in COPIES:
            continue
        problems += lint(root, name, IN_COMPONENTS, tokens)
        if name.endswith(".tsx"):
            problems += unknown_colours(root, name, known)
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--write", action="store_true", help=f"record the copies in {LOCK}")
    args = parser.parse_args()
    if args.write:
        (args.root / LOCK).write_text("".join(f"{digest(args.root / n)}  {n}\n" for n in COPIES))
    problems = check(args.root)
    for problem in problems:
        print(f"✗ {problem}", file=sys.stderr)
    if not problems:
        print("✓ design: copies unchanged and of one version; colours, times, sizes and names from the tokens; the kit styles itself only")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
