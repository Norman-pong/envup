from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[5]
SKILLS = ROOT / ".agents/skills"
SCRIPTS = SKILLS / "release/scripts"


class WorkflowAssetTests(unittest.TestCase):
    def test_release_examples_are_valid_bash(self):
        text = (SCRIPTS.parent / "SKILL.md").read_text(encoding="utf-8")
        for block in re.findall(r"```bash\n(.*?)```", text, re.DOTALL):
            with self.subTest(first_line=block.splitlines()[0]):
                self.assertNotRegex(block, r"<[a-z-]+>")
                subprocess.run(
                    ["bash", "--noprofile", "--norc", "-n"],
                    input=block,
                    text=True,
                    check=True,
                    env={},
                    timeout=10,
                )

    def run_release_example(self, marker, failing_command):
        text = (SCRIPTS.parent / "SKILL.md").read_text(encoding="utf-8")
        (example,) = [
            block
            for block in re.findall(r"```bash\n(.*?)```", text, re.DOTALL)
            if marker in block
        ]
        with tempfile.TemporaryDirectory() as directory:
            for name in ("tee", "mktemp"):
                Path(directory, name).symlink_to(shutil.which(name))
            return subprocess.run(
                [
                    shutil.which("bash"),
                    "--noprofile",
                    "--norc",
                    "-c",
                    """
                    cargo() { echo "cargo:$1"; [[ "$1" != "$FAIL" ]]; }
                    git() { echo "git:$1"; }
                    python3() { echo recorded; }
                    release_dir=$PWD
                    """
                    + example,
                ],
                cwd=directory,
                env={"PATH": directory, "TMPDIR": directory, "FAIL": failing_command},
                text=True,
                capture_output=True,
                timeout=10,
            )

    def test_local_gate_preserves_failed_test_status_through_tee(self):
        success = self.run_release_example("cargo fmt --check", "")
        self.assertEqual(success.returncode, 0, success.stderr)
        self.assertIn("git:diff", success.stdout)
        failure = self.run_release_example("cargo fmt --check", "test")
        self.assertIn("cargo:test", failure.stdout)
        self.assertNotEqual(failure.returncode, 0)
        self.assertNotIn("cargo:package", failure.stdout)

    def test_publish_failure_does_not_record_success(self):
        success = self.run_release_example("crates-publish.log", "")
        self.assertEqual(success.returncode, 0, success.stderr)
        self.assertIn("recorded", success.stdout)
        failure = self.run_release_example("crates-publish.log", "publish")
        self.assertIn("cargo:publish", failure.stdout)
        self.assertNotIn("recorded", failure.stdout)
        self.assertNotEqual(failure.returncode, 0)

    def test_internal_skills_stay_outside_public_discovery(self):
        public = list((ROOT / "skills").glob("*/SKILL.md"))
        self.assertEqual([path.parent.name for path in public], ["envup"])
        for name in ("development", "release"):
            with self.subTest(skill=name):
                text = (SKILLS / name / "SKILL.md").read_text(encoding="utf-8")
                header = text.split("---\n", 2)[1]
                self.assertIn(f"name: {name}\n", header)
                self.assertRegex(header, r"(?m)^description: \S")
                self.assertIn('metadata:\n  internal: "true"\n', header)

    def test_guides_reference_the_project_skills_and_release_tool(self):
        development = (SKILLS / "development/SKILL.md").read_text(encoding="utf-8")
        release = (SKILLS / "release/SKILL.md").read_text(encoding="utf-8")
        self.assertIn(".agents/skills/release/SKILL.md", development)
        tool = (SCRIPTS / "release.py").relative_to(ROOT).as_posix()
        self.assertIn(f"python3 {tool} preflight", development)
        self.assertIn(f'release_tool="$PWD/{tool}"', release)

    def test_windows_regression_binds_artifact_and_isolation(self):
        text = (SCRIPTS / "windows-regression.ps1").read_text(encoding="utf-8")
        for marker in (
            "artifact hash mismatch",
            "artifact must be inside the regression directory",
            "$env:ENVUP_CONFIG_DIR",
            "$ownsProbes = $false",
            "$ownsProbes = $true",
            "default envup config exists before isolated regression",
            "source_sha",
            "artifact_sha256",
            "cleanup_ok = $false",
        ):
            self.assertIn(marker, text)

    def test_windows_regression_does_not_restore_rejected_probe_layer(self):
        text = (SCRIPTS / "windows-regression.ps1").read_text(encoding="utf-8")
        self.assertNotIn("ProcessStartInfo", text)
        self.assertNotIn("GetEnvironmentVariableW", text)
        self.assertNotIn("SetLastError", text)
        self.assertIn("temporary_cmd_forwarder", text)

    def test_windows_cleanup_requires_safe_root_and_explicit_ownership(self):
        text = (SCRIPTS / "windows-cleanup.ps1").read_text(encoding="utf-8")
        self.assertIn("^envup-release-[A-Za-z0-9._-]+$", text)
        self.assertIn("if ($OwnsProbes)", text)
        self.assertIn("successful regression requires probe ownership", text)
        self.assertIn("REMOTE_CLEANUP_OK", text)

    def test_ci_validates_workflow_assets_without_executing_regression(self):
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        scripts = SCRIPTS.relative_to(ROOT).as_posix()
        self.assertIn(f"python3 -m unittest discover -s {scripts}/tests", text)
        self.assertIn(f"{scripts}/release.py preflight --tool git --tool gh", text)
        for script in ("windows-regression.ps1", "windows-cleanup.ps1"):
            self.assertIn(f"'{scripts}/{script}'", text)
        self.assertIn("Language.Parser]::ParseFile", text)
        self.assertIn("NO_COLOR=1", text)
        self.assertNotIn("windows-regression.ps1 -Artifact", text)


if __name__ == "__main__":
    unittest.main()
