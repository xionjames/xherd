#!/usr/bin/env python3
"""Upgrade test of the xherd image (R-1314): a job and a changed setting made
with the previous minor's published image are still there under this one.

    python3 scripts/docker-test/upgrade.py [--image xherd:dev] [--from IMAGE]
"""

import argparse
import re
import sys

# No __pycache__ in the tree.
sys.dont_write_bytecode = True

from dockertest import ROOT, Env, Failed, run  # noqa: E402

PUBLISHED = "ghcr.io/xionjames/xherd"
# Not the default, so that a lost config shows.
SLOTS = 7


def previous_images():
    """The releases of the minor before the one in `Cargo.toml`, newest first."""
    cargo = (ROOT / "Cargo.toml").read_text()
    current = re.search(r'^version = "(\d+)\.(\d+)\.', cargo, re.M).groups()
    current = tuple(map(int, current))
    tags = run("git", "-C", str(ROOT), "ls-remote", "--tags", "origin")
    # Stable releases only: a pre-release tag does not end after the patch.
    older = [
        v
        for m in re.finditer(r"refs/tags/v(\d+)\.(\d+)\.(\d+)$", tags, re.M)
        if (v := tuple(map(int, m.groups())))[:2] < current
    ]
    if not older:
        raise SystemExit(f"no release before {current[0]}.{current[1]} on origin")
    minor = max(older)[:2]
    return [
        f"{PUBLISHED}:{'.'.join(map(str, v))}"
        for v in sorted(older, reverse=True)
        if v[:2] == minor
    ]


def pull_first(images):
    """A tag can lack its image (a failed or unfinished release)."""
    for image in images:
        try:
            run("docker", "pull", "-q", image)
            return image
        except Failed as e:
            print(f"warning: {e}", file=sys.stderr)
    raise SystemExit(f"could not pull any of: {', '.join(images)}")


def main():
    args = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    args.add_argument("--image", default="xherd:dev")
    args.add_argument("--from", dest="old", help="default: the previous minor's image")
    args = args.parse_args()
    old = args.old or pull_first(previous_images())

    with Env() as env:
        env.start(old)
        print(f"healthy: {old}")
        env.enable_runtime()
        _, before = env.job_at_commit_gate("upgrade")
        env.api("PUT", "/config", {"maxConcurrentJobs": SLOTS})
        old_schema, _ = env.read_data("old")
        env.remove_container()

        env.start(args.image)
        print(f"healthy: {args.image}")
        job = env.job("upgrade")
        for field in ("name", "branch"):
            if job[field] != before[field]:
                raise Failed(f"the job's {field} is {job[field]!r}, was {before[field]!r}")
        if [c["id"] for c in job["commits"]] != ["C01"]:
            raise Failed(f"the job's proposals are {job['commits']}")
        slots = env.api("GET", "/config")["config"]["maxConcurrentJobs"]
        if slots != SLOTS:
            raise Failed(f"maxConcurrentJobs is {slots}, was {SLOTS}")

        schema, copies = env.read_data("new")
        if schema > old_schema:
            found = [c for c in copies if c.endswith(f"-from-{old_schema}.db")]
            if not found:
                raise Failed(f"migrated from {old_schema} without a copy: {copies}")
            print(f"migrated from schema {old_schema} to {schema}, copy: {found[0]}")
        elif schema == old_schema:
            print(f"schema {schema} in both: no migration to check")
        else:
            raise Failed(f"schema went from {old_schema} down to {schema}")
        print("upgrade test passed: the job and the setting are still there")


if __name__ == "__main__":
    main()
