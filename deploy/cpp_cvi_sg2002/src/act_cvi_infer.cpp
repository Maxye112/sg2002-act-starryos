#include <cviruntime.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <limits>
#include <memory>
#include <numeric>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

#include <sys/resource.h>
#include <sys/stat.h>
#include <fcntl.h>
#include <signal.h>
#include <unistd.h>

#define STB_IMAGE_IMPLEMENTATION
#include "stb_image.h"

namespace {

constexpr int kImageW = 224;
constexpr int kImageH = 224;
constexpr int kImageC = 3;

char g_last_stage[192] = "process_start";

[[noreturn]] void Die(const std::string& message);

size_t CStrLen(const char* s) {
  size_t n = 0;
  while (s && s[n]) ++n;
  return n;
}

void WriteAll(int fd, const char* s) {
  if (!s) return;
  const size_t n = CStrLen(s);
  if (n) (void)write(fd, s, n);
}

void AppendChar(char* buf, size_t cap, size_t& pos, char ch) {
  if (pos + 1 < cap) buf[pos++] = ch;
}

void AppendText(char* buf, size_t cap, size_t& pos, const char* text) {
  if (!text) return;
  while (*text && pos + 1 < cap) buf[pos++] = *text++;
}

void AppendInt(char* buf, size_t cap, size_t& pos, long value) {
  if (value < 0) {
    AppendChar(buf, cap, pos, '-');
    value = -value;
  }
  char tmp[32];
  size_t n = 0;
  do {
    tmp[n++] = static_cast<char>('0' + (value % 10));
    value /= 10;
  } while (value && n < sizeof(tmp));
  while (n > 0) AppendChar(buf, cap, pos, tmp[--n]);
}

void AppendHexPtr(char* buf, size_t cap, size_t& pos, const void* ptr) {
  AppendText(buf, cap, pos, "0x");
  uintptr_t value = reinterpret_cast<uintptr_t>(ptr);
  bool started = false;
  for (int shift = static_cast<int>(sizeof(uintptr_t) * 8) - 4; shift >= 0; shift -= 4) {
    const unsigned digit = static_cast<unsigned>((value >> shift) & 0xFU);
    if (digit || started || shift == 0) {
      started = true;
      AppendChar(buf, cap, pos, static_cast<char>(digit < 10 ? '0' + digit : 'a' + digit - 10));
    }
  }
}

void FatalSignalHandler(int sig, siginfo_t* info, void*) {
  char buf[384];
  size_t pos = 0;
  AppendText(buf, sizeof(buf), pos, "\n[fatal] signal=");
  AppendInt(buf, sizeof(buf), pos, sig);
  AppendText(buf, sizeof(buf), pos, " fault_addr=");
  AppendHexPtr(buf, sizeof(buf), pos, info ? info->si_addr : nullptr);
  AppendText(buf, sizeof(buf), pos, " last_stage=");
  AppendText(buf, sizeof(buf), pos, g_last_stage);
  AppendChar(buf, sizeof(buf), pos, '\n');
  if (pos < sizeof(buf)) buf[pos] = '\0';
  WriteAll(STDERR_FILENO, buf);
  _exit(128 + sig);
}

void InstallFatalSignalHandlers() {
  struct sigaction sa {};
  sa.sa_sigaction = FatalSignalHandler;
  sa.sa_flags = SA_SIGINFO;
  sigemptyset(&sa.sa_mask);
  sigaction(SIGSEGV, &sa, nullptr);
  sigaction(SIGBUS, &sa, nullptr);
  sigaction(SIGABRT, &sa, nullptr);
  sigaction(SIGILL, &sa, nullptr);
}

void Stage(const std::string& message) {
  std::strncpy(g_last_stage, message.c_str(), sizeof(g_last_stage) - 1);
  g_last_stage[sizeof(g_last_stage) - 1] = '\0';
}

std::string FormatMs(double ms) {
  std::ostringstream oss;
  oss << std::fixed << std::setprecision(3) << ms;
  return oss.str();
}

void PrintStageTiming(bool enabled, const std::string& stage, double elapsed_ms, const std::string& extra = "") {
  if (!enabled) return;
  std::cout << "stage=" << stage << " elapsed_ms=" << FormatMs(elapsed_ms);
  if (!extra.empty()) std::cout << " " << extra;
  std::cout << "\n";
  std::cout.flush();
}

using SteadyClock = std::chrono::steady_clock;

double ElapsedMs(SteadyClock::time_point t0, SteadyClock::time_point t1) {
  return std::chrono::duration<double, std::milli>(t1 - t0).count();
}

struct FrameTiming {
  double image_decode_ms = 0.0;
  double resize_interp_ms = 0.0;
  double fill_inputs_ms = 0.0;
  double inference_ms = 0.0;
  double postprocess_ms = 0.0;
  std::string resize_method = "bilinear";

  void Add(const FrameTiming& other) {
    image_decode_ms += other.image_decode_ms;
    resize_interp_ms += other.resize_interp_ms;
    fill_inputs_ms += other.fill_inputs_ms;
    inference_ms += other.inference_ms;
    postprocess_ms += other.postprocess_ms;
  }

