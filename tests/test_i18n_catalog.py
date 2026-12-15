import json
import tempfile
import unittest
from pathlib import Path

from scripts.dev.i18n.i18n_placeholders import validate_placeholders
from scripts.dev.i18n.i18n_catalog import (
    build_catalog,
    extract_catalogs,
    extract_source,
    find_entry,
    translated_text,
)


class CatalogTests(unittest.TestCase):
    def test_catalog_preserves_first_seen_order_and_deduplicates_by_english(self):
        entries = build_catalog([
            {"english": "Install", "french": "Installer"},
            {"english": "Cancel", "french": "Annuler"},
            {"english": "Install", "french": "Installer"},
        ])
        self.assertEqual([entry["english"] for entry in entries], ["Install", "Cancel"])
        self.assertEqual(entries[0]["french"], "Installer")

    def test_catalog_merges_missing_translation_and_rejects_conflicts(self):
        entries = build_catalog([{"english": "Install"}, {"english": "Install", "french": "Installer"}])
        self.assertEqual(entries[0]["french"], "Installer")
        with self.assertRaisesRegex(ValueError, "conflicting translation"):
            build_catalog([{"english": "Install", "french": "Installer"}, {"english": "Install", "french": "Installer maintenant"}])

    def test_lookup_and_empty_translation_fall_back_to_english(self):
        entries = build_catalog([{"english": "Install", "russian": "Установить", "french": ""}])
        self.assertEqual(find_entry(entries, "Install"), entries[0])
        self.assertIsNone(find_entry(entries, "Missing"))
        self.assertEqual(translated_text(entries[0], "fr"), "Install")
        self.assertEqual(translated_text(entries[0], "ru"), "Install")

    def test_extracted_source_translations_use_canonical_french_typography(self):
        self.assertEqual(
            extract_source('t!("Vraiment ?", "Really?", fr: "Vraiment ?");')[0]["french"],
            "Vraiment\u00a0?",
        )

    def test_extracts_french_macro_entries_and_deduplicates_them(self):
        source = '''
            t!("Installer", "Install", fr: "Installer");
            tf!("{} erreur", "{} error", fr: "{} erreur", name);
            t!("Oui", "Yes");
            t!("Accent", "Quote: \\\"yes\\\"", fr: "Accentuation");
        '''
        self.assertEqual(extract_source(source), [
            {"english": "Install", "french": "Installer"},
            {"english": "{} error", "french": "{} erreur"},
            {"english": "Yes"},
            {"english": 'Quote: "yes"', "french": "Accentuation"},
        ])



class PlaceholderTests(unittest.TestCase):
    def test_validation_accepts_supported_placeholders_and_reordering(self):
        self.assertIsNone(validate_placeholders("{name} has {0} files: {}", "{} fichiers pour {name} ({0})"))

    def test_validation_rejects_missing_changed_and_malformed_placeholders(self):
        for translated in ("{name}", "{name} {1} {}", "{name} {0} {x}", "{name} {0} {"):
            with self.subTest(translated=translated):
                with self.assertRaisesRegex(ValueError, "placeholder"):
                    validate_placeholders("{name} {0} {}", translated)

    def test_validation_ignores_escaped_rust_format_braces(self):
        self.assertIsNone(validate_placeholders("{{value}}: {count}", "{{valeur}} : {count}"))

    def test_validation_ignores_literal_ellipsis_code_block(self):
        self.assertIsNone(validate_placeholders(
            "every 5.min { ... }",
            "every 5.min { ... }",
        ))


