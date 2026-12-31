#!/usr/bin/env python3
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

SCHEMA = 1
STAGES = (
    "local",
    "ci",
    "windows",
    "linux",
    "macos",
    "crates",
    "crates_verify",
    "tap",
    "tap_verify",
    "documented",
)
PLATFORMS = ("windows", "linux", "macos")
CREDENTIAL_COVERAGE = {"native_credentials", "secret_exec", "credential_cleanup"}
STABLE_COVERAGE = {
    "actual_entry_points", "scoped_delivery", "audited_grants",
    "portable_migration", "encrypted_migration", "recovery", "session_sharing",
}
CI_ARTIFACTS = {
    "windows": ("envup-windows-x86_64", "envup.exe"),
    "linux": ("envup-linux-x86_64", "envup"),
    "macos": ("envup-macos-aarch64", "envup"),
}
DEPENDENCIES = {
    "local": (),
    "ci": ("local",),
    "windows": ("ci",),
    "linux": ("ci",),
    "macos": ("ci",),
    "crates": PLATFORMS,
    "crates_verify": ("crates",),
    "tap": ("crates_verify",),
    "tap_verify": ("tap",),
    "documented": ("tap_verify",),
}
TARGETS = {
    "crates": ("local", "ci") + PLATFORMS,
    "crates_verify": ("local", "ci") + PLATFORMS + ("crates",),
    "tap": ("local", "ci") + PLATFORMS + ("crates", "crates_verify"),
    "tap_verify": ("local", "ci") + PLATFORMS + ("crates", "crates_verify", "tap"),
    "complete": STAGES,
}
VERSION_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)
SHA_RE = re.compile(r"^[0-9a-f]{40}$")
HASH_RE = re.compile(r"^[0-9a-f]{64}$")
GAP_RE = re.compile(r"^[a-z0-9_]{1,64}$")


class FlowError(Exception):
    pass


def timestamp():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


def validate_version(value):
    if not isinstance(value, str) or not VERSION_RE.fullmatch(value):
        raise FlowError("invalid semantic version")


def validate_sha(value):
    if not isinstance(value, str) or not SHA_RE.fullmatch(value):
        raise FlowError("invalid source commit")


def run_command(command, cwd):
    try:
        result = subprocess.run(
            command, cwd=cwd, text=True, capture_output=True, timeout=120
        )
    except (OSError, subprocess.TimeoutExpired):
        raise FlowError(f"cannot complete command: {command[0]} {command[1]}") from None
    if result.returncode != 0:
        raise FlowError(f"command failed: {command[0]} {command[1]}")
    return result.stdout


def git(repo, *args):
    return run_command(("git",) + args, repo).strip()


def package_version(repo):
    text = (repo / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
    if match is None:
        raise FlowError("package version is missing")
    validate_version(match.group(1))
    return match.group(1)


def version_key(value):
    core = value.split("-", 1)[0].split("+", 1)[0]
    return tuple(int(part) for part in core.split("."))


def external_path(repo, value):
    path = Path(value).expanduser().resolve()
    root = repo.resolve()
    if path == root or root in path.parents:
        raise FlowError("release evidence must be outside the repository")
    return path


def file_hash(path):
    if not path.is_file():
        raise FlowError("evidence file is missing")
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def evidence(path):
    digest = file_hash(path)
    os.chmod(path, 0o600)
    return {"path": str(path), "sha256": digest}


def read_json(path):
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        raise FlowError("invalid JSON evidence") from None
    if not isinstance(value, dict):
        raise FlowError("JSON evidence must be an object")
    return value


def write_json(path, value):
    if not path.parent.is_dir():
        raise FlowError("evidence parent directory is missing")
    descriptor = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", dir=path.parent, delete=False
        ) as handle:
            descriptor = Path(handle.name)
            os.chmod(descriptor, 0o600)
            json.dump(value, handle, ensure_ascii=False, indent=2, sort_keys=True)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(descriptor, path)
    finally:
        if descriptor is not None and descriptor.exists():
            descriptor.unlink()


