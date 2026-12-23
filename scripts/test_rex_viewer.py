"""Unit tests for the Rex viewer adapter's pure logic (integrations/rex-viewer/herdr_rex.py).

No Rex, herdr or core runs here; `just rex-viewer-smoke` is the test that uses them. These cover
what the adapter must get right without any server: the split tree rebuilt from herdr's layout
records, the pin comparison, the Rex event filter that keeps the adapter from reacting to its
own CLI calls, and the session-proof rule.
"""

import importlib.util
import json
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("herdr_rex", ROOT / "integrations/rex-viewer/herdr_rex.py")
herdr_rex = importlib.util.module_from_spec(SPEC)
# dataclass looks the module up in sys.modules on Python 3.13 (the Linux gate), so it must be there first.
sys.modules[SPEC.name] = herdr_rex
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


def make_cfg(**over):
    base = dict(herdr_socket="/x", herdr_session="work", hc_session=None, hc="/nonexistent/hc", rex_bin="rex",
                rex_server=None, block_env={}, host="h", config_dir=Path("/x"), pin_file=Path("/x"))
    base.update(over)
    return herdr_rex.Config(**base)


def pane(key="K1", pane_id="w1:p1", tab="w1:t1", ws="w1", **over):
    p = {"pane_key": key, "pane_id": pane_id, "tab_id": tab, "workspace_id": ws, "core_address": "t1"}
    p.update(over)
    return p


class CoreSessionFieldTests(unittest.TestCase):
    def test_the_pane_records_core_session_is_used_without_asking_core(self):
        # hc points at nothing: any call to it would raise, so this proves no `hc get` proof ran
        ad = herdr_rex.Adapter(make_cfg())
        el, why = ad.eligible(pane(core_session="herdr-work"))
        self.assertIsNone(why)
        self.assertEqual((el.address, el.session, el.waiting), ("t1", "herdr-work", None))

    def test_the_field_beats_the_naming_rule(self):
        ad = herdr_rex.Adapter(make_cfg(herdr_session="work"))
        el, _ = ad.eligible(pane(core_session="elsewhere"))
        self.assertEqual(el.session, "elsewhere")

    def test_without_the_field_the_labels_are_the_proof(self):
        ad = herdr_rex.Adapter(make_cfg())
        doc = {"state": "live", "labels": {"herdr.session": "herdr-work", "herdr.pane_id": "w1:p1"}}
        run = mock.Mock(return_value=mock.Mock(returncode=0, stdout=json.dumps(doc), stderr=""))
        with mock.patch.object(herdr_rex.subprocess, "run", run):
            el, why = ad.eligible(pane())
        self.assertIsNone(why)
        self.assertEqual(el.session, "herdr-work")
        self.assertEqual(run.call_args.kwargs["env"]["HC_SESSION"], "herdr-work")

    def test_a_terminal_labelled_for_another_pane_fails_the_proof(self):
        ad = herdr_rex.Adapter(make_cfg())
        doc = {"state": "live", "labels": {"herdr.session": "herdr-work", "herdr.pane_id": "w9:p9"}}
        run = mock.Mock(return_value=mock.Mock(returncode=0, stdout=json.dumps(doc), stderr=""))
        with mock.patch.object(herdr_rex.subprocess, "run", run):
            el, why = ad.eligible(pane())
        self.assertIsNone(el)
        self.assertIn("labelled for pane w9:p9", why)

    def test_ignoring_the_field_acts_like_an_older_server(self):
        ad = herdr_rex.Adapter(make_cfg(use_pane_core_session=False, herdr_session=None))
        el, why = ad.eligible(pane(core_session="herdr-work"))
        self.assertIsNone(el)
        self.assertIn("not provable", why)

    def test_machine_panes_still_wait_for_phase_4(self):
        ad = herdr_rex.Adapter(make_cfg())
        el, why = ad.eligible(pane(core_address="vm/t3", machine="vm", core_session="herdr-work"))
        self.assertIsNone(el)
        self.assertIn("phase 4", why)

    def test_a_waiting_pane_gets_a_placeholder_not_an_attach(self):
        ad = herdr_rex.Adapter(make_cfg())
        el, _ = ad.eligible(pane(core_session="herdr-work", core_waiting=True, core_waiting_cause="machine_dormant"))
        self.assertEqual(el.waiting, "machine_dormant")
        node = ad.block_node(el, (80, 24))["block"]
        self.assertEqual(node["label"], "hm:K1·wait:machine_dormant·i:work")
        self.assertNotIn("attach", node["options"]["command"])
        self.assertIn("machine_dormant", " ".join(node["options"]["command"]))


