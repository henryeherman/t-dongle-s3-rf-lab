// microSD FAT32 storage, standalone RF CSV logger, persistent /SD:/config.ini,
// and 24-bit BMP LCD screenshot capture.
#define PW_LOG_MODULE_NAME "sd"

#include "sd_storage.h"

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#include <ff.h>
#include <zephyr/fs/fs.h>
#include <zephyr/kernel.h>
#include <zephyr/storage/disk_access.h>

#include "ble_scanner.h"
#include "distance_estimator.h"
#include "pw_log/log.h"

namespace tdongle {
namespace {

constexpr const char* kDiskName = "SD";
constexpr const char* kMountPoint = "/SD:";
constexpr const char* kLogsDir = "/SD:/logs";
constexpr const char* kShotsDir = "/SD:/shots";
constexpr const char* kConfigPath = "/SD:/config.ini";
constexpr uint32_t kDefaultLogIntervalS = 15;
constexpr uint32_t kMinLogIntervalS = 2;
constexpr uint32_t kMaxLogIntervalS = 3600;

K_MUTEX_DEFINE(g_sd_mutex);

FATFS g_fat_fs;
fs_mount_t g_mp = {
    .type = FS_FATFS,
    .mnt_point = kMountPoint,
    .fs_data = &g_fat_fs,
    .storage_dev = nullptr,
    .flags = 0,
};

std::atomic<bool> g_mounted{false};
std::atomic<bool> g_logging{false};
std::atomic<uint32_t> g_log_interval_s{kDefaultLogIntervalS};

StorageStatus g_status{};

// Shared scratch buffers guarded by g_sd_mutex (keeps thread stacks small).
uint8_t g_bmp_row_bgr[Screen::kWidth * 3];
uint8_t g_rgb565_row[Screen::kWidth * 2];
char g_line_buf[256];
ApEntry g_log_aps[16];
BleDeviceEntry g_log_ble[16];

void SetLastErrorLocked(const char* msg) {
  if (msg == nullptr) {
    g_status.last_error[0] = '\0';
    return;
  }
  std::strncpy(g_status.last_error, msg, sizeof(g_status.last_error) - 1);
  g_status.last_error[sizeof(g_status.last_error) - 1] = '\0';
}

bool BuildSafePath(std::string_view rel, char* out, size_t out_size) {
  // Trim leading slashes / whitespace.
  while (!rel.empty() && (rel.front() == '/' || rel.front() == '\\')) {
    rel.remove_prefix(1);
  }
  while (!rel.empty() && (rel.back() == '/' || rel.back() == '\\')) {
    rel.remove_suffix(1);
  }
  if (rel.empty() || rel == ".") {
    const int n = std::snprintf(out, out_size, "%s", kMountPoint);
    return n > 0 && static_cast<size_t>(n) < out_size;
  }
  // Reject directory traversal or drive prefixes.
  if (rel.find("..") != std::string_view::npos ||
      rel.find(':') != std::string_view::npos ||
      rel.find('\\') != std::string_view::npos) {
    return false;
  }
  const int n = std::snprintf(out, out_size, "%s/%.*s", kMountPoint,
                              static_cast<int>(rel.size()), rel.data());
  return n > 0 && static_cast<size_t>(n) < out_size;
}

void EnsureDirLocked(const char* path) {
  fs_dirent entry{};
  if (fs_stat(path, &entry) == 0) {
    return;
  }
  const int rc = fs_mkdir(path);
  if (rc != 0 && rc != -EEXIST) {
    PW_LOG_WARN("fs_mkdir(%s) failed: %d", path, rc);
  }
}

void RefreshCapacityLocked() {
  if (!g_status.mounted) {
    g_status.total_mb = 0;
    g_status.free_mb = 0;
    return;
  }
  struct fs_statvfs sbuf{};
  const int rc = fs_statvfs(kMountPoint, &sbuf);
  if (rc == 0) {
    const uint64_t total_bytes =
        static_cast<uint64_t>(sbuf.f_blocks) * sbuf.f_frsize;
    const uint64_t free_bytes =
        static_cast<uint64_t>(sbuf.f_bfree) * sbuf.f_frsize;
    g_status.total_mb = static_cast<uint32_t>(total_bytes >> 20);
    g_status.free_mb = static_cast<uint32_t>(free_bytes >> 20);
  }
}

uint32_t FindNextIndexLocked(const char* dir_path,
                             const char* prefix,
                             const char* suffix) {
  fs_dir_t dir;
  fs_dir_t_init(&dir);
  if (fs_opendir(&dir, dir_path) != 0) {
    return 1;
  }
  const size_t prefix_len = std::strlen(prefix);
  const size_t suffix_len = std::strlen(suffix);
  uint32_t max_idx = 0;
  fs_dirent entry{};
  while (fs_readdir(&dir, &entry) == 0 && entry.name[0] != '\0') {
    if (entry.type != FS_DIR_ENTRY_FILE) {
      continue;
    }
    const size_t len = std::strlen(entry.name);
    if (len <= prefix_len + suffix_len) {
      continue;
    }
    if (std::strncmp(entry.name, prefix, prefix_len) != 0) {
      continue;
    }
    if (std::strcmp(entry.name + len - suffix_len, suffix) != 0) {
      continue;
    }
    char* end = nullptr;
    const unsigned long v =
        std::strtoul(entry.name + prefix_len, &end, 10);
    if (end == entry.name + len - suffix_len && v > max_idx && v < 99999) {
      max_idx = static_cast<uint32_t>(v);
    }
  }
  fs_closedir(&dir);
  return max_idx + 1;
}

bool MountLocked() {
  if (g_status.mounted) {
    RefreshCapacityLocked();
    return true;
  }

  // Initialize SDMMC block device first so card presence is probed cleanly.
  const int init_rc = disk_access_ioctl(kDiskName, DISK_IOCTL_CTRL_INIT, nullptr);
  if (init_rc != 0) {
    std::snprintf(g_status.last_error, sizeof(g_status.last_error),
                  "SD init failed (%d)", init_rc);
    PW_LOG_INFO("microSD not available (disk init rc=%d)", init_rc);
    return false;
  }

  const int rc = fs_mount(&g_mp);
  if (rc != 0) {
    std::snprintf(g_status.last_error, sizeof(g_status.last_error),
                  "FAT mount failed (%d)", rc);
    PW_LOG_WARN("microSD FAT32 mount failed (rc=%d)", rc);
    return false;
  }

  g_status.mounted = true;
  g_mounted.store(true, std::memory_order_release);
  SetLastErrorLocked("");
  EnsureDirLocked(kLogsDir);
  EnsureDirLocked(kShotsDir);
  RefreshCapacityLocked();
  PW_LOG_INFO("microSD mounted at %s (%u MB free / %u MB total)",
              kMountPoint,
              unsigned(g_status.free_mb),
              unsigned(g_status.total_mb));
  return true;
}

bool EnsureLogFileLocked() {
  if (!g_status.mounted) {
    return false;
  }
  if (g_status.active_log_file[0] != '\0') {
    return true;
  }
  EnsureDirLocked(kLogsDir);
  const uint32_t next_idx = FindNextIndexLocked(kLogsDir, "rf_", ".csv");
  std::snprintf(g_status.active_log_file, sizeof(g_status.active_log_file),
                "logs/rf_%04u.csv", unsigned(next_idx));

  char full_path[80];
  std::snprintf(full_path, sizeof(full_path), "%s/%s", kMountPoint,
                g_status.active_log_file);
  fs_file_t file;
  fs_file_t_init(&file);
  const int rc = fs_open(&file, full_path, FS_O_CREATE | FS_O_WRITE | FS_O_TRUNC);
  if (rc != 0) {
    std::snprintf(g_status.last_error, sizeof(g_status.last_error),
                  "Log create failed (%d)", rc);
    g_status.active_log_file[0] = '\0';
    return false;
  }
  static constexpr char kHeader[] =
      "uptime_s,type,label,addr,channel,rssi_dbm,extra\n";
  fs_write(&file, kHeader, sizeof(kHeader) - 1);
  fs_sync(&file);
  fs_close(&file);
  g_status.log_entries = 0;
  PW_LOG_INFO("Started RF CSV log: /SD:/%s", g_status.active_log_file);
  return true;
}

void CsvSanitize(const char* src, char* dst, size_t dst_size) {
  size_t o = 0;
  for (size_t i = 0; src != nullptr && src[i] != '\0' && o + 1 < dst_size; ++i) {
    char c = src[i];
    if (c == ',' || c == '\r' || c == '\n' || c == '"') {
      c = ' ';
    } else if (static_cast<unsigned char>(c) < 0x20 ||
               static_cast<unsigned char>(c) > 0x7e) {
      c = '?';
    }
    dst[o++] = c;
  }
  dst[o] = '\0';
}

const char* ViewToName(DisplayView v) {
  switch (v) {
    case DisplayView::kOverview: return "overview";
    case DisplayView::kChannels: return "channels";
    case DisplayView::kAps: return "aps";
    case DisplayView::kLink: return "link";
    case DisplayView::kPet: return "pet";
    case DisplayView::kBle: return "ble";
    case DisplayView::kWaterfall: return "waterfall";
    case DisplayView::kDistance: return "distance";
    case DisplayView::kHuntWifi: return "hunt_wifi";
    case DisplayView::kHuntBle: return "hunt_ble";
    default: return "pet";
  }
}

bool NameToView(std::string_view s, DisplayView* out) {
  if (s == "overview") { *out = DisplayView::kOverview; return true; }
  if (s == "channels") { *out = DisplayView::kChannels; return true; }
  if (s == "aps") { *out = DisplayView::kAps; return true; }
  if (s == "link") { *out = DisplayView::kLink; return true; }
  if (s == "pet") { *out = DisplayView::kPet; return true; }
  if (s == "ble") { *out = DisplayView::kBle; return true; }
  if (s == "waterfall") { *out = DisplayView::kWaterfall; return true; }
  if (s == "distance") { *out = DisplayView::kDistance; return true; }
  if (s == "hunt_wifi") { *out = DisplayView::kHuntWifi; return true; }
  if (s == "hunt_ble") { *out = DisplayView::kHuntBle; return true; }
  return false;
}

const char* DistKindToName(DistanceTargetKind k) {
  switch (k) {
    case DistanceTargetKind::kWifi: return "wifi";
    case DistanceTargetKind::kBle: return "ble";
    case DistanceTargetKind::kAuto:
    default: return "auto";
  }
}

void WriteLe16(uint8_t* p, uint16_t v) {
  p[0] = static_cast<uint8_t>(v & 0xffu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xffu);
}

void WriteLe32(uint8_t* p, uint32_t v) {
  p[0] = static_cast<uint8_t>(v & 0xffu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xffu);
  p[2] = static_cast<uint8_t>((v >> 16) & 0xffu);
  p[3] = static_cast<uint8_t>((v >> 24) & 0xffu);
}

std::string_view Trim(std::string_view s) {
  while (!s.empty() && (s.front() == ' ' || s.front() == '\t' ||
                        s.front() == '\r' || s.front() == '\n')) {
    s.remove_prefix(1);
  }
  while (!s.empty() && (s.back() == ' ' || s.back() == '\t' ||
                        s.back() == '\r' || s.back() == '\n')) {
    s.remove_suffix(1);
  }
  return s;
}

SdActionResult LoadConfigLocked(DongleState& state) {
  SdActionResult res{};
  if (!g_status.mounted) {
    std::snprintf(res.message, sizeof(res.message), "SD card not mounted");
    return res;
  }

  fs_file_t file;
  fs_file_t_init(&file);
  const int rc = fs_open(&file, kConfigPath, FS_O_READ);
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "No config.ini (%d)", rc);
    return res;
  }

