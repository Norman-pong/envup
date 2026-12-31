import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

MODULE_PATH = Path(__file__).resolve().parents[1] / "release.py"
SPEC = importlib.util.spec_from_file_location("envup_release", MODULE_PATH)
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)

SOURCE = "a" * 40
OTHER_SOURCE = "b" * 40
ARTIFACT = "c" * 64
VERSION = "0.6.0"


class ReleaseStateTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.repo = self.root / "repo"
        self.repo.mkdir()
        self.state_path = self.root / "state.json"
        self.log = self.root / "local.log"
        self.log.write_text("passed\n", encoding="utf-8")
        self.head = SOURCE
        self.git_patch = mock.patch.object(release, "git", side_effect=self.fake_git)
        self.git_patch.start()
        self.addCleanup(self.git_patch.stop)

    def fake_git(self, repo, *args):
        if args[0] == "rev-parse":
            return self.head
        if args[0] == "status":
            return ""
        raise AssertionError(args)

    def state(self):
        return release.new_state(VERSION, SOURCE)

    def apply(self, state, stage, outcome="passed"):
        log = self.root / f"{stage}.log"
        if not log.exists():
            log.write_text(f"{stage}: {outcome}\n", encoding="utf-8")
        release.apply_record(self.repo, state, stage, outcome, log)

    def advance_to_ci(self, state):
        self.apply(state, "local")
        ci_path = self.root / "ci.json"
        release.write_json(
            ci_path, release.normalized_ci(state, self.ci_payload(), "42")
        )
        release.apply_record(self.repo, state, "ci", "passed", ci_path)
        state["ci_run_id"] = "42"

    def platform_result(self, platform, gaps=None):
        result = {
            "schema": 1,
            "platform": platform,
            "version": VERSION,
            "source_sha": SOURCE,
            "artifact_sha256": ARTIFACT,
            "regression_ok": True,
            "cleanup_ok": True,
            "coverage": [
                "regression",
                "cleanup",
                "native_credentials",
                "secret_exec",
                "credential_cleanup",
            ],
            "gaps": gaps or [],
        }
        if platform == "windows":
            result["process_adapter"] = "temporary_cmd_forwarder"
        return result

    def record_platform(self, state, platform, gaps=None):
        result = self.platform_result(platform, gaps)
        path = self.root / f"{platform}.json"
        release.write_json(path, result)
        validated = release.validate_platform_result(state, platform, result)
        release.apply_record(self.repo, state, platform, "passed", path)
        state["stages"][platform]["gaps"] = validated
        state["artifacts"][platform] = ARTIFACT
        release.refresh_gaps(state)

    def complete_state(self):
        state = self.state()
        self.advance_to_ci(state)
        for platform in release.PLATFORMS:
            state["artifacts"][platform] = ARTIFACT
            self.record_platform(state, platform)
        for stage in ("crates", "crates_verify", "tap", "tap_verify", "documented"):
            self.apply(state, stage)
        return state

    def ci_payload(self):
        names = [
            "skill",
            "test (macos-26, envup-macos-aarch64)",
            "test (ubuntu-22.04, envup-linux-x86_64)",
            "test (windows-latest, envup-windows-x86_64)",
        ]
        return {
            "databaseId": 42,
            "status": "completed",
            "conclusion": "success",
            "headSha": SOURCE,
            "url": "https://example.invalid/run/1",
            "jobs": [
                {"name": name, "status": "completed", "conclusion": "success"}
                for name in names
            ],
        }

    def test_new_state_has_ordered_pending_stages(self):
        state = self.state()
        release.validate_state(state)
        self.assertEqual(list(state["stages"]), list(release.STAGES))
        self.assertTrue(
            all(item["status"] == "pending" for item in state["stages"].values())
        )

    def test_invalid_version_is_rejected(self):
        with self.assertRaises(release.FlowError):
            release.new_state("0.6", SOURCE)

    def test_out_of_order_stage_is_rejected(self):
        with self.assertRaisesRegex(release.FlowError, "blocked by local"):
            self.apply(self.state(), "ci")

    def test_ci_requires_all_four_successful_jobs(self):
        state = self.state()
        result = release.normalized_ci(state, self.ci_payload(), "42")
        self.assertEqual(result["run_id"], "42")
        payload = self.ci_payload()
        payload["jobs"].pop()
        with self.assertRaisesRegex(release.FlowError, "three platform jobs"):
            release.normalized_ci(state, payload, "42")

    def test_ci_rejects_pending_job(self):
        payload = self.ci_payload()
        payload["jobs"][0]["status"] = "in_progress"
        payload["jobs"][0]["conclusion"] = None
        with self.assertRaisesRegex(release.FlowError, "unsuccessful job"):
            release.normalized_ci(self.state(), payload, "42")

    def test_ci_rejects_different_run_for_same_commit(self):
        with self.assertRaisesRegex(release.FlowError, "CI run ID"):
            release.normalized_ci(self.state(), self.ci_payload(), "43")

    def test_ci_rejects_other_source(self):
        payload = self.ci_payload()
        payload["headSha"] = OTHER_SOURCE
        with self.assertRaisesRegex(release.FlowError, "different source"):
            release.normalized_ci(self.state(), payload, "42")

    def test_platform_record_preserves_artifact_and_gaps(self):
        state = self.state()
        self.advance_to_ci(state)
        state["artifacts"]["windows"] = ARTIFACT
        self.record_platform(state, "windows", ["desktop_shellexecute_gui"])
        self.assertEqual(state["artifacts"]["windows"], ARTIFACT)
        self.assertEqual(state["gaps"], ["desktop_shellexecute_gui"])

    def test_platform_requires_cleanup(self):
        state = self.state()
        state["artifacts"]["linux"] = ARTIFACT
        result = self.platform_result("linux")
        result["cleanup_ok"] = False
        with self.assertRaisesRegex(release.FlowError, "cleanup"):
            release.validate_platform_result(state, "linux", result)

    def test_platform_rejects_wrong_artifact(self):
        state = self.state()
        state["artifacts"]["macos"] = ARTIFACT
        result = self.platform_result("macos")
        result["artifact_sha256"] = "d" * 64
        with self.assertRaisesRegex(release.FlowError, "artifact hash"):
            release.validate_platform_result(state, "macos", result)

    def test_platform_rejects_wrong_source(self):
        state = self.state()
        state["artifacts"]["linux"] = ARTIFACT
        result = self.platform_result("linux")
        result["source_sha"] = OTHER_SOURCE
        with self.assertRaisesRegex(release.FlowError, "source"):
            release.validate_platform_result(state, "linux", result)

    def test_windows_requires_explicit_process_adapter(self):
        state = self.state()
        state["artifacts"]["windows"] = ARTIFACT
        result = self.platform_result("windows")
        del result["process_adapter"]
        with self.assertRaisesRegex(release.FlowError, "process adapter"):
            release.validate_platform_result(state, "windows", result)

    def test_required_credential_evidence_cannot_be_missing_or_a_gap(self):
        state = self.state()
        for platform in release.PLATFORMS:
            state["artifacts"][platform] = ARTIFACT
            for item in ("native_credentials", "secret_exec", "credential_cleanup"):
                with self.subTest(platform=platform, item=item):
                    result = self.platform_result(platform)
                    result["coverage"].remove(item)
                    with self.assertRaisesRegex(release.FlowError, item):
                        release.validate_platform_result(state, platform, result)
                    result = self.platform_result(platform, [item])
                    with self.assertRaisesRegex(release.FlowError, item):
                        release.validate_platform_result(state, platform, result)

    def test_stable_release_needs_delivery_migration_and_recovery(self):
        state = release.new_state("1.0.0", SOURCE)
        for platform in release.PLATFORMS:
            state["artifacts"][platform] = ARTIFACT
            result = self.platform_result(platform)
            result["version"] = "1.0.0"
            with self.assertRaisesRegex(release.FlowError, "scoped_delivery"):
                release.validate_platform_result(state, platform, result)
            result["coverage"].extend([
                "actual_entry_points", "scoped_delivery", "audited_grants",
                "portable_migration", "encrypted_migration", "recovery",
            ])
            with self.assertRaisesRegex(release.FlowError, "session_sharing"):
                release.validate_platform_result(state, platform, result)
            result["coverage"].append("session_sharing")
            if platform == "macos":
                with self.assertRaisesRegex(release.FlowError, "launch_agent_restore"):
                    release.validate_platform_result(state, platform, result)
                result["coverage"].append("launch_agent_restore")
            self.assertEqual(release.validate_platform_result(state, platform, result), [])
            for item in result["coverage"][5:]:
                with self.subTest(platform=platform, item=item):
                    result["gaps"] = [item]
                    with self.assertRaisesRegex(release.FlowError, item):
                        release.validate_platform_result(state, platform, result)

    def test_stable_prepublication_needs_an_isolated_clipboard(self):
        state = release.new_state("1.0.0", SOURCE)
        self.advance_to_ci(state)
        for platform in release.PLATFORMS:
            state["artifacts"][platform] = ARTIFACT
            result = self.platform_result(platform)
            result["version"] = "1.0.0"
            result["coverage"].extend(sorted(release.STABLE_COVERAGE))
            if platform == "macos":
                result["coverage"].append("launch_agent_restore")
            path = self.root / f"{platform}.json"
            release.write_json(path, result)
            release.apply_record(self.repo, state, platform, "passed", path)
            state["stages"][platform]["gaps"] = []
        with self.assertRaisesRegex(release.FlowError, "isolated_clipboard"):
            release.check_state(self.repo, state, "crates")
        path = self.root / "linux.json"
        result = release.read_json(path)
        result["coverage"].append("isolated_clipboard")
        release.write_json(path, result)
        state["stages"]["linux"]["evidence"] = release.evidence(path)
        self.assertTrue(release.check_state(self.repo, state, "crates")["ok"])

    def test_published_050_evidence_still_valid_without_credentials(self):
        state = release.new_state("0.5.0", SOURCE)
        state["artifacts"]["windows"] = ARTIFACT
        result = self.platform_result("windows", ["desktop_shellexecute_gui"])
        result.update(version="0.5.0", coverage=["registry", "cleanup"])
        self.assertEqual(
            release.validate_platform_result(state, "windows", result), result["gaps"]
        )

    def test_public_skill_compatibility_and_private_examples(self):
        root = MODULE_PATH.parents[4]
        guide = root / "skills/envup/SKILL.md"
        original = guide.read_text(encoding="utf-8")
        current = release.package_version(root)
        release.validate_public_skill(current, original)
        legacy = "---\ncompatibility: Requires envup 0.5.0 or newer.\n---\nenvup status"
        release.validate_public_skill("0.5.0", legacy)
        with self.assertRaisesRegex(release.FlowError, "0.6.0"):
            release.validate_public_skill(VERSION, legacy)
        for example in (
            "envup secret set",
            "envup exec --secret",
            "envup exec --prompt",
            "envup exec --stdin-from",
        ):
            with self.subTest(example=example):
                with self.assertRaisesRegex(release.FlowError, example):
                    release.validate_public_skill(
                        current, original.replace(example, "")
                    )

    def test_stable_skill_rejects_old_minimum_and_missing_examples(self):
        guide = MODULE_PATH.parents[4] / "skills/envup/SKILL.md"
        public = guide.read_text(encoding="utf-8")
        with self.assertRaisesRegex(release.FlowError, "1.0.0"):
            release.validate_public_skill("1.0.0", public.replace("1.0.0", "0.7.0"))
        for command in ("exec --env", "audit", "secret export", "secret import"):
            with self.subTest(command=command):
                with self.assertRaisesRegex(release.FlowError, command):
                    release.validate_public_skill("1.0.0", public.replace(f"envup {command} ", ""))

    def test_source_drift_blocks_prepublication_record(self):
        state = self.state()
        self.apply(state, "local")
        self.head = OTHER_SOURCE
        with self.assertRaisesRegex(release.FlowError, "drifted"):
            self.apply(state, "ci")

    def test_post_crate_source_drift_allows_later_evidence(self):
        state = self.state()
        self.advance_to_ci(state)
        for platform in release.PLATFORMS:
            state["artifacts"][platform] = ARTIFACT
            self.record_platform(state, platform)
        self.apply(state, "crates")
        self.head = OTHER_SOURCE
        self.apply(state, "crates_verify")
        self.assertEqual(state["stages"]["crates_verify"]["status"], "passed")

    def test_recorded_crate_cannot_rewrite_earlier_stage(self):
        state = self.state()
        self.advance_to_ci(state)
        for platform in release.PLATFORMS:
            state["artifacts"][platform] = ARTIFACT
            self.record_platform(state, platform)
        self.apply(state, "crates")
        with self.assertRaisesRegex(release.FlowError, "cannot be rewritten"):
            self.apply(state, "ci", "failed")

    def test_tampered_evidence_is_detected(self):
        state = self.complete_state()
        self.log.write_text("changed\n", encoding="utf-8")
        with self.assertRaisesRegex(release.FlowError, "evidence changed"):
            release.check_state(self.repo, state, "complete")

    def test_complete_state_checks_all_stages(self):
        state = self.complete_state()
        result = release.check_state(self.repo, state, "complete")
        self.assertTrue(result["ok"])
        self.assertEqual(result["version"], VERSION)

    def test_check_revalidates_platform_binding_even_when_evidence_is_unchanged(self):
        state = self.complete_state()
        state["artifacts"]["linux"] = "e" * 64
        release.write_json(self.state_path, state)
        with self.assertRaisesRegex(release.FlowError, "artifact hash"):
            release.main(
                [
                    "--repo",
                    str(self.repo),
                    "check",
                    "--state",
                    str(self.state_path),
                    "--target",
                    "complete",
                ]
            )

    def test_check_rejects_ci_run_drift_after_artifact_registration(self):
        state = self.complete_state()
        state["ci_run_id"] = "43"
        with self.assertRaisesRegex(release.FlowError, "CI run"):
            release.check_state(self.repo, state, "tap")

    def test_check_rejects_omitted_platform_gap(self):
        state = self.complete_state()
        path = self.root / "windows.json"
        release.write_json(
            path, self.platform_result("windows", ["desktop_shellexecute_gui"])
        )
        state["stages"]["windows"]["evidence"] = release.evidence(path)
        state["stages"]["windows"]["gaps"] = ["desktop_shellexecute_gui"]
        release.refresh_gaps(state)
        self.assertEqual(
            release.check_state(self.repo, state, "complete")["gaps"],
            ["desktop_shellexecute_gui"],
        )
        state["gaps"] = []
        with self.assertRaisesRegex(release.FlowError, "gaps"):
            release.check_state(self.repo, state, "complete")

    def test_tap_cannot_use_local_gate_log_as_push_evidence(self):
        state = self.complete_state()
        with self.assertRaisesRegex(release.FlowError, "already owned by local"):
            release.apply_record(self.repo, state, "tap", "passed", self.log)

    def test_crates_check_only_allows_first_publication(self):
        state = self.state()
        self.advance_to_ci(state)
        for platform in release.PLATFORMS:
            state["artifacts"][platform] = ARTIFACT
            self.record_platform(state, platform)
        self.assertTrue(
            release.check_state(self.repo, state, "crates", clean=True)["ok"]
        )
        self.apply(state, "crates")
        with self.assertRaisesRegex(release.FlowError, "already published"):
            release.check_state(self.repo, state, "crates", clean=True)
        self.assertTrue(release.check_state(self.repo, state, "crates_verify")["ok"])

    def test_state_cannot_be_its_own_evidence(self):
        release.write_json(self.state_path, self.state())
        original = self.state_path.read_bytes()
        with self.assertRaisesRegex(release.FlowError, "release state"):
            release.main(
                [
                    "--repo",
                    str(self.repo),
                    "record",
                    "--state",
                    str(self.state_path),
                    "--stage",
                    "local",
                    "--evidence",
                    str(self.state_path),
                ]
            )
        self.assertEqual(self.state_path.read_bytes(), original)

    def test_summary_does_not_expose_evidence_paths(self):
        state = self.state()
        self.apply(state, "local")
        rendered = json.dumps(release.summary(state))
        self.assertNotIn(str(self.log), rendered)
        self.assertNotIn(self.log.name, rendered)

    def test_state_files_are_private(self):
        release.write_json(self.state_path, self.state())
        self.assertEqual(os.stat(self.state_path).st_mode & 0o777, 0o600)

    def test_recorded_evidence_is_private(self):
        state = self.state()
        self.apply(state, "local")
        self.assertEqual(os.stat(self.log).st_mode & 0o777, 0o600)

    def test_repository_internal_state_is_rejected(self):
        with self.assertRaisesRegex(release.FlowError, "outside the repository"):
            release.external_path(self.repo, self.repo / "state.json")

    def test_failed_stage_can_be_retried(self):
        state = self.state()
        self.apply(state, "local")
        self.apply(state, "ci", "failed")
        self.assertEqual(state["stages"]["ci"]["status"], "failed")
        self.apply(state, "ci")
        self.assertEqual(state["stages"]["ci"]["status"], "passed")

    def test_passed_stage_without_evidence_is_invalid(self):
        state = self.state()
        state["stages"]["local"]["status"] = "passed"
        with self.assertRaisesRegex(release.FlowError, "no evidence"):
            release.validate_state(state)

    def test_invalid_stage_entry_is_rejected(self):
        state = self.state()
        state["stages"]["local"] = "passed"
        with self.assertRaisesRegex(release.FlowError, "invalid stage status"):
            release.validate_state(state)

    def test_platform_rejects_non_string_coverage(self):
        state = self.state()
        state["artifacts"]["linux"] = ARTIFACT
        result = self.platform_result("linux")
        result["coverage"] = [42]
        with self.assertRaisesRegex(release.FlowError, "coverage"):
            release.validate_platform_result(state, "linux", result)

    def test_ci_evidence_cannot_overwrite_another_stage(self):
        state = self.state()
        self.apply(state, "local")
        with self.assertRaisesRegex(release.FlowError, "already owned by local"):
            release.assert_new_evidence_path(state, "ci", self.log)

    def test_later_target_checks_complete_dependency_chain(self):
        state = self.complete_state()
        state["stages"]["crates"]["status"] = "failed"
        with self.assertRaisesRegex(release.FlowError, "blocked by.*crates"):
            release.check_state(self.repo, state, "tap")

    def prepare_artifact(self):
        state = self.state()
        self.advance_to_ci(state)
        release.write_json(self.state_path, state)
        artifact = self.root / "envup.exe"
        artifact.write_bytes(b"ci-artifact")
        return artifact

    def download_artifact(self, command, cwd):
        self.assertEqual(cwd, self.repo.resolve())
        self.assertEqual(
            tuple(command[:-1]),
            ("gh", "run", "download", "42", "--name", "envup-windows-x86_64", "--dir"),
        )
        Path(command[-1], "envup.exe").write_bytes(b"ci-artifact")

    def record_artifact(self, artifact):
        with contextlib.redirect_stdout(io.StringIO()):
            release.main(
                [
                    "--repo",
                    str(self.repo),
                    "record-artifact",
                    "--state",
                    str(self.state_path),
                    "--platform",
                    "windows",
                    "--path",
                    str(artifact),
                ]
            )

    def test_unrelated_local_artifact_does_not_replace_verified_evidence(self):
        artifact = self.prepare_artifact()
        with mock.patch.object(
            release, "run_command", side_effect=self.download_artifact
        ):
            self.record_artifact(artifact)
            previous = self.state_path.read_bytes()
            artifact.write_bytes(b"unrelated-local-build")
            with self.assertRaisesRegex(release.FlowError, "CI artifact"):
                self.record_artifact(artifact)
        self.assertEqual(self.state_path.read_bytes(), previous)

    def test_artifact_download_requires_original_ci_run(self):
        artifact = self.prepare_artifact()
        state = release.load_state(self.state_path)
        state["ci_run_id"] = "43"
        release.write_json(self.state_path, state)
        with mock.patch.object(release, "run_command") as command:
            with self.assertRaisesRegex(release.FlowError, "CI run"):
                self.record_artifact(artifact)
        command.assert_not_called()

    def test_artifact_and_platform_cli_preserve_binding(self):
        artifact = self.prepare_artifact()
        digest = release.file_hash(artifact)
        with mock.patch.object(
            release, "run_command", side_effect=self.download_artifact
        ) as command:
            self.record_artifact(artifact)
        command.assert_called_once()
        result = self.platform_result("windows")
        result["artifact_sha256"] = digest
        result_path = self.root / "windows-result.json"
        release.write_json(result_path, result)
        with contextlib.redirect_stdout(io.StringIO()):
            release.main(
                [
                    "--repo",
                    str(self.repo),
                    "record-platform",
                    "--state",
                    str(self.state_path),
                    "--platform",
                    "windows",
                    "--evidence",
                    str(result_path),
                ]
            )
        saved = release.load_state(self.state_path)
        self.assertEqual(saved["artifacts"]["windows"], digest)
        self.assertEqual(saved["stages"]["windows"]["status"], "passed")
        self.assertEqual(
            saved["stages"]["windows"]["evidence"]["sha256"],
            release.file_hash(result_path),
        )
        with mock.patch.object(
            release, "run_command", side_effect=self.download_artifact
        ):
            self.record_artifact(artifact)
        self.assertEqual(release.load_state(self.state_path), saved)

    def test_init_cli_creates_external_private_state(self):
        with mock.patch.object(release, "preflight") as checked:
            with mock.patch.object(release, "package_version", return_value=VERSION):
                with contextlib.redirect_stdout(io.StringIO()):
                    release.main(
                        [
                            "--repo",
                            str(self.repo),
                            "init",
                            "--state",
                            str(self.state_path),
                            "--version",
                            VERSION,
                        ]
                    )
        checked.assert_called_once_with(
            self.repo.resolve(), ["git", "cargo", "gh"], True
        )
        saved = release.load_state(self.state_path)
        self.assertEqual(saved["source_sha"], SOURCE)
        self.assertEqual(saved["version"], VERSION)
        self.assertEqual(os.stat(self.state_path).st_mode & 0o777, 0o600)

    def test_record_ci_after_publication_does_not_write_evidence(self):
        state = self.complete_state()
        release.write_json(self.state_path, state)
        evidence_path = self.root / "late-ci.json"
        with mock.patch.object(release, "run_command") as command:
            with self.assertRaisesRegex(release.FlowError, "cannot be rewritten"):
                release.main(
                    [
                        "--repo",
                        str(self.repo),
                        "record-ci",
                        "--state",
                        str(self.state_path),
                        "--run-id",
                        "42",
                        "--evidence",
                        str(evidence_path),
                    ]
                )
        command.assert_not_called()
        self.assertFalse(evidence_path.exists())

    def test_record_ci_cli_stores_normalized_evidence(self):
        state = self.state()
        self.apply(state, "local")
        release.write_json(self.state_path, state)
        evidence_path = self.root / "ci.json"
        with mock.patch.object(
            release, "run_command", return_value=json.dumps(self.ci_payload())
        ):
            with contextlib.redirect_stdout(io.StringIO()):
                release.main(
                    [
                        "--repo",
                        str(self.repo),
                        "record-ci",
                        "--state",
                        str(self.state_path),
                        "--run-id",
                        "42",
                        "--evidence",
                        str(evidence_path),
                    ]
                )
        saved = release.load_state(self.state_path)
        self.assertEqual(saved["ci_run_id"], "42")
        self.assertEqual(saved["stages"]["ci"]["status"], "passed")
        self.assertEqual(release.read_json(evidence_path)["headSha"], SOURCE)


if __name__ == "__main__":
    unittest.main()
