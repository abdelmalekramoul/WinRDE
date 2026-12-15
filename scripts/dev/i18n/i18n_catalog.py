"""Extract Rust translation macros into a deduplicated JSON catalog."""

from __future__ import annotations

import argparse
import ast
import json
import re
import sys
from pathlib import Path
from typing import Iterable

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from scripts.dev.i18n.i18n_placeholders import validate_placeholders
from scripts.dev.i18n.i18n_typography import normalize_french_typography


# Each source file is assigned deliberately; common/ only contains macro tests/examples.
SOURCE_GROUPS: dict[str, tuple[str, ...]] = {
    "installer/ui": ("src/ui.rs",),
    "installer/install": ("src/main.rs", "src/install"),
    "installer/cli": ("src/cli.rs", "src/update"),
    "topbar/fly": ("plugins/topbar/src/fly.rs",),
    "topbar/settings": ("plugins/topbar/src/settings.rs",),
    "topbar/main": ("plugins/topbar/src/main.rs",),
    "topbar/divers": ("plugins/topbar/src/lang.rs", "plugins/topbar/src/shot.rs", "plugins/topbar/src/hist.rs", "plugins/topbar/src/second.rs"),
    "rtaskmgr-win32/draw": ("plugins/rtaskmgr-win32/src/draw.rs", "plugins/rtaskmgr-win32/src/ui.rs"),
    "rtaskmgr-win32/app": ("plugins/rtaskmgr-win32/src/app.rs",),
    "rtaskmgr-win32/model": ("plugins/rtaskmgr-win32/src/model.rs",),
    "rtaskmgr-win32/boost": ("plugins/rtaskmgr-win32/src/boost.rs", "plugins/rtaskmgr-win32/src/data.rs"),
    "rtaskmgr-win32/divers": ("plugins/rtaskmgr-win32/src/suspect.rs", "plugins/rtaskmgr-win32/src/startup.rs", "plugins/rtaskmgr-win32/src/main.rs", "plugins/rtaskmgr-win32/src/sys.rs", "plugins/rtaskmgr-win32/src/gpu.rs"),
    "rust-settings/main": ("plugins/rust-settings/src/main.rs",),
    "rust-settings/network": ("plugins/rust-settings/src/net.rs", "plugins/rust-settings/src/wifi.rs", "plugins/rust-settings/src/bt.rs", "plugins/rust-settings/src/hotspot.rs"),
    "rust-settings/system": ("plugins/rust-settings/src/wu.rs", "plugins/rust-settings/src/power.rs", "plugins/rust-settings/src/display.rs", "plugins/rust-settings/src/ext.rs", "plugins/rust-settings/src/audio.rs"),
    "rust-search/launcher": ("plugins/rust-search/src/bin/rs-launcher.rs",),
    "rust-search/script": ("plugins/rust-search/src/script.rs", "plugins/rust-search/src/quick.rs", "plugins/rust-search/src/mods_rt.rs"),
    "rust-search/store": ("plugins/rust-search/src/store_win.rs",),
    "rust-explorer/main": ("plugins/rust-explorer/src/main.rs",),
    "rust-explorer/divers": ("plugins/rust-explorer/src/recycle.rs", "plugins/rust-explorer/src/jobs.rs", "plugins/rust-explorer/src/power.rs"),
    "rust-explorer/ui": ("plugins/rust-explorer/src/ui.rs",),
    "debloat/apps": ("plugins/debloat/src/main.rs",),
    "rs-du/clean": ("plugins/rs-du/src/clean.rs",),
    "rs-du/divers": ("plugins/rs-du/src/main.rs",),
    "purge/apps": ("plugins/purge/src/main.rs",),
    "photoview/viewer": ("plugins/photoview/src/main.rs",),
    "wiztree/tree": ("plugins/wiztree/src/main.rs",),
}

LABELS = {"fr": "french"}


def build_catalog(records: Iterable[dict[str, str]]) -> list[dict[str, str]]:
    """Merge entries by English source text, preserving first-seen order."""
    catalog: list[dict[str, str]] = []
    by_english: dict[str, dict[str, str]] = {}
    for record in records:
        english = record.get("english", "")
        if not english:
            raise ValueError("catalog entry has no English source")
        entry = by_english.get(english)
        if entry is None:
            entry = {"english": english}
            by_english[english] = entry
            catalog.append(entry)
        for language, text in record.items():
            if language == "english" or not text:
                continue
            old = entry.get(language)
            if old is not None and old != text:
                if language == "french":
                    raise ValueError(f"conflicting translation for {english!r} ({language})")
                continue
            entry[language] = text
    return catalog


def find_entry(catalog: list[dict[str, str]], english: str) -> dict[str, str] | None:
    return next((entry for entry in catalog if entry["english"] == english), None)


def translated_text(entry: dict[str, str], language: str) -> str:
    return entry.get(LABELS.get(language, ""), "") or entry["english"]