  DistanceConfig dcfg = GetDistanceConfig();
  bool dist_changed = false;
  bool auto_log = false;
  uint32_t interval_s = g_status.log_interval_s;
  int applied = 0;

  char file_buf[512];
  const ssize_t nread = fs_read(&file, file_buf, sizeof(file_buf) - 1);
  fs_close(&file);
  if (nread < 0) {
    std::snprintf(res.message, sizeof(res.message), "Read error (%d)", int(nread));
    return res;
  }
  file_buf[nread] = '\0';

  char* cursor = file_buf;
  while (*cursor != '\0') {
    char* nl = std::strchr(cursor, '\n');
    if (nl != nullptr) {
      *nl = '\0';
    }
    const std::string_view line = Trim(cursor);
    if (!line.empty() && line.front() != '#' && line.front() != ';') {
      const size_t eq = line.find('=');
      if (eq != std::string_view::npos) {
        const std::string_view key = Trim(line.substr(0, eq));
        const std::string_view val = Trim(line.substr(eq + 1));
        if (key == "pet") {
          if (val == "puppy") {
            state.SetPetSpecies(PetSpecies::kPuppy);
            ++applied;
          } else if (val == "kitten") {
            state.SetPetSpecies(PetSpecies::kKitten);
            ++applied;
          }
        } else if (key == "view") {
          DisplayView v{};
          if (NameToView(val, &v)) {
            state.SetView(v);
            ++applied;
          }
        } else if (key == "banner") {
          state.SetDisplayMessage(val);
          ++applied;
        } else if (key == "dist_env") {
          if (val == "open") {
            dcfg.env = DistanceEnv::kOpen;
            dist_changed = true;
          } else if (val == "dense") {
            dcfg.env = DistanceEnv::kDense;
            dist_changed = true;
          } else if (val == "indoor") {
            dcfg.env = DistanceEnv::kIndoor;
            dist_changed = true;
          }
        } else if (key == "dist_kind") {
          if (val == "wifi") {
            dcfg.kind = DistanceTargetKind::kWifi;
            dist_changed = true;
          } else if (val == "ble") {
            dcfg.kind = DistanceTargetKind::kBle;
            dist_changed = true;
          } else if (val == "auto") {
            dcfg.kind = DistanceTargetKind::kAuto;
            dist_changed = true;
          }
        } else if (key == "dist_target") {
          const size_t n = std::min(val.size(), sizeof(dcfg.target) - 1);
          std::memcpy(dcfg.target, val.data(), n);
          dcfg.target[n] = '\0';
          dist_changed = true;
        } else if (key == "dist_tx_1m") {
          char tmp[16];
          const size_t n = std::min(val.size(), sizeof(tmp) - 1);
          std::memcpy(tmp, val.data(), n);
          tmp[n] = '\0';
          const long v = std::strtol(tmp, nullptr, 10);
          if (v >= -100 && v <= 0) {
            dcfg.tx_power_1m_dbm = static_cast<int8_t>(v);
            dist_changed = true;
          }
        } else if (key == "auto_log") {
          auto_log = (val == "1" || val == "true" || val == "on");
          ++applied;
        } else if (key == "log_interval_s") {
          char tmp[16];
          const size_t n = std::min(val.size(), sizeof(tmp) - 1);
          std::memcpy(tmp, val.data(), n);
          tmp[n] = '\0';
          const unsigned long v = std::strtoul(tmp, nullptr, 10);
          if (v >= kMinLogIntervalS && v <= kMaxLogIntervalS) {
            interval_s = static_cast<uint32_t>(v);
            ++applied;
          }
        }
      }
    }
    if (nl == nullptr) {
      break;
    }
    cursor = nl + 1;
  }

