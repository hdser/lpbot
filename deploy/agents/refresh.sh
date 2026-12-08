#!/usr/bin/env bash
# Keeps forward agent panels current on the `lpbot: agents` dashboard.
#
#   deploy/agents/refresh.sh [experiment.yml ...]
#       scores, replays and loads each panel: `lpbot agent evaluate`, then
#       `lpbot run` into runs/<experiment without "agent-">, then
#       `lpbot load-results`. Hourly. The scoring keeps the stored scores
#       that cannot have changed and replays the rest (the decisions that
#       are new or whose horizon was not over), so it does not grow with
#       the run; after a rebuild of the binary it replays every score once.
#       The first two hold the store's lock only while they read the
#       history, and say for how long: a paper run's step or an agent's
#       look waits for the reading, not for the replays.
#   deploy/agents/refresh.sh --looks [experiment.yml ...]
#       loads only the looks decided since the last load, with their
#       reasoning (`lpbot load-looks`), without replays: every minute.
#       With no experiment named, it then writes every agent's state now
#       (`lpbot supervisor status --load`) for the dashboard's Now row, the
#       live executor's journals into `transactions` (`lpbot
#       load-transactions`), and
#       logs a line for each agent whose state changed.
#
# With no experiment named, every experiment under experiments/ whose window
# is open at the end (`to: open`) and one of whose decisions files exists.
# It reads only the stored history, which the agents bring up to the head at
# each look: it never runs `agent next` or `agent decide`. The database is
# LPBOT_DB_URL, else the one in deploy/.env, as `make load` does. In cron
# (`deploy/RUNBOOK.md`, "Keeping the agents dashboard current"):
#
#   * * * * *  $HOME/lpbot/deploy/agents/refresh.sh --looks >> $HOME/lpbot/logs/agent-refresh.log 2>&1
#   17 * * * * $HOME/lpbot/deploy/agents/refresh.sh >> $HOME/lpbot/logs/agent-refresh.log 2>&1
#
# The per-minute job writes a line only when it loads something. The full
# output of the last full refresh is in logs/agent-refresh-last.log.
set -uo pipefail
cd "$(dirname "$(realpath "$0")")/../.." || exit 1

stamp() { date -u +%FT%TZ; }

mode=full
if [ "${1:-}" = "--looks" ]; then
  mode=looks
  shift
fi

# One refresh of each mode at a time. Without flock (macOS), no lock.
mkdir -p logs
exec 9>"logs/.agent-refresh-$mode.lock"
if command -v flock >/dev/null && ! flock -n 9; then
  [ "$mode" = full ] && echo "$(stamp) the previous refresh is still running; skipped"
  exit 0
fi

lpbot=target/release/lpbot
if [ ! -x "$lpbot" ]; then
  echo "$(stamp) $lpbot is not built: CARGO_BUILD_JOBS=2 cargo build --release -p lpbot"
  exit 1
fi

env_value() { sed -n "s/^$1=//p" deploy/.env 2>/dev/null | head -n 1 | tr -d "\"'"; }
data_dir=$(env_value DATA_DIR)
export LPBOT_DATA_DIR="${LPBOT_DATA_DIR:-${data_dir:-data}/lake}"
if [ -z "${LPBOT_DB_URL:-}" ]; then
  password=$(env_value POSTGRES_PASSWORD)
  if [ -z "$password" ]; then
    echo "$(stamp) no database: set LPBOT_DB_URL, or POSTGRES_PASSWORD in deploy/.env"
    exit 1
  fi
  export LPBOT_DB_URL="postgres://lpbot:${password}@127.0.0.1:5432/lpbot"
  unset password
fi

# The forward panels with decisions on disk.
named=$#
if [ $# -eq 0 ]; then
  for exp in experiments/*.yml; do
    # A server runner owns this panel's daily evaluation/replay policy.
    # Keep its inexpensive decided-look loading on the normal minute schedule.
    # Explicit experiment arguments remain available for authorized recovery.
    stem=$(basename "$exp" .yml)
    [ "$mode" = full ] && [ -f "data/codex/runner-managed/$stem" ] && continue
    grep -qE '\bto:[[:space:]]*open\b' "$exp" || continue
    # `decisions: <path>` in a panel, `agent.decisions: [<path>, ...]` in a
    # single-agent run.
    for decisions in $(grep -oE 'decisions:[[:space:]]*(\[[^]]*\]|[^ ,}]+)' "$exp" |
      sed -E "s/decisions:[[:space:]]*//; s/[][\"']//g; s/,/ /g"); do
      if [ -e "$decisions" ]; then
        set -- "$@" "$exp"
        break
      fi
    done
  done
fi

status=0
if [ "$mode" = looks ]; then
  for exp in "$@"; do
    stem=$(basename "$exp" .yml)
    if ! out=$("$lpbot" load-looks "$exp" 2>&1); then
      status=1
    fi
    printf '%s\n' "$out" | grep -v 'already loaded' | grep . |
      while IFS= read -r line; do echo "$(stamp) $stem: $line"; done
  done
  # Every agent's state now, whatever runs it. A binary built before the
  # command existed is skipped quietly.
  if [ "$named" -eq 0 ] && "$lpbot" supervisor status --help >/dev/null 2>&1; then
    if ! out=$("$lpbot" supervisor status --load --changes 2>&1); then
      status=1
    fi
    printf '%s\n' "$out" | grep . |
      while IFS= read -r line; do echo "$(stamp) $line"; done
  fi
  # The live executor's journals into the transactions table, quietly
  # unless it fails. A binary built before the command existed is skipped.
  if [ "$named" -eq 0 ] && "$lpbot" load-transactions --help >/dev/null 2>&1; then
    for journal in data/live/*/journal.jsonl; do
      [ -f "$journal" ] || continue
      if ! out=$("$lpbot" load-transactions "$journal" 2>&1); then
        status=1
        printf '%s\n' "$out" | grep . |
          while IFS= read -r line; do echo "$(stamp) $journal: $line"; done
      fi
    done
  fi
  exit $status
fi

last=logs/agent-refresh-last.log
: >"$last"
for exp in "$@"; do
  stem=$(basename "$exp" .yml)
  results="runs/${stem#agent-}"
  if nice -n 10 "$lpbot" agent evaluate "$exp" --jobs 2 >>"$last" 2>&1 &&
    nice -n 10 "$lpbot" run "$exp" --results-dir "$results" >>"$last" 2>&1 &&
    "$lpbot" load-results --results-dir "$results" >>"$last" 2>&1; then
    echo "$(stamp) $stem: $(grep '^loaded ' "$last" | tail -n 1)"
  else
    echo "$(stamp) $stem: failed; see $last"
    status=1
  fi
done
exit $status
