// MCUboot A/B firmware updater supporting both:
//   1. Drop-in microSD updates (/SD:/update.bin -> slot1_partition + swap)
//   2. Live Pigweed RPC streaming updates (OtaBegin / OtaWriteChunk / OtaFinish)
// with automatic image confirmation on healthy boot and automatic rollback on crash.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string_view>

#include "screen.h"

namespace tdongle {

struct OtaStatus {
  bool mcuboot_enabled = false;
  bool confirmed = false;
  uint32_t slot1_max_bytes = 0;
  bool in_progress = false;
  uint32_t bytes_written = 0;
  uint32_t total_bytes = 0;
  char fw_version[32] = {};
};

struct OtaResult {
  bool ok = false;
  uint32_t bytes_written = 0;
  char message[64] = {};
};

// Confirms the currently running MCUboot image (prevents rollback on next reboot)
// and initializes OTA state. Call once after core hardware is healthy.
void InitOtaUpdater();

// Returns current MCUboot slot & streaming OTA state.
OtaStatus GetOtaStatus();

// Checks if /SD:/update.bin exists; if so, flashes it to slot1 with a live LCD
// progress bar, renames it to /SD:/update.bak, marks upgrade test, and reboots.
// Returns true only if an update was found and reboot scheduled.
bool CheckAndApplyBootSdUpdate(Screen& screen);

// Flashes a signed MCUboot image from /SD:/<rel_path> (default "update.bin")
// into slot1_partition, marks upgrade test, renames update.bin -> update.bak,
// and schedules a reboot.
OtaResult ApplySdFirmwareUpdate(std::string_view rel_path, Screen* screen = nullptr);

// Pigweed RPC streaming OTA session into slot1_partition.
OtaResult OtaStreamBegin(uint32_t total_bytes);
OtaResult OtaStreamWriteChunk(uint32_t offset, const uint8_t* data, size_t len);
OtaResult OtaStreamFinish(bool reboot_now);
OtaResult OtaStreamAbort();

}  // namespace tdongle