def new_state(version, source_sha):
    validate_version(version)
    validate_sha(source_sha)
    now = timestamp()
    return {
        "schema": SCHEMA,
        "version": version,
        "source_sha": source_sha,
        "created_at": now,
        "updated_at": now,
        "ci_run_id": None,
        "artifacts": {},
        "gaps": [],
        "stages": {stage: {"status": "pending", "evidence": None} for stage in STAGES},
    }


def validate_state(state):
    if state.get("schema") != SCHEMA:
        raise FlowError("unsupported release state schema")
    validate_version(state.get("version", ""))
    validate_sha(state.get("source_sha", ""))
    run_id = state.get("ci_run_id")
    if run_id is not None and (
        not isinstance(run_id, str) or not re.fullmatch(r"[1-9][0-9]*", run_id)
    ):
        raise FlowError("invalid CI run ID")
    stages = state.get("stages")
    if not isinstance(stages, dict) or set(stages) != set(STAGES):
        raise FlowError("release stages are incomplete")
    for stage, entry in stages.items():
        if not isinstance(entry, dict) or entry.get("status") not in (
            "pending",
            "passed",
            "failed",
        ):
            raise FlowError(f"invalid stage status: {stage}")
        item = entry.get("evidence")
        if entry["status"] == "passed" and item is None:
            raise FlowError(f"passed stage has no evidence: {stage}")
        if item is not None and (
            not isinstance(item, dict)
            or not isinstance(item.get("path"), str)
            or not isinstance(item.get("sha256"), str)
            or not HASH_RE.fullmatch(item["sha256"])
        ):
            raise FlowError(f"invalid stage evidence: {stage}")
    artifacts = state.get("artifacts")
    if not isinstance(artifacts, dict):
        raise FlowError("invalid artifact evidence")
    for platform, digest in artifacts.items():
        if (
            platform not in PLATFORMS
            or not isinstance(digest, str)
            or not HASH_RE.fullmatch(digest)
        ):
            raise FlowError("invalid artifact evidence")
    gaps = state.get("gaps", [])
    if not isinstance(gaps, list) or any(
        not isinstance(gap, str) or not GAP_RE.fullmatch(gap) for gap in gaps
    ):
        raise FlowError("invalid release gap")


def load_state(path):
    state = read_json(path)
    validate_state(state)
    return state


def save_state(path, state):
    validate_state(state)
    state["updated_at"] = timestamp()
    write_json(path, state)


def descendants(stage):
    result = set()
    for candidate in STAGES:
        if stage in DEPENDENCIES[candidate]:
            result.add(candidate)
            result.update(descendants(candidate))
    return result


def refresh_gaps(state):
    gaps = set()
    for platform in PLATFORMS:
        gaps.update(state["stages"][platform].get("gaps", []))
    state["gaps"] = sorted(gaps)


def assert_replaceable(state, stage):
    affected = {stage} | descendants(stage)
    if state["stages"]["crates"]["status"] == "passed" and "crates" in affected:
        raise FlowError("a recorded crate release cannot be rewritten")


def reset_from(state, stage):
    assert_replaceable(state, stage)
    affected = {stage} | descendants(stage)
    for name in affected:
        state["stages"][name] = {"status": "pending", "evidence": None}
    if "ci" in affected:
        state["ci_run_id"] = None
        state["artifacts"] = {}
    refresh_gaps(state)


def assert_current_source(repo, state):
    if git(repo, "rev-parse", "HEAD") != state["source_sha"]:
        raise FlowError("source commit drifted from the release state")


def assert_clean(repo):
    if git(repo, "status", "--porcelain", "--untracked-files=all"):
        raise FlowError("release requires a clean worktree")


def assert_dependencies(state, stage):
    missing = [
        dependency
        for dependency in DEPENDENCIES[stage]
        if state["stages"][dependency]["status"] != "passed"
    ]
    if missing:
        raise FlowError(f"stage {stage} is blocked by {','.join(missing)}")


def apply_record(repo, state, stage, outcome, evidence_path):
    if outcome not in ("passed", "failed"):
        raise FlowError("invalid stage outcome")
    if stage in ("local", "ci") + PLATFORMS + ("crates",):
        assert_current_source(repo, state)
    assert_dependencies(state, stage)
    assert_new_evidence_path(state, stage, evidence_path)
    reset_from(state, stage)
    if stage == "crates" and outcome == "passed":
        assert_clean(repo)
    state["stages"][stage] = {
        "status": outcome,
        "evidence": evidence(evidence_path),
    }