def _split_arguments(text: str) -> list[str]:
    parts: list[str] = []
    start = depth = 0
    quote = escaped = False
    for i, char in enumerate(text):
        if quote:
            if escaped:
                escaped = False
            elif char == "\\":
                escaped = True
            elif char == '"':
                quote = False
        elif char == '"':
            quote = True
        elif char in "([{":
            depth += 1
        elif char in ")]}":
            depth -= 1
        elif char == "," and depth == 0:
            parts.append(text[start:i].strip())
            start = i + 1
    if text[start:].strip():
        parts.append(text[start:].strip())
    return parts


def _literal(segment: str) -> str | None:
    match = re.match(r'(?:r#*"(.*?)"#*|"((?:\\.|[^"\\])*)")', segment, re.S)
    if not match:
        return None
    if match.group(1) is not None:
        return match.group(1)
    raw = match.group(2)
    raw = re.sub(r"\\u\{([0-9a-fA-F_]+)\}", lambda m: chr(int(m.group(1).replace("_", ""), 16)), raw)
    try:
        return ast.literal_eval(f'"{raw}"')
    except SyntaxError:
        return None


def _records_from_call(kind: str, body: str) -> list[dict[str, str]]:
    args = _split_arguments(body)
    if kind in ("t", "tf", "it"):
        strings = [_literal(arg) for arg in args]
        if len(strings) < 2 or not strings[1]:
            return []
        record = {"english": strings[1]}
        for arg in args[2:]:
            label = re.match(r"fr\s*:\s*", arg)
            text = _literal(arg[label.end():]) if label else None
            if text is not None:
                record["french"] = normalize_french_typography(text)
        return [record]
    if kind == "Tr":
        fields = [_literal(arg) for arg in args[:5]]
        if len(fields) >= 2 and fields[1]:
            return [{"english": fields[1]}]
    return []


def _calls(source: str, name: str) -> Iterable[str]:
    pattern = re.compile(rf"\b{re.escape(name)}\s*!?\s*\(")
    for match in pattern.finditer(source):
        start = match.end()
        depth = 1
        quote = escaped = False
        for i in range(start, len(source)):
            char = source[i]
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
                    yield source[start:i]
                    break


def extract_source(source: str) -> list[dict[str, str]]:
    records: list[dict[str, str]] = []
    call_pattern = re.compile(r"\b(t|tf|it|Tr)\s*!?\s*\(")
    for match in call_pattern.finditer(source):
        start = match.end()
        depth = 1
        quote = escaped = False
        for i in range(start, len(source)):
            char = source[i]
            if quote:
                if escaped:
                    escaped = False
                elif char == "\\":
                    escaped = True
                elif char == '\"':
                    quote = False
            elif char == '\"':
                quote = True
            elif char == "(":
                depth += 1
            elif char == ")":
                depth -= 1
                if depth == 0:
                    records.extend(_records_from_call(match.group(1), source[start:i]))
                    break
    return build_catalog(records)


def extract_catalog(paths: Iterable[Path]) -> list[dict[str, str]]:
    records: list[dict[str, str]] = []
    for path in sorted(paths):
        source = path.read_text(encoding="utf-8")
        call_pattern = re.compile(r"\b(t|tf|it|Tr)\s*!?\s*\(")
        for match in call_pattern.finditer(source):
            start = match.end()
            depth = 1
            quote = escaped = False
            for i in range(start, len(source)):
                char = source[i]
                if quote:
                    if escaped:
                        escaped = False
                    elif char == "\\":
                        escaped = True
                    elif char == '\"':
                        quote = False
                elif char == '\"':
                    quote = True
                elif char == "(":
                    depth += 1
                elif char == ")":
                    depth -= 1
                    if depth == 0:
                        records.extend(_records_from_call(match.group(1), source[start:i]))
                        break
    return build_catalog(records)


def source_mapping(root: Path) -> dict[str, list[Path]]:
    """Return the explicit source-file to catalog mapping."""
    mapping: dict[str, list[Path]] = {}
    for domain, sources in SOURCE_GROUPS.items():
        paths: list[Path] = []
        for source in sources:
            path = root / source
            if path.is_dir():
                paths.extend(sorted(path.rglob("*.rs")))
            elif path.is_file():
                paths.append(path)
        mapping[domain] = sorted(set(paths))
    return mapping


def extract_catalogs(root: Path, mapping: dict[str, Iterable[Path]]) -> dict[str, list[dict[str, str]]]:
    """Extract each component/domain independently, excluding shared macro examples."""
    catalogs: dict[str, list[dict[str, str]]] = {}
    for domain, paths in mapping.items():
        records: list[dict[str, str]] = []
        for path in sorted(paths):
            records.extend(extract_source(path.read_text(encoding="utf-8")))
        catalogs[domain] = build_catalog(records)
    french_source = root / "src" / "installer_fr.rs"
    if french_source.is_file():
        source = french_source.read_text(encoding="utf-8")
        pattern = r'^\s*"((?:\\.|[^"\\])+)"\s*=>\s*"((?:\\.|[^"\\])+)"\s*,'
        for english, french in re.findall(pattern, source, re.M):
            english, french = _literal(f'"{english}"'), _literal(f'"{french}"')
            for catalog in catalogs.values():
                entry = find_entry(catalog, english)
                if entry is not None:
                    entry["french"] = normalize_french_typography(french)
    return catalogs


