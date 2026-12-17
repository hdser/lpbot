#!/usr/bin/env bash
# Works out the ladder every night, after the stored history is current
# (docs/PLAN.md, piece 3; deploy/RUNBOOK.md, "The ladder every night"):
#
#   1. replays every frozen rule that runs forward (an experiment under
#      experiments/ whose window is open at the end and that has no agent)
#      into runs/forward-rules, up to the newest stored block. A rule is
#      replayed only when the ladder file reads that replay: not when the
#      file reads the tables of its paper run (runs/paper/<experiment>,
#      which `lpbot paper` keeps current by itself), and not when the file
#      does not name runs/forward-rules at all;
#   2. replays each family's random-entry twins (experiments/
#      forward-twins-<family>-<token>.yml) into runs/forward-twins/<family>,
#      when the ladder file reads that folder: what a family's `beat_twins`
#      gate is held against, over the same days;
#   3. runs `lpbot select ladder` on the owner's ladder file, which writes
#      the plan to data/selection/<ladder>.json and, with a database, the
#      ladder's rows of the `standings` table (LPBOT_DB_URL, else the one in
#      deploy/.env, as `make load` does);
#   4. writes data/selection/lending.md: each paper run's scorecard with its
#      capital counted as lent on Aave v3 while no campaign is open
#      (`lpbot select scorecard --lend`). Only once the market's index is
#      stored (`make lending-history FROM=<day>`); it changes no run, no
#      table and no plan.
#
#   deploy/selection/nightly.sh [ladder.yml]     default selection/ladder.yml
#
# Until the owner has written selection/ladder.yml, cron runs it on
# selection/ladder.example.yml: its rows say the gates are placeholders.
#
# Agent panels are replayed by deploy/agents/refresh.sh, hourly. The plan
# moves nothing: the owner approves it (`lpbot select approve`) before the
# trader takes it. In cron, after the history job:
#
#   13 5 * * *  $HOME/lpbot/deploy/selection/nightly.sh >> $HOME/lpbot/logs/select-nightly.log 2>&1
#
# The log gets a line when a run starts and one when it ends; the full
# output of the last run is in logs/select-nightly-last.log.
set -uo pipefail
cd "$(dirname "$(realpath "$0")")/../.." || exit 1

stamp() { date -u +%FT%TZ; }
ladder="${1:-selection/ladder.yml}"

mkdir -p logs
exec 9>"logs/.select-nightly.lock"
if command -v flock >/dev/null && ! flock -n 9; then
  echo "$(stamp) the previous run is still going; skipped"
  exit 0
fi

lpbot="${LPBOT_BIN:-target/release/lpbot}"
if [ ! -x "$lpbot" ]; then
  echo "$(stamp) FAILED: $lpbot is not built: CARGO_BUILD_JOBS=2 cargo build --release -p lpbot"
  exit 1
fi
if [ ! -f "$ladder" ]; then
  echo "$(stamp) FAILED: no ladder file at $ladder: copy selection/ladder.example.yml there and set the gates"
  exit 1
fi

env_value() { sed -n "s/^$1=//p" deploy/.env 2>/dev/null | head -n 1 | tr -d "\"'"; }
data_dir=$(env_value DATA_DIR)
export LPBOT_DATA_DIR="${LPBOT_DATA_DIR:-${data_dir:-data}/lake}"
load=
if [ -z "${LPBOT_DB_URL:-}" ]; then
  password=$(env_value POSTGRES_PASSWORD)
  [ -n "$password" ] && export LPBOT_DB_URL="postgres://lpbot:${password}@127.0.0.1:5432/lpbot"
  unset password
fi
[ -n "${LPBOT_DB_URL:-}" ] && load=--load

# Whether the ladder file names this results folder, its comments left out.
# grep reads to the end (no -q), so sed is never cut off under pipefail.
reads() { sed 's/#.*//' "$ladder" | grep -E "$1([^[:alnum:]_.-]|\$)" >/dev/null; }