def assert_new_evidence_path(state, stage, path):
    for name, entry in state["stages"].items():
        item = entry.get("evidence")
        if name != stage and item is not None and Path(item["path"]) == path:
            raise FlowError(f"evidence path is already owned by {name}")


def normalized_ci(state, payload, run_id):
    if str(payload.get("databaseId")) != run_id:
        raise FlowError("CI run ID differs from the requested run")
    if payload.get("status") != "completed" or payload.get("conclusion") != "success":
        raise FlowError("CI run is not successfully completed")
    if payload.get("headSha") != state["source_sha"]:
        raise FlowError("CI run belongs to a different source commit")
    jobs = payload.get("jobs")
    if not isinstance(jobs, list) or len(jobs) != 4:
        raise FlowError("CI run must contain three platform jobs and one skill job")
    if any(
        job.get("status") != "completed" or job.get("conclusion") != "success"
        for job in jobs
    ):
        raise FlowError("CI contains an unsuccessful job")
    names = [job.get("name", "") for job in jobs]
    if names.count("skill") != 1:
        raise FlowError("CI skill job is missing")
    for marker in ("macos-", "ubuntu-22.04", "windows-latest"):
        if sum(marker in name for name in names) != 1:
            raise FlowError(f"CI platform job is missing: {marker}")
    return {
        "run_id": str(run_id),
        "url": payload.get("url", ""),
        "headSha": payload["headSha"],
        "status": payload["status"],
        "conclusion": payload["conclusion"],
        "jobs": [
            {
                "name": job["name"],
                "status": job["status"],
                "conclusion": job["conclusion"],
            }
            for job in jobs
        ],
    }


def verified_evidence_path(repo, state, stage):
    item = state["stages"][stage]["evidence"]
    path = external_path(repo, item["path"])
    if file_hash(path) != item["sha256"]:
        raise FlowError(f"evidence changed after recording: {stage}")
    return path


def verified_ci_run(repo, state):
    ci = read_json(verified_evidence_path(repo, state, "ci"))
    run_id = state["ci_run_id"]
    if (
        not run_id
        or ci.get("run_id") != run_id
        or ci.get("headSha") != state["source_sha"]
    ):
        raise FlowError("CI run does not match the recorded source and run ID")
    return run_id


def verified_artifact_hash(repo, state, platform, path):
    run_id = verified_ci_run(repo, state)
    digest = file_hash(path)
    name, binary = CI_ARTIFACTS[platform]
    with tempfile.TemporaryDirectory(dir=path.parent) as folder:
        run_command(
            ("gh", "run", "download", run_id, "--name", name, "--dir", folder), repo
        )
        if file_hash(Path(folder, binary)) != digest:
            raise FlowError("binary differs from the CI artifact for this run")
    return digest


def validate_platform_result(state, platform, result):
    if result.get("schema") != SCHEMA or result.get("platform") != platform:
        raise FlowError("platform evidence schema does not match")
    if result.get("version") != state["version"]:
        raise FlowError("platform evidence version does not match")
    if result.get("source_sha") != state["source_sha"]:
        raise FlowError("platform evidence source does not match")
    digest = state["artifacts"].get(platform)
    if digest is None or result.get("artifact_sha256") != digest:
        raise FlowError("platform artifact hash does not match")
    if result.get("regression_ok") is not True or result.get("cleanup_ok") is not True:
        raise FlowError("platform regression and cleanup must both succeed")
    coverage = result.get("coverage")
    if (
        not isinstance(coverage, list)
        or not coverage
        or any(not isinstance(item, str) or not item for item in coverage)
    ):
        raise FlowError("platform coverage is missing")
    gaps = result.get("gaps")
    if not isinstance(gaps, list) or any(
        not isinstance(gap, str) or not GAP_RE.fullmatch(gap) for gap in gaps
    ):
        raise FlowError("platform gaps are invalid")
    if version_key(state["version"]) >= (0, 6, 0):
        missing = CREDENTIAL_COVERAGE - (set(coverage) - set(gaps))
        if missing:
            raise FlowError(
                f"{platform} requires credential coverage: {','.join(sorted(missing))}"
            )
    if version_key(state["version"]) >= (1, 0, 0):
        required = STABLE_COVERAGE | ({"launch_agent_restore"} if platform == "macos" else set())
        missing = required - (set(coverage) - set(gaps))
        if missing:
            raise FlowError(f"{platform} requires coverage: {','.join(sorted(missing))}")
    if (
        platform == "windows"
        and result.get("process_adapter") != "temporary_cmd_forwarder"
    ):
        raise FlowError("Windows process adapter must be explicit")
    return sorted(set(gaps))