  if (dist_changed) {
    SetDistanceConfig(dcfg.kind, dcfg.env, dcfg.tx_power_1m_dbm, dcfg.target);
    ++applied;
  }

  g_status.log_interval_s = interval_s;
  g_log_interval_s.store(interval_s, std::memory_order_release);
  if (auto_log) {
    if (EnsureLogFileLocked()) {
      g_status.logging_enabled = true;
      g_logging.store(true, std::memory_order_release);
    }
  }

  res.ok = true;
  std::snprintf(res.message, sizeof(res.message),
                "Loaded config.ini (%d keys)", applied);
  PW_LOG_INFO("%s", res.message);
  return res;
}

DongleState* g_state_for_hunt = nullptr;
HuntTargetConfig g_hunt_wifi{};
HuntTargetConfig g_hunt_ble{};

bool ParseHuntFileLocked(const char* full_path,
                         DistanceTargetKind kind,
                         HuntTargetConfig* out) {
  *out = HuntTargetConfig{};
  out->dist.kind = kind;
  out->dist.env = DistanceEnv::kOpen;  // Default open-field for hunts.

  if (!g_status.mounted) {
    return false;
  }

  fs_file_t file;
  fs_file_t_init(&file);
  if (fs_open(&file, full_path, FS_O_READ) != 0) {
    return false;
  }

  char buf[512];
  const ssize_t n = fs_read(&file, buf, sizeof(buf) - 1);
  fs_close(&file);
  if (n <= 0) {
    return false;
  }
  buf[n] = '\0';

  bool has_target = false;
  auto append_target = [&](std::string_view tok) {
    if (tok.empty()) {
      return;
    }
    const size_t cur_len = std::strlen(out->dist.target);
    const size_t cap = sizeof(out->dist.target) - 1;
    if (cur_len >= cap) {
      return;
    }
    size_t pos = cur_len;
    if (pos > 0 && pos + 1 < cap) {
      out->dist.target[pos++] = ',';
    }
    const size_t cp = std::min(tok.size(), cap - pos);
    if (cp > 0) {
      std::memcpy(out->dist.target + pos, tok.data(), cp);
      out->dist.target[pos + cp] = '\0';
      has_target = true;
    }
  };

  char* cursor = buf;
  while (*cursor != '\0') {
    char* nl = std::strchr(cursor, '\n');
    const size_t line_len =
        (nl != nullptr) ? static_cast<size_t>(nl - cursor) : std::strlen(cursor);
    std::string_view line = Trim(std::string_view(cursor, line_len));
    if (!line.empty() && line[0] != '#' && line[0] != ';') {
      const size_t eq = line.find('=');
      if (eq == std::string_view::npos) {
        append_target(line);
      } else {
        const std::string_view key = Trim(line.substr(0, eq));
        const std::string_view val = Trim(line.substr(eq + 1));
        if (key == "target" || key == "ssid" || key == "mac" || key == "name") {
          append_target(val);
        } else if (key == "label") {
          const size_t cp = std::min(val.size(), sizeof(out->label) - 1);
          std::memcpy(out->label, val.data(), cp);
          out->label[cp] = '\0';
        } else if (key == "env") {
          if (val == "open") {
            out->dist.env = DistanceEnv::kOpen;
          } else if (val == "dense") {
            out->dist.env = DistanceEnv::kDense;
          } else {
            out->dist.env = DistanceEnv::kIndoor;
          }
        } else if (key == "tx_power_1m" || key == "tx_1m") {
          char tmp[16];
          const size_t cp = std::min(val.size(), sizeof(tmp) - 1);
          std::memcpy(tmp, val.data(), cp);
          tmp[cp] = '\0';
          const long v = std::strtol(tmp, nullptr, 10);
          if (v >= -100 && v <= 0) {
            out->dist.tx_power_1m_dbm = static_cast<int8_t>(v);
          }
        } else if (key == "autostart") {
          out->autostart = (val == "1" || val == "true" || val == "on");
        }
      }
    }
    if (nl == nullptr) {
      break;
    }
    cursor = nl + 1;
  }

  out->enabled = has_target;
  return has_target;
}

void ReloadHuntFilesLocked(DongleState* state, bool apply_autostart) {
  const bool w_ok = ParseHuntFileLocked("/SD:/track_wifi.txt",
                                        DistanceTargetKind::kWifi,
                                        &g_hunt_wifi);
  const bool b_ok = ParseHuntFileLocked("/SD:/track_ble.txt",
                                        DistanceTargetKind::kBle,
                                        &g_hunt_ble);
  DongleState* st = (state != nullptr) ? state : g_state_for_hunt;
  if (st != nullptr) {
    st->SetHuntEnabled(w_ok, b_ok);
    if (apply_autostart) {
      if (b_ok && g_hunt_ble.autostart) {
        st->SetView(DisplayView::kHuntBle);
      } else if (w_ok && g_hunt_wifi.autostart) {
        st->SetView(DisplayView::kHuntWifi);
      }
    }
  }
  if (w_ok) {
    PW_LOG_INFO("Loaded /SD:/track_wifi.txt target='%s' env=%s autostart=%d",
                g_hunt_wifi.dist.target, DistanceEnvName(g_hunt_wifi.dist.env),
                g_hunt_wifi.autostart ? 1 : 0);
  }
  if (b_ok) {
    PW_LOG_INFO("Loaded /SD:/track_ble.txt target='%s' env=%s autostart=%d",
                g_hunt_ble.dist.target, DistanceEnvName(g_hunt_ble.dist.env),
                g_hunt_ble.autostart ? 1 : 0);
  }
}

bool IsHuntPath(std::string_view rel_or_full) {
  return rel_or_full.find("track_wifi.txt") != std::string_view::npos ||
         rel_or_full.find("track_ble.txt") != std::string_view::npos;
}

}  // namespace

HuntTargetConfig GetHuntWifiConfig() {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  const HuntTargetConfig copy = g_hunt_wifi;
  k_mutex_unlock(&g_sd_mutex);
  return copy;
}

HuntTargetConfig GetHuntBleConfig() {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  const HuntTargetConfig copy = g_hunt_ble;
  k_mutex_unlock(&g_sd_mutex);
  return copy;
}

void ReloadSdHuntTargets(DongleState* state) {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  ReloadHuntFilesLocked(state, /*apply_autostart=*/false);
  k_mutex_unlock(&g_sd_mutex);
}

bool InitSdStorage(DongleState& state) {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  g_state_for_hunt = &state;
  g_status.log_interval_s = kDefaultLogIntervalS;
  const bool ok = MountLocked();
  if (ok) {
    LoadConfigLocked(state);
    ReloadHuntFilesLocked(&state, /*apply_autostart=*/true);
  }
  k_mutex_unlock(&g_sd_mutex);
  return ok;
}

StorageStatus MountSdStorage() {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (MountLocked()) {
    ReloadHuntFilesLocked(nullptr, /*apply_autostart=*/false);
  }
  const StorageStatus out = g_status;
  k_mutex_unlock(&g_sd_mutex);
  return out;
}