last=logs/select-nightly-last.log
echo "$(stamp) started, ladder $ladder"
failed=
rules=0
paper=0
unread=0
twins=0
lent=0
{
  for exp in experiments/*.yml; do
    # A family's twins are a baseline, replayed below into a folder of their own.
    case "$exp" in experiments/forward-twins-*) continue ;; esac
    grep -qE '\bto:[[:space:]]*open\b' "$exp" || continue
    # An agent's run names its decisions file; deploy/agents/refresh.sh replays those.
    grep -q 'decisions' "$exp" && continue
    name=$(sed -n 's/^experiment:[[:space:]]*\([^[:space:]#]*\).*/\1/p' "$exp" | head -n 1)
    name="${name:-$(basename "$exp" .yml)}"
    # A paper run writes its own tables, and the ladder reads them where they are.
    if reads "runs/paper/$name"; then
      paper=$((paper + 1))
      echo "== $(stamp) $exp is not replayed: the ladder reads runs/paper/$name, which its paper run writes"
      continue
    fi
    if ! reads runs/forward-rules; then
      unread=$((unread + 1))
      echo "== $(stamp) $exp is not replayed: the ladder does not read runs/forward-rules"
      continue
    fi
    rules=$((rules + 1))
    echo "== $(stamp) lpbot run $exp"
    nice -n 10 "$lpbot" run "$exp" --results-dir runs/forward-rules || failed="${failed:+$failed, }$exp"
  done
  for exp in experiments/forward-twins-*.yml; do
    [ -e "$exp" ] || continue
    # forward-twins-<family>-<token>.yml goes to runs/forward-twins/<family>.
    family=$(basename "$exp" .yml)
    family=${family#forward-twins-}
    family=${family%-*}
    if ! reads "runs/forward-twins/$family"; then
      unread=$((unread + 1))
      echo "== $(stamp) $exp is not replayed: the ladder does not read runs/forward-twins/$family"
      continue
    fi
    twins=$((twins + 1))
    echo "== $(stamp) lpbot run $exp"
    nice -n 10 "$lpbot" run "$exp" --results-dir "runs/forward-twins/$family" || failed="${failed:+$failed, }$exp"
  done
  echo "== $(stamp) lpbot select ladder $ladder"
  "$lpbot" select ladder "$ladder" $load || failed="${failed:+$failed, }the ladder"
  # What lending the idle capital would have added to each paper run.
  if [ -d "$LPBOT_DATA_DIR/lending/chain=ethereum/venue=aave_v3" ]; then
    mkdir -p data/selection
    report=data/selection/lending.md
    : >"$report.new"
    for runs in runs/paper/*/runs; do
      [ -d "$runs" ] || continue
      name=$(basename "$(dirname "$runs")")
      lent=$((lent + 1))
      echo "== $(stamp) lpbot select scorecard $name --lend aave_v3"
      nice -n 10 "$lpbot" select scorecard "$name" --results-dir "runs/paper/$name" --lend aave_v3 >>"$report.new" ||
        failed="${failed:+$failed, }lending on $name"
      echo >>"$report.new"
    done
    mv "$report.new" "$report"
  else
    echo "== $(stamp) no lending report: no index of Aave v3 is stored (make lending-history FROM=<day>)"
  fi
} >"$last" 2>&1

if [ -n "$failed" ]; then
  echo "$(stamp) FAILED: $failed. See $last"
  exit 1
fi
skipped=
[ "$paper" -gt 0 ] && skipped=", $paper read from their paper runs"
[ "$unread" -gt 0 ] && skipped="$skipped, $unread the ladder does not read"
[ "$twins" -gt 0 ] && skipped=", $twins twin experiment(s) replayed$skipped"
[ "$lent" -gt 0 ] && skipped="$skipped, $lent paper run(s) counted with lending in data/selection/lending.md"
echo "$(stamp) ok: $rules forward rule experiment(s) replayed$skipped; $(grep -m1 -oE 'Written to [^ ]+' "$last" || echo 'no plan written')"
