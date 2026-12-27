import hashlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import agent_detection_manifest_check as check


def manifest(agent_id: str, version: str, contains: str = "ready") -> str:
    return f'''id = "{agent_id}"
version = "{version}"
min_engine_version = 1
updated_at = "2026-06-10T00:00:00Z"

[[rules]]
id = "idle"
state = "idle"
contains = ["{contains}"]
'''


def catalog(agent_id: str = "codex", path: str = "codex.toml") -> str:
    return f'''schema_version = 1

[[agents]]
id = "{agent_id}"
path = "{path}"
'''


STAGED_BUNDLED_MANIFEST = manifest("codex", "2026.06.10.2").replace(
    "min_engine_version = 1", "min_engine_version = 2"
)
STAGED_PUBLISHED_MANIFEST = manifest("codex", "2026.06.10.1")
STAGED_TEST_EXCEPTION = {
    "codex": (
        "2026.06.10.2",
        "2026.06.10.1",
        hashlib.sha256(STAGED_PUBLISHED_MANIFEST.encode()).hexdigest(),
    ),
}


def staged_manifest_dirs(root: Path) -> tuple[Path, Path]:
    bundled = root / "bundled"
    published = root / "published"
    bundled.mkdir()
    published.mkdir()
    (bundled / "codex.toml").write_text(STAGED_BUNDLED_MANIFEST, encoding="utf-8", newline="\n")
    (published / "codex.toml").write_text(STAGED_PUBLISHED_MANIFEST, encoding="utf-8", newline="\n")
    (published / "index.toml").write_text(catalog())
    return bundled, published


UNPUBLISHED_TEST_MANIFEST = manifest("testagent", "2026.06.10.1")
UNPUBLISHED_TEST_EXCEPTION = {
    "testagent": (
        "2026.06.10.1",
        hashlib.sha256(UNPUBLISHED_TEST_MANIFEST.encode()).hexdigest(),
    ),
}


def unpublished_manifest_dirs(root: Path) -> tuple[Path, Path]:
    bundled = root / "bundled"
    published = root / "published"
    bundled.mkdir()
    published.mkdir()
    (bundled / "testagent.toml").write_text(UNPUBLISHED_TEST_MANIFEST, encoding="utf-8", newline="\n")
    (published / "index.toml").write_text("schema_version = 1\nagents = []\n")
    return bundled, published