class BlockLabelTests(unittest.TestCase):
    def test_label_round_trip(self):
        self.assertEqual(herdr_rex.own_key("hm:K1"), ("K1", {}))
        self.assertEqual(herdr_rex.own_key(herdr_rex.make_label("K1", waiting="unreachable")), ("K1", {"wait": "unreachable"}))
        self.assertEqual(herdr_rex.own_key(herdr_rex.make_label("K1", passive=True)), ("K1", {"passive": True}))
        self.assertEqual(herdr_rex.own_key("hm:K1·relay"), ("K1", {"relay": True}))

    def test_a_block_that_is_not_ours_has_no_key(self):
        self.assertIsNone(herdr_rex.own_key("logs"))
        self.assertIsNone(herdr_rex.own_key(""))

    def test_passive_blocks_carry_the_flag_and_the_label(self):
        ad = herdr_rex.Adapter(make_cfg())
        el = herdr_rex.Eligible(pane(), "t1", "herdr-work")
        ad._passive_keys = {"K1"}
        node = ad.block_node(el, None)["block"]
        self.assertEqual(node["label"], "hm:K1·passive·i:work")
        self.assertEqual(node["options"]["command"][-2:], ["--passive-size", "t1"])
        ad._passive_keys = set()
        self.assertNotIn("--passive-size", ad.block_node(el, None)["block"]["options"]["command"])

    def test_passive_hidden_is_the_default_and_can_be_turned_off(self):
        self.assertTrue(make_cfg().passive_hidden)
        ns = herdr_rex.build_parser().parse_args(["run"])
        self.assertTrue(ns.passive_hidden)
        self.assertFalse(herdr_rex.build_parser().parse_args(["run", "--no-passive-hidden"]).passive_hidden)
        self.assertTrue(herdr_rex.build_parser().parse_args(["run", "--passive-hidden"]).passive_hidden)
        self.assertFalse(herdr_rex.Adapter(make_cfg(passive_hidden=False)).passive_supported())

    def test_an_hc_without_the_flag_means_no_passive_blocks(self):
        # the default is on, but /nonexistent/hc cannot be run: no passive attach is claimed
        self.assertFalse(herdr_rex.Adapter(make_cfg()).passive_supported())


