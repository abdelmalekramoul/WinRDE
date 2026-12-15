import tempfile
import unittest
from pathlib import Path

from scripts.dev.i18n.i18n_inject import update_sources


class InjectionTests(unittest.TestCase):
    def test_dry_run_does_not_write_and_update_is_idempotent(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src.rs"
            original = 't!("Да", "Yes", ja: "はい", pt: "Sim");\n'
            source.write_text(original, encoding="utf-8")
            mapping = {"sample/ui": [source]}
            translations = {"sample/ui": {"Yes": "Oui"}}

            changes, conflicts = update_sources(root, mapping, translations, dry_run=True)
            self.assertEqual(conflicts, [])
            self.assertEqual(len(changes), 1)
            self.assertEqual(source.read_text(encoding="utf-8"), original)

            update_sources(root, mapping, translations)
            updated = source.read_text(encoding="utf-8")
            self.assertIn('fr: "Oui"', updated)
            self.assertEqual(update_sources(root, mapping, translations), ([], []))

    def test_existing_typography_only_difference_is_synchronized_without_conflict(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src.rs"
            source.write_text('t!("Vraiment ?", "Really?", fr: "Vraiment ?");\n', encoding="utf-8")
            translations = {"sample/ui": {"Really?": "Vraiment\u00a0?"}}
            changes, conflicts = update_sources(root, {"sample/ui": [source]}, translations)
            self.assertEqual(conflicts, [])
            self.assertEqual(len(changes), 1)
            self.assertIn('fr: "Vraiment\u00a0?"', source.read_text(encoding="utf-8"))
            self.assertEqual(update_sources(root, {"sample/ui": [source]}, translations), ([], []))

    def test_existing_conflict_is_reported_preserved_and_forceable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src.rs"
            source.write_text('t!("Да", "Yes", fr: "Oui déjà");\n', encoding="utf-8")
            mapping = {"sample/ui": [source]}
            translations = {"sample/ui": {"Yes": "Oui"}}

            changes, conflicts = update_sources(root, mapping, translations)
            self.assertEqual(changes, [])
            self.assertEqual(len(conflicts), 1)
            self.assertIn("Oui déjà", source.read_text(encoding="utf-8"))

            changes, conflicts = update_sources(root, mapping, translations, force=True)
            self.assertEqual(len(conflicts), 1)  # reported, but force permits the requested overwrite
            self.assertEqual(len(changes), 1)
            self.assertIn('fr: "Oui"', source.read_text(encoding="utf-8"))

    def test_installer_typography_sync_preserves_blank_lines(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src" / "installer_fr.rs"
            source.parent.mkdir()
            original = 'pub(crate) fn translate(english: &str) -> Option<&\'static str> {\n    Some(match english {\n        "Really?" => "Vraiment ?",\n\n        _ => return None,\n    })\n}\n'
            source.write_text(original, encoding="utf-8")
            update_sources(root, {}, {"installer/ui": {"Really?": "Vraiment\u00a0?"}})
            self.assertIn('\n\n        _ => return None,', source.read_text(encoding="utf-8"))

    def test_formatted_macro_translation_is_inserted_before_format_arguments(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src.rs"
            source.write_text('tf!("{} шт", "{} pcs", ja: "{} 個", pt: "{} un.", count);\n', encoding="utf-8")
            mapping = {"sample/ui": [source]}
            translations = {"sample/ui": {"{} pcs": "{} unités"}}

            changes, conflicts = update_sources(root, mapping, translations)
            self.assertEqual(conflicts, [])
            self.assertEqual(len(changes), 1)
            self.assertIn('pt: "{} un.", fr: "{} unités", count', source.read_text(encoding="utf-8"))

    def test_installer_typography_synchronization_is_idempotent(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src" / "installer_fr.rs"
            source.parent.mkdir()
            source.write_text('pub(crate) fn translate(english: &str) -> Option<&\'static str> {\n    Some(match english {\n        "Really?" => "Vraiment ?",\n        _ => return None,\n    })\n}\n', encoding="utf-8")
            mapping = {}
            translations = {"installer/ui": {"Really?": "Vraiment\u00a0?"}}
            self.assertEqual(update_sources(root, mapping, translations), ([str(source)], []))
            self.assertEqual(update_sources(root, mapping, translations), ([], []))

    def test_installer_translations_are_added_to_match_arms(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "src" / "installer_fr.rs"
            source.parent.mkdir()
            source.write_text('pub(crate) fn translate(english: &str) -> Option<&\'static str> {\n    Some(match english {\n        _ => return None,\n    })\n}\n', encoding="utf-8")
            mapping = {}
            translations = {"installer/ui": {"Install": "Installer"}}

            changes, conflicts = update_sources(root, mapping, translations)
            self.assertEqual(conflicts, [])
            self.assertEqual(len(changes), 1)
            self.assertIn('"Install" => "Installer",', source.read_text(encoding="utf-8"))
