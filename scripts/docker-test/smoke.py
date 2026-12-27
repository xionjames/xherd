#!/usr/bin/env python3
"""Smoke test of the xherd image (R-1314): it becomes healthy, and one job
with a fake runtime goes from creation to an approved commit on its branch.

    python3 scripts/docker-test/smoke.py [--image xherd:dev]
"""

import argparse
import sys

# No __pycache__ in the tree.
sys.dont_write_bytecode = True

from dockertest import Env  # noqa: E402


def main():
    args = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    args.add_argument("--image", default="xherd:dev")
    image = args.parse_args().image

    with Env() as env:
        env.start(image)
        print(f"healthy: {image}")
        env.enable_runtime()
        repo, _ = env.job_at_commit_gate("smoke")
        print("the fake agent proposed a commit")
        env.approve_commit(repo, "smoke")
        print("smoke test passed: the approved commit is on the job's branch")


if __name__ == "__main__":
    main()