class WorkspaceScopeTests(unittest.TestCase):
    WS = {"workspace_id": "w1", "label": "alpha"}

    def test_no_scope_mirrors_everything(self):
        self.assertTrue(herdr_rex.workspace_in_scope((), self.WS))
        self.assertTrue(herdr_rex.workspace_in_scope((), None))

    def test_label_or_id_selects_a_workspace(self):
        self.assertTrue(herdr_rex.workspace_in_scope(("alpha",), self.WS))
        self.assertTrue(herdr_rex.workspace_in_scope(("beta", "w1"), self.WS))
        self.assertFalse(herdr_rex.workspace_in_scope(("beta",), self.WS))
        self.assertFalse(herdr_rex.workspace_in_scope(("alpha",), None))

    def test_flag_is_repeatable(self):
        ns = herdr_rex.build_parser().parse_args(["run", "--workspace", "a", "--workspace", "b"])
        self.assertEqual(herdr_rex.config_from(ns).workspaces, ("a", "b"))

    def _reconcile(self, scope):
        """One pass over two workspaces; the adapter already owns a block for each pane."""
        ad = herdr_rex.Adapter(make_cfg(workspaces=scope))
        snap = {"panes": [pane("K1", "w1:p1", "w1:t1", "w1"), pane("K2", "w2:p1", "w2:t1", "w2")],
                "workspaces": [{"workspace_id": "w1", "label": "alpha"}, {"workspace_id": "w2", "label": "beta"}],
                "tabs": [{"tab_id": "w1:t1", "label": "t"}, {"tab_id": "w2:t1", "label": "t"}], "layouts": []}
        ad.api = mock.Mock(snapshot=mock.Mock(return_value=snap))
        ad.eligible = lambda p: (herdr_rex.Eligible(p, "t1", "herdr-work"), None)
        ad.fg_ok = lambda *a: True
        opened = []
        ad.open_missing = lambda by_ws_tab, *a, **k: opened.extend(k_ for ks in by_ws_tab.values() for k_ in ks)
        state = {"s1": {"label": "hm·h·alpha", "active": "win1", "windows": {"win1": "t"},
                        "blocks": {"b1": ("hm:K1", "win1")}},
                 "s2": {"label": "hm·h·beta", "active": "win2", "windows": {"win2": "t"},
                        "blocks": {"b2": ("hm:K2", "win2")}}}
        ad.read_rex = lambda: state
        ad.sync_layouts = lambda *a: None
        ad.sync_window_order = lambda *a: None
        ad.rex = mock.Mock()
        actions = ad.reconcile()
        return actions, opened, ad.rex.call.call_args_list

    def test_a_scoped_out_workspace_has_its_blocks_closed_and_its_session_destroyed(self):
        actions, opened, calls = self._reconcile(("alpha",))
        self.assertEqual(actions["closed"], ["K2"])
        self.assertEqual(opened, [])
        self.assertIn(("block.close", {"session_id": "s2", "block_id": "b2"}), [(c.args[0], c.args[1]) for c in calls])
        self.assertEqual(actions["destroyed"], ["s2"])

    def test_without_scope_nothing_is_closed(self):
        actions, _opened, _calls = self._reconcile(())
        self.assertEqual(actions["closed"], [])

    def test_a_scoped_out_pane_is_never_opened(self):
        ad = herdr_rex.Adapter(make_cfg(workspaces=("alpha",)))
        snap = {"panes": [pane("K2", "w2:p1", "w2:t1", "w2")], "workspaces": [{"workspace_id": "w2", "label": "beta"}],
                "tabs": [], "layouts": []}
        ad.api = mock.Mock(snapshot=mock.Mock(return_value=snap))
        ad.eligible = mock.Mock(side_effect=AssertionError("eligible must not be asked for a scoped-out pane"))
        ad.read_rex = lambda: {}
        ad.sync_layouts = lambda *a: None
        ad.open_missing = mock.Mock()
        ad.rex = mock.Mock()
        ad.reconcile()
        self.assertEqual(ad.open_missing.call_args.args[0], {})


def leaf(k):
    return {"pane": k}


def split(direction, ratio, a, b):
    return {"split": direction, "ratio": ratio, "first": a, "second": b}


