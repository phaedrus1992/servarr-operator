"""Tests for scripts/gen-fork-ci.py. gen-fork-ci_test.sh checks the command line output."""

import importlib.util
import sys
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parent.parent
WORKFLOWS = SCRIPTS.parent / ".github" / "workflows"

# The hyphen in the file name keeps the script from a plain import.
spec = importlib.util.spec_from_file_location("gen_fork_ci", SCRIPTS / "gen-fork-ci.py")
assert spec is not None and spec.loader is not None
gen = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gen)

SOURCE = """name: CI
on:
  push:
permissions:
  contents: read
jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - run: make
"""


def run(monkeypatch: pytest.MonkeyPatch, *args: str) -> int:
    monkeypatch.setattr(sys, "argv", ["gen-fork-ci.py", *args])
    return gen.main()


def test_the_checked_in_fork_workflow_matches_ci() -> None:
    source = (WORKFLOWS / "ci.yaml").read_text(encoding="utf-8")

    assert gen.generate(source) == (WORKFLOWS / "ci-fork.yaml").read_text(
        encoding="utf-8"
    )


def test_each_job_gets_the_fork_guard() -> None:
    result = gen.generate(SOURCE)

    assert f"    if: {gen.IS_FORK}\n" in result
    assert "'build' || 'build (not a fork)'" in result


def test_a_source_with_no_jobs_line_is_refused() -> None:
    with pytest.raises(ValueError, match="no top-level 'jobs:' line"):
        gen.generate("name: CI\n")


def test_a_job_with_its_own_condition_is_refused() -> None:
    source = SOURCE.replace("    runs-on:", "    if: always()\n    runs-on:")

    with pytest.raises(ValueError, match="the fork guard needs that key"):
        gen.generate(source)


def test_a_cache_action_that_is_not_known_is_refused() -> None:
    source = SOURCE.replace("run: make", "uses: actions/cache@abc")

    with pytest.raises(ValueError, match="a cache step is left"):
        gen.generate(source)


def test_a_job_header_that_cannot_be_read_is_refused() -> None:
    with pytest.raises(ValueError, match="cannot read the job header"):
        gen.guard_job("  build: {}")


def test_main_writes_the_output_and_then_the_check_passes(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    source, output = tmp_path / "ci.yaml", tmp_path / "fork.yaml"
    source.write_text(SOURCE, encoding="utf-8")
    paths = ["--source", str(source), "--output", str(output)]

    assert run(monkeypatch, *paths) == 0
    assert run(monkeypatch, "--check", *paths) == 0


def test_the_check_fails_for_a_stale_output(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    source, output = tmp_path / "ci.yaml", tmp_path / "fork.yaml"
    source.write_text(SOURCE, encoding="utf-8")
    output.write_text("old\n", encoding="utf-8")

    code = run(monkeypatch, "--check", "--source", str(source), "--output", str(output))

    assert code == 1
    assert "is out of date" in capsys.readouterr().err
    assert output.read_text(encoding="utf-8") == "old\n"
