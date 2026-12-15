"""Inject validated French catalog translations into Rust source files."""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path
from typing import Iterable

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from scripts.dev.i18n.i18n_catalog import _literal, _split_arguments, check_catalogs, source_mapping
from scripts.dev.i18n.i18n_placeholders import validate_placeholders
from scripts.dev.i18n.i18n_typography import normalize_french_typography


def _calls(source: str) -> Iterable[tuple[str, list[tuple[int, int, str]]]]:
    """Yield macro names and top-level argument ranges."""
    pattern = re.compile(r"\b(t|tf)!\s*\(")
    for match in pattern.finditer(source):
        start, depth, quote, escaped = match.end(), 1, False, False
        for end in range(start, len(source)):
            char = source[end]
            if quote:
                if escaped:
                    escaped = False
                elif char == "\\":
                    escaped = True
                elif char == '"':
                    quote = False
            elif char == '"':
                quote = True
            elif char == "(":
                depth += 1
            elif char == ")":
                depth -= 1
                if depth == 0:
                    args = _split_arguments(source[start:end])
                    ranges = []
                    cursor = start
                    for arg in args:
                        pos = source.find(arg, cursor, end)
                        ranges.append((pos, pos + len(arg), arg))
                        cursor = pos + len(arg)
                    yield match.group(1), ranges
                    break


def _rust_string(text: str) -> str:
    escaped = []
    for char in text:
        if char == "\\":
            escaped.append("\\\\")
        elif char == '"':
            escaped.append('\\"')
        elif char == "\n":
            escaped.append("\\n")
        elif char == "\r":
            escaped.append("\\r")
        elif char == "\t":
            escaped.append("\\t")
        elif ord(char) < 0x20 or ord(char) == 0x7F:
            escaped.append(f"\\u{{{ord(char):x}}}")
        else:
            escaped.append(char)
    return '"' + "".join(escaped) + '"'


def _inject_macro(source: str, translations: dict[str, str], path: Path, force: bool) -> tuple[str, list[str]]:
    conflicts: list[str] = []
    edits: list[tuple[int, int, str]] = []
    for kind, args in _calls(source):
        if len(args) < 2:
            continue
        english = _literal(args[1][2])
        if not english or english not in translations:
            continue
        french = normalize_french_typography(translations[english])
        try:
            validate_placeholders(english, french)
        except ValueError as exc:
            raise ValueError(f"{path}: {exc}") from exc
        fr_index = next((i for i, (_, _, arg) in enumerate(args[2:], 2) if re.match(r"fr\s*:", arg)), None)
        if fr_index is not None:
            old = _literal(re.sub(r"^fr\s*:\s*", "", args[fr_index][2]))
            if old == french:
                continue
            if normalize_french_typography(old) == french:
                begin, end, _ = args[fr_index]
                edits.append((begin, end, f"fr: {_rust_string(french)}"))
                continue
            conflicts.append(f"{path}: existing fr differs for {english!r}: {old!r} != {french!r}")
            if force:
                begin, end, _ = args[fr_index]
                edits.append((begin, end, f"fr: {_rust_string(french)}"))
            continue
        locale_index = 1
        for i, (_, _, arg) in enumerate(args[2:], 2):
            if re.match(r"(?:ja|pt|zh|cs)\s*:", arg):
                locale_index = i
            elif kind == "tf" and _literal(arg) is None:
                break
        insert_at = args[locale_index][1]
        edits.append((insert_at, insert_at, f", fr: {_rust_string(french)}"))
    for start, end, replacement in reversed(edits):
        source = source[:start] + replacement + source[end:]
    return source, conflicts