class SplitCatalogTests(unittest.TestCase):
    def test_extract_catalogs_routes_sources_to_explicit_component_domains(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            ui, app = root / "ui.rs", root / "app.rs"
            ui.write_text('t!("Installer", "Install", fr: "Installer");', encoding="utf-8")
            app.write_text('t!("Quitter", "Quit", fr: "Quitter");', encoding="utf-8")
            catalogs = extract_catalogs(root, {"installer/ui": [ui], "topbar/main": [app]})
            self.assertEqual(catalogs["installer/ui"][0]["english"], "Install")
            self.assertEqual(catalogs["topbar/main"][0]["english"], "Quit")
            self.assertEqual(catalogs["installer/ui"][0]["french"], "Installer")

    def test_catalog_check_rejects_translation_with_changed_placeholders(self):
        from scripts.dev.i18n.i18n_catalog import check_translation_consistency
        with self.assertRaisesRegex(ValueError, "placeholder"):
            check_translation_consistency({"sample/ui": [{"english": "Hello {name}", "french": "Bonjour {personne}"}]})

    def test_catalog_check_rejects_noncanonical_french_spacing(self):
        from scripts.dev.i18n.i18n_catalog import check_translation_consistency
        with self.assertRaisesRegex(ValueError, "typography"):
            check_translation_consistency({"sample/ui": [{"english": "Really?", "french": "Vraiment ?"}]})

    def test_merge_duplicate_english_requires_consistent_french(self):
        from scripts.dev.i18n.i18n_catalog import check_translation_consistency
        with self.assertRaisesRegex(ValueError, "conflicting translation"):
            check_translation_consistency({
                "installer/ui": [{"english": "Open", "french": "Ouvrir"}],
                "topbar/main": [{"english": "Open", "french": "Lancer"}],
            })

    def test_update_preserves_translations_and_reports_obsolete_entries(self):
        from scripts.dev.i18n.i18n_catalog import update_catalog
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "translations/catalog/installer/ui.json"
            output.parent.mkdir(parents=True)
            output.write_text('[{"english":"Install","french":"Installer"},{"english":"Old","french":"Ancien"}]\n', encoding="utf-8")
            source = root / "ui.rs"
            source.write_text('t!("Quitter", "Quit"); t!("Installer", "Install");', encoding="utf-8")
            obsolete = update_catalog(root, "installer/ui", [source], remove_obsolete=False)
            result = json.loads(output.read_text(encoding="utf-8"))
            self.assertEqual([entry["english"] for entry in result], ["Quit", "Install", "Old"])
            self.assertEqual(result[1]["french"], "Installer")
            self.assertEqual(obsolete, ["Old"])

    def test_check_accepts_catalog_translations_and_detects_duplicate_conflicts(self):
        from scripts.dev.i18n.i18n_catalog import check_catalogs
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            one, two = root / "one.rs", root / "two.rs"
            one.write_text('t!("Open", "Open");', encoding="utf-8")
            two.write_text('t!("Open", "Open");', encoding="utf-8")
            mapping = {"one/ui": [one], "two/ui": [two]}
            for domain, french in (("one/ui", "Ouvrir"), ("two/ui", "Ouvrir")):
                output = root / "translations/catalog" / (domain.replace("/", "/") + ".json")
                output.parent.mkdir(parents=True, exist_ok=True)
                output.write_text(json.dumps([{"english": "Open", "french": french}]), encoding="utf-8")
            self.assertTrue(check_catalogs(root, mapping))
            conflict = root / "translations/catalog/two/ui.json"
            conflict.write_text('[{"english":"Open","french":"Lancer"}]', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "conflicting translation"):
                check_catalogs(root, mapping)


    def test_source_mapping_has_27_catalogs_and_excludes_common(self):
        from scripts.dev.i18n.i18n_catalog import SOURCE_GROUPS
        self.assertEqual(len(SOURCE_GROUPS), 27)
        self.assertTrue(all(not any(path.startswith("common/") for path in paths) for paths in SOURCE_GROUPS.values()))

    def test_check_detects_missing_component_file(self):
        from scripts.dev.i18n.i18n_catalog import check_catalogs
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "ui.rs"
            source.write_text('t!("Quitter", "Quit");', encoding="utf-8")
            self.assertFalse(check_catalogs(root, {"installer/ui": [source]}))


if __name__ == "__main__":
    unittest.main()