SdActionResult UnmountSdStorage() {
  SdActionResult res{};
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted) {
    res.ok = true;
    std::snprintf(res.message, sizeof(res.message), "Already unmounted");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  g_status.logging_enabled = false;
  g_logging.store(false, std::memory_order_release);
  g_status.active_log_file[0] = '\0';

  disk_access_ioctl(kDiskName, DISK_IOCTL_CTRL_SYNC, nullptr);
  const int rc = fs_unmount(&g_mp);
  if (rc == 0) {
    g_status.mounted = false;
    g_status.total_mb = 0;
    g_status.free_mb = 0;
    g_mounted.store(false, std::memory_order_release);
    SetLastErrorLocked("");
    res.ok = true;
    std::snprintf(res.message, sizeof(res.message), "Unmounted /SD:");
    PW_LOG_INFO("microSD safely unmounted");
  } else {
    std::snprintf(res.message, sizeof(res.message), "Unmount failed (%d)", rc);
    SetLastErrorLocked(res.message);
  }
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

StorageStatus GetStorageStatus() {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (g_status.mounted) {
    RefreshCapacityLocked();
  }
  const StorageStatus out = g_status;
  k_mutex_unlock(&g_sd_mutex);
  return out;
}

bool IsSdMounted() { return g_mounted.load(std::memory_order_acquire); }

bool IsSdLogging() { return g_logging.load(std::memory_order_acquire); }

uint32_t GetSdLogIntervalSeconds() {
  return g_log_interval_s.load(std::memory_order_acquire);
}

StorageStatus SetSdLogging(bool enabled, uint32_t interval_s) {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (interval_s > 0) {
    const uint32_t clamped =
        std::clamp(interval_s, kMinLogIntervalS, kMaxLogIntervalS);
    g_status.log_interval_s = clamped;
    g_log_interval_s.store(clamped, std::memory_order_release);
  }

  if (enabled) {
    if (!g_status.mounted && !MountLocked()) {
      g_status.logging_enabled = false;
      g_logging.store(false, std::memory_order_release);
    } else if (EnsureLogFileLocked()) {
      g_status.logging_enabled = true;
      g_logging.store(true, std::memory_order_release);
      SetLastErrorLocked("");
    }
  } else {
    g_status.logging_enabled = false;
    g_logging.store(false, std::memory_order_release);
    PW_LOG_INFO("RF CSV logging paused (%u entries in /SD:/%s)",
                unsigned(g_status.log_entries),
                g_status.active_log_file);
  }
  const StorageStatus out = g_status;
  k_mutex_unlock(&g_sd_mutex);
  return out;
}

StorageStatus LogRfSnapshot(int64_t uptime_s, const LinkQualityData& link) {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    const StorageStatus out = g_status;
    k_mutex_unlock(&g_sd_mutex);
    return out;
  }
  if (!EnsureLogFileLocked()) {
    const StorageStatus out = g_status;
    k_mutex_unlock(&g_sd_mutex);
    return out;
  }

  char full_path[80];
  std::snprintf(full_path, sizeof(full_path), "%s/%s", kMountPoint,
                g_status.active_log_file);
  fs_file_t file;
  fs_file_t_init(&file);
  const int rc = fs_open(&file, full_path, FS_O_CREATE | FS_O_WRITE | FS_O_APPEND);
  if (rc != 0) {
    std::snprintf(g_status.last_error, sizeof(g_status.last_error),
                  "Log open failed (%d)", rc);
    const StorageStatus out = g_status;
    k_mutex_unlock(&g_sd_mutex);
    return out;
  }

  auto write_row = [&](int len) {
    if (len > 0) {
      const size_t n = std::min<size_t>(static_cast<size_t>(len),
                                        sizeof(g_line_buf) - 1);
      if (fs_write(&file, g_line_buf, n) == static_cast<ssize_t>(n)) {
        ++g_status.log_entries;
      }
    }
  };

  // 1. Channel summary row.
  const ChannelReportData ch = GetChannelReport();
  if (ch.valid) {
    write_row(std::snprintf(
        g_line_buf, sizeof(g_line_buf),
        "%lld,CHAN,best_ch%u,,%u,%d,aps=%u;nonstd=%u\n",
        static_cast<long long>(uptime_s),
        unsigned(ch.best_channel),
        unsigned(ch.best_channel),
        int(ch.channels[ch.best_channel - 1].max_rssi),
        unsigned(ch.total_aps),
        unsigned(ch.non_standard_aps)));
  }

  // 2. Top cached Wi-Fi APs.
  const size_t ap_count = GetCachedAps(g_log_aps, std::size(g_log_aps));
  char clean_label[40];
  char bssid_str[18];
  for (size_t i = 0; i < ap_count; ++i) {
    const ApEntry& ap = g_log_aps[i];
    CsvSanitize(ap.hidden ? "<hidden>" : ap.ssid, clean_label,
                sizeof(clean_label));
    std::snprintf(bssid_str, sizeof(bssid_str),
                  "%02x:%02x:%02x:%02x:%02x:%02x",
                  ap.bssid[0], ap.bssid[1], ap.bssid[2],
                  ap.bssid[3], ap.bssid[4], ap.bssid[5]);
    write_row(std::snprintf(
        g_line_buf, sizeof(g_line_buf),
        "%lld,WIFI,%s,%s,%u,%d,%s\n",
        static_cast<long long>(uptime_s),
        clean_label, bssid_str, unsigned(ap.channel), int(ap.rssi),
        ap.security));
  }

  // 3. Top cached BLE devices.
  const size_t ble_count = GetCachedBleDevices(g_log_ble, std::size(g_log_ble));
  for (size_t i = 0; i < ble_count; ++i) {
    const BleDeviceEntry& dev = g_log_ble[i];
    const char* raw_name =
        dev.name[0] != '\0'
            ? dev.name
            : (dev.vendor[0] != '\0' ? dev.vendor : dev.addr_str);
    CsvSanitize(raw_name, clean_label, sizeof(clean_label));
    write_row(std::snprintf(
        g_line_buf, sizeof(g_line_buf),
        "%lld,BLE,%s,%s,0,%d,type=%s;pkts=%u\n",
        static_cast<long long>(uptime_s),
        clean_label, dev.addr_str, int(dev.rssi),
        dev.addr_type_str, unsigned(dev.packets)));
  }

  // 4. Connected Wi-Fi link row.
  if (link.connected) {
    CsvSanitize(link.ssid, clean_label, sizeof(clean_label));
    write_row(std::snprintf(
        g_line_buf, sizeof(g_line_buf),
        "%lld,LINK,%s,%s,%u,%d,ip=%s;gw=%s\n",
        static_cast<long long>(uptime_s),
        clean_label, link.bssid, unsigned(link.channel), int(link.rssi),
        link.ipv4, link.gateway));
  }

  // 5. Distance radar estimate row.
  const DistanceSnapshot dist = GetDistanceSnapshot();
  if (dist.valid) {
    CsvSanitize(dist.target_label, clean_label, sizeof(clean_label));
    write_row(std::snprintf(
        g_line_buf, sizeof(g_line_buf),
        "%lld,DIST,%s,%s,0,%d,cm=%u;zone=%s;trend=%s\n",
        static_cast<long long>(uptime_s),
        clean_label, dist.target_addr, int(dist.rssi_raw),
        unsigned(dist.distance_cm),
        DistanceZoneName(dist.zone),
        DistanceTrendName(dist.trend)));
  }

  fs_sync(&file);
  fs_close(&file);
  RefreshCapacityLocked();
  SetLastErrorLocked("");
  const StorageStatus out = g_status;
  k_mutex_unlock(&g_sd_mutex);
  return out;
}

