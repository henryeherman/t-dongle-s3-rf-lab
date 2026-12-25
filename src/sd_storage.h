// Thread-safe microSD FAT32 storage, standalone RF CSV logger, persistent
// config (/SD:/config.ini), and 24-bit BMP LCD screenshot capture.
#pragma once

#include <cstddef>
#include <cstdint>
#include <functional>
#include <string_view>

#include "distance_estimator.h"
#include "dongle_state.h"
#include "screen.h"
#include "wifi_analyzer.h"

namespace tdongle {

struct StorageStatus {
  bool mounted = false;
  uint32_t total_mb = 0;
  uint32_t free_mb = 0;
  bool logging_enabled = false;
  uint32_t log_interval_s = 15;
  char active_log_file[48] = {};
  uint32_t log_entries = 0;
  uint32_t screenshots_saved = 0;
  char last_error[64] = {};
};

struct ScreenshotResult {
  bool ok = false;
  char path[48] = {};
  uint32_t size_bytes = 0;
  char error[64] = {};
};

struct SdFileItem {
  char name[64] = {};
  bool is_dir = false;
  uint32_t size_bytes = 0;
};

struct SdActionResult {
  bool ok = false;
  char message[64] = {};
};

struct HuntTargetConfig {
  bool enabled = false;
  bool autostart = false;
  DistanceConfig dist{};
  char label[24] = {};
};

// Returns persistent SD hunt target configs loaded from /SD:/track_wifi.txt
// and /SD:/track_ble.txt (automatically refreshed on mount/write/delete).
HuntTargetConfig GetHuntWifiConfig();
HuntTargetConfig GetHuntBleConfig();
void ReloadSdHuntTargets(DongleState* state = nullptr);

// Initializes mutexes and attempts to mount the microSD card at /SD:.
// Safe to call when no card is inserted (leaves mounted=false).
bool InitSdStorage(DongleState& state);

// Attempts to mount /SD: (or refreshes capacity stats if already mounted).
StorageStatus MountSdStorage();

// Safely stops logging and unmounts /SD:.
SdActionResult UnmountSdStorage();

// Returns current SD mount, capacity, logging, and screenshot status.
StorageStatus GetStorageStatus();

// Lightweight lock-free status checks for StatusResponse / UI loop.
bool IsSdMounted();
bool IsSdLogging();
uint32_t GetSdLogIntervalSeconds();

// Enables or disables continuous RF CSV logging to /SD:/logs/rf_XXXX.csv.
// If interval_s == 0, preserves the current interval (default 15 s).
StorageStatus SetSdLogging(bool enabled, uint32_t interval_s = 0);

// Appends one snapshot of current Wi-Fi/Channel/BLE/Link/Distance data to the
// active CSV log file (auto-creating a log file if needed).
StorageStatus LogRfSnapshot(int64_t uptime_s, const LinkQualityData& link);

// Saves the current 160x80 LCD framebuffer as a 24-bit BMP in /SD:/shots/.
ScreenshotResult SaveLcdScreenshot(const Screen& screen);

// Saves current pet/view/banner/distance/logging settings to /SD:/config.ini.
SdActionResult SaveSdConfig(const DongleState& state);

// Loads settings from /SD:/config.ini into state, distance estimator, and SD.
SdActionResult LoadSdConfig(DongleState& state);

// Lists entries in a relative directory under /SD: (e.g. "", "logs", "shots").
// Returns 0 on success or negative errno on failure.
int ListSdDirectory(std::string_view rel_path,
                    const std::function<bool(const SdFileItem&)>& cb);

// Streams a file under /SD: in chunks up to 256 bytes.
// Callback receives (offset, data, len, eof) and returns false to cancel.
int ReadSdFile(
    std::string_view rel_path,
    const std::function<bool(uint32_t, const uint8_t*, size_t, bool)>& cb);

// Writes a chunk to a file under /SD: (creating parent dirs; offset == 0 truncates).
SdActionResult WriteSdFileChunk(std::string_view rel_path,
                                uint32_t offset,
                                const uint8_t* data,
                                size_t len);

// Sector-buffered streaming upload session under /SD: (used by Storage.UploadFile).
SdActionResult BeginSdUpload(std::string_view rel_path);
SdActionResult WriteSdUploadData(uint32_t offset,
                                 const uint8_t* data,
                                 size_t len,
                                 uint32_t* total_written_out = nullptr);
SdActionResult FinishSdUpload(uint32_t* total_written_out = nullptr);
void AbortSdUpload();

// Deletes a file under /SD: (refuses empty path or directory traversal).
SdActionResult DeleteSdFile(std::string_view rel_path);

// Creates a standard MBR + FAT32 partition on the microSD card (capped at
// max_size_mb MiB, default 8192 MiB = 8 GiB; smaller cards use full capacity),
// verifies sector writeback, and mounts /SD:.
SdActionResult FormatSdCardFat32(uint32_t max_size_mb = 8192);

}  // namespace tdongle