class TreeDiffTests(unittest.TestCase):
    WANT = split("horizontal", 0.4, leaf("a"), split("vertical", 0.5, leaf("b"), leaf("c")))

    def test_equal_trees_have_no_difference(self):
        self.assertEqual(herdr_rex.tree_diff(self.WANT, self.WANT), [])

    def test_ratio_within_tolerance_is_the_same(self):
        have = split("horizontal", 0.405, leaf("a"), split("vertical", 0.5, leaf("b"), leaf("c")))
        self.assertEqual(herdr_rex.tree_diff(self.WANT, have), [])

    def test_ratio_difference_names_the_path(self):
        have = split("horizontal", 0.4, leaf("a"), split("vertical", 0.7, leaf("b"), leaf("c")))
        self.assertEqual(herdr_rex.tree_diff(self.WANT, have), [("ratio", (True,))])

    def test_swapped_leaves_are_leaf_differences_with_equal_skeleton(self):
        have = split("horizontal", 0.4, leaf("b"), split("vertical", 0.5, leaf("a"), leaf("c")))
        kinds = {k for k, _ in herdr_rex.tree_diff(self.WANT, have)}
        self.assertEqual(kinds, {"leaf"})
        self.assertEqual(herdr_rex.skeleton(self.WANT), herdr_rex.skeleton(have))

    def test_another_direction_or_a_leaf_for_a_split_is_a_shape_difference(self):
        other_dir = split("vertical", 0.4, leaf("a"), split("vertical", 0.5, leaf("b"), leaf("c")))
        self.assertEqual(herdr_rex.tree_diff(self.WANT, other_dir), [("shape", ())])
        flat = split("horizontal", 0.4, leaf("a"), leaf("b"))
        self.assertIn(("shape", (True,)), herdr_rex.tree_diff(self.WANT, flat))
        self.assertNotEqual(herdr_rex.skeleton(self.WANT), herdr_rex.skeleton(flat))

    def test_node_at_follows_false_first_true_second(self):
        self.assertEqual(herdr_rex.node_at(self.WANT, (True, False)), leaf("b"))
        self.assertIsNone(herdr_rex.node_at(self.WANT, (False, True)))
        self.assertEqual(herdr_rex.node_at(self.WANT, ()), self.WANT)

    def test_rekey_renames_leaves_only(self):
        t = split("horizontal", 0.5, leaf("p1"), leaf("p2"))
        self.assertEqual(herdr_rex.rekey(t, {"p1": "A", "p2": "B"}), split("horizontal", 0.5, leaf("A"), leaf("B")))

    def test_rex_window_tree_reads_session_view_layouts(self):
        window = {"layers": [{"kind": "tiled", "layout": {"split": {
            "direction": "horizontal", "ratio": 0.4,
            "before": {"block_id": "b1"},
            "after": {"split": {"direction": "vertical", "ratio": 0.5, "before": {"block_id": "b2"}, "after": {"block_id": "bx"}}}}}}]}
        tree = herdr_rex.rex_window_tree(window, {"b1": "a", "b2": "b"})
        self.assertEqual(tree, split("horizontal", 0.4, leaf("a"), split("vertical", 0.5, leaf("b"), leaf("!bx"))))
        self.assertIsNone(herdr_rex.rex_window_tree({"layers": []}, {}))

    def test_herdr_tree_for_a_layout_has_the_rex_tree_form(self):
        ad = herdr_rex.Adapter(make_cfg())
        els = {k: herdr_rex.Eligible(pane(key=k, pane_id=pid), "t1", "s")
               for k, pid in (("a", "w1:p1"), ("b", "w1:p2"), ("c", "w1:p3"))}
        self.assertEqual(ad.want_tree(LAYOUT, els, "w1:t1"),
                         split("horizontal", 0.4, leaf("a"), split("vertical", 0.5, leaf("b"), leaf("c"))))
        del els["b"]  # a pane with no block collapses its split
        self.assertEqual(ad.want_tree(LAYOUT, els, "w1:t1"), split("horizontal", 0.4, leaf("a"), leaf("c")))


class WindowMatchTests(unittest.TestCase):
    def test_a_window_shows_the_tab_most_of_its_blocks_belong_to(self):
        tab_of = {"a": "t1", "b": "t1", "c": "t2", "d": "t2"}
        tab_win, win_tab = herdr_rex.match_windows({"W1": ["a", "b", "c"], "W2": ["d"]}, tab_of, {})
        self.assertEqual(tab_win, {"t1": "W1", "t2": "W2"})
        self.assertEqual(win_tab, {"W1": "t1", "W2": "t2"})

    def test_a_tie_keeps_the_earlier_match(self):
        tab_of = {"a": "t1", "b": "t2"}
        _, win_tab = herdr_rex.match_windows({"W1": ["a", "b"]}, tab_of, {"W1": "t2"})
        self.assertEqual(win_tab, {"W1": "t2"})
        _, win_tab = herdr_rex.match_windows({"W1": ["a", "b"]}, tab_of, {"W1": "t1"})
        self.assertEqual(win_tab, {"W1": "t1"})

    def test_matching_is_one_to_one(self):
        tab_win, win_tab = herdr_rex.match_windows({"W1": ["a"], "W2": ["b"]}, {"a": "t1", "b": "t1"}, {})
        self.assertEqual(len(tab_win), 1)
        self.assertEqual(len(win_tab), 1)


