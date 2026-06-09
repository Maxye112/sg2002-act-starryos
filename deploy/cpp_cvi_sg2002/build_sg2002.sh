#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

# SG2002 板端成品使用 Xuantie C906 + xthead musl 工具链（非仓库内 riscv64-linux-musl-cross）。
OSPROJ_ROOT="$(cd "${REPO_ROOT}/.." && pwd)"
DEFAULT_MILKV_TOOLCHAIN="${OSPROJ_ROOT}/toolchains/milkv-host-tools/gcc/riscv64-linux-musl-x86_64"
DEFAULT_SG2002_TOOLCHAIN_PREFIX="${DEFAULT_MILKV_TOOLCHAIN}/bin/riscv64-unknown-linux-musl-"
DEFAULT_SG2002_SYSROOT="${DEFAULT_MILKV_TOOLCHAIN}/sysroot"

DEFAULT_TPU_SDK="${OSPROJ_ROOT}/toolchains/tpu-sdk-sg200x"
TPU_SDK_ROOT="${TPU_SDK_ROOT:-${DEFAULT_TPU_SDK}}"
BUILD_DIR="${BUILD_DIR:-${SCRIPT_DIR}/build-sg2002}"
SG2002_TOOLCHAIN_PREFIX="${SG2002_TOOLCHAIN_PREFIX:-${DEFAULT_SG2002_TOOLCHAIN_PREFIX}}"
SG2002_SYSROOT="${SG2002_SYSROOT:-${DEFAULT_SG2002_SYSROOT}}"

if [[ ! -d "${TPU_SDK_ROOT}/lib" ]]; then
  echo "missing TPU SDK: ${TPU_SDK_ROOT}" >&2
  echo "set TPU_SDK_ROOT to CVITEK tpu-sdk-sg200x (not vendored in this repo)" >&2
  exit 1
fi

if [[ ! -x "${SG2002_TOOLCHAIN_PREFIX}g++" ]]; then
  echo "missing Xuantie toolchain compiler: ${SG2002_TOOLCHAIN_PREFIX}g++" >&2
  echo "expected Milk-V host tools at: ${DEFAULT_MILKV_TOOLCHAIN}" >&2
  exit 1
fi

cmake_args=(
  -S "${SCRIPT_DIR}"
  -B "${BUILD_DIR}"
  -DCMAKE_BUILD_TYPE=Release
  -DCMAKE_TOOLCHAIN_FILE="${SCRIPT_DIR}/cmake/sg2002-riscv64-toolchain.cmake"
  -DTPU_SDK_ROOT="${TPU_SDK_ROOT}"
  -DSG2002_TOOLCHAIN_PREFIX="${SG2002_TOOLCHAIN_PREFIX}"
)

if [[ -n "${SG2002_SYSROOT}" ]]; then
  cmake_args+=(-DSG2002_SYSROOT="${SG2002_SYSROOT}")
fi

cmake "${cmake_args[@]}"
cmake --build "${BUILD_DIR}" --target act_cvi_infer -j"$(nproc)"

mkdir -p "${REPO_ROOT}/bin/sg2002"
cp "${BUILD_DIR}/act_cvi_infer" "${REPO_ROOT}/bin/sg2002/"
if command -v "${SG2002_TOOLCHAIN_PREFIX}strip" >/dev/null 2>&1; then
  "${SG2002_TOOLCHAIN_PREFIX}strip" "${REPO_ROOT}/bin/sg2002/act_cvi_infer"
fi
echo "wrote ${REPO_ROOT}/bin/sg2002/act_cvi_infer"