  double PipelineMs() const {
    return image_decode_ms + resize_interp_ms + fill_inputs_ms + inference_ms + postprocess_ms;
  }
};

void PrintFrameTimingDetail(bool enabled, const FrameTiming& timing) {
  if (!enabled) return;
  PrintStageTiming(enabled, "image_decode", timing.image_decode_ms);
  PrintStageTiming(enabled, "resize_interp", timing.resize_interp_ms,
                   "method=" + timing.resize_method + " size=224x224 layout=NCHW");
  PrintStageTiming(enabled, "fill_inputs", timing.fill_inputs_ms);
  PrintStageTiming(enabled, "inference", timing.inference_ms);
  PrintStageTiming(enabled, "postprocess", timing.postprocess_ms);
  PrintStageTiming(enabled, "pipeline", timing.PipelineMs());
}

void PrintFrameTimingSummary(const FrameTiming& total, int count) {
  if (count <= 0) return;
  const double n = static_cast<double>(count);
  std::cout << std::fixed << std::setprecision(3);
  std::cout << "timing_frames: " << count << "\n";
  std::cout << "avg_image_decode_ms: " << (total.image_decode_ms / n) << "\n";
  std::cout << "avg_resize_interp_ms: " << (total.resize_interp_ms / n) << "\n";
  std::cout << "avg_inference_ms: " << (total.inference_ms / n) << "\n";
  std::cout << "avg_fill_inputs_ms: " << (total.fill_inputs_ms / n) << "\n";
  std::cout << "avg_postprocess_ms: " << (total.postprocess_ms / n) << "\n";
  std::cout << "avg_pipeline_ms: " << (total.PipelineMs() / n) << "\n";
  std::cout.flush();
}

struct ActParams {
  std::vector<float> state_q01;
  std::vector<float> state_q99;
  std::vector<float> action_q01;
  std::vector<float> action_q99;
  std::vector<float> latent;
  std::array<float, 3> image_mean{0.485f, 0.456f, 0.406f};
  std::array<float, 3> image_std{0.229f, 0.224f, 0.225f};
  int state_dim = 2;
  int latent_dim = 32;
  int action_chunk_size = 8;
  int action_dim = 3;
};

enum class ModelLoadMode {
  Path,
  Fd,
  Buffer,
};

std::string ModelLoadModeName(ModelLoadMode mode) {
  switch (mode) {
    case ModelLoadMode::Path:
      return "path";
    case ModelLoadMode::Fd:
      return "fd";
    case ModelLoadMode::Buffer:
      return "buffer";
  }
  return "unknown";
}

ModelLoadMode ParseModelLoadMode(const std::string& value) {
  if (value == "path") return ModelLoadMode::Path;
  if (value == "fd") return ModelLoadMode::Fd;
  if (value == "buffer") return ModelLoadMode::Buffer;
  Die("invalid --model-load-mode: " + value + " (expected path, fd, or buffer)");
}

struct Options {
  std::string model_path = "models/act_sg2002.cvimodel";
  ModelLoadMode model_load_mode = ModelLoadMode::Path;
  std::string image_path = "data/frame_000000.jpg";
  std::string params_path = "config/act_params.json";
  std::string eval_manifest_path;
  std::string dataset_root = "data";
  std::array<float, 2> state{0.0f, 0.0f};
  int runs = 1;
  int warmup = 1;
  int eval_limit = 0;
  int eval_progress = 50;
  float deadband = 0.01f;
  float eval_turn_eps = 0.005f;
  std::string eval_results_path = "results/results.json";
  bool eval_feedback_state = true;
  bool print_stage_timing = false;
};

struct MemStats {
  long vm_rss_kb = -1;
  long vm_hwm_kb = -1;
  long vm_size_kb = -1;
  long statm_rss_kb = -1;
  long statm_size_kb = -1;
  long ru_maxrss_kb = -1;
};

struct DatasetSample {
  int index = 0;
  int episode_index = -1;
  std::string image_path;
  std::array<float, 2> state{0.0f, 0.0f};
  std::array<float, 3> action{0.0f, 0.0f, 0.0f};
};

enum class TurnLabel {
  Straight,
  Left,
  Right,
};

struct TurnStats {
  int gt_left = 0;
  int gt_right = 0;
  int gt_straight_ignored = 0;
  int turn_total = 0;
  int turn_correct = 0;
  int left_correct = 0;
  int right_correct = 0;
  int turn_pred_straight = 0;
  int turn_pred_opposite = 0;
};

struct EvalSnapshot {
  std::string status = "running";
  int current = 0;
  int total = 0;
  int episode_resets = 0;
  double sum_abs = 0.0;
  double sum_sq = 0.0;
  int acc_005 = 0;
  int acc_010 = 0;
  int acc_020 = 0;
  TurnStats turn_stats;
  double elapsed_ms = 0.0;
  FrameTiming timing_total;
  int timing_frames = 0;
  bool has_first_frame = false;
  DatasetSample first_sample;
  std::vector<float> first_frame_action;
  std::vector<std::string> model_input_tensors;
  std::vector<std::string> model_output_tensors;
  std::string model_target;
};

[[noreturn]] void Die(const std::string& message) {
  Stage(std::string("die: ") + message);
  std::cerr << "error: " << message << "\n";
  std::cerr.flush();
  std::exit(1);
}

void CheckCvi(CVI_RC rc, const std::string& what) {
  if (rc != 0) {
    Stage(what + " returned error rc=" + std::to_string(rc));
    Die(what + " failed, rc=" + std::to_string(rc));
  }
  Stage(what + " ok");
}

std::string ReadFile(const std::string& path) {
  std::ifstream file(path, std::ios::binary);
  if (!file) Die("failed to open " + path);
  return std::string(std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>());
}

std::vector<float> ParseNumberArray(const std::string& text, const std::string& key) {
  const std::string needle = "\"" + key + "\"";
  size_t pos = text.find(needle);
  if (pos == std::string::npos) Die("missing JSON key: " + key);
  pos = text.find('[', pos);
  if (pos == std::string::npos) Die("missing JSON array for key: " + key);
  const size_t end = text.find(']', pos);
  if (end == std::string::npos) Die("unterminated JSON array for key: " + key);

  std::vector<float> values;
  const char* p = text.c_str() + pos + 1;
  const char* last = text.c_str() + end;
  while (p < last) {
    while (p < last && (std::isspace(static_cast<unsigned char>(*p)) || *p == ',')) ++p;
    if (p >= last) break;
    char* next = nullptr;
    const float value = std::strtof(p, &next);
    if (next == p) Die("invalid numeric value in key: " + key);
    values.push_back(value);
    p = next;
  }
  return values;
}

int ParseIntValue(const std::string& text, const std::string& key, int fallback) {
  const std::string needle = "\"" + key + "\"";
  size_t pos = text.find(needle);
  if (pos == std::string::npos) return fallback;
  pos = text.find(':', pos);
  if (pos == std::string::npos) return fallback;
  char* next = nullptr;
  const long value = std::strtol(text.c_str() + pos + 1, &next, 10);
  return next == text.c_str() + pos + 1 ? fallback : static_cast<int>(value);
}

ActParams LoadParams(const std::string& path) {
  Stage("load_params_begin path=" + path);
  const std::string text = ReadFile(path);
  ActParams p;
  p.state_q01 = ParseNumberArray(text, "state_q01");
  p.state_q99 = ParseNumberArray(text, "state_q99");
  p.action_q01 = ParseNumberArray(text, "action_q01");
  p.action_q99 = ParseNumberArray(text, "action_q99");
  p.latent = ParseNumberArray(text, "latent");
  const auto mean = ParseNumberArray(text, "image_mean");
  const auto std = ParseNumberArray(text, "image_std");
  for (int i = 0; i < 3 && i < static_cast<int>(mean.size()); ++i) p.image_mean[i] = mean[i];
  for (int i = 0; i < 3 && i < static_cast<int>(std.size()); ++i) p.image_std[i] = std[i];
  p.state_dim = ParseIntValue(text, "state_dim", p.state_dim);
  p.latent_dim = ParseIntValue(text, "latent_dim", p.latent_dim);
  p.action_chunk_size = ParseIntValue(text, "action_chunk_size", p.action_chunk_size);
  p.action_dim = ParseIntValue(text, "action_dim", p.action_dim);

  if (static_cast<int>(p.state_q01.size()) != p.state_dim ||
      static_cast<int>(p.state_q99.size()) != p.state_dim ||
      static_cast<int>(p.latent.size()) != p.latent_dim ||
      static_cast<int>(p.action_q01.size()) != p.action_dim ||
      static_cast<int>(p.action_q99.size()) != p.action_dim) {
    Die("invalid parameter dimensions in " + path);
  }
  Stage("load_params_done state_dim=" + std::to_string(p.state_dim) +
        " latent_dim=" + std::to_string(p.latent_dim) +
        " action_chunk=" + std::to_string(p.action_chunk_size) +
        " action_dim=" + std::to_string(p.action_dim));
  return p;
}

void PrintUsage(const char* argv0) {
  std::cerr
      << "Usage: " << argv0 << " [options]\n"
      << "  --model PATH       CVI cvimodel path\n"
      << "  --model-load-mode MODE  Model registration path: path, fd, or buffer\n"
      << "  --image PATH       Input RGB image path\n"
      << "  --params PATH      JSON params path\n"
      << "  --eval-manifest PATH  CSV manifest for whole-dataset evaluation\n"
      << "  --dataset-root PATH   Root used to resolve relative image paths in manifest\n"
      << "  --state L R        Raw state [left_vel right_vel]\n"
      << "  --runs N           Timed inference runs\n"
      << "  --warmup N         Warmup runs\n"
      << "  --deadband X       Straight threshold for left-right diff\n"
      << "  --eval-turn-eps X  GT/pred turn threshold for dataset evaluation\n"
      << "  --eval-limit N     Limit dataset evaluation samples, 0 = all\n"
      << "  --eval-progress N  Write progress every N samples, 0 = only at end\n"
      << "  --eval-results PATH  JSON path for eval progress and metrics\n"
      << "  --eval-open-loop-state  Use GT state for every eval frame instead of previous prediction\n"
      << "  --stage-timing       Print per-frame stage=... timing for first eval/timed run\n"
      << "                       (avg_image_decode/resize_interp/inference always printed at end)\n";
}

Options ParseArgs(int argc, char** argv) {
  Options opt;
  for (int i = 1; i < argc; ++i) {
    const std::string arg = argv[i];
    auto require_value = [&](const std::string& name) -> const char* {
      if (i + 1 >= argc) Die("missing value for " + name);
      return argv[++i];
    };
    if (arg == "--model") opt.model_path = require_value(arg);
    else if (arg == "--model-load-mode") opt.model_load_mode = ParseModelLoadMode(require_value(arg));
    else if (arg == "--image") opt.image_path = require_value(arg);
    else if (arg == "--params") opt.params_path = require_value(arg);
    else if (arg == "--eval-manifest") opt.eval_manifest_path = require_value(arg);
    else if (arg == "--dataset-root") opt.dataset_root = require_value(arg);
    else if (arg == "--runs") opt.runs = std::max(1, std::atoi(require_value(arg)));
    else if (arg == "--warmup") opt.warmup = std::max(0, std::atoi(require_value(arg)));
    else if (arg == "--eval-limit") opt.eval_limit = std::max(0, std::atoi(require_value(arg)));
    else if (arg == "--eval-progress") opt.eval_progress = std::max(0, std::atoi(require_value(arg)));
    else if (arg == "--eval-results") opt.eval_results_path = require_value(arg);
    else if (arg == "--deadband") opt.deadband = std::strtof(require_value(arg), nullptr);
    else if (arg == "--eval-turn-eps") opt.eval_turn_eps = std::strtof(require_value(arg), nullptr);
    else if (arg == "--state") {
      opt.state[0] = std::strtof(require_value(arg), nullptr);
      opt.state[1] = std::strtof(require_value(arg), nullptr);
    } else if (arg == "--eval-open-loop-state") opt.eval_feedback_state = false;
    else if (arg == "--stage-timing") opt.print_stage_timing = true;
    else if (arg == "-h" || arg == "--help") {
      PrintUsage(argv[0]);
      std::exit(0);
    } else {
      Die("unknown argument: " + arg);
    }
  }
  return opt;
}

long ParseStatusKb(const std::string& text, const std::string& key) {
  const size_t pos = text.find(key);
  if (pos == std::string::npos) return -1;
  const char* p = text.c_str() + pos + key.size();
  while (*p && !std::isdigit(static_cast<unsigned char>(*p))) ++p;
  char* next = nullptr;
  const long value = std::strtol(p, &next, 10);
  return next == p ? -1 : value;
}

MemStats ReadMemStats() {
  MemStats stats;
  {
    std::ifstream file("/proc/self/status");
    if (file) {
      const std::string text((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());
      stats.vm_rss_kb = ParseStatusKb(text, "VmRSS:");
      stats.vm_hwm_kb = ParseStatusKb(text, "VmHWM:");
      stats.vm_size_kb = ParseStatusKb(text, "VmSize:");
    }
  }
  {
    std::ifstream file("/proc/self/statm");
    long pages_size = -1;
    long pages_rss = -1;
    if (file >> pages_size >> pages_rss) {
      const long page_kb = static_cast<long>(sysconf(_SC_PAGESIZE)) / 1024;
      if (page_kb > 0) {
        stats.statm_size_kb = pages_size * page_kb;
        stats.statm_rss_kb = pages_rss * page_kb;
      }
    }
  }
  {
    struct rusage usage {};
    if (getrusage(RUSAGE_SELF, &usage) == 0) stats.ru_maxrss_kb = usage.ru_maxrss;
  }
  return stats;
}

void PrintMemStats(const std::string& label) {
  const MemStats stats = ReadMemStats();
  std::cout << "mem_" << label << "_kb:"
            << " VmRSS=" << stats.vm_rss_kb
            << " VmHWM=" << stats.vm_hwm_kb
            << " VmSize=" << stats.vm_size_kb
            << " statm_RSS=" << stats.statm_rss_kb
            << " statm_Size=" << stats.statm_size_kb
            << " ru_maxrss=" << stats.ru_maxrss_kb << "\n";
  std::cout.flush();
}

std::vector<float> PreprocessImageCpuBilinear(const stbi_uc* raw, int src_w, int src_h,
                                              const ActParams& params) {
  std::vector<float> nchw(kImageC * kImageH * kImageW);
  const float scale_x = static_cast<float>(src_w) / kImageW;
  const float scale_y = static_cast<float>(src_h) / kImageH;

  for (int y = 0; y < kImageH; ++y) {
    const float src_y = (static_cast<float>(y) + 0.5f) * scale_y - 0.5f;
    const int y0 = std::clamp(static_cast<int>(std::floor(src_y)), 0, src_h - 1);
    const int y1 = std::min(y0 + 1, src_h - 1);
    const float wy = src_y - y0;
    for (int x = 0; x < kImageW; ++x) {
      const float src_x = (static_cast<float>(x) + 0.5f) * scale_x - 0.5f;
      const int x0 = std::clamp(static_cast<int>(std::floor(src_x)), 0, src_w - 1);
      const int x1 = std::min(x0 + 1, src_w - 1);
      const float wx = src_x - x0;

      const stbi_uc* p00 = raw + (y0 * src_w + x0) * 3;
      const stbi_uc* p01 = raw + (y0 * src_w + x1) * 3;
      const stbi_uc* p10 = raw + (y1 * src_w + x0) * 3;
      const stbi_uc* p11 = raw + (y1 * src_w + x1) * 3;

      for (int c = 0; c < 3; ++c) {
        const float top = p00[c] * (1.0f - wx) + p01[c] * wx;
        const float bot = p10[c] * (1.0f - wx) + p11[c] * wx;
        const float pixel = (top * (1.0f - wy) + bot * wy) / 255.0f;
        nchw[c * kImageH * kImageW + y * kImageW + x] =
            (pixel - params.image_mean[c]) / params.image_std[c];
      }
    }
  }
  return nchw;
}

std::vector<float> LoadAndPreprocessImage(const std::string& path, const ActParams& params,
                                           FrameTiming* timing) {
  Stage("image_decode_begin path=" + path);
  const auto decode_t0 = SteadyClock::now();
  int src_w = 0, src_h = 0, src_c = 0;
  stbi_uc* raw = stbi_load(path.c_str(), &src_w, &src_h, &src_c, 3);
  if (!raw) Die("failed to decode image: " + path);
  const auto decode_t1 = SteadyClock::now();
  Stage("image_decode_done src_w=" + std::to_string(src_w) +
        " src_h=" + std::to_string(src_h) +
        " src_c=" + std::to_string(src_c));

  Stage("image_preprocess_begin resize=224x224 layout=NCHW backend=cpu");
  const auto resize_t0 = SteadyClock::now();
  std::vector<float> nchw = PreprocessImageCpuBilinear(raw, src_w, src_h, params);
  std::string resize_method = "bilinear";

  const auto resize_t1 = SteadyClock::now();
  stbi_image_free(raw);
  if (timing) {
    timing->image_decode_ms = ElapsedMs(decode_t0, decode_t1);
    timing->resize_interp_ms = ElapsedMs(resize_t0, resize_t1);
    timing->resize_method = resize_method;
  }
  Stage("image_preprocess_done values=" + std::to_string(nchw.size()) +
        " method=" + resize_method);
  return nchw;
}

std::array<float, 2> NormalizeState(const std::array<float, 2>& state, const ActParams& params) {
  std::array<float, 2> out{};
  for (int i = 0; i < 2; ++i) {
    float denom = params.state_q99[i] - params.state_q01[i];
    if (denom == 0.0f) denom = 1e-8f;
    out[i] = 2.0f * (state[i] - params.state_q01[i]) / denom - 1.0f;
  }
  return out;
}

std::vector<float> DenormalizeAction(const std::vector<float>& action, const ActParams& params) {
  std::vector<float> out(action.size());
  for (size_t i = 0; i < action.size(); ++i) {
    const int d = static_cast<int>(i % params.action_dim);
    float denom = params.action_q99[d] - params.action_q01[d];
    if (denom == 0.0f) denom = 1e-8f;
    out[i] = (action[i] + 1.0f) * 0.5f * denom + params.action_q01[d];
  }
  return out;
}

const char* TurnDecision(float left, float right, float deadband) {
  const float diff = left - right;
  if (std::abs(diff) < deadband) return "straight";
  return diff > 0.0f ? "right" : "left";
}

TurnLabel LabelFromDiff(float diff, float eps) {
  if (diff > eps) return TurnLabel::Right;
  if (diff < -eps) return TurnLabel::Left;
  return TurnLabel::Straight;
}

void UpdateTurnStats(TurnStats& stats, float gt_diff, float pred_diff, float eps) {
  const TurnLabel gt = LabelFromDiff(gt_diff, eps);
  const TurnLabel pred = LabelFromDiff(pred_diff, eps);
  if (gt == TurnLabel::Straight) {
    ++stats.gt_straight_ignored;
    return;
  }
  ++stats.turn_total;
  if (gt == TurnLabel::Left) ++stats.gt_left;
  if (gt == TurnLabel::Right) ++stats.gt_right;
  if (gt == pred) {
    ++stats.turn_correct;
    if (gt == TurnLabel::Left) ++stats.left_correct;
    if (gt == TurnLabel::Right) ++stats.right_correct;
  } else if (pred == TurnLabel::Straight) {
    ++stats.turn_pred_straight;
  } else {
    ++stats.turn_pred_opposite;
  }
}

std::string JsonEscape(const std::string& value) {
  std::string out;
  out.reserve(value.size());
  for (char ch : value) {
    if (ch == '"' || ch == '\\') out.push_back('\\');
    out.push_back(ch);
  }
  return out;
}

void WriteTextFileAtomic(const std::string& path, const std::string& content) {
  const size_t slash = path.find_last_of('/');
  if (slash != std::string::npos) {
    const std::string dir = path.substr(0, slash);
    mkdir(dir.c_str(), 0755);
  }
  const std::string tmp = path + ".tmp";
  {
    std::ofstream out(tmp, std::ios::binary);
    if (!out) Die("failed to write " + tmp);
    out << content;
  }
  if (std::rename(tmp.c_str(), path.c_str()) != 0) {
    std::ofstream out(path, std::ios::binary);
    if (!out) Die("failed to write " + path);
    out << content;
  }
}

void AppendJsonStringArray(std::ostringstream& oss, const std::string& key, const std::vector<std::string>& values) {
  oss << "  \"" << key << "\": [";
  for (size_t i = 0; i < values.size(); ++i) {
    if (i) oss << ", ";
    oss << "\"" << JsonEscape(values[i]) << "\"";
  }
  oss << "]";
}

void WriteEvalResultsJson(const Options& opt,
                          const ActParams& params,
                          const EvalSnapshot& snap,
                          const MemStats* end_mem) {
  std::ostringstream oss;
  oss << std::fixed << std::setprecision(6);
  const int done = snap.current;
  const double n = done > 0 ? static_cast<double>(done) : 0.0;
  const double diff_mae = n > 0.0 ? snap.sum_abs / n : 0.0;
  const double diff_rmse = n > 0.0 ? std::sqrt(snap.sum_sq / n) : 0.0;
  const double turn_acc =
      snap.turn_stats.turn_total > 0
          ? static_cast<double>(snap.turn_stats.turn_correct) / snap.turn_stats.turn_total
          : 0.0;
  const double left_acc = snap.turn_stats.gt_left > 0
                              ? static_cast<double>(snap.turn_stats.left_correct) / snap.turn_stats.gt_left
                              : 0.0;
  const double right_acc = snap.turn_stats.gt_right > 0
                               ? static_cast<double>(snap.turn_stats.right_correct) / snap.turn_stats.gt_right
                               : 0.0;
  const double avg_ms = done > 0 ? snap.elapsed_ms / done : 0.0;
  const double percent = snap.total > 0 ? 100.0 * done / snap.total : 0.0;

  oss << "{\n";
  oss << "  \"status\": \"" << JsonEscape(snap.status) << "\",\n";
  oss << "  \"progress\": {\"current\": " << done << ", \"total\": " << snap.total
      << ", \"percent\": " << percent << "},\n";
  oss << "  \"model\": \"" << JsonEscape(opt.model_path) << "\",\n";
  oss << "  \"manifest\": \"" << JsonEscape(opt.eval_manifest_path) << "\",\n";
  oss << "  \"dataset_root\": \"" << JsonEscape(opt.dataset_root) << "\",\n";
  oss << "  \"eval_state_mode\": \""
      << (opt.eval_feedback_state ? "closed_loop_feedback_state" : "open_loop_gt_state") << "\",\n";
  oss << "  \"episode_resets\": " << snap.episode_resets << ",\n";
  oss << "  \"model_target\": \"" << JsonEscape(snap.model_target) << "\",\n";
  AppendJsonStringArray(oss, "model_input_tensors", snap.model_input_tensors);
  oss << ",\n";
  AppendJsonStringArray(oss, "model_output_tensors", snap.model_output_tensors);
  oss << ",\n";

  if (snap.has_first_frame) {
    const float left = snap.first_frame_action[0];
    const float right = snap.first_frame_action[1];
    const float gripper =
        params.action_dim > 2 && snap.first_frame_action.size() > 2 ? snap.first_frame_action[2] : 0.0f;
    oss << "  \"first_frame\": {\n";
    oss << "    \"index\": " << snap.first_sample.index << ",\n";
    oss << "    \"episode_index\": " << snap.first_sample.episode_index << ",\n";
    oss << "    \"image_path\": \"" << JsonEscape(snap.first_sample.image_path) << "\",\n";
    oss << "    \"first_step\": {\n";
    oss << "      \"left_vel\": " << left << ",\n";
    oss << "      \"right_vel\": " << right << ",\n";
    oss << "      \"gripper_target\": " << gripper << ",\n";
    oss << "      \"wheel_diff\": " << (left - right) << ",\n";
    oss << "      \"decision\": \"" << TurnDecision(left, right, opt.deadband) << "\"\n";
    oss << "    },\n";
    oss << "    \"action_chunk\": [\n";
    bool first_chunk = true;
    for (int t = 0; t < params.action_chunk_size; ++t) {
      const size_t off = static_cast<size_t>(t) * params.action_dim;
      if (off + 1 >= snap.first_frame_action.size()) break;
      const float step_left = snap.first_frame_action[off + 0];
      const float step_right = snap.first_frame_action[off + 1];
      const float step_gripper =
          params.action_dim > 2 && off + 2 < snap.first_frame_action.size() ? snap.first_frame_action[off + 2] : 0.0f;
      if (!first_chunk) oss << ",\n";
      first_chunk = false;
      oss << "      {\"step\": " << t
          << ", \"left_vel\": " << step_left
          << ", \"right_vel\": " << step_right
          << ", \"gripper_target\": " << step_gripper
          << ", \"wheel_diff\": " << (step_left - step_right)
          << ", \"decision\": \"" << TurnDecision(step_left, step_right, opt.deadband) << "\"}";
    }
    if (!first_chunk) oss << "\n";
    oss << "    ]\n";
    oss << "  },\n";
  }

  oss << "  \"metrics\": {\n";
  oss << "    \"samples_done\": " << done << ",\n";
  oss << "    \"diff_mae\": " << diff_mae << ",\n";
  oss << "    \"diff_rmse\": " << diff_rmse << ",\n";
  oss << "    \"diff_acc_abs_le_0.005\": " << (n > 0.0 ? static_cast<double>(snap.acc_005) / n : 0.0) << ",\n";
  oss << "    \"diff_acc_abs_le_0.010\": " << (n > 0.0 ? static_cast<double>(snap.acc_010) / n : 0.0) << ",\n";
  oss << "    \"diff_acc_abs_le_0.020\": " << (n > 0.0 ? static_cast<double>(snap.acc_020) / n : 0.0) << ",\n";
  oss << "    \"eval_turn_eps\": " << opt.eval_turn_eps << ",\n";
  oss << "    \"gt_left\": " << snap.turn_stats.gt_left << ",\n";
  oss << "    \"gt_right\": " << snap.turn_stats.gt_right << ",\n";
  oss << "    \"gt_straight_ignored\": " << snap.turn_stats.gt_straight_ignored << ",\n";
  oss << "    \"turn_total\": " << snap.turn_stats.turn_total << ",\n";
  oss << "    \"turn_correct\": " << snap.turn_stats.turn_correct << ",\n";
  oss << "    \"turn_accuracy_ignore_gt_straight\": " << turn_acc << ",\n";
  oss << "    \"left_turn_accuracy\": " << left_acc << ",\n";
  oss << "    \"right_turn_accuracy\": " << right_acc << ",\n";
  oss << "    \"turn_pred_straight\": " << snap.turn_stats.turn_pred_straight << ",\n";
  oss << "    \"turn_pred_opposite\": " << snap.turn_stats.turn_pred_opposite << "\n";
  oss << "  },\n";
  const double timing_n = snap.timing_frames > 0 ? static_cast<double>(snap.timing_frames) : 0.0;
  oss << "  \"timing\": {\n";
  oss << "    \"elapsed_ms\": " << snap.elapsed_ms << ",\n";
  oss << "    \"avg_ms_per_frame\": " << avg_ms << ",\n";
  oss << "    \"timing_frames\": " << snap.timing_frames << ",\n";
  oss << "    \"avg_image_decode_ms\": " << (timing_n > 0.0 ? snap.timing_total.image_decode_ms / timing_n : 0.0)
      << ",\n";
  oss << "    \"avg_resize_interp_ms\": " << (timing_n > 0.0 ? snap.timing_total.resize_interp_ms / timing_n : 0.0)
      << ",\n";
  oss << "    \"avg_inference_ms\": " << (timing_n > 0.0 ? snap.timing_total.inference_ms / timing_n : 0.0) << ",\n";
  oss << "    \"avg_fill_inputs_ms\": " << (timing_n > 0.0 ? snap.timing_total.fill_inputs_ms / timing_n : 0.0)
      << ",\n";
  oss << "    \"avg_postprocess_ms\": " << (timing_n > 0.0 ? snap.timing_total.postprocess_ms / timing_n : 0.0)
      << ",\n";
  oss << "    \"avg_pipeline_ms\": " << (timing_n > 0.0 ? snap.timing_total.PipelineMs() / timing_n : 0.0) << "\n";
  oss << "  }";

  if (end_mem) {
    oss << ",\n  \"memory\": {\n";
    oss << "    \"VmRSS_kb\": " << end_mem->vm_rss_kb << ",\n";
    oss << "    \"VmHWM_kb\": " << end_mem->vm_hwm_kb << ",\n";
    oss << "    \"VmSize_kb\": " << end_mem->vm_size_kb << ",\n";
    oss << "    \"statm_RSS_kb\": " << end_mem->statm_rss_kb << ",\n";
    oss << "    \"statm_Size_kb\": " << end_mem->statm_size_kb << ",\n";
    oss << "    \"ru_maxrss_kb\": " << end_mem->ru_maxrss_kb << "\n";
    oss << "  }";
  }

  oss << "\n}\n";
  WriteTextFileAtomic(opt.eval_results_path, oss.str());
}

void PrintFrameWheelGtPred(int frame_no, int sample_index, float gt_left, float gt_right, float pred_left,
                           float pred_right) {
  std::cout << std::fixed << std::setprecision(6) << "frame=" << frame_no << " index=" << sample_index
            << " gt_left=" << gt_left << " gt_right=" << gt_right << " pred_left=" << pred_left
            << " pred_right=" << pred_right << "\n";
  std::cout.flush();
}

void PrintEvalMetrics(const Options& opt, const EvalSnapshot& snap) {
  const int done = snap.current;
  const double n = done > 0 ? static_cast<double>(done) : 0.0;
  std::cout << std::fixed << std::setprecision(6);
  std::cout << "samples: " << done << "/" << snap.total << "\n";
  std::cout << "eval_state_mode: " << (opt.eval_feedback_state ? "closed_loop_feedback_state" : "open_loop_gt_state")
            << "\n";
  if (opt.eval_feedback_state) std::cout << "episode_resets: " << snap.episode_resets << "\n";
  if (n > 0.0) {
    std::cout << "diff_mae: " << (snap.sum_abs / n) << "\n";
    std::cout << "diff_rmse: " << std::sqrt(snap.sum_sq / n) << "\n";
    std::cout << "diff_acc_abs_le_0.005: " << (static_cast<double>(snap.acc_005) / n) << "\n";
    std::cout << "diff_acc_abs_le_0.010: " << (static_cast<double>(snap.acc_010) / n) << "\n";
    std::cout << "diff_acc_abs_le_0.020: " << (static_cast<double>(snap.acc_020) / n) << "\n";
  }
  std::cout << "eval_turn_eps: " << opt.eval_turn_eps << "\n";
  std::cout << "gt_left: " << snap.turn_stats.gt_left << "\n";
  std::cout << "gt_right: " << snap.turn_stats.gt_right << "\n";
  std::cout << "gt_straight_ignored: " << snap.turn_stats.gt_straight_ignored << "\n";
  std::cout << "turn_total: " << snap.turn_stats.turn_total << "\n";
  std::cout << "turn_correct: " << snap.turn_stats.turn_correct << "\n";
  std::cout << "turn_accuracy_ignore_gt_straight: "
            << (snap.turn_stats.turn_total ? static_cast<double>(snap.turn_stats.turn_correct) / snap.turn_stats.turn_total
                                           : 0.0)
            << "\n";
  std::cout << "left_turn_accuracy: "
            << (snap.turn_stats.gt_left ? static_cast<double>(snap.turn_stats.left_correct) / snap.turn_stats.gt_left
                                        : 0.0)
            << "\n";
  std::cout << "right_turn_accuracy: "
            << (snap.turn_stats.gt_right ? static_cast<double>(snap.turn_stats.right_correct) / snap.turn_stats.gt_right
                                         : 0.0)
            << "\n";
  std::cout << "turn_pred_straight: " << snap.turn_stats.turn_pred_straight << "\n";
  std::cout << "turn_pred_opposite: " << snap.turn_stats.turn_pred_opposite << "\n";
  PrintFrameTimingSummary(snap.timing_total, snap.timing_frames);
  std::cout.flush();
}

std::vector<std::string> SplitCsvLine(const std::string& line) {
  std::vector<std::string> fields;
  std::string field;
  bool quoted = false;
  for (char ch : line) {
    if (ch == '"') quoted = !quoted;
    else if (ch == ',' && !quoted) {
      fields.push_back(field);
      field.clear();
    } else {
      field.push_back(ch);
    }
  }
  fields.push_back(field);
  return fields;
}

float ParseFloatField(const std::string& value, const std::string& name, int line_no) {
  char* end = nullptr;
  const float parsed = std::strtof(value.c_str(), &end);
  if (end == value.c_str()) {
    Die("invalid float field " + name + " at manifest line " + std::to_string(line_no));
  }
  return parsed;
}

std::string JoinPath(const std::string& root, const std::string& path) {
  if (path.empty() || path[0] == '/') return path;
  if (root.empty() || root == ".") return path;
  if (root.back() == '/') return root + path;
  return root + "/" + path;
}

std::vector<DatasetSample> LoadEvalManifest(const std::string& path, const std::string& dataset_root) {
  Stage("load_eval_manifest_begin path=" + path + " dataset_root=" + dataset_root);
  std::ifstream file(path);
  if (!file) Die("failed to open eval manifest: " + path);

  std::vector<DatasetSample> samples;
  std::string line;
  int line_no = 0;
  bool has_episode_index = false;
  while (std::getline(file, line)) {
    ++line_no;
    if (line.empty()) continue;
    if (line_no == 1 && line.find("image_path") != std::string::npos) {
      has_episode_index = line.find("episode_index") != std::string::npos;
      continue;
    }

    const std::vector<std::string> fields = SplitCsvLine(line);
    const size_t expected = has_episode_index ? 8 : 7;
    if (fields.size() < expected) Die("bad CSV line " + std::to_string(line_no));

    DatasetSample sample;
    sample.index = static_cast<int>(ParseFloatField(fields[0], "index", line_no));
    size_t offset = 1;
    if (has_episode_index) {
      sample.episode_index = static_cast<int>(ParseFloatField(fields[1], "episode_index", line_no));
      offset = 2;
    }
    sample.image_path = JoinPath(dataset_root, fields[offset + 0]);
    sample.state[0] = ParseFloatField(fields[offset + 1], "state_left", line_no);
    sample.state[1] = ParseFloatField(fields[offset + 2], "state_right", line_no);
    sample.action[0] = ParseFloatField(fields[offset + 3], "gt_left", line_no);
    sample.action[1] = ParseFloatField(fields[offset + 4], "gt_right", line_no);
    sample.action[2] = ParseFloatField(fields[offset + 5], "gt_gripper", line_no);
    samples.push_back(std::move(sample));
  }
  if (samples.empty()) Die("eval manifest has no samples: " + path);
  Stage("load_eval_manifest_done samples=" + std::to_string(samples.size()));
  return samples;
}

uint16_t FloatToBf16(float value) {
  uint32_t bits = 0;
  std::memcpy(&bits, &value, sizeof(bits));
  const uint32_t lsb = (bits >> 16) & 1U;
  const uint32_t rounding_bias = 0x7FFFU + lsb;
  return static_cast<uint16_t>((bits + rounding_bias) >> 16);
}

float Bf16ToFloat(uint16_t value) {
  const uint32_t bits = static_cast<uint32_t>(value) << 16;
  float out = 0.0f;
  std::memcpy(&out, &bits, sizeof(out));
  return out;
}

const char* FmtName(CVI_FMT fmt) {
  switch (fmt) {
    case CVI_FMT_FP32:
      return "FP32";
    case CVI_FMT_INT32:
      return "INT32";
    case CVI_FMT_UINT32:
      return "UINT32";
    case CVI_FMT_BF16:
      return "BF16";
    case CVI_FMT_INT16:
      return "INT16";
    case CVI_FMT_UINT16:
      return "UINT16";
    case CVI_FMT_INT8:
      return "INT8";
    case CVI_FMT_UINT8:
      return "UINT8";
    default:
      return "UNKNOWN";
  }
}

std::string ShapeString(const CVI_SHAPE& shape) {
  std::ostringstream oss;
  oss << "[";
  for (size_t i = 0; i < shape.dim_size; ++i) {
    if (i) oss << ",";
    oss << shape.dim[i];
  }
  oss << "]";
  return oss.str();
}

std::string TensorDesc(const CVI_TENSOR& tensor) {
  std::ostringstream oss;
  oss << (tensor.name ? tensor.name : "(unnamed)")
      << " shape=" << ShapeString(tensor.shape)
      << " fmt=" << FmtName(tensor.fmt)
      << " count=" << tensor.count
      << " bytes=" << CVI_NN_TensorSize(const_cast<CVI_TENSOR*>(&tensor))
      << " qscale=" << tensor.qscale
      << " zp=" << tensor.zero_point;
  return oss.str();
}

std::vector<std::string> CollectTensorDescs(CVI_TENSOR* tensors, int32_t num) {
  std::vector<std::string> out;
  out.reserve(static_cast<size_t>(num));
  for (int32_t i = 0; i < num; ++i) out.push_back(TensorDesc(tensors[i]));
  return out;
}

void PrintTensors(const char* label, CVI_TENSOR* tensors, int32_t num) {
  std::cout << label << ":\n";
  for (int32_t i = 0; i < num; ++i) {
    std::cout << "  [" << i << "] " << TensorDesc(tensors[i]) << "\n";
  }
  std::cout.flush();
}

void PrintFirstStep(const std::vector<float>& action, const ActParams& params, float deadband) {
  if (action.size() < static_cast<size_t>(params.action_dim)) Die("model output has fewer than action_dim values");
  const float left = action[0];
  const float right = action[1];
  const float gripper = params.action_dim > 2 ? action[2] : 0.0f;
  std::cout << std::setprecision(8)
            << "first_step: left_vel=" << left
            << " right_vel=" << right
            << " gripper_target=" << gripper
            << " diff=" << (left - right)
            << " decision=" << TurnDecision(left, right, deadband) << "\n";
  std::cout.flush();
}

void PrintChunk(const std::vector<float>& action, const ActParams& params, float deadband) {
  std::cout << "action_chunk:\n";
  for (int t = 0; t < params.action_chunk_size; ++t) {
    const size_t off = static_cast<size_t>(t) * params.action_dim;
    if (off + 1 >= action.size()) break;
    const float left = action[off + 0];
    const float right = action[off + 1];
    const float gripper = params.action_dim > 2 && off + 2 < action.size() ? action[off + 2] : 0.0f;
    std::cout << "  [" << t << "] left_vel=" << left
              << " right_vel=" << right
              << " gripper_target=" << gripper
              << " diff=" << (left - right)
              << " decision=" << TurnDecision(left, right, deadband) << "\n";
  }
  std::cout.flush();
}

CVI_TENSOR* FindInput(CVI_TENSOR* inputs, int32_t input_num, const char* name, size_t fallback_count) {
  Stage(std::string("find_input_begin name=") + name + " fallback_count=" + std::to_string(fallback_count));
  if (CVI_TENSOR* by_name = CVI_NN_GetTensorByName(name, inputs, input_num)) {
    Stage(std::string("find_input_by_name_done name=") + name + " desc=" + TensorDesc(*by_name));
    return by_name;
  }
  for (int32_t i = 0; i < input_num; ++i) {
    if (inputs[i].count == fallback_count) {
      Stage(std::string("find_input_by_count_done name=") + name + " index=" + std::to_string(i) +
            " desc=" + TensorDesc(inputs[i]));
      return &inputs[i];
    }
  }
  Die(std::string("missing input tensor: ") + name);
}

CVI_TENSOR* FindOutput(CVI_TENSOR* outputs, int32_t output_num, const char* name, size_t fallback_count) {
  Stage(std::string("find_output_begin name=") + name + " fallback_count=" + std::to_string(fallback_count));
  if (CVI_TENSOR* by_name = CVI_NN_GetTensorByName(name, outputs, output_num)) {
    Stage(std::string("find_output_by_name_done name=") + name + " desc=" + TensorDesc(*by_name));
    return by_name;
  }
  for (int32_t i = 0; i < output_num; ++i) {
    if (outputs[i].count == fallback_count) {
      Stage(std::string("find_output_by_count_done name=") + name + " index=" + std::to_string(i) +
            " desc=" + TensorDesc(outputs[i]));
      return &outputs[i];
    }
  }
  if (output_num > 0) {
    Stage(std::string("find_output_fallback_first name=") + name + " desc=" + TensorDesc(outputs[0]));
    return &outputs[0];
  }
  Die(std::string("missing output tensor: ") + name);
}

void* TensorPtrOrDie(CVI_TENSOR* tensor) {
  Stage(std::string("tensor_ptr_begin ") + TensorDesc(*tensor));
  void* ptr = CVI_NN_TensorPtr(tensor);
  if (!ptr) ptr = tensor->sys_mem;
  if (!ptr) Die(std::string("tensor has no host memory: ") + (tensor->name ? tensor->name : "(unnamed)"));
  std::ostringstream oss;
  oss << "tensor_ptr_done name=" << (tensor->name ? tensor->name : "(unnamed)") << " ptr=" << ptr;
  Stage(oss.str());
  return ptr;
}

void FillTensor(CVI_TENSOR* tensor, const std::vector<float>& values) {
  Stage(std::string("fill_tensor_begin values=") + std::to_string(values.size()) + " " + TensorDesc(*tensor));
  if (tensor->count < values.size()) {
    Die(std::string("tensor too small: ") + TensorDesc(*tensor));
  }
  void* ptr = TensorPtrOrDie(tensor);
  const float qscale = tensor->qscale == 0.0f ? 1.0f : tensor->qscale;
  const int zp = tensor->zero_point;

  switch (tensor->fmt) {
    case CVI_FMT_FP32: {
      std::memcpy(ptr, values.data(), values.size() * sizeof(float));
      break;
    }
    case CVI_FMT_BF16: {
      auto* dst = static_cast<uint16_t*>(ptr);
      for (size_t i = 0; i < values.size(); ++i) dst[i] = FloatToBf16(values[i]);
      break;
    }
    case CVI_FMT_INT8: {
      auto* dst = static_cast<int8_t*>(ptr);
      for (size_t i = 0; i < values.size(); ++i) {
        const int q = static_cast<int>(std::lrint(values[i] * qscale + zp));
        dst[i] = static_cast<int8_t>(std::clamp(q, -128, 127));
      }
      break;
    }
    case CVI_FMT_UINT8: {
      auto* dst = static_cast<uint8_t*>(ptr);
      for (size_t i = 0; i < values.size(); ++i) {
        const int q = static_cast<int>(std::lrint(values[i] * qscale + zp));
        dst[i] = static_cast<uint8_t>(std::clamp(q, 0, 255));
      }
      break;
    }
    default:
      Die(std::string("unsupported input tensor fmt: ") + FmtName(tensor->fmt));
  }
  Stage(std::string("fill_tensor_done name=") + (tensor->name ? tensor->name : "(unnamed)"));
}

std::vector<float> ReadTensor(CVI_TENSOR* tensor, size_t count) {
  Stage(std::string("read_tensor_begin count=") + std::to_string(count) + " " + TensorDesc(*tensor));
  if (tensor->count < count) Die(std::string("output tensor too small: ") + TensorDesc(*tensor));
  const void* ptr = TensorPtrOrDie(tensor);
  std::vector<float> out(count);
  const float qscale = tensor->qscale == 0.0f ? 1.0f : tensor->qscale;
  const int zp = tensor->zero_point;

  switch (tensor->fmt) {
    case CVI_FMT_FP32: {
      const auto* src = static_cast<const float*>(ptr);
      std::copy(src, src + count, out.begin());
      break;
    }
    case CVI_FMT_BF16: {
      const auto* src = static_cast<const uint16_t*>(ptr);
      for (size_t i = 0; i < count; ++i) out[i] = Bf16ToFloat(src[i]);
      break;
    }
    case CVI_FMT_INT8: {
      const auto* src = static_cast<const int8_t*>(ptr);
      for (size_t i = 0; i < count; ++i) out[i] = (static_cast<int>(src[i]) - zp) / qscale;
      break;
    }
    case CVI_FMT_UINT8: {
      const auto* src = static_cast<const uint8_t*>(ptr);
      for (size_t i = 0; i < count; ++i) out[i] = (static_cast<int>(src[i]) - zp) / qscale;
      break;
    }
    default:
      Die(std::string("unsupported output tensor fmt: ") + FmtName(tensor->fmt));
  }
  Stage(std::string("read_tensor_done name=") + (tensor->name ? tensor->name : "(unnamed)") +
        " values=" + std::to_string(out.size()));
  return out;
}

std::vector<int8_t> ReadModelFile(const std::string& path) {
  Stage("model_read_buffer_begin path=" + path);
  std::ifstream file(path, std::ios::binary | std::ios::ate);
  if (!file) Die("failed to open model file: " + path);

  const std::streamoff end = file.tellg();
  if (end <= 0 || end > std::numeric_limits<uint32_t>::max()) {
    Die("invalid model file size: " + path);
  }

  std::vector<int8_t> data(static_cast<size_t>(end));
  file.seekg(0, std::ios::beg);
  if (!file.read(reinterpret_cast<char*>(data.data()), data.size())) {
    Die("failed to read model file: " + path);
  }

  Stage("model_read_buffer_done bytes=" + std::to_string(data.size()));
  return data;
}

class CviActRunner {
 public:
  explicit CviActRunner(const std::string& model_path, ModelLoadMode load_mode, const ActParams& params)
      : params_(params) {
    Stage("model_register_begin path=" + model_path +
          " load_mode=" + ModelLoadModeName(load_mode));
    RegisterModel(model_path, load_mode);
    Stage("model_register_done");
    Stage("get_input_output_tensors_begin");
    CheckCvi(CVI_NN_GetInputOutputTensors(model_, &inputs_, &input_num_, &outputs_, &output_num_),
             "CVI_NN_GetInputOutputTensors");
    Stage("get_input_output_tensors_done inputs=" + std::to_string(input_num_) +
          " outputs=" + std::to_string(output_num_));
    Stage("find_required_tensors_begin");
    image_ = FindInput(inputs_, input_num_, "image", kImageC * kImageH * kImageW);
    state_ = FindInput(inputs_, input_num_, "state", params_.state_dim);
    latent_ = FindInput(inputs_, input_num_, "latent", params_.latent_dim);
    action_ = FindOutput(outputs_, output_num_, "action",
                         params_.action_chunk_size * params_.action_dim);
    Stage("find_required_tensors_done");
  }

  ~CviActRunner() {
    if (model_) {
      Stage("model_cleanup_begin");
      CVI_NN_CleanupModel(model_);
      model_ = nullptr;
      Stage("model_cleanup_done");
    }
  }

  CviActRunner(const CviActRunner&) = delete;
  CviActRunner& operator=(const CviActRunner&) = delete;

  void PrintModelTensors() const {
    PrintTensors("inputs", inputs_, input_num_);
    PrintTensors("outputs", outputs_, output_num_);
    std::cout << "model_target: " << CVI_NN_GetModelTarget(model_) << "\n";
    std::cout.flush();
  }

  void CollectModelTensorInfo(std::vector<std::string>* input_descs,
                              std::vector<std::string>* output_descs,
                              std::string* model_target) const {
    if (input_descs) *input_descs = CollectTensorDescs(inputs_, input_num_);
    if (output_descs) *output_descs = CollectTensorDescs(outputs_, output_num_);
    if (model_target) {
      const char* target = CVI_NN_GetModelTarget(model_);
      *model_target = target ? target : "";
    }
  }

  std::vector<float> Run(const std::string& image_path, const std::array<float, 2>& raw_state,
                         FrameTiming* timing = nullptr) {
    FrameTiming local_timing;
    FrameTiming* frame_timing = timing ? timing : &local_timing;
    frame_timing->fill_inputs_ms = 0.0;
    frame_timing->inference_ms = 0.0;
    frame_timing->postprocess_ms = 0.0;

    const int run_id = ++run_id_;
    Stage("run_begin id=" + std::to_string(run_id) +
          " image=" + image_path +
          " raw_state=[" + std::to_string(raw_state[0]) + "," + std::to_string(raw_state[1]) + "]");
    std::vector<float> image = LoadAndPreprocessImage(image_path, params_, frame_timing);
    Stage("state_normalize_begin id=" + std::to_string(run_id));
    const std::array<float, 2> state_norm = NormalizeState(raw_state, params_);
    std::vector<float> state = {state_norm[0], state_norm[1]};
    Stage("state_normalize_done id=" + std::to_string(run_id) +
          " state_norm=[" + std::to_string(state[0]) + "," + std::to_string(state[1]) + "]");

    const auto fill_t0 = SteadyClock::now();
    Stage("fill_image_begin id=" + std::to_string(run_id));
    FillTensor(image_, image);
    Stage("fill_image_done id=" + std::to_string(run_id));
    Stage("fill_state_begin id=" + std::to_string(run_id));
    FillTensor(state_, state);
    Stage("fill_state_done id=" + std::to_string(run_id));
    Stage("fill_latent_begin id=" + std::to_string(run_id));
    FillTensor(latent_, params_.latent);
    Stage("fill_latent_done id=" + std::to_string(run_id));
    frame_timing->fill_inputs_ms = ElapsedMs(fill_t0, SteadyClock::now());

    const auto infer_t0 = SteadyClock::now();
    Stage("forward_begin id=" + std::to_string(run_id));
    CheckCvi(CVI_NN_Forward(model_, inputs_, input_num_, outputs_, output_num_), "CVI_NN_Forward");
    Stage("forward_done id=" + std::to_string(run_id));
    frame_timing->inference_ms = ElapsedMs(infer_t0, SteadyClock::now());

    const auto post_t0 = SteadyClock::now();
    const size_t action_count = static_cast<size_t>(params_.action_chunk_size) * params_.action_dim;
    Stage("read_action_begin id=" + std::to_string(run_id));
    std::vector<float> action_norm = ReadTensor(action_, action_count);
    Stage("read_action_done id=" + std::to_string(run_id));
    Stage("denormalize_action_begin id=" + std::to_string(run_id));
    std::vector<float> action = DenormalizeAction(action_norm, params_);
    Stage("denormalize_action_done id=" + std::to_string(run_id));
    frame_timing->postprocess_ms = ElapsedMs(post_t0, SteadyClock::now());
    Stage("run_done id=" + std::to_string(run_id));
    return action;
  }

 private:
  void RegisterModel(const std::string& model_path, ModelLoadMode load_mode) {
    switch (load_mode) {
      case ModelLoadMode::Path:
        CheckCvi(CVI_NN_RegisterModel(model_path.c_str(), &model_), "CVI_NN_RegisterModel");
        return;
      case ModelLoadMode::Fd: {
        Stage("model_open_fd_begin path=" + model_path);
        const int fd = open(model_path.c_str(), O_RDONLY);
        if (fd < 0) Die("failed to open model fd: " + model_path);
        Stage("model_open_fd_done fd=" + std::to_string(fd));
        const CVI_RC rc = CVI_NN_RegisterModelFromFd(fd, 0, &model_);
        close(fd);
        CheckCvi(rc, "CVI_NN_RegisterModelFromFd");
        return;
      }
      case ModelLoadMode::Buffer:
        model_buffer_ = ReadModelFile(model_path);
        CheckCvi(CVI_NN_RegisterModelFromBuffer(
                     model_buffer_.data(),
                     static_cast<uint32_t>(model_buffer_.size()),
                     &model_),
                 "CVI_NN_RegisterModelFromBuffer");
        return;
    }
  }

  CVI_MODEL_HANDLE model_ = nullptr;
  CVI_TENSOR* inputs_ = nullptr;
  int32_t input_num_ = 0;
  CVI_TENSOR* outputs_ = nullptr;
  int32_t output_num_ = 0;
  CVI_TENSOR* image_ = nullptr;
  CVI_TENSOR* state_ = nullptr;
  CVI_TENSOR* latent_ = nullptr;
  CVI_TENSOR* action_ = nullptr;
  const ActParams& params_;
  std::vector<int8_t> model_buffer_;
  int run_id_ = 0;
};

int EvaluateManifest(CviActRunner& runner, const ActParams& params, const Options& opt) {
  Stage("evaluate_manifest_begin");
  const std::vector<DatasetSample> all_samples = LoadEvalManifest(opt.eval_manifest_path, opt.dataset_root);
  const int sample_count =
      opt.eval_limit > 0 ? std::min<int>(opt.eval_limit, all_samples.size()) : static_cast<int>(all_samples.size());

  EvalSnapshot snap;
  snap.total = sample_count;
  runner.CollectModelTensorInfo(&snap.model_input_tensors, &snap.model_output_tensors, &snap.model_target);
  runner.PrintModelTensors();

  std::array<float, 2> feedback_state{0.0f, 0.0f};
  int prev_episode = std::numeric_limits<int>::min();

  WriteEvalResultsJson(opt, params, snap, nullptr);

  const auto t0 = std::chrono::steady_clock::now();
  for (int i = 0; i < sample_count; ++i) {
    Stage("eval_sample_begin index=" + std::to_string(i));
    DatasetSample sample = all_samples[i];
    const bool new_episode = sample.episode_index != prev_episode;
    if (opt.eval_feedback_state && (i == 0 || new_episode)) {
      feedback_state = sample.state;
      ++snap.episode_resets;
    } else if (opt.eval_feedback_state) {
      sample.state = feedback_state;
    }
    prev_episode = sample.episode_index;

    FrameTiming frame_timing;
    std::vector<float> pred = runner.Run(sample.image_path, sample.state, &frame_timing);
    if (pred.size() < 2) Die("model output has fewer than 2 action values");
    snap.timing_total.Add(frame_timing);
    ++snap.timing_frames;
    if (opt.print_stage_timing && i == 0) {
      PrintFrameTimingDetail(true, frame_timing);
    }

    const float pred_diff = pred[0] - pred[1];
    const float gt_diff = sample.action[0] - sample.action[1];
    const float err = pred_diff - gt_diff;
    snap.sum_abs += std::abs(err);
    snap.sum_sq += static_cast<double>(err) * err;
    if (std::abs(err) <= 0.005f) ++snap.acc_005;
    if (std::abs(err) <= 0.010f) ++snap.acc_010;
    if (std::abs(err) <= 0.020f) ++snap.acc_020;
    UpdateTurnStats(snap.turn_stats, gt_diff, pred_diff, opt.eval_turn_eps);
    PrintFrameWheelGtPred(i, sample.index, sample.action[0], sample.action[1], pred[0], pred[1]);

    if (i == 0) {
      snap.has_first_frame = true;
      snap.first_sample = sample;
      snap.first_frame_action = pred;
      PrintFirstStep(pred, params, opt.deadband);
      PrintChunk(pred, params, opt.deadband);
    }

    if (opt.eval_feedback_state) feedback_state = {pred[0], pred[1]};

    snap.current = i + 1;
    const auto now = std::chrono::steady_clock::now();
    snap.elapsed_ms = std::chrono::duration<double, std::milli>(now - t0).count();

    const bool should_report =
        opt.eval_progress > 0 && ((i + 1) % opt.eval_progress == 0 || i + 1 == sample_count);
    if (should_report) {
      std::cout << "eval_progress: " << (i + 1) << "/" << sample_count << "\n";
      std::cout.flush();
      WriteEvalResultsJson(opt, params, snap, nullptr);
    }

    Stage("eval_sample_done index=" + std::to_string(i));
  }

  snap.status = "completed";
  snap.current = sample_count;
  const double avg_ms = sample_count > 0 ? snap.elapsed_ms / sample_count : 0.0;
  const MemStats end_mem = ReadMemStats();
  WriteEvalResultsJson(opt, params, snap, &end_mem);

  PrintEvalMetrics(opt, snap);
  PrintStageTiming(
      opt.print_stage_timing,
      "eval",
      snap.elapsed_ms,
      "frames=" + std::to_string(sample_count) + " avg_ms=" + FormatMs(avg_ms));
  Stage("evaluate_manifest_done");
  return 0;
}

}  // namespace

int main(int argc, char** argv) {
  InstallFatalSignalHandlers();
  Stage("main_begin argc=" + std::to_string(argc));
  try {
    Stage("parse_args_begin");
    Options opt = ParseArgs(argc, argv);
    Stage("parse_args_done model=" + opt.model_path +
          " params=" + opt.params_path +
          " image=" + opt.image_path +
          " runs=" + std::to_string(opt.runs) +
          " warmup=" + std::to_string(opt.warmup));
    ActParams params = LoadParams(opt.params_path);
    PrintMemStats("start");

    Stage("runner_create_begin");
    const auto load_t0 = std::chrono::steady_clock::now();
    std::cout << "preprocess_backend: cpu\n";
    std::cout.flush();
    CviActRunner runner(opt.model_path, opt.model_load_mode, params);
    const auto load_t1 = std::chrono::steady_clock::now();
    Stage("runner_create_done");
    PrintStageTiming(opt.print_stage_timing, "model_load",
                     std::chrono::duration<double, std::milli>(load_t1 - load_t0).count());
    PrintMemStats("after_model_load");

    if (!opt.eval_manifest_path.empty()) {
      Stage("eval_manifest_mode_begin path=" + opt.eval_manifest_path);
      const int rc = EvaluateManifest(runner, params, opt);
      PrintMemStats("end");
      Stage("eval_manifest_mode_done rc=" + std::to_string(rc));
      return rc;
    }

    Stage("warmup_begin count=" + std::to_string(opt.warmup));
    const auto warmup_t0 = std::chrono::steady_clock::now();
    for (int i = 0; i < opt.warmup; ++i) {
      Stage("warmup_iter_begin index=" + std::to_string(i));
      (void)runner.Run(opt.image_path, opt.state);
      Stage("warmup_iter_done index=" + std::to_string(i));
    }
    const auto warmup_t1 = std::chrono::steady_clock::now();
    Stage("warmup_done");
    if (opt.warmup > 0) {
      PrintStageTiming(
          opt.print_stage_timing,
          "warmup",
          std::chrono::duration<double, std::milli>(warmup_t1 - warmup_t0).count(),
          "runs=" + std::to_string(opt.warmup));
      PrintMemStats("after_warmup");
    }

    Stage("timed_runs_begin count=" + std::to_string(opt.runs));
    const auto infer_t0 = SteadyClock::now();
    FrameTiming timing_total;
    for (int i = 0; i < opt.runs; ++i) {
      Stage("timed_run_iter_begin index=" + std::to_string(i));
      FrameTiming frame_timing;
      (void)runner.Run(opt.image_path, opt.state, &frame_timing);
      timing_total.Add(frame_timing);
      if (opt.print_stage_timing && i == 0) {
        PrintFrameTimingDetail(true, frame_timing);
      }
      Stage("timed_run_iter_done index=" + std::to_string(i));
    }
    const auto infer_t1 = SteadyClock::now();
    Stage("timed_runs_done");
    const double total_ms = ElapsedMs(infer_t0, infer_t1);
    const double avg_ms = opt.runs > 0 ? total_ms / opt.runs : 0.0;
    PrintStageTiming(
        opt.print_stage_timing,
        "infer",
        total_ms,
        "runs=" + std::to_string(opt.runs) + " avg_ms=" + FormatMs(avg_ms));
    PrintFrameTimingSummary(timing_total, opt.runs);
    PrintMemStats("end");
    Stage("main_done rc=0");
    return 0;
  } catch (const std::exception& e) {
    Stage("exception_caught");
    Die(e.what());
  }
}