class FakeApi:
    def __init__(self, panes=None):
        self.calls = []
        self.panes = panes or []

    def request(self, method, params=None):
        self.calls.append((method, params))
        if method == "pane.list":
            return {"panes": self.panes}
        if method == "pane.mark_seen":
            return {"changed": 1}
        return {}


class FakeRex:
    def __init__(self):
        self.calls = []
        self.views = {}

    def call(self, method, payload=None, session=None):
        self.calls.append((method, payload))
        return {}

    def view(self, sid):
        return self.views[sid]


def synced_adapter():
    ad = herdr_rex.Adapter(make_cfg())
    ad.api, ad.rex = FakeApi(), FakeRex()
    return ad


ELS2 = {k: herdr_rex.Eligible(pane(key=k, pane_id=pid), "t1", "s") for k, pid in (("a", "w1:p1"), ("b", "w1:p2"))}
LAY2 = {"panes": [{"pane_id": "w1:p1"}, {"pane_id": "w1:p2"}], "zoomed": False, "focused_pane_id": "w1:p1"}
BLOCKS2 = {"a": "ba", "b": "bb"}


class RatioSyncTests(unittest.TestCase):
    def test_herdr_moved_so_rex_is_set_to_herdrs_ratio(self):
        ad = synced_adapter()
        ad.st.synced_tree["W"] = split("horizontal", 0.5, leaf("a"), leaf("b"))
        want, have = split("horizontal", 0.7, leaf("a"), leaf("b")), split("horizontal", 0.5, leaf("a"), leaf("b"))
        acts = {"synced": []}
        ad.fix_ratios("S", "W", "w1:t1", LAY2, ELS2, want, have, herdr_rex.tree_diff(want, have), BLOCKS2, acts)
        self.assertEqual(ad.rex.calls[0][0], "session.resize_pane")
        self.assertEqual(ad.rex.calls[0][1]["ratio"], 0.7)
        self.assertEqual((ad.rex.calls[0][1]["before_block_id"], ad.rex.calls[0][1]["after_block_id"]), ("ba", "bb"))
        self.assertEqual(ad.api.calls, [])
        self.assertEqual(ad.st.synced_tree["W"]["ratio"], 0.7)

    def test_a_drag_in_rex_is_mapped_back_to_herdr(self):
        ad = synced_adapter()
        ad.st.synced_tree["W"] = split("horizontal", 0.5, leaf("a"), leaf("b"))
        want, have = split("horizontal", 0.5, leaf("a"), leaf("b")), split("horizontal", 0.66, leaf("a"), leaf("b"))
        acts = {"synced": []}
        ad.fix_ratios("S", "W", "w1:t1", LAY2, ELS2, want, have, herdr_rex.tree_diff(want, have), BLOCKS2, acts)
        self.assertEqual(ad.rex.calls, [])
        self.assertEqual(ad.api.calls, [("layout.set_split_ratio", {"tab_id": "w1:t1", "path": [], "ratio": 0.66})])
        # the next pass finds Rex and the mapped herdr equal; a further drag is again Rex's, not herdr's
        self.assertEqual(ad.st.synced_tree["W"]["ratio"], 0.66)

    def test_first_sight_is_herdrs(self):
        ad = synced_adapter()
        want, have = split("horizontal", 0.5, leaf("a"), leaf("b")), split("horizontal", 0.66, leaf("a"), leaf("b"))
        ad.fix_ratios("S", "W", "w1:t1", LAY2, ELS2, want, have, herdr_rex.tree_diff(want, have), BLOCKS2, {"synced": []})
        self.assertEqual(ad.rex.calls[0][0], "session.resize_pane")

    def test_with_a_pane_that_has_no_block_nothing_is_mapped_into_herdr(self):
        ad = synced_adapter()
        ad.st.synced_tree["W"] = split("horizontal", 0.5, leaf("a"), leaf("b"))
        want, have = split("horizontal", 0.5, leaf("a"), leaf("b")), split("horizontal", 0.66, leaf("a"), leaf("b"))
        lay3 = {**LAY2, "panes": LAY2["panes"] + [{"pane_id": "w1:p3"}]}  # herdr's paths include the PTY pane
        ad.fix_ratios("S", "W", "w1:t1", lay3, ELS2, want, have, herdr_rex.tree_diff(want, have), BLOCKS2, {"synced": []})
        self.assertEqual(ad.api.calls, [])
        self.assertEqual(ad.rex.calls[0][1]["ratio"], 0.5)