def check_translation_consistency(catalogs: dict[str, list[dict[str, str]]]) -> None:
    translations: dict[str, str] = {}
    for domain, catalog in catalogs.items():
        for entry in catalog:
            french = entry.get("french", "")
            if not french:
                continue
            english = entry["english"]
            try:
                validate_placeholders(english, french)
            except ValueError as exc:
                raise ValueError(f"invalid French translation in {domain}: {exc}") from exc
            if normalize_french_typography(french) != french:
                raise ValueError(f"invalid French typography in {domain} for {english!r}")
            old = translations.get(english)
            if old is not None and old != french:
                raise ValueError(f"conflicting translation for {english!r} across catalogs ({domain})")
            translations[english] = french


def _catalog_path(root: Path, domain: str) -> Path:
    parts = domain.split("/")
    if len(parts) != 2 or any(part in ("", ".", "..") for part in parts):
        raise ValueError(f"invalid catalog domain: {domain}")
    return root / "translations" / "catalog" / parts[0] / f"{parts[1]}.json"


def _legacy_translations(root: Path) -> dict[str, str]:
    path = root / "translations" / "catalog.json"
    if not path.is_file():
        return {}
    return {entry["english"]: entry.get("french", "") for entry in json.loads(path.read_text(encoding="utf-8")) if entry.get("french")}


def update_catalog(root: Path, domain: str, paths: Iterable[Path], *, remove_obsolete: bool = True) -> list[str]:
    """Refresh one catalog, preserving translations and returning obsolete source texts."""
    output = _catalog_path(root, domain)
    current = extract_catalogs(root, {domain: paths})[domain]
    existing = json.loads(output.read_text(encoding="utf-8")) if output.is_file() else []
    preserved = _legacy_translations(root)
    preserved.update({entry["english"]: entry.get("french", "") for entry in existing if entry.get("french")})
    present = {entry["english"] for entry in current}
    obsolete_entries = [entry for entry in existing if entry.get("english") not in present]
    obsolete = [entry["english"] for entry in obsolete_entries]
    for entry in current:
        if not entry.get("french") and preserved.get(entry["english"]):
            entry["french"] = preserved[entry["english"]]
    if not remove_obsolete:
        current.extend(obsolete_entries)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(current, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    return obsolete


def check_catalogs(root: Path, mapping: dict[str, Iterable[Path]]) -> bool:
    """Check checked-in catalogs against extraction and translation invariants."""
    catalogs = extract_catalogs(root, mapping)
    check_translation_consistency(catalogs)
    valid = True
    legacy = _legacy_translations(root)
    checked: dict[str, list[dict[str, str]]] = {}
    for domain, extracted in catalogs.items():
        path = _catalog_path(root, domain)
        if not path.is_file():
            print(f"Missing catalog: {path.relative_to(root)}")
            valid = False
            continue
        actual = json.loads(path.read_text(encoding="utf-8"))
        checked[domain] = actual
        expected = json.loads(json.dumps(extracted))
        actual_by_english = {entry["english"]: entry for entry in actual}
        for entry in expected:
            actual_entry = actual_by_english.get(entry["english"], {})
            actual_translation = actual_entry.get("french", "")
            if not entry.get("french") and (actual_translation or legacy.get(entry["english"])):
                entry["french"] = actual_translation or legacy[entry["english"]]
        if actual != expected:
            print(f"Out of date catalog: {path.relative_to(root)}")
            valid = False
    check_translation_consistency(checked)
    return valid


def main() -> None:
    root = Path(__file__).resolve().parents[3]
    parser = argparse.ArgumentParser(description="Extract and validate component translation catalogs")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--list", action="store_true", help="list component/domain catalogs and entry counts")
    mode.add_argument("--check", action="store_true", help="validate checked-in catalogs")
    mode.add_argument("--update", metavar="COMPONENT/DOMAIN", help="refresh one catalog")
    args = parser.parse_args()
    mapping = source_mapping(root)
    if args.list:
        catalogs = extract_catalogs(root, mapping)
        for domain, catalog in catalogs.items():
            print(f"{domain}: {len(catalog)}")
        return
    if args.check:
        if not check_catalogs(root, mapping):
            raise SystemExit(1)
        print("All translation catalogs are up to date")
        return
    if args.update:
        if args.update not in mapping:
            parser.error(f"unknown catalog: {args.update}")
        obsolete = update_catalog(root, args.update, mapping[args.update])
        print(f"Updated {args.update}; {len(obsolete)} obsolete entr{'y' if len(obsolete) == 1 else 'ies'}")
        for english in obsolete:
            print(f"  obsolete: {english}")
        return
    catalogs = extract_catalogs(root, mapping)
    check_translation_consistency(catalogs)
    for domain, paths in mapping.items():
        update_catalog(root, domain, paths)
    print(f"Wrote {len(catalogs)} translation catalogs")


if __name__ == "__main__":
    main()