class AgentDetectionManifestCheckTests(unittest.TestCase):
    def test_validates_bundled_and_matching_published_catalog(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundled = root / "bundled"
            website = root / "website"
            bundled.mkdir()
            website.mkdir()
            content = manifest("codex", "2026.06.10.1")
            (bundled / "codex.toml").write_text(content)
            (website / "codex.toml").write_text(content)
            (website / "index.toml").write_text(catalog())

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=1)
            check.validate_catalog(website, bundled_manifests, engine_version=1)

    def test_a_fork_owned_bundled_manifest_is_not_compared_with_the_published_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundled = root / "bundled"
            website = root / "website"
            bundled.mkdir()
            website.mkdir()
            fork_owned = manifest("codex", "2026.06.10.2").replace(
                'updated_at = "2026-06-10T00:00:00Z"\n',
                'updated_at = "2026-06-10T00:00:00Z"\nfork = true\n',
            )
            (bundled / "codex.toml").write_text(fork_owned)
            (website / "codex.toml").write_text(manifest("codex", "2026.06.10.1"))
            (website / "index.toml").write_text(catalog())

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=1)
            check.validate_catalog(website, bundled_manifests, engine_version=1)

    def test_rejects_a_non_boolean_fork_field(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "codex.toml"
            path.write_text(
                manifest("codex", "2026.06.10.1").replace(
                    'updated_at = "2026-06-10T00:00:00Z"\n',
                    'updated_at = "2026-06-10T00:00:00Z"\nfork = "yes"\n',
                )
            )
            with self.assertRaisesRegex(check.CheckError, "fork must be a boolean"):
                check.validate_manifest(path, engine_version=1)

    def test_answer_anchor_is_fork_only_and_checked(self):
        anchor = (
            "\n[answer_anchor]\nprompt_line_regex = ['^> ']\n"
            "answer_line_regex = ['^\\\\* ']\npinned_top_rows = 1\nbottom = \"ctrl_end\"\n"
        )
        fork = 'updated_at = "2026-06-10T00:00:00Z"\nfork = true\n'
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "codex.toml"
            base = manifest("codex", "2026.06.10.1")
            path.write_text(base + anchor)
            with self.assertRaisesRegex(check.CheckError, "fork-owned"):
                check.validate_manifest(path, engine_version=1)
            forked = base.replace('updated_at = "2026-06-10T00:00:00Z"\n', fork)
            path.write_text(forked + anchor)
            check.validate_manifest(path, engine_version=1)
            path.write_text(forked + anchor.replace('"ctrl_end"', '"home"'))
            with self.assertRaisesRegex(check.CheckError, "bottom"):
                check.validate_manifest(path, engine_version=1)
            path.write_text(forked + anchor + "scrolled_line_regex = ['more below$']\n")
            check.validate_manifest(path, engine_version=1)
            path.write_text(forked + anchor + "scrolled_line_regex = [1]\n")
            with self.assertRaisesRegex(check.CheckError, "scrolled_line_regex"):
                check.validate_manifest(path, engine_version=1)
            path.write_text(forked + anchor + "extra = 1\n")
            with self.assertRaisesRegex(check.CheckError, "unknown field"):
                check.validate_manifest(path, engine_version=1)

    def test_answer_anchor_has_the_engines_bounds_and_trims_the_region(self):
        fork = 'updated_at = "2026-06-10T00:00:00Z"\nfork = true\n'
        base = manifest("codex", "2026.06.10.1").replace(
            'updated_at = "2026-06-10T00:00:00Z"\n', fork
        )

        def anchor(prompt: str, region: str = "above_prompt_box") -> str:
            return (
                f'\n[answer_anchor]\nregion = "{region}"\nprompt_line_regex = {prompt}\n'
                "answer_line_regex = ['^x']\n"
            )

        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "codex.toml"
            path.write_text(base + anchor(str(["a"] * 8)))
            check.validate_manifest(path, engine_version=1)
            path.write_text(base + anchor(str(["a"] * 9)))
            with self.assertRaisesRegex(check.CheckError, "max is 8"):
                check.validate_manifest(path, engine_version=1)
            path.write_text(base + anchor(str(["a" * 513])))
            with self.assertRaisesRegex(check.CheckError, "max length 512"):
                check.validate_manifest(path, engine_version=1)
            path.write_text(base + anchor(str(["a" * 512])))
            check.validate_manifest(path, engine_version=1)
            path.write_text(base + anchor("['a']", " whole_recent"))
            check.validate_manifest(path, engine_version=1)

    def test_blocked_reason_must_name_a_known_reason_on_a_blocked_rule(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "codex.toml"
            blocked = manifest("codex", "2026.06.10.1").replace(
                'state = "idle"', 'state = "blocked"\nblocked_reason = "question"'
            )
            path.write_text(blocked)
            check.validate_manifest(path, engine_version=1)
            path.write_text(blocked.replace('"question"', '"later"'))
            with self.assertRaisesRegex(check.CheckError, "invalid blocked_reason"):
                check.validate_manifest(path, engine_version=1)
            path.write_text(
                manifest("codex", "2026.06.10.1").replace(
                    'state = "idle"', 'state = "idle"\nblocked_reason = "form"'
                )
            )
            with self.assertRaisesRegex(check.CheckError, "requires state blocked"):
                check.validate_manifest(path, engine_version=1)

    def test_rejects_published_version_lower_than_bundled(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundled = root / "bundled"
            website = root / "website"
            bundled.mkdir()
            website.mkdir()
            (bundled / "codex.toml").write_text(manifest("codex", "2026.06.10.2"))
            (website / "codex.toml").write_text(manifest("codex", "2026.06.10.1"))
            (website / "index.toml").write_text(catalog())

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=1)
            with self.assertRaisesRegex(check.CheckError, "lower than bundled"):
                check.validate_catalog(website, bundled_manifests, engine_version=1)

    @patch.dict(check.STAGED_PUBLISHED_MANIFESTS, STAGED_TEST_EXCEPTION, clear=True)
    def test_allows_explicitly_staged_published_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled, website = staged_manifest_dirs(Path(tmp))

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=2)
            check.validate_catalog(website, bundled_manifests, engine_version=2)

    @patch.dict(check.STAGED_PUBLISHED_MANIFESTS, STAGED_TEST_EXCEPTION, clear=True)
    def test_rejects_mutated_staged_published_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled, website = staged_manifest_dirs(Path(tmp))
            with (website / "codex.toml").open("a") as manifest_file:
                manifest_file.write("\n# unexpected mutation\n")

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=2)
            with self.assertRaisesRegex(check.CheckError, "lower than bundled"):
                check.validate_catalog(website, bundled_manifests, engine_version=2)

    def test_rejects_unlisted_published_manifest_lag_for_new_engine(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundled = root / "bundled"
            website = root / "website"
            bundled.mkdir()
            website.mkdir()
            bundled_content = manifest("codex", "2026.06.10.2").replace(
                "min_engine_version = 1", "min_engine_version = 2"
            )
            (bundled / "codex.toml").write_text(bundled_content)
            (website / "codex.toml").write_text(manifest("codex", "2026.06.10.1"))
            (website / "index.toml").write_text(catalog())

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=2)
            with self.assertRaisesRegex(check.CheckError, "lower than bundled"):
                check.validate_catalog(website, bundled_manifests, engine_version=2)

    def test_rejects_same_version_content_drift(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundled = root / "bundled"
            website = root / "website"
            bundled.mkdir()
            website.mkdir()
            (bundled / "codex.toml").write_text(manifest("codex", "2026.06.10.1", "ready"))
            (website / "codex.toml").write_text(manifest("codex", "2026.06.10.1", "changed"))
            (website / "index.toml").write_text(catalog())

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=1)
            with self.assertRaisesRegex(check.CheckError, "same version"):
                check.validate_catalog(website, bundled_manifests, engine_version=1)

    @patch.dict(check.UNPUBLISHED_BUNDLED_MANIFESTS, UNPUBLISHED_TEST_EXCEPTION, clear=True)
    def test_allows_exact_unpublished_bundled_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled, published = unpublished_manifest_dirs(Path(tmp))
            bundled_manifests = check.load_manifest_dir(bundled, engine_version=3)
            check.validate_catalog(
                published,
                bundled_manifests,
                engine_version=3,
                allow_unpublished=True,
            )

    @patch.dict(check.UNPUBLISHED_BUNDLED_MANIFESTS, UNPUBLISHED_TEST_EXCEPTION, clear=True)
    def test_release_gate_rejects_exact_unpublished_bundled_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled, published = unpublished_manifest_dirs(Path(tmp))
            bundled_manifests = check.load_manifest_dir(bundled, engine_version=3)
            with self.assertRaisesRegex(check.CheckError, "missing bundled agent"):
                check.validate_catalog(published, bundled_manifests, engine_version=3)

    @patch.dict(check.UNPUBLISHED_BUNDLED_MANIFESTS, UNPUBLISHED_TEST_EXCEPTION, clear=True)
    def test_rejects_mutated_unpublished_bundled_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled, published = unpublished_manifest_dirs(Path(tmp))
            with (bundled / "testagent.toml").open("a") as manifest_file:
                manifest_file.write("\n# unexpected mutation\n")
            bundled_manifests = check.load_manifest_dir(bundled, engine_version=3)
            with self.assertRaisesRegex(check.CheckError, "missing bundled agent"):
                check.validate_catalog(
                    published,
                    bundled_manifests,
                    engine_version=3,
                    allow_unpublished=True,
                )

    def test_rejects_unknown_catalog_agent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundled = root / "bundled"
            website = root / "website"
            bundled.mkdir()
            website.mkdir()
            (bundled / "codex.toml").write_text(manifest("codex", "2026.06.10.1"))
            (website / "newagent.toml").write_text(manifest("newagent", "2026.06.10.1"))
            (website / "index.toml").write_text(catalog("newagent", "newagent.toml"))

            bundled_manifests = check.load_manifest_dir(bundled, engine_version=1)
            with self.assertRaisesRegex(check.CheckError, "unknown agent"):
                check.validate_catalog(website, bundled_manifests, engine_version=1)

    def test_rejects_manifest_requiring_newer_engine(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled = Path(tmp) / "bundled"
            bundled.mkdir()
            (bundled / "codex.toml").write_text(
                manifest("codex", "2026.06.10.1").replace(
                    "min_engine_version = 1", "min_engine_version = 2"
                )
            )

            with self.assertRaisesRegex(check.CheckError, "exceeds engine"):
                check.load_manifest_dir(bundled, engine_version=1)

    def test_rejects_top_non_empty_lines_below_engine_three(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled = Path(tmp) / "bundled"
            bundled.mkdir()
            content = manifest("codex", "2026.06.10.1").replace(
                'contains = ["ready"]',
                'region = "top_non_empty_lines(1)"\ncontains = ["ready"]',
            )
            (bundled / "codex.toml").write_text(content)

            with self.assertRaisesRegex(check.CheckError, "requires min_engine_version 3"):
                check.load_manifest_dir(bundled, engine_version=3)

    def test_rejects_osc_status_below_engine_five(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled = Path(tmp) / "bundled"
            bundled.mkdir()
            content = manifest("codex", "2026.06.10.1").replace(
                'contains = ["ready"]',
                'region = "osc_status"\ncontains = ["ready"]',
            )
            (bundled / "codex.toml").write_text(content)

            with self.assertRaisesRegex(check.CheckError, "requires min_engine_version 5"):
                check.load_manifest_dir(bundled, engine_version=5)

    def test_rejects_a_gate_region_below_engine_six(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundled = Path(tmp) / "bundled"
            bundled.mkdir()
            gate = 'contains = ["ready"]\nnot = [{ region = "%s", contains = ["off"] }]'
            content = manifest("codex", "2026.06.10.1")
            path = bundled / "codex.toml"
            path.write_text(content.replace('contains = ["ready"]', gate % "osc_progress"))
            with self.assertRaisesRegex(check.CheckError, "requires min_engine_version 6"):
                check.load_manifest_dir(bundled, engine_version=6)

            content = content.replace("min_engine_version = 1", "min_engine_version = 6")
            path.write_text(content.replace('contains = ["ready"]', gate % "osc_progress"))
            check.load_manifest_dir(bundled, engine_version=6)
            path.write_text(content.replace('contains = ["ready"]', gate % "nowhere"))
            with self.assertRaisesRegex(check.CheckError, "invalid region"):
                check.load_manifest_dir(bundled, engine_version=6)

    def test_top_non_empty_lines_requires_canonical_positive_bounded_count(self):
        base_rule = {
            "id": "test",
            "state": "working",
            "contains": ["ready"],
        }
        name = "top_non_empty_lines"
        for count in ("1", str(check.MAX_TOP_REGION_LINE_COUNT)):
            rule = {**base_rule, "region": f"{name}({count})"}
            check.validate_rule(Path("test.toml"), 0, rule, {"gates": 0, "matchers": 0})
        for count in (
            "0",
            "01",
            "+1",
            str(check.MAX_TOP_REGION_LINE_COUNT + 1),
            "9" * 40,
        ):
            rule = {**base_rule, "region": f"{name}({count})"}
            with self.subTest(region=rule["region"]):
                with self.assertRaisesRegex(check.CheckError, "invalid region"):
                    check.validate_rule(
                        Path("test.toml"), 0, rule, {"gates": 0, "matchers": 0}
                    )


if __name__ == "__main__":
    unittest.main()
