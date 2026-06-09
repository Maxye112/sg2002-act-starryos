#!/bin/sh
set -eu

ACT_DIR="${ACT_DIR:-$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)}"
DEFAULT_MODEL="$ACT_DIR/models/act_sg2002_decoder_last_linear2_bf16.cvimodel"
MODEL_SRC="${MODEL_SRC:-${MODEL:-$DEFAULT_MODEL}}"
MODEL="$MODEL_SRC"
MODEL_RAM="${MODEL_RAM:-/tmp/$(basename "$MODEL_SRC")}"
PARAMS="${PARAMS:-$ACT_DIR/config/act_params.json}"
BIN="${BIN:-$ACT_DIR/bin/act_cvi_infer}"
IMAGE="${IMAGE:-$ACT_DIR/data/frame_000000.jpg}"
LEFT_VEL="${LEFT_VEL:-0}"
RIGHT_VEL="${RIGHT_VEL:-0}"
WARMUP="${WARMUP:-1}"
RUNS="${RUNS:-5}"
DEADBAND="${DEADBAND:-0.01}"
RESULTS_DIR="${RESULTS_DIR:-$ACT_DIR/results}"
LD_LIBRARY_PATH="$ACT_DIR/lib:${LD_LIBRARY_PATH:-}"
export LD_LIBRARY_PATH

usage() {
  echo "Usage:"
  echo "  $0 single [IMAGE] [LEFT_VEL] [RIGHT_VEL]"
  echo "  $0 eval [MANIFEST] [DATASET_ROOT]"
  echo
  echo "Environment:"
  echo "  MODEL_SRC  Source cvimodel (default: $DEFAULT_MODEL)"
  echo "  MODEL_RAM  RAM cache path (default: /tmp/<model-name>)"
  echo "  STAGE_MODEL_TO_TMP=1  Copy model to /tmp before eval (default for eval)"
  echo "  STAGE_TIMING=0  Print stage=... elapsed_ms=... lines from this script"
  echo "  EVAL_LIMIT=0  Frame limit, 0 = all"
  echo "  EVAL_PROGRESS=50  Progress interval"
  echo "  RESULTS_DIR=$ACT_DIR/results"
}

now_ms() {
  awk '{printf "%.0f\n", $1 * 1000}' /proc/uptime 2>/dev/null || echo 0
}

print_meminfo() {
  if [ -r /proc/meminfo ]; then
    awk '/^MemTotal:|^MemFree:|^MemAvailable:|^Committed_AS:/ { print }' /proc/meminfo
  fi
}

print_stage() {
  if [ "${STAGE_TIMING:-0}" != "1" ]; then
    return 0
  fi
  stage="$1"
  elapsed_ms="$2"
  echo "stage=${stage} elapsed_ms=${elapsed_ms}"
  print_meminfo
}

ensure_model_in_ram() {
  if [ "${STAGE_MODEL_TO_TMP:-0}" = "0" ]; then
    MODEL="$MODEL_SRC"
    return 0
  fi

  case "$MODEL_SRC" in
    /tmp/*)
      MODEL="$MODEL_SRC"
      print_stage "copy_model" 0
      return 0
      ;;
  esac

  if [ -f "$MODEL_RAM" ] && [ ! "$MODEL_SRC" -nt "$MODEL_RAM" ]; then
    print_stage "copy_model" 0
    MODEL="$MODEL_RAM"
    return 0
  fi

  t0="$(now_ms)"
  print_meminfo
  cp -f "$MODEL_SRC" "$MODEL_RAM"
  t1="$(now_ms)"
  MODEL="$MODEL_RAM"
  print_stage "copy_model" "$((t1 - t0))"
}

mode="${1:-single}"

case "$mode" in
  single)
    image="${2:-$IMAGE}"
    left_vel="${3:-$LEFT_VEL}"
    right_vel="${4:-$RIGHT_VEL}"
    stage_timing_args=""
    if [ "${STAGE_TIMING:-0}" = "1" ]; then
      stage_timing_args="--stage-timing"
    fi
    exec "$BIN" \
      --model "$MODEL" \
      --image "$image" \
      --params "$PARAMS" \
      --state "$left_vel" "$right_vel" \
      --warmup "$WARMUP" \
      --runs "$RUNS" \
      $stage_timing_args
    ;;
  eval)
    manifest="${2:-$ACT_DIR/data/eval_manifest.csv}"
    dataset_root="${3:-$ACT_DIR/data}"
    STAGE_MODEL_TO_TMP="${STAGE_MODEL_TO_TMP:-1}"
    ensure_model_in_ram
    mkdir -p "$RESULTS_DIR"
    stage_timing_args=""
    if [ "${STAGE_TIMING:-0}" = "1" ]; then
      stage_timing_args="--stage-timing"
    fi
    exec "$BIN" \
      --model "$MODEL" \
      --params "$PARAMS" \
      --eval-manifest "$manifest" \
      --dataset-root "$dataset_root" \
      --eval-limit "${EVAL_LIMIT:-0}" \
      --eval-progress "${EVAL_PROGRESS:-50}" \
      --eval-results "$RESULTS_DIR/results.json" \
      --eval-turn-eps "${EVAL_TURN_EPS:-0.005}" \
      --deadband "$DEADBAND" \
      $stage_timing_args
    ;;
  -h|--help|help)
    usage
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac
