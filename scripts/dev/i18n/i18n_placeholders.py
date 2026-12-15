"""Validate that translated format strings preserve their formatting arguments."""

from __future__ import annotations

from collections import Counter


def _placeholders(text: str) -> Counter[str]:
    """Return Rust format argument selectors, rejecting malformed braces."""
    result: Counter[str] = Counter()
    i = 0
    while i < len(text):
        char = text[i]
        if char == "}" and i + 1 < len(text) and text[i + 1] == "}":
            i += 2
            continue
        if char == "}":
            raise ValueError(f"placeholder syntax has unmatched closing brace in {text!r}")
        if char != "{":
            i += 1
            continue
        if i + 1 < len(text) and text[i + 1] == "{":
            i += 2
            continue
        end = text.find("}", i + 1)
        if end < 0 or "{" in text[i + 1:end]:
            raise ValueError(f"placeholder syntax has unmatched or nested opening brace in {text!r}")
        field = text[i + 1:end].split("!", 1)[0].split(":", 1)[0].strip()
        if field == "...":
            i = end + 1
            continue
        if field and not (field.isdecimal() or field.isidentifier()):
            raise ValueError(f"placeholder syntax has invalid selector {{{field}}} in {text!r}")
        result[field] += 1
        i = end + 1
    return result


def validate_placeholders(source: str, translated: str) -> None:
    """Raise ``ValueError`` unless source and translation use the same arguments.

    Argument order may differ, but each implicit, positional, or named selector
    must occur the same number of times. Rust's escaped ``{{`` and ``}}`` are
    treated as literal braces, not formatting arguments.
    """
    expected = _placeholders(source)
    actual = _placeholders(translated)
    if actual != expected:
        missing = expected - actual
        extra = actual - expected
        details = []
        if missing:
            details.append(f"missing {dict(missing)}")
        if extra:
            details.append(f"unexpected {dict(extra)}")
        raise ValueError(f"placeholder mismatch: {'; '.join(details)}; source={source!r}, translation={translated!r}")