ScreenshotResult SaveLcdScreenshot(const Screen& screen) {
  ScreenshotResult res{};
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    std::snprintf(res.error, sizeof(res.error), "SD card not mounted");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  EnsureDirLocked(kShotsDir);
  const uint32_t next_idx = FindNextIndexLocked(kShotsDir, "lcd_", ".bmp");
  std::snprintf(res.path, sizeof(res.path), "shots/lcd_%04u.bmp",
                unsigned(next_idx));

  char full_path[80];
  std::snprintf(full_path, sizeof(full_path), "%s/%s", kMountPoint, res.path);

  fs_file_t file;
  fs_file_t_init(&file);
  const int rc = fs_open(&file, full_path, FS_O_CREATE | FS_O_WRITE | FS_O_TRUNC);
  if (rc != 0) {
    std::snprintf(res.error, sizeof(res.error), "Open failed (%d)", rc);
    SetLastErrorLocked(res.error);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  constexpr uint32_t kWidth = Screen::kWidth;    // 160
  constexpr uint32_t kHeight = Screen::kHeight;  // 80
  constexpr uint32_t kRowBytes = kWidth * 3;     // 480 (already 4-byte aligned!)
  constexpr uint32_t kPixelBytes = kRowBytes * kHeight;  // 38400
  constexpr uint32_t kFileBytes = 54 + kPixelBytes;      // 38454

  uint8_t hdr[54] = {};
  hdr[0] = 'B';
  hdr[1] = 'M';
  WriteLe32(hdr + 2, kFileBytes);
  WriteLe32(hdr + 10, 54);
  WriteLe32(hdr + 14, 40);  // BITMAPINFOHEADER
  WriteLe32(hdr + 18, kWidth);
  WriteLe32(hdr + 22, kHeight);  // positive = bottom-up rows
  WriteLe16(hdr + 26, 1);        // planes
  WriteLe16(hdr + 28, 24);       // 24-bit BGR
  WriteLe32(hdr + 34, kPixelBytes);

  bool write_ok = (fs_write(&file, hdr, sizeof(hdr)) == sizeof(hdr));
  // Write bottom-up rows (y = 79 down to 0) directly from the RGB565 framebuffer.
  for (int y = Screen::kHeight - 1; y >= 0 && write_ok; --y) {
    if (!screen.CopyRow(y, g_rgb565_row, sizeof(g_rgb565_row))) {
      write_ok = false;
      break;
    }
    for (int x = 0; x < Screen::kWidth; ++x) {
      const uint16_t px =
          static_cast<uint16_t>((static_cast<uint16_t>(g_rgb565_row[x * 2]) << 8) |
                                g_rgb565_row[x * 2 + 1]);
      const uint8_t r5 = static_cast<uint8_t>((px >> 11) & 0x1fu);
      const uint8_t g6 = static_cast<uint8_t>((px >> 5) & 0x3fu);
      const uint8_t b5 = static_cast<uint8_t>(px & 0x1fu);
      g_bmp_row_bgr[x * 3 + 0] = static_cast<uint8_t>((b5 << 3) | (b5 >> 2));
      g_bmp_row_bgr[x * 3 + 1] = static_cast<uint8_t>((g6 << 2) | (g6 >> 4));
      g_bmp_row_bgr[x * 3 + 2] = static_cast<uint8_t>((r5 << 3) | (r5 >> 2));
    }
    if (fs_write(&file, g_bmp_row_bgr, sizeof(g_bmp_row_bgr)) !=
        static_cast<ssize_t>(sizeof(g_bmp_row_bgr))) {
      write_ok = false;
    }
  }

  fs_sync(&file);
  fs_close(&file);

  if (write_ok) {
    ++g_status.screenshots_saved;
    RefreshCapacityLocked();
    SetLastErrorLocked("");
    res.ok = true;
    res.size_bytes = kFileBytes;
    PW_LOG_INFO("Saved LCD BMP screenshot: /SD:/%s (%u B)",
                res.path, unsigned(res.size_bytes));
  } else {
    std::snprintf(res.error, sizeof(res.error), "BMP write failed");
    SetLastErrorLocked(res.error);
  }
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

SdActionResult SaveSdConfig(const DongleState& state) {
  SdActionResult res{};
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    std::snprintf(res.message, sizeof(res.message), "SD card not mounted");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  const DeviceSnapshot snap = state.Snapshot();
  const DistanceConfig dcfg = GetDistanceConfig();

  fs_file_t file;
  fs_file_t_init(&file);
  const int rc = fs_open(&file, kConfigPath, FS_O_CREATE | FS_O_WRITE | FS_O_TRUNC);
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "Open config.ini failed (%d)", rc);
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  const int len = std::snprintf(
      g_line_buf, sizeof(g_line_buf),
      "# T-Dongle S3 RF Lab config\n"
      "pet=%s\n"
      "view=%s\n"
      "banner=%s\n"
      "dist_env=%s\n"
      "dist_kind=%s\n"
      "dist_target=%s\n"
      "dist_tx_1m=%d\n"
      "auto_log=%u\n"
      "log_interval_s=%u\n",
      snap.pet_species == PetSpecies::kPuppy ? "puppy" : "kitten",
      ViewToName(snap.active_view),
      snap.display_message,
      DistanceEnvName(dcfg.env),
      DistKindToName(dcfg.kind),
      dcfg.target,
      int(dcfg.tx_power_1m_dbm),
      g_status.logging_enabled ? 1u : 0u,
      unsigned(g_status.log_interval_s));

  const size_t to_write =
      (len > 0) ? std::min<size_t>(static_cast<size_t>(len), sizeof(g_line_buf) - 1) : 0;
  const ssize_t written = fs_write(&file, g_line_buf, to_write);
  fs_sync(&file);
  fs_close(&file);

  if (written == static_cast<ssize_t>(to_write)) {
    res.ok = true;
    std::snprintf(res.message, sizeof(res.message),
                  "Saved /SD:/config.ini (%u B)", unsigned(written));
    SetLastErrorLocked("");
    PW_LOG_INFO("%s", res.message);
  } else {
    std::snprintf(res.message, sizeof(res.message), "Write config.ini failed");
    SetLastErrorLocked(res.message);
  }
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

SdActionResult LoadSdConfig(DongleState& state) {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted) {
    MountLocked();
  }
  const SdActionResult res = LoadConfigLocked(state);
  ReloadHuntFilesLocked(&state, /*apply_autostart=*/false);
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

int ListSdDirectory(std::string_view rel_path,
                    const std::function<bool(const SdFileItem&)>& cb) {
  char full_path[96];
  if (!BuildSafePath(rel_path, full_path, sizeof(full_path))) {
    return -EINVAL;
  }

  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    k_mutex_unlock(&g_sd_mutex);
    return -ENODEV;
  }

  fs_dir_t dir;
  fs_dir_t_init(&dir);
  const int rc = fs_opendir(&dir, full_path);
  if (rc != 0) {
    k_mutex_unlock(&g_sd_mutex);
    return rc;
  }

  fs_dirent entry{};
  while (fs_readdir(&dir, &entry) == 0 && entry.name[0] != '\0') {
    SdFileItem item{};
    std::strncpy(item.name, entry.name, sizeof(item.name) - 1);
    item.name[sizeof(item.name) - 1] = '\0';
    item.is_dir = (entry.type == FS_DIR_ENTRY_DIR);
    item.size_bytes = static_cast<uint32_t>(entry.size);
    if (!cb(item)) {
      break;
    }
  }
  fs_closedir(&dir);
  k_mutex_unlock(&g_sd_mutex);
  return 0;
}

int ReadSdFile(
    std::string_view rel_path,
    const std::function<bool(uint32_t, const uint8_t*, size_t, bool)>& cb) {
  if (rel_path.empty()) {
    return -EINVAL;
  }
  char full_path[96];
  if (!BuildSafePath(rel_path, full_path, sizeof(full_path))) {
    return -EINVAL;
  }

  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    k_mutex_unlock(&g_sd_mutex);
    return -ENODEV;
  }

  fs_file_t file;
  fs_file_t_init(&file);
  const int rc = fs_open(&file, full_path, FS_O_READ);
  if (rc != 0) {
    k_mutex_unlock(&g_sd_mutex);
    return rc;
  }

  uint8_t chunk[256];
  uint32_t offset = 0;
  int err = 0;
  while (true) {
    const ssize_t n = fs_read(&file, chunk, sizeof(chunk));
    if (n < 0) {
      err = static_cast<int>(n);
      break;
    }
    const bool eof = (n < static_cast<ssize_t>(sizeof(chunk)));
    if (n > 0 || offset == 0) {
      if (!cb(offset, chunk, static_cast<size_t>(n), eof)) {
        break;
      }
    }
    offset += static_cast<uint32_t>(n);
    if (eof) {
      break;
    }
  }
  fs_close(&file);
  k_mutex_unlock(&g_sd_mutex);
  return err;
}

