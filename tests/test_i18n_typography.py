import json
import tempfile
import unittest
from pathlib import Path

from scripts.dev.i18n.i18n_typography import normalize_catalogs, normalize_french_typography


class FrenchTypographyTests(unittest.TestCase):
    def test_normalizes_nonbreaking_spaces_around_french_punctuation(self):
        self.assertEqual(
            normalize_french_typography('Oui : non ; quoi ! où ? « test » à 50 % et %VAR%'),
            'Oui\u00a0: non\u00a0; quoi\u00a0! où\u00a0? «\u00a0test\u00a0» à 50\u00a0% et %VAR%',
        )

    def test_preserves_debug_format_selector_punctuation(self):
        self.assertEqual(
            normalize_french_typography("erreur : {e:?}"),
            "erreur\u00a0: {e:?}",
        )
        self.assertEqual(
            normalize_french_typography("erreur : {e : ?}"),
            "erreur\u00a0: {e:?}",
        )
    def test_normalizes_catalog_preserving_debug_format_selector(self):
        with tempfile.TemporaryDirectory() as directory:
            catalog = Path(directory) / "catalog.json"
            catalog.write_text(json.dumps([{
                "english": "cannot save: {e:?}",
                "french": "impossible d’enregistrer : {e : ?}",
            }]), encoding="utf-8")
            normalize_catalogs([catalog])
            self.assertEqual(
                json.loads(catalog.read_text(encoding="utf-8"))[0]["french"],
                "impossible d’enregistrer\u00a0: {e:?}",
            )




    def test_preserves_format_specifiers_and_times(self):
        self.assertEqual(
            normalize_french_typography('service {0:<18} à 12:00'),
            'service {0:<18} à 12:00',
        )


    def test_corrects_microphone_label(self):
        with tempfile.TemporaryDirectory() as directory:
            catalog = Path(directory) / "catalog.json"
            catalog.write_text(json.dumps([{
                "english": "Microphone muted",
                "french": "Microphone en sourdine",
            }]), encoding="utf-8")
            normalize_catalogs([catalog])
            self.assertEqual(json.loads(catalog.read_text(encoding="utf-8"))[0]["french"], "Microphone coupé")


    def test_fixes_escaped_newline_only_when_english_has_a_real_newline(self):
        with tempfile.TemporaryDirectory() as directory:
            catalog = Path(directory) / "catalog.json"
            catalog.write_text(json.dumps([
                {"english": "First\nsecond", "french": r"Premier\\nsecond"},
                {"english": "Literal slash n", "french": r"Barre\n oblique"},
            ]), encoding="utf-8")
            normalize_catalogs([catalog])
            entries = json.loads(catalog.read_text(encoding="utf-8"))
            self.assertEqual(entries[0]["french"], "Premier\nsecond")
            self.assertEqual(entries[1]["french"], r"Barre\n oblique")

    def test_normalizes_only_french_fields_in_catalogs(self):
        with tempfile.TemporaryDirectory() as directory:
            catalog = Path(directory) / "catalog.json"
            catalog.write_text(json.dumps([
                {"english": "Really?", "french": "Vraiment ?"},
                {"english": "Rate", "french": "50 %"},
            ]), encoding="utf-8")
            self.assertEqual(normalize_catalogs([catalog]), [catalog])
            entries = json.loads(catalog.read_text(encoding="utf-8"))
            self.assertEqual(entries[0]["french"], "Vraiment\u00a0?")
            self.assertEqual(entries[1]["french"], "50\u00a0%")
            self.assertEqual(entries[0]["english"], "Really?")


if __name__ == "__main__":
    unittest.main()