class OrderAndZoomSyncTests(unittest.TestCase):
    def test_swaps_bring_the_leaf_order_to_herdrs(self):
        ad = synced_adapter()
        want = split("horizontal", 0.5, leaf("a"), split("vertical", 0.5, leaf("b"), leaf("c")))
        have = split("horizontal", 0.5, leaf("c"), split("vertical", 0.5, leaf("a"), leaf("b")))
        names = {"ba": "a", "bb": "b", "bc": "c"}
        ad.fix_order("S", "W", want, have, {"a": "ba", "b": "bb", "c": "bc"}, {"synced": []})
        order = ["c", "a", "b"]
        for _m, payload in ad.rex.calls:
            i, j = order.index(names[payload["block_id"]]), order.index(names[payload["other_block_id"]])
            order[i], order[j] = order[j], order[i]
        self.assertEqual(order, ["a", "b", "c"])

    def zoom_state(self, rex_zoomed):
        return {"block_keys": {"ba": "a", "bb": "b"}, "view": {"W": {"tiled_zoomed_block_id": rex_zoomed}}}

    def test_herdr_zoom_is_asserted_in_rex_on_first_sight(self):
        ad = synced_adapter()
        lay = {**LAY2, "zoomed": True, "focused_pane_id": "w1:p2"}
        ad.sync_zoom("S", "W", "w1:t1", lay, ELS2, self.zoom_state(None), BLOCKS2, {"synced": []})
        self.assertEqual(ad.rex.calls, [("session.zoom_block", {"session_id": "S", "block_id": "bb", "zoom": True})])

    def test_herdr_unzoom_is_asserted_without_moving_rex_focus(self):
        ad = synced_adapter()
        ad.st.synced_zoom["W"] = "b"
        ad.sync_zoom("S", "W", "w1:t1", LAY2, ELS2, self.zoom_state("bb"), BLOCKS2, {"synced": []})
        self.assertEqual(ad.rex.calls, [("session.zoom_block", {"session_id": "S", "window_id": "W", "zoom": False})])

    def test_a_zoom_made_in_rex_is_mapped_back(self):
        ad = synced_adapter()
        ad.st.synced_zoom["W"] = None  # herdr and Rex were both unzoomed
        ad.sync_zoom("S", "W", "w1:t1", LAY2, ELS2, self.zoom_state("bb"), BLOCKS2, {"synced": []})
        self.assertEqual(ad.rex.calls, [])
        self.assertEqual(ad.api.calls, [("pane.zoom", {"pane_id": "w1:p2", "mode": "on"})])

    def test_an_unzoom_in_rex_is_mapped_back_too(self):
        ad = synced_adapter()
        ad.st.synced_zoom["W"] = "b"
        lay = {**LAY2, "zoomed": True, "focused_pane_id": "w1:p2"}
        ad.sync_zoom("S", "W", "w1:t1", lay, ELS2, self.zoom_state(None), BLOCKS2, {"synced": []})
        self.assertEqual(ad.api.calls, [("pane.zoom", {"pane_id": "w1:p2", "mode": "off"})])

    def test_window_order_follows_tab_numbers(self):
        ad = synced_adapter()
        els = {"a": herdr_rex.Eligible(pane(key="a", tab="w1:t1"), "t", "s"),
               "b": herdr_rex.Eligible(pane(key="b", pane_id="w1:p2", tab="w1:t2"), "t", "s")}
        s = {"windows": {"WA": "", "WB": ""}, "order": ["WB", "WA"],
             "blocks": {"b1": ("hm:a", "WA"), "b2": ("hm:b", "WB")}}
        tabs = {"w1:t1": {"number": 1}, "w1:t2": {"number": 2}}
        self.assertEqual(ad.window_order("S", s, els, tabs), ["WA", "WB"])
        ad.sync_window_order("S", s, els, tabs, {"synced": []})
        self.assertEqual(ad.rex.calls, [("session.move_window", {"session_id": "S", "window_id": "WA", "before_window_id": "WB"})])


