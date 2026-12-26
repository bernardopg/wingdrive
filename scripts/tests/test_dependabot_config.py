"""Check the Dependabot ignore rules against the versions the workspace declares."""

import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def majors_by_dependency():
    """Map each dependency of the Bun workspace to the majors its manifests ask for."""
    manifests = [ROOT / "package.json"]
    for pattern in json.loads(manifests[0].read_text())["workspaces"]:
        manifests += ROOT.glob(f"{pattern}/package.json")
    majors = {}
    for manifest in manifests:
        package = json.loads(manifest.read_text())
        for section in ("dependencies", "devDependencies", "optionalDependencies"):
            for name, version in package.get(section, {}).items():
                if not version.startswith("workspace:") and (major := re.search(r"\d+", version)):
                    majors.setdefault(name, set()).add(major.group())
    return majors


def ignored_whole(config):
    """Return the names the root Bun entry ignores with no `versions` or `update-types` filter."""
    entries = re.split(r"^  - (?=package-ecosystem:)", config, flags=re.M)
    root = [e for e in entries if e.startswith("package-ecosystem: bun\n    directory: /\n")]
    if len(root) != 1:
        raise ValueError("expected one Bun entry for the root directory")
    rules = root[0].split("\n    ignore:\n")[1]
    rules = re.sub(r"^\s*#.*\n", "", rules, flags=re.M)
    rule = r'^      - dependency-name: "?([^"\n]+)"?\n(?!        \S)'
    return set(re.findall(rule, rules + "\n", flags=re.M))


class DependabotConfigTests(unittest.TestCase):
    def test_a_dependency_held_at_two_majors_is_ignored_whole(self):
        # Dependabot writes one version of a dependency to every manifest of a workspace, so any
        # update of these moves some manifest to a major it cannot use.
        split = {name for name, majors in majors_by_dependency().items() if len(majors) > 1}
        self.assertIn("typescript", split)
        config = (ROOT / ".github/dependabot.yml").read_text()
        self.assertEqual(split - ignored_whole(config), set())

    def test_a_filtered_rule_does_not_count_as_whole(self):
        config = (
            "updates:\n  - package-ecosystem: bun\n    directory: /\n    ignore:\n"
            "      # reason\n      - dependency-name: whole\n"
            "      - dependency-name: \"@scope/majors\"\n"
            "        update-types: [version-update:semver-major]\n"
            "      # reason\n      - dependency-name: last\n\n"
            "  - package-ecosystem: bun\n    directories:\n      - /website\n    ignore:\n"
            "      - dependency-name: other\n"
        )
        self.assertEqual(ignored_whole(config), {"whole", "last"})


if __name__ == "__main__":
    unittest.main()