def check_state(repo, state, target, clean=False):
    if target == "crates" and state["stages"]["crates"]["status"] == "passed":
        raise FlowError("crate already published; continue with crates_verify")
    required = TARGETS[target]
    missing = [
        stage for stage in required if state["stages"][stage]["status"] != "passed"
    ]
    if missing:
        raise FlowError(f"target {target} is blocked by {','.join(missing)}")
    verified_ci_run(repo, state)
    gaps = set()
    clipboard_verified = False
    for stage in STAGES:
        entry = state["stages"][stage]
        if entry["status"] != "passed" or stage == "ci":
            continue
        path = verified_evidence_path(repo, state, stage)
        if stage in PLATFORMS:
            result = read_json(path)
            actual = validate_platform_result(state, stage, result)
            if "isolated_clipboard" in result["coverage"] and "isolated_clipboard" not in actual:
                clipboard_verified = True
            if entry.get("gaps") != actual:
                raise FlowError(f"recorded gaps differ from evidence: {stage}")
            gaps.update(actual)
    if version_key(state["version"]) >= (1, 0, 0) and not clipboard_verified:
        raise FlowError("isolated_clipboard evidence required on at least one platform")
    if state["gaps"] != sorted(gaps):
        raise FlowError("release gaps differ from platform evidence")
    if target == "crates":
        assert_current_source(repo, state)
        if clean:
            assert_clean(repo)
    return {
        "ok": True,
        "target": target,
        "version": state["version"],
        "source_sha": state["source_sha"],
        "gaps": state["gaps"],
    }


def summary(state):
    pending = [
        stage for stage in STAGES if state["stages"][stage]["status"] != "passed"
    ]
    return {
        "version": state["version"],
        "source_sha": state["source_sha"],
        "ci_run_id": state["ci_run_id"],
        "next": pending[0] if pending else None,
        "stages": {
            stage: {
                "status": entry["status"],
                "evidence_sha256": (
                    entry["evidence"]["sha256"] if entry["evidence"] else None
                ),
            }
            for stage, entry in state["stages"].items()
        },
        "artifacts": state["artifacts"],
        "gaps": state["gaps"],
    }


def validate_evals(path, skill_name):
    document = read_json(path)
    evals = document.get("evals")
    if (
        document.get("skill_name") != skill_name
        or not isinstance(evals, list)
        or len(evals) < 2
    ):
        raise FlowError(f"skill evals are incomplete: {skill_name}")
    identifiers = set()
    for item in evals:
        if not isinstance(item, dict) or not isinstance(item.get("id"), int):
            raise FlowError(f"invalid skill eval: {skill_name}")
        if item["id"] in identifiers:
            raise FlowError(f"duplicate skill eval id: {skill_name}")
        identifiers.add(item["id"])
        if not item.get("prompt") or not item.get("expected_output"):
            raise FlowError(f"skill eval prompt is incomplete: {skill_name}")
        expectations = item.get("expectations")
        if not isinstance(expectations, list) or not expectations:
            raise FlowError(f"skill eval assertions are missing: {skill_name}")


def validate_internal_skill(directory):
    name = directory.name
    guide = directory / "SKILL.md"
    evals = directory / "evals/evals.json"
    if not guide.is_file() or not evals.is_file():
        raise FlowError(f"internal skill assets are missing: {name}")
    text = guide.read_text(encoding="utf-8")
    header = re.match(r"---\n(.*?)\n---\n", text, re.DOTALL)
    if not header or f"name: {name}" not in header[1].splitlines():
        raise FlowError(f"skill name must match its directory: {name}")
    if not re.search(r'^metadata:\n  internal: "true"$', header[1], re.MULTILINE):
        raise FlowError(f"internal skill is not hidden: {name}")
    validate_evals(evals, name)