class FocusTests(unittest.TestCase):
    def view(self, active, focused):
        blocks = [{"block_id": "b1", "label": "hm:K1"}, {"block_id": "b2", "label": "hm:K2·passive"}, {"block_id": "bz", "label": "mine"}]
        return {"active_window_id": active, "windows": [{"window_id": "W", "focused_block_id": focused, "layers": [{"blocks": blocks}]}]}

    def setUp(self):
        self.ad = synced_adapter()
        self.ad.owned_ids = {"S"}
        self.ad.api.panes = [{"pane_key": "K1", "pane_id": "w1:p1", "workspace_id": "w1", "agent_status": "idle"},
                             {"pane_key": "K2", "pane_id": "w1:p2", "workspace_id": "w1", "agent_status": "done"}]

    def marked(self):
        return [m for m, _ in self.ad.api.calls if m == "pane.mark_seen"]

    def test_focus_on_a_done_pane_marks_its_workspace_seen(self):
        self.ad.st.focus["S"] = ("W", "b1")
        self.ad.rex.views["S"] = self.view("W", "b2")
        self.assertEqual(self.ad.check_focus("S"), "w1:p2")
        self.assertIn(("pane.mark_seen", {"workspace_id": "w1"}), self.ad.api.calls)

    def test_focus_on_a_pane_that_is_not_done_marks_nothing(self):
        self.ad.st.focus["S"] = ("W", "b2")
        self.ad.rex.views["S"] = self.view("W", "b1")
        self.assertIsNone(self.ad.check_focus("S"))
        self.assertEqual(self.marked(), [])

    def test_no_move_no_mark(self):
        self.ad.st.focus["S"] = ("W", "b2")
        self.ad.rex.views["S"] = self.view("W", "b2")
        self.assertIsNone(self.ad.check_focus("S"))
        self.assertEqual(self.marked(), [])

    def test_the_first_look_only_records_focus(self):
        self.ad.rex.views["S"] = self.view("W", "b2")
        self.assertIsNone(self.ad.check_focus("S"))
        self.assertEqual(self.ad.st.focus["S"], ("W", "b2"))
        self.assertEqual(self.marked(), [])

    def test_focus_in_a_block_that_is_not_ours_marks_nothing(self):
        self.ad.st.focus["S"] = ("W", "b1")
        self.ad.rex.views["S"] = self.view("W", "bz")
        self.assertIsNone(self.ad.check_focus("S"))
        self.assertEqual(self.marked(), [])

    def test_focus_that_moved_because_its_block_closed_is_not_a_person(self):
        self.ad.st.focus["S"] = ("W", "gone")
        self.ad.rex.views["S"] = self.view("W", "b2")
        self.assertIsNone(self.ad.check_focus("S"))
        self.assertEqual(self.marked(), [])

    def test_sessions_the_adapter_does_not_own_are_never_read(self):
        self.ad.owned_ids = set()
        self.assertIsNone(self.ad.check_focus("S"))
        self.assertEqual(self.ad.api.calls, [])

    def test_only_view_changes_name_a_session_to_check(self):
        ev = {"type": "session_event", "payload": {"session_id": "S", "event": {"type": "session_view_changed"}}}
        self.assertEqual(herdr_rex.rex_event_session(ev), "S")
        ev["payload"]["event"]["type"] = "client_connected"
        self.assertIsNone(herdr_rex.rex_event_session(ev))


class SignatureTests(unittest.TestCase):
    def snap(self, zoomed=False, focused="w1:p1", cause=None):
        return {"panes": [{"pane_key": "K", "pane_id": "w1:p1", "core_waiting": bool(cause), "core_waiting_cause": cause}],
                "workspaces": [], "tabs": [{"tab_id": "w1:t1", "number": 1}],
                "layouts": [{"tab_id": "w1:t1", "panes": [], "splits": [], "zoomed": zoomed, "focused_pane_id": focused}]}

    def test_zoom_and_waiting_cause_change_the_signature(self):
        sig = herdr_rex.Adapter.signature
        self.assertNotEqual(sig(self.snap()), sig(self.snap(zoomed=True)))
        self.assertNotEqual(sig(self.snap()), sig(self.snap(cause="unreachable")))

    def test_focus_without_zoom_does_not(self):
        sig = herdr_rex.Adapter.signature
        self.assertEqual(sig(self.snap(focused="w1:p1")), sig(self.snap(focused="w1:p2")))