def _inject_installer(source: str, translations: dict[str, str], path: Path, force: bool) -> tuple[str, list[str]]:
    conflicts: list[str] = []
    edits: list[tuple[int, int, str]] = []
    pattern = re.compile(r'^[ \t]*"((?:\\.|[^"\\])+)"[ \t]*=>[ \t]*"((?:\\.|[^"\\])+)"[ \t]*,', re.M)
    existing: dict[str, tuple[str, int, int]] = {}
    for match in pattern.finditer(source):
        english = _literal(f'"{match.group(1)}"')
        french = _literal(f'"{match.group(2)}"')
        existing[english] = (french, match.start(), match.end())
    for english, french in translations.items():
        validate_placeholders(english, french)
        if english in existing:
            old, start, end = existing[english]
            if old == french:
                continue
            if normalize_french_typography(old) == french:
                edits.append((start, end, f"        {_rust_string(english)} => {_rust_string(french)},"))
                continue
            conflicts.append(f"{path}: existing installer translation differs for {english!r}: {old!r} != {french!r}")
            if force:
                edits.append((start, end, f"        {_rust_string(english)} => {_rust_string(french)},"))
            continue
        fallback = re.search(r"^\s*_\s*=>\s*return None,", source, re.M)
        if not fallback:
            raise ValueError(f"{path}: cannot find installer match fallback arm")
        edits.append((fallback.start(), fallback.start(), f"        {_rust_string(english)} => {_rust_string(french)},\n"))
    for start, end, replacement in reversed(edits):
        source = source[:start] + replacement + source[end:]
    return source, conflicts


def _load_translations(root: Path) -> dict[str, dict[str, str]]:
    result: dict[str, dict[str, str]] = {}
    for path in sorted((root / "translations" / "catalog").rglob("*.json")):
        domain = f"{path.parent.name}/{path.stem}"
        catalog = json.loads(path.read_text(encoding="utf-8"))
        result[domain] = {entry["english"]: entry["french"] for entry in catalog if entry.get("french")}
    return result


def update_sources(
    root: Path,
    mapping: dict[str, Iterable[Path]],
    translations: dict[str, dict[str, str]],
    *,
    dry_run: bool = False,
    force: bool = False,
) -> tuple[list[str], list[str]]:
    """Inject French values, returning changed paths and preserved conflicts."""
    changes: list[str] = []
    conflicts: list[str] = []
    for domain, paths in mapping.items():
        values = translations.get(domain, {})
        for path in sorted(paths):
            original = path.read_text(encoding="utf-8")
            updated, issues = _inject_macro(original, values, path, force)
            conflicts.extend(issues)
            if updated != original:
                changes.append(str(path))
                if not dry_run:
                    path.write_text(updated, encoding="utf-8")
    installer_path = root / "src" / "installer_fr.rs"
    if installer_path.is_file():
        values: dict[str, str] = {}
        for domain, entries in translations.items():
            if domain.startswith("installer/"):
                for english, french in entries.items():
                    previous = values.get(english)
                    if previous is not None and previous != french:
                        raise ValueError(f"conflicting installer translation for {english!r}")
                    values[english] = french
        original = installer_path.read_text(encoding="utf-8")
        updated, issues = _inject_installer(original, values, installer_path, force)
        conflicts.extend(issues)
        if updated != original:
            changes.append(str(installer_path))
            if not dry_run:
                installer_path.write_text(updated, encoding="utf-8")
    return changes, conflicts



def main() -> None:
    root = Path(__file__).resolve().parents[3]
    parser = argparse.ArgumentParser(description="Safely inject French catalog translations into Rust sources")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--dry-run", action="store_true", help="report source files that would change")
    mode.add_argument("--update", action="store_true", help="write source changes")
    parser.add_argument("--force", action="store_true", help="replace conflicting existing French translations")
    args = parser.parse_args()
    mapping = source_mapping(root)
    try:
        if not check_catalogs(root, mapping):
            parser.error("catalogs are out of date; run scripts/dev/i18n/i18n_catalog.py --check")
        changes, conflicts = update_sources(root, mapping, _load_translations(root), dry_run=args.dry_run, force=args.force)
    except (ValueError, json.JSONDecodeError) as exc:
        parser.error(str(exc))
    for path in changes:
        print(f"would update: {path}" if args.dry_run else f"updated: {path}")
    for conflict in conflicts:
        print(f"conflict: {conflict}")
    print(f"{len(changes)} file(s) {'would change' if args.dry_run else 'changed'}; {len(conflicts)} conflict(s)")
    if conflicts and not args.force:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