def validate_public_skill(current, public):
    header = re.match(r"---\n(.*?)\n---\n", public, re.DOTALL)
    compatibility = header and re.search(
        r"^compatibility: Requires envup (\d+\.\d+\.\d+) or newer\.?$",
        header[1],
        re.MULTILINE,
    )
    if not compatibility or version_key(compatibility[1]) > version_key(current):
        raise FlowError(
            "public skill compatibility is missing or exceeds the package version"
        )
    if version_key(current) >= (0, 5, 0) and "envup status" not in public:
        raise FlowError("public skill does not cover the status command")
    if version_key(current) >= (0, 6, 0):
        if version_key(compatibility[1]) < (0, 6, 0):
            raise FlowError("public skill credential commands require envup 0.6.0")
        for command in (
            "secret set",
            "exec --prompt",
            "exec --secret",
            "exec --stdin-from",
        ):
            if f"`envup {command} " not in public:
                raise FlowError(f"public skill does not cover envup {command}")


    if version_key(current) >= (1, 0, 0):
        if version_key(compatibility[1]) < (1, 0, 0):
            raise FlowError("public skill scoped delivery requires envup 1.0.0")
        for command in ("exec --env", "audit", "secret export", "secret import"):
            if f"`envup {command} " not in public:
                raise FlowError(f"public skill does not cover envup {command}")


def preflight(repo, tools, clean):
    required = (
        "AGENTS.md",
        "PLAN.md",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        ".github/workflows/ci.yml",
        "skills/envup/SKILL.md",
        ".agents/skills/release/scripts/windows-regression.ps1",
        ".agents/skills/release/scripts/windows-cleanup.ps1",
    )
    missing = [name for name in required if not (repo / name).is_file()]
    if missing:
        raise FlowError(f"workflow assets are missing: {','.join(missing)}")
    for name in ("development", "release"):
        validate_internal_skill(repo / ".agents/skills" / name)
    current = package_version(repo)
    public = (repo / "skills/envup/SKILL.md").read_text(encoding="utf-8")
    validate_public_skill(current, public)
    for tool in tools:
        if shutil.which(tool) is None:
            raise FlowError(f"required tool is missing: {tool}")
    if git(repo, "rev-parse", "--is-inside-work-tree") != "true":
        raise FlowError("release script must run in the envup worktree")
    if clean:
        assert_clean(repo)
    return {
        "ok": True,
        "version": current,
        "source_sha": git(repo, "rev-parse", "HEAD"),
    }