if __name__ == "__main__":
    unittest.main()


class OwnershipTests(unittest.TestCase):
    """Two adapters on one Rex server must not touch each other's sessions or blocks."""

    def adapter(self, session, keys, rex_sessions):
        ad = herdr_rex.Adapter(make_cfg(herdr_session=session))
        ad._all_keys = set(keys)
        ad.rex = mock.Mock()
        ad.rex.sessions.return_value = [{"session_id": sid, "label": "hm·h·x"} for sid in rex_sessions]
        ad.rex.view.side_effect = lambda sid: {
            "label": "hm·h·x", "active_window_id": "w", "windows": [{"window_id": "w", "label": "t", "layers": [
                {"blocks": [{"block_id": b, "label": l} for b, l in rex_sessions[sid]]}]}]}
        return ad

    SESSIONS = {
        "sA": [("a1", "hm:KA·i:alpha"), ("sh", "plain shell")],
        "sB": [("b1", "hm:KB·i:beta")],
        "sL": [("l1", "hm:KA2"), ("l2", "hm:KX")],  # legacy, untagged
    }

    def test_an_adapter_reads_only_its_own_instance(self):
        st = self.adapter("alpha", {"KA", "KA2"}, self.SESSIONS).read_rex()
        self.assertEqual(set(st), {"sA", "sL"})
        self.assertEqual(st["sA"]["block_keys"], {"a1": "KA"})

    def test_a_foreign_hm_block_in_a_session_is_not_parsed_but_keeps_the_session_non_empty(self):
        st = self.adapter("alpha", {"KA2"}, self.SESSIONS).read_rex()
        self.assertEqual(st["sL"]["block_keys"], {"l1": "KA2"})
        self.assertIsNone(herdr_rex.own_key(st["sL"]["blocks"]["l2"][0]))
        self.assertTrue(st["sL"]["blocks"])

    def test_plain_blocks_are_never_parsed(self):
        st = self.adapter("alpha", {"KA"}, self.SESSIONS).read_rex()
        self.assertIsNone(herdr_rex.own_key(st["sA"]["blocks"]["sh"][0]))
        self.assertIn("sh", st["sA"]["blocks"])

    def test_the_other_adapter_sees_the_other_session_only(self):
        st = self.adapter("beta", {"KB"}, self.SESSIONS).read_rex()
        self.assertEqual(set(st), {"sB"})

    def test_a_session_this_adapter_saw_stays_owned_when_its_blocks_are_gone(self):
        ad = self.adapter("alpha", {"KA"}, {"sA": [("a1", "hm:KA·i:alpha")]})
        ad.read_rex()
        ad.rex.view.side_effect = lambda sid: {"label": "x", "active_window_id": "w", "windows": [{"window_id": "w", "layers": [{"blocks": []}]}]}
        self.assertEqual(set(ad.read_rex()), {"sA"})
        other = self.adapter("beta", {"KB"}, {"sA": []})
        other.rex.view.side_effect = ad.rex.view.side_effect
        self.assertEqual(other.read_rex(), {})

    def test_new_labels_carry_the_instance(self):
        self.assertEqual(herdr_rex.own_key(herdr_rex.make_label("K", inst="alpha", passive=True)),
                         ("K", {"passive": True, "inst": "alpha"}))
        self.assertEqual(make_cfg(herdr_session=None).instance, "default")

    def test_scoping_out_a_workspace_destroys_only_this_instances_session(self):
        ws = WorkspaceScopeTests()
        actions, _opened, calls = ws._reconcile(("alpha",))
        self.assertEqual({c.args[1]["session_id"] for c in calls if c.args[0] == "session.destroy"}, {"s2"})
