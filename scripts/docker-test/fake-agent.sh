#!/bin/sh
# The fake runtime of the Docker tests: no model, no login. xherd starts it in
# the job's tmux session and types its prompts; it reports them as a runtime's
# hooks would and, for the quick command (feature in an older image without it),
# writes a file and proposes a commit.
# Usage: sh fake-agent.sh LOG
exec 2>>"$1"
set -x

hook() { echo '{}' | xherd hook "$1"; }

hook session-start
while IFS= read -r line; do
  hook user-prompt-submit
  case "$line" in
    *xherd:quick* | *xherd:feature*)
      echo hello >hello.txt
      mkdir -p .xherd/spec
      printf '## %s\n- test\n' State Decisions 'Code map' 'Watch out' >.xherd/spec/memory.md
      xherd commit propose C01 --subject "Add hello" --files hello.txt >>"$1"
      ;;
  esac
  hook stop
done