def build_parser():
    parser = argparse.ArgumentParser(prog="envup-release")
    parser.add_argument(
        "--repo", type=Path, default=Path(__file__).resolve().parents[4]
    )
    commands = parser.add_subparsers(dest="command", required=True)
    pre = commands.add_parser("preflight")
    pre.add_argument("--clean", action="store_true")
    pre.add_argument("--homebrew", action="store_true")
    pre.add_argument("--tool", action="append", dest="tools")
    init = commands.add_parser("init")
    init.add_argument("--state", required=True, type=Path)
    init.add_argument("--version", required=True)
    show = commands.add_parser("show")
    show.add_argument("--state", required=True, type=Path)
    record = commands.add_parser("record")
    record.add_argument("--state", required=True, type=Path)
    record.add_argument("--stage", required=True, choices=STAGES)
    record.add_argument("--evidence", required=True, type=Path)
    record.add_argument("--outcome", choices=("passed", "failed"), default="passed")
    ci = commands.add_parser("record-ci")
    ci.add_argument("--state", required=True, type=Path)
    ci.add_argument("--run-id", required=True)
    ci.add_argument("--evidence", required=True, type=Path)
    artifact = commands.add_parser("record-artifact")
    artifact.add_argument("--state", required=True, type=Path)
    artifact.add_argument("--platform", required=True, choices=PLATFORMS)
    artifact.add_argument("--path", required=True, type=Path)
    platform = commands.add_parser("record-platform")
    platform.add_argument("--state", required=True, type=Path)
    platform.add_argument("--platform", required=True, choices=PLATFORMS)
    platform.add_argument("--evidence", required=True, type=Path)
    platform.add_argument("--outcome", choices=("passed", "failed"), default="passed")
    check = commands.add_parser("check")
    check.add_argument("--state", required=True, type=Path)
    check.add_argument("--target", required=True, choices=tuple(TARGETS))
    check.add_argument("--clean", action="store_true")
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    repo = args.repo.expanduser().resolve()
    if args.command in ("record", "record-ci", "record-platform"):
        state_path = external_path(repo, args.state)
        evidence_path = external_path(repo, args.evidence)
        if evidence_path == state_path:
            raise FlowError("evidence cannot replace the release state")
        state = load_state(state_path)
    if args.command == "preflight":
        tools = args.tools if args.tools is not None else ["git", "cargo", "gh"]
        if args.homebrew:
            tools.append("brew")
        result = preflight(repo, tools, args.clean)
    elif args.command == "init":
        preflight(repo, ["git", "cargo", "gh"], True)
        state_path = external_path(repo, args.state)
        if state_path.exists():
            raise FlowError("release state already exists")
        if args.version != package_version(repo):
            raise FlowError("requested version differs from Cargo.toml")
        state = new_state(args.version, git(repo, "rev-parse", "HEAD"))
        save_state(state_path, state)
        result = summary(state)
    elif args.command == "show":
        result = summary(load_state(external_path(repo, args.state)))
    elif args.command == "record":
        if args.outcome == "passed" and args.stage == "ci":
            raise FlowError("use record-ci for successful CI evidence")
        if args.outcome == "passed" and args.stage in PLATFORMS:
            raise FlowError("use record-platform for successful platform evidence")
        apply_record(repo, state, args.stage, args.outcome, evidence_path)
        save_state(state_path, state)
        result = summary(state)
    elif args.command == "record-ci":
        assert_current_source(repo, state)
        assert_dependencies(state, "ci")
        assert_replaceable(state, "ci")
        assert_new_evidence_path(state, "ci", evidence_path)
        if not re.fullmatch(r"[1-9][0-9]*", args.run_id):
            raise FlowError("invalid CI run ID")
        try:
            payload = json.loads(
                run_command(
                    (
                        "gh",
                        "run",
                        "view",
                        args.run_id,
                        "--json",
                        "databaseId,status,conclusion,headSha,url,jobs",
                    ),
                    repo,
                )
            )
        except json.JSONDecodeError:
            raise FlowError("invalid CI JSON evidence") from None
        normalized = normalized_ci(state, payload, args.run_id)
        write_json(evidence_path, normalized)
        apply_record(repo, state, "ci", "passed", evidence_path)
        state["ci_run_id"] = str(args.run_id)
        save_state(state_path, state)
        result = summary(state)
    elif args.command == "record-artifact":
        state_path = external_path(repo, args.state)
        state = load_state(state_path)
        assert_current_source(repo, state)
        assert_dependencies(state, args.platform)
        if state["stages"]["crates"]["status"] == "passed":
            raise FlowError("artifacts cannot change after crate publication")
        digest = verified_artifact_hash(
            repo, state, args.platform, external_path(repo, args.path)
        )
        if state["artifacts"].get(args.platform) != digest:
            reset_from(state, args.platform)
            state["artifacts"][args.platform] = digest
            save_state(state_path, state)
        result = summary(state)
    elif args.command == "record-platform":
        gaps = []
        if args.outcome == "passed":
            gaps = validate_platform_result(
                state, args.platform, read_json(evidence_path)
            )
        apply_record(
            repo,
            state,
            args.platform,
            args.outcome,
            evidence_path,
        )
        state["stages"][args.platform]["gaps"] = gaps
        refresh_gaps(state)
        save_state(state_path, state)
        result = summary(state)
    elif args.command == "check":
        state = load_state(external_path(repo, args.state))
        result = check_state(repo, state, args.target, args.clean)
    else:
        raise FlowError("unsupported command")
    print(json.dumps(result, ensure_ascii=False, sort_keys=True))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except FlowError as error:
        print(f"error: {error}", file=sys.stderr)
        sys.exit(1)
