"""Regression fixtures for the source and dependency enforcement scripts."""

from pathlib import Path
import unittest
from unittest.mock import patch

from architecture_check import members, violations
from source_quality import CLONE_LINES, metrics, previous_dirs


class DependencyBoundaryTests(unittest.TestCase):
    def test_optional_target_specific_alias_cannot_bypass_a_boundary(self):
        graph = members()
        origin = graph["norte-code-wire"]
        forbidden = graph["norte-code-agent"]
        edge = {
            "name": forbidden["name"], "rename": "innocuous",
            "path": str(Path(forbidden["manifest_path"]).parent),
            "source": None, "kind": "dev", "optional": True, "target": "cfg(windows)",
        }
        origin["dependencies"].append(edge)
        self.assertFalse(any("norte-code-wire -> norte-code-agent" in e for e in violations(graph)))
        edge["kind"] = None
        self.assertTrue(any("norte-code-wire -> norte-code-agent" in e for e in violations(graph)))


class QualityTests(unittest.TestCase):
    def test_base_workspace_includes_removed_crates_but_not_unrelated_nested_crates(self):
        manifest = b'[workspace]\nmembers=["old", "tools/*"]\nexclude=["tools/skip"]'
        tree = b'old/Cargo.toml\0nested/old/Cargo.toml\0tools/fixture/Cargo.toml\0tools/skip/Cargo.toml\0'
        with patch('source_quality.git', side_effect=[manifest, tree]):
            self.assertEqual(previous_dirs('base'), ['old/src', 'tools/fixture/src'])

    def test_identical_blocks_in_different_locations_remain_detectable(self):
        block = "\n".join(f"call_{i}();" for i in range(CLONE_LINES))
        (sizes, occurrences, _) = metrics([
            ("first.rs", block), ("second.rs", "// temporary header\n" + block.replace("call_", "  call_")),
        ])
        self.assertEqual(sizes["second.rs"], CLONE_LINES + 1)
        self.assertEqual(list(occurrences.values()), [2])


if __name__ == "__main__":
    unittest.main()