// Shared sector-aligned upload session state (guarded by g_sd_mutex).
namespace {

fs_file_t g_up_file;
bool g_up_open = false;
uint32_t g_up_pos = 0;       // logical bytes accepted (written + buffered)
size_t g_up_buf_len = 0;     // bytes currently buffered in g_up_buf
char g_up_path[96] = {};
// 1,024 B = 2 exact 512-byte FAT32 sectors, 4-byte aligned for ESP32 SDMMC DMA.
alignas(4) uint8_t g_up_buf[1024];

int FlushUploadBufLocked() {
  if (!g_up_open || g_up_buf_len == 0) {
    return 0;
  }
  const ssize_t n = fs_write(&g_up_file, g_up_buf, g_up_buf_len);
  if (n != static_cast<ssize_t>(g_up_buf_len)) {
    return (n < 0) ? static_cast<int>(n) : -EIO;
  }
  g_up_buf_len = 0;
  return 0;
}

void CloseUploadLocked() {
  if (g_up_open) {
    (void)fs_close(&g_up_file);
    g_up_open = false;
  }
  g_up_buf_len = 0;
  g_up_pos = 0;
  g_up_path[0] = '\0';
}

void EnsureParentDirsLocked(const char* full_path) {
  char dir_path[96];
  std::strncpy(dir_path, full_path, sizeof(dir_path) - 1);
  dir_path[sizeof(dir_path) - 1] = '\0';
  for (char* p = dir_path + std::strlen(kMountPoint) + 1; *p != '\0'; ++p) {
    if (*p == '/') {
      *p = '\0';
      (void)fs_mkdir(dir_path);
      *p = '/';
    }
  }
}

}  // namespace

SdActionResult BeginSdUpload(std::string_view rel_path) {
  SdActionResult res{};
  if (rel_path.empty() || rel_path == "." || rel_path == "/") {
    std::snprintf(res.message, sizeof(res.message), "Refusing empty path");
    return res;
  }
  char full_path[96];
  if (!BuildSafePath(rel_path, full_path, sizeof(full_path))) {
    std::snprintf(res.message, sizeof(res.message), "Invalid path");
    return res;
  }

  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    std::snprintf(res.message, sizeof(res.message), "SD card not mounted");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  CloseUploadLocked();
  EnsureParentDirsLocked(full_path);
  (void)fs_unlink(full_path);

  fs_file_t_init(&g_up_file);
  const int rc = fs_open(&g_up_file, full_path, FS_O_CREATE | FS_O_WRITE);
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "Open failed (%d)", rc);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  std::strncpy(g_up_path, full_path, sizeof(g_up_path) - 1);
  g_up_path[sizeof(g_up_path) - 1] = '\0';
  g_up_open = true;
  g_up_pos = 0;
  g_up_buf_len = 0;

  res.ok = true;
  std::snprintf(res.message, sizeof(res.message), "Upload started");
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

