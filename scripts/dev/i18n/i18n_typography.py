"""Normalize French spacing conventions in translated UI text."""

from __future__ import annotations

import argparse
import json
import re
from pathlib import Path
from typing import Iterable


_NBSP = "\u00a0"
_PERCENT_TOKEN = re.compile(r"%[A-Za-z_][A-Za-z0-9_]*%")


def normalize_french_typography(text: str) -> str:
    """Use non-breaking spaces at French punctuation boundaries.

    Existing whitespace before ``:;!?»›`` and after ``«‹`` is normalized;
    missing spaces are inserted. Percent signs gain a preceding NBSP, except
    percent-delimited environment-variable tokens such as ``%ProgramData%``.
    """
    protected: list[str] = []

    def protect(match: re.Match[str]) -> str:
        protected.append(match.group(0))
        return f"\x00{len(protected) - 1}\x00"

    text = _PERCENT_TOKEN.sub(protect, text)
    text = re.sub(r"\{([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([?])\}", r"{\1:\2}", text)
    technical: list[str] = []

    def protect_technical(match: re.Match[str]) -> str:
        technical.append(match.group(0))
        return f"\x01{len(technical) - 1}\x01"

    text = re.sub(r"\{[^{}]*\}|(?<!\d)\d{1,2}:\d{2}(?!\d)", protect_technical, text)
    text = re.sub(r"\s*([:;!?»›])", lambda match: _NBSP + match.group(1), text)
    text = re.sub(r"([«‹])\s*", lambda match: match.group(1) + _NBSP, text)
    text = re.sub(r"\s*%", _NBSP + "%", text)
    for index, token in enumerate(technical):
        text = text.replace(f"\x01{index}\x01", token)
    for index, token in enumerate(protected):
        text = text.replace(f"\x00{index}\x00", token)
    return text


def normalize_catalogs(paths: Iterable[Path]) -> list[Path]:
    """Normalize French values in JSON catalogs, preserving structure and order."""
    changed: list[Path] = []
    for path in sorted(paths):
        original = path.read_text(encoding="utf-8")
        catalog = json.loads(original)
        for entry in catalog:
            french = entry.get("french")
            if french:
                english = entry.get("english", "")
                if "\n" in english:
                    french = french.replace("\\\\n", "\n")
                if english == "Microphone muted" and french == "Microphone en sourdine":
                    french = "Microphone coupé"
                entry["french"] = normalize_french_typography(french)
        updated = json.dumps(catalog, ensure_ascii=False, indent=2) + "\n"
        if updated != original:
            path.write_text(updated, encoding="utf-8")
            changed.append(path)
    return changed


def main() -> None:
    root = Path(__file__).resolve().parents[3]
    paths = sorted((root / "translations" / "catalog").rglob("*.json"))
    parser = argparse.ArgumentParser(description="Normalize French typography in translation catalogs")
    parser.add_argument("--check", action="store_true", help="fail if any catalog needs normalization")
    args = parser.parse_args()
    if args.check:
        invalid = []
        for path in paths:
            catalog = json.loads(path.read_text(encoding="utf-8"))
            if any(entry.get("french") and normalize_french_typography(entry["french"]) != entry["french"] for entry in catalog):
                invalid.append(path)
        if invalid:
            for path in invalid:
                print(f"Needs normalization: {path.relative_to(root)}")
            raise SystemExit(1)
        print(f"{len(paths)} catalogs have canonical French typography")
        return
    changed = normalize_catalogs(paths)
    print(f"Normalized {len(changed)} catalog(s) using French non-breaking spaces")


if __name__ == "__main__":
    main()
