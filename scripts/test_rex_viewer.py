"""Unit tests for the Rex viewer adapter's pure logic (integrations/rex-viewer/herdr_rex.py).

No Rex, herdr or core runs here; `just rex-viewer-smoke` is the test that uses them. These cover
what the adapter must get right without any server: the split tree rebuilt from herdr's layout
records, the pin comparison, the Rex event filter that keeps the adapter from reacting to its
own CLI calls, and the session-proof rule.
"""

import importlib.util
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("herdr_rex", ROOT / "integrations/rex-viewer/herdr_rex.py")
herdr_rex = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(herdr_rex)


def rect(x, y, w, h):
    return {"x": x, "y": y, "width": w, "height": h}


# one pane left (40 %), two stacked on the right: what `pane split` produced in the live run
LAYOUT = {
    "panes": [
        {"pane_id": "w1:p1", "rect": rect(0, 0, 48, 40)},
        {"pane_id": "w1:p2", "rect": rect(48, 0, 72, 20)},
        {"pane_id": "w1:p3", "rect": rect(48, 20, 72, 20)},
    ],
    "splits": [
        {"id": "split_0_root", "direction": "right", "ratio": 0.4, "rect": rect(0, 0, 120, 40)},
        {"id": "split_1_1", "direction": "down", "ratio": 0.5, "rect": rect(48, 0, 72, 40)},
    ],
}


class LayoutTreeTests(unittest.TestCase):
    def test_rebuilds_nested_splits_from_rects(self):
        tree = herdr_rex.layout_tree(LAYOUT)
        self.assertEqual(tree["split"], "horizontal")
        self.assertEqual(tree["ratio"], 0.4)
        self.assertEqual(tree["first"], {"pane": "w1:p1"})
        self.assertEqual(tree["second"]["split"], "vertical")
        self.assertEqual(herdr_rex.tree_panes(tree), ["w1:p1", "w1:p2", "w1:p3"])

    def test_prune_collapses_a_split_that_lost_a_pane(self):
        tree = herdr_rex.layout_tree(LAYOUT)
        pruned = herdr_rex.prune(tree, {"w1:p1", "w1:p3"})
        self.assertEqual(pruned["first"], {"pane": "w1:p1"})
        self.assertEqual(pruned["second"], {"pane": "w1:p3"})
        self.assertIsNone(herdr_rex.prune(tree, set()))

    def test_single_pane_is_a_leaf(self):
        one = {"panes": [{"pane_id": "w1:p1", "rect": rect(0, 0, 120, 40)}], "splits": []}
        self.assertEqual(herdr_rex.layout_tree(one), {"pane": "w1:p1"})

    def test_missing_split_record_still_yields_a_tree(self):
        broken = {**LAYOUT, "splits": []}
        tree = herdr_rex.layout_tree(broken)
        self.assertCountEqual(herdr_rex.tree_panes(tree), ["w1:p1", "w1:p2", "w1:p3"])


class PinTests(unittest.TestCase):
    FP = {"version": "1.0.0-preview.2", "api_revision": 31, "digests": {"session.view": "aa", "block.close": "bb"}}

    def pin(self, **over):
        pin = {"rex": {"version": "1.0.0-preview.2", "api_revision": 31}, "digests": {"session.view": "aa", "block.close": "bb"}}
        pin["digests"].update(over.get("digests", {}))
        pin["rex"].update(over.get("rex", {}))
        return pin

    def test_equal_pin_means_no_smoke_test(self):
        self.assertEqual(herdr_rex.pin_differs(self.pin(), self.FP), [])

    def test_any_difference_is_named(self):
        self.assertIn("session.view schema changed", herdr_rex.pin_differs(self.pin(digests={"session.view": "zz"}), self.FP))
        self.assertTrue(herdr_rex.pin_differs(self.pin(rex={"version": "1.0.0-preview.1"}), self.FP))
        self.assertTrue(herdr_rex.pin_differs(self.pin(rex={"api_revision": 30}), self.FP))
        self.assertEqual(herdr_rex.pin_differs(None, self.FP), ["no pin file"])

    def test_digest_ignores_descriptions(self):
        a = {"name": "m", "description": "old words", "input_schema": {"type": "object"}, "output_schema": {}}
        b = {**a, "description": "new words"}
        self.assertEqual(herdr_rex.digest(a), herdr_rex.digest(b))
        self.assertNotEqual(herdr_rex.digest(a), herdr_rex.digest({**a, "input_schema": {"type": "string"}}))


class RexEventFilterTests(unittest.TestCase):
    def test_own_cli_calls_do_not_trigger_a_pass(self):
        # every `rex` call joins and leaves as a client: reacting to that would loop forever
        self.assertFalse(herdr_rex.rex_event_relevant({"type": "client_joined", "payload": {}}))
        self.assertFalse(herdr_rex.rex_event_relevant({"type": "client_left", "payload": {}}))
        inner = {"type": "session_event", "payload": {"event": {"type": "client_connected"}}}
        self.assertFalse(herdr_rex.rex_event_relevant(inner))

    def test_structure_changes_do_trigger(self):
        for name in ("session_view_changed", "block_closed", "block_created", "window_closed"):
            ev = {"type": "session_event", "payload": {"event": {"type": name}}}
            self.assertTrue(herdr_rex.rex_event_relevant(ev), name)
        self.assertTrue(herdr_rex.rex_event_relevant({"type": "session_destroyed"}))


class SessionProofTests(unittest.TestCase):
    def cfg(self, herdr_session, hc_session=None):
        return herdr_rex.Config(
            herdr_socket="/x", herdr_session=herdr_session, hc_session=hc_session, hc="hc", rex_bin="rex",
            rex_server=None, block_env={}, host="h", config_dir=Path("/x"), pin_file=Path("/x"))

    def test_core_session_follows_the_documented_rule(self):
        self.assertEqual(self.cfg("default").derived_core_session, "default")
        self.assertEqual(self.cfg("work").derived_core_session, "herdr-work")
        self.assertEqual(self.cfg("work", hc_session="other").derived_core_session, "other")

    def test_no_session_name_means_no_guess(self):
        self.assertIsNone(self.cfg(None).derived_core_session)


if __name__ == "__main__":
    unittest.main()