SdActionResult WriteSdUploadData(uint32_t offset,
                                 const uint8_t* data,
                                 size_t len,
                                 uint32_t* total_written_out) {
  SdActionResult res{};
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_up_open) {
    std::snprintf(res.message, sizeof(res.message), "No active SD upload");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  if (offset != g_up_pos) {
    std::snprintf(res.message, sizeof(res.message),
                  "Offset mismatch (got %u, want %u)",
                  unsigned(offset), unsigned(g_up_pos));
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  size_t src_off = 0;
  while (src_off < len) {
    const size_t space = sizeof(g_up_buf) - g_up_buf_len;
    const size_t take = std::min(space, len - src_off);
    std::memcpy(g_up_buf + g_up_buf_len, data + src_off, take);
    g_up_buf_len += take;
    src_off += take;
    g_up_pos += static_cast<uint32_t>(take);

    if (g_up_buf_len == sizeof(g_up_buf)) {
      const int rc = FlushUploadBufLocked();
      if (rc != 0) {
        CloseUploadLocked();
        std::snprintf(res.message, sizeof(res.message), "Write failed (%d)", rc);
        k_mutex_unlock(&g_sd_mutex);
        return res;
      }
    }
  }

  if (total_written_out != nullptr) {
    *total_written_out = g_up_pos;
  }
  res.ok = true;
  std::snprintf(res.message, sizeof(res.message), "OK");
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

SdActionResult FinishSdUpload(uint32_t* total_written_out) {
  SdActionResult res{};
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_up_open) {
    std::snprintf(res.message, sizeof(res.message), "No active SD upload");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  const uint32_t final_bytes = g_up_pos;
  const int rc = FlushUploadBufLocked();
  if (rc == 0) {
    (void)fs_sync(&g_up_file);
  }
  const bool was_hunt = IsHuntPath(g_up_path);
  CloseUploadLocked();
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "Flush failed (%d)", rc);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  RefreshCapacityLocked();
  if (was_hunt) {
    ReloadHuntFilesLocked(nullptr, /*apply_autostart=*/false);
  }
  if (total_written_out != nullptr) {
    *total_written_out = final_bytes;
  }
  res.ok = true;
  std::snprintf(res.message, sizeof(res.message), "Uploaded %u B",
                unsigned(final_bytes));
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

void AbortSdUpload() {
  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  CloseUploadLocked();
  k_mutex_unlock(&g_sd_mutex);
}

SdActionResult WriteSdFileChunk(std::string_view rel_path,
                                uint32_t offset,
                                const uint8_t* data,
                                size_t len) {
  SdActionResult res{};
  if (rel_path.empty() || rel_path == "." || rel_path == "/") {
    std::snprintf(res.message, sizeof(res.message), "Refusing empty path");
    return res;
  }
  char full_path[96];
  if (!BuildSafePath(rel_path, full_path, sizeof(full_path))) {
    std::snprintf(res.message, sizeof(res.message), "Invalid path");
    return res;
  }

  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    std::snprintf(res.message, sizeof(res.message), "SD card not mounted");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  if (offset == 0) {
    CloseUploadLocked();
    EnsureParentDirsLocked(full_path);
    (void)fs_unlink(full_path);

    fs_file_t_init(&g_up_file);
    const int rc = fs_open(&g_up_file, full_path, FS_O_CREATE | FS_O_WRITE);
    if (rc != 0) {
      std::snprintf(res.message, sizeof(res.message), "Open failed (%d)", rc);
      k_mutex_unlock(&g_sd_mutex);
      return res;
    }
    std::strncpy(g_up_path, full_path, sizeof(g_up_path) - 1);
    g_up_path[sizeof(g_up_path) - 1] = '\0';
    g_up_open = true;
    g_up_pos = 0;
    g_up_buf_len = 0;
  } else if (!g_up_open || std::strcmp(g_up_path, full_path) != 0) {
    CloseUploadLocked();
    fs_file_t_init(&g_up_file);
    const int rc = fs_open(&g_up_file, full_path, FS_O_CREATE | FS_O_READ | FS_O_WRITE);
    if (rc != 0) {
      std::snprintf(res.message, sizeof(res.message), "Reopen failed (%d)", rc);
      k_mutex_unlock(&g_sd_mutex);
      return res;
    }
    std::strncpy(g_up_path, full_path, sizeof(g_up_path) - 1);
    g_up_path[sizeof(g_up_path) - 1] = '\0';
    g_up_open = true;
    g_up_pos = UINT32_MAX;
    g_up_buf_len = 0;
  }

  if (len > 0) {
    if (offset != g_up_pos) {
      (void)FlushUploadBufLocked();
      (void)fs_seek(&g_up_file, offset, FS_SEEK_SET);
      g_up_pos = offset;
    }
    const size_t nbytes = std::min<size_t>(len, 256);
    std::memcpy(g_up_buf, data, nbytes);
    const ssize_t n = fs_write(&g_up_file, g_up_buf, nbytes);
    if (n != static_cast<ssize_t>(nbytes)) {
      CloseUploadLocked();
      std::snprintf(res.message, sizeof(res.message), "Write failed (%d)", int(n));
      k_mutex_unlock(&g_sd_mutex);
      return res;
    }
    g_up_pos += static_cast<uint32_t>(nbytes);
  }

  // Final chunk (< 256 bytes, including a 0-byte EOF marker) closes the file.
  if (len < 256) {
    CloseUploadLocked();
    RefreshCapacityLocked();
    if (IsHuntPath(rel_path)) {
      ReloadHuntFilesLocked(nullptr, /*apply_autostart=*/false);
    }
  }

  res.ok = true;
  std::snprintf(res.message, sizeof(res.message), "Wrote %u B @ %u",
                unsigned(len), unsigned(offset));
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

SdActionResult DeleteSdFile(std::string_view rel_path) {
  SdActionResult res{};
  if (rel_path.empty() || rel_path == "." || rel_path == "/") {
    std::snprintf(res.message, sizeof(res.message), "Refusing empty path");
    return res;
  }
  char full_path[96];
  if (!BuildSafePath(rel_path, full_path, sizeof(full_path))) {
    std::snprintf(res.message, sizeof(res.message), "Invalid path");
    return res;
  }

  k_mutex_lock(&g_sd_mutex, K_FOREVER);
  if (!g_status.mounted && !MountLocked()) {
    std::snprintf(res.message, sizeof(res.message), "SD card not mounted");
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  const int rc = fs_unlink(full_path);
  if (rc == 0) {
    RefreshCapacityLocked();
    if (IsHuntPath(rel_path)) {
      ReloadHuntFilesLocked(nullptr, /*apply_autostart=*/false);
    }
    res.ok = true;
    std::snprintf(res.message, sizeof(res.message), "Deleted %.*s",
                  static_cast<int>(std::min<size_t>(rel_path.size(), 48)),
                  rel_path.data());
  } else if (rc == -ENOENT && IsHuntPath(rel_path)) {
    ReloadHuntFilesLocked(nullptr, /*apply_autostart=*/false);
    res.ok = true;
    std::snprintf(res.message, sizeof(res.message), "Already cleared (%.*s)",
                  static_cast<int>(std::min<size_t>(rel_path.size(), 40)),
                  rel_path.data());
  } else if (rc == -ENOENT) {
    std::snprintf(res.message, sizeof(res.message), "File not found (-2)");
  } else {
    std::snprintf(res.message, sizeof(res.message), "Delete failed (%d)", rc);
  }
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

namespace {

void PutLe16(uint8_t* p, uint16_t v) {
  p[0] = static_cast<uint8_t>(v & 0xFFu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
}

void PutLe32(uint8_t* p, uint32_t v) {
  p[0] = static_cast<uint8_t>(v & 0xFFu);
  p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
  p[2] = static_cast<uint8_t>((v >> 16) & 0xFFu);
  p[3] = static_cast<uint8_t>((v >> 24) & 0xFFu);
}

int ZeroSectorsLocked(uint32_t start_lba, uint32_t count) {
  std::memset(g_up_buf, 0, sizeof(g_up_buf));
  uint32_t lba = start_lba;
  uint32_t rem = count;
  uint32_t ops = 0;
  while (rem > 0) {
    const uint32_t n = (rem >= 2u) ? 2u : 1u;
    const int rc = disk_access_write(kDiskName, g_up_buf, lba, n);
    if (rc != 0) {
      return rc;
    }
    lba += n;
    rem -= n;
    if ((++ops & 63u) == 0u) {
      k_yield();
    }
  }
  return 0;
}

}  // namespace

SdActionResult FormatSdCardFat32(uint32_t max_size_mb) {
  SdActionResult res{};
  k_mutex_lock(&g_sd_mutex, K_FOREVER);

  CloseUploadLocked();
  g_status.logging_enabled = false;
  g_logging.store(false, std::memory_order_release);
  g_status.active_log_file[0] = '\0';
  g_status.log_entries = 0;

  if (g_status.mounted) {
    (void)fs_unmount(&g_mp);
    g_status.mounted = false;
    g_mounted.store(false, std::memory_order_release);
    g_status.total_mb = 0;
    g_status.free_mb = 0;
  }

  int rc = disk_access_ioctl(kDiskName, DISK_IOCTL_CTRL_INIT, nullptr);
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "SD init failed (%d)", rc);
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  uint32_t total_sectors = 0;
  uint32_t sector_size = 512;
  rc = disk_access_ioctl(kDiskName, DISK_IOCTL_GET_SECTOR_COUNT, &total_sectors);
  if (rc != 0 || total_sectors < 133120u) {
    std::snprintf(res.message, sizeof(res.message),
                  "SD too small or unreadable (%u sec)", unsigned(total_sectors));
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  (void)disk_access_ioctl(kDiskName, DISK_IOCTL_GET_SECTOR_SIZE, &sector_size);
  if (sector_size != 512u) {
    std::snprintf(res.message, sizeof(res.message),
                  "Unsupported sector size (%u)", unsigned(sector_size));
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  constexpr uint32_t kPartStart = 2048u;  // 1 MiB aligned
  constexpr uint32_t kRsvdSectors = 32u;
  constexpr uint32_t kNumFats = 2u;

  const uint32_t cap_mb = (max_size_mb > 0u) ? max_size_mb : 8192u;
  const uint64_t avail_sectors = static_cast<uint64_t>(total_sectors - kPartStart);
  const uint64_t cap_sectors = static_cast<uint64_t>(cap_mb) * 2048ULL;
  const uint32_t part_sectors = static_cast<uint32_t>(
      std::min<uint64_t>(avail_sectors, std::min<uint64_t>(cap_sectors, 0xFFFFFFFFULL)));

  uint8_t spc = 1u;
  if (part_sectors >= 16777216u) {
    spc = 64u;  // 32 KiB clusters (>= 8 GiB -> ~262k clusters, fast FAT write)
  } else if (part_sectors >= 4194304u) {
    spc = 16u;  // 8 KiB clusters (2..8 GiB -> 262k..524k clusters)
  } else if (part_sectors >= 1048576u) {
    spc = 8u;   // 4 KiB clusters (512 MiB..2 GiB)
  }

  const uint32_t clusters_est = (part_sectors - kRsvdSectors) / spc;
  const uint32_t fat_sectors = ((clusters_est + 2u) * 4u + 511u) / 512u;
  const uint32_t data_sectors =
      part_sectors - kRsvdSectors - (kNumFats * fat_sectors);
  const uint32_t total_clusters = data_sectors / spc;
  if (total_clusters < 65525u) {
    std::snprintf(res.message, sizeof(res.message),
                  "Partition too small for FAT32 (%u clus)",
                  unsigned(total_clusters));
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  PW_LOG_INFO("Formatting SD: disk=%u MB, part=%u MB (LBA %u, %u sec, spc=%u, fat=%u sec)",
              unsigned(total_sectors / 2048u),
              unsigned(part_sectors / 2048u),
              unsigned(kPartStart),
              unsigned(part_sectors),
              unsigned(spc),
              unsigned(fat_sectors));

  // 1. Write MBR at LBA 0 and read back to verify the card actually stores writes.
  std::memset(g_up_buf, 0, sizeof(g_up_buf));
  uint8_t* mbr = g_up_buf;
  uint8_t* pte = mbr + 446;
  pte[0] = 0x00u;
  pte[1] = 0xFEu;
  pte[2] = 0xFFu;
  pte[3] = 0xFFu;
  pte[4] = 0x0Cu;  // W95 FAT32 (LBA)
  pte[5] = 0xFEu;
  pte[6] = 0xFFu;
  pte[7] = 0xFFu;
  PutLe32(pte + 8, kPartStart);
  PutLe32(pte + 12, part_sectors);
  mbr[510] = 0x55u;
  mbr[511] = 0xAAu;

  rc = disk_access_write(kDiskName, mbr, 0, 1);
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "MBR write failed (%d)", rc);
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  (void)disk_access_ioctl(kDiskName, DISK_IOCTL_CTRL_SYNC, nullptr);
  rc = disk_access_read(kDiskName, g_up_buf + 512, 0, 1);
  if (rc != 0 || std::memcmp(mbr, g_up_buf + 512, 512) != 0) {
    std::snprintf(res.message, sizeof(res.message),
                  "SD verify fail (rc=%d %uMB got=%02x%02x%02x%02x)",
                  rc, unsigned(total_sectors / 2048u),
                  unsigned(g_up_buf[512]), unsigned(g_up_buf[513]),
                  unsigned(g_up_buf[514]), unsigned(g_up_buf[515]));
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  // 2. Write FAT32 Volume Boot Record (VBR) at kPartStart and backup at +6.
  std::memset(g_up_buf, 0, sizeof(g_up_buf));
  uint8_t* vbr = g_up_buf;
  vbr[0] = 0xEBu;
  vbr[1] = 0x58u;
  vbr[2] = 0x90u;
  std::memcpy(vbr + 3, "MSWIN4.1", 8);
  PutLe16(vbr + 11, 512u);
  vbr[13] = spc;
  PutLe16(vbr + 14, static_cast<uint16_t>(kRsvdSectors));
  vbr[16] = static_cast<uint8_t>(kNumFats);
  vbr[21] = 0xF8u;
  PutLe16(vbr + 24, 63u);
  PutLe16(vbr + 26, 255u);
  PutLe32(vbr + 28, kPartStart);
  PutLe32(vbr + 32, part_sectors);
  PutLe32(vbr + 36, fat_sectors);
  PutLe32(vbr + 44, 2u);  // RootClus = 2
  PutLe16(vbr + 48, 1u);  // FSInfo = 1
  PutLe16(vbr + 50, 6u);  // BkBootSec = 6
  vbr[64] = 0x80u;
  vbr[66] = 0x29u;
  PutLe32(vbr + 67, k_uptime_get_32() ^ 0x54444F4Eu);
  std::memcpy(vbr + 71, "TDONGLE    ", 11);
  std::memcpy(vbr + 82, "FAT32   ", 8);
  vbr[510] = 0x55u;
  vbr[511] = 0xAAu;

  rc = disk_access_write(kDiskName, vbr, kPartStart, 1);
  if (rc == 0) {
    rc = disk_access_write(kDiskName, vbr, kPartStart + 6u, 1);
  }
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "VBR write failed (%d)", rc);
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  // 3. Write FSInfo at kPartStart + 1 and backup at +7.
  std::memset(g_up_buf, 0, sizeof(g_up_buf));
  uint8_t* fsi = g_up_buf;
  PutLe32(fsi + 0, 0x41615252u);
  PutLe32(fsi + 484, 0x61417272u);
  PutLe32(fsi + 488, total_clusters - 1u);
  PutLe32(fsi + 492, 3u);
  fsi[510] = 0x55u;
  fsi[511] = 0xAAu;

  rc = disk_access_write(kDiskName, fsi, kPartStart + 1u, 1);
  if (rc == 0) {
    rc = disk_access_write(kDiskName, fsi, kPartStart + 7u, 1);
  }
  if (rc == 0) {
    rc = ZeroSectorsLocked(kPartStart + 2u, 4u);
  }
  if (rc == 0) {
    rc = ZeroSectorsLocked(kPartStart + 8u, kRsvdSectors - 8u);
  }
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "Reserved write failed (%d)", rc);
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  // 4. Write FAT1 and FAT2 (first sector holds media/EOC/root, rest zeroed).
  for (uint32_t f = 0; f < kNumFats; ++f) {
    const uint32_t fat_lba = kPartStart + kRsvdSectors + f * fat_sectors;
    std::memset(g_up_buf, 0, 512);
    PutLe32(g_up_buf + 0, 0x0FFFFFF8u);
    PutLe32(g_up_buf + 4, 0x0FFFFFFFu);
    PutLe32(g_up_buf + 8, 0x0FFFFFFFu);
    rc = disk_access_write(kDiskName, g_up_buf, fat_lba, 1);
    if (rc == 0 && fat_sectors > 1u) {
      rc = ZeroSectorsLocked(fat_lba + 1u, fat_sectors - 1u);
    }
    if (rc != 0) {
      std::snprintf(res.message, sizeof(res.message), "FAT%u write failed (%d)",
                    unsigned(f + 1u), rc);
      SetLastErrorLocked(res.message);
      k_mutex_unlock(&g_sd_mutex);
      return res;
    }
  }

  // 5. Write Root Directory cluster (volume label entry + zeroed remaining sectors).
  const uint32_t root_lba = kPartStart + kRsvdSectors + kNumFats * fat_sectors;
  std::memset(g_up_buf, 0, 512);
  std::memcpy(g_up_buf, "TDONGLE    ", 11);
  g_up_buf[11] = 0x08u;  // ATTR_VOLUME_ID
  rc = disk_access_write(kDiskName, g_up_buf, root_lba, 1);
  if (rc == 0 && spc > 1u) {
    rc = ZeroSectorsLocked(root_lba + 1u, spc - 1u);
  }
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "Root dir write failed (%d)", rc);
    SetLastErrorLocked(res.message);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }

  (void)disk_access_ioctl(kDiskName, DISK_IOCTL_CTRL_SYNC, nullptr);

  // 6. Mount the freshly formatted FAT32 filesystem immediately.
  if (!MountLocked()) {
    std::snprintf(res.message, sizeof(res.message),
                  "Formatted, mount failed (%.32s)", g_status.last_error);
    k_mutex_unlock(&g_sd_mutex);
    return res;
  }
  ReloadHuntFilesLocked(nullptr, /*apply_autostart=*/false);
  res.ok = true;
  std::snprintf(res.message, sizeof(res.message),
                "Formatted %u MB FAT32 (TDONGLE)",
                unsigned(g_status.total_mb));
  k_mutex_unlock(&g_sd_mutex);
  return res;
}

}  // namespace tdongle
