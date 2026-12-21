// MCUboot A/B firmware updater (microSD drop-in + Pigweed RPC streaming).
#define PW_LOG_MODULE_NAME "ota"

#include "ota_updater.h"

#include <algorithm>
#include <cstdio>
#include <cstring>

#include <zephyr/dfu/flash_img.h>
#include <zephyr/dfu/mcuboot.h>
#include <zephyr/fs/fs.h>
#include <zephyr/kernel.h>
#include <zephyr/storage/flash_map.h>
#include <zephyr/sys/reboot.h>

#include "pw_log/log.h"
#include "sd_storage.h"
#include "usb_drive.h"

namespace tdongle {
namespace {

constexpr uint32_t kMcubootMagic = 0x96f3b83du;
constexpr const char* kFwVersion = "0.2.0-mcuboot";

K_MUTEX_DEFINE(g_ota_mutex);

flash_img_context g_flash_img{};
bool g_in_progress = false;
uint32_t g_total_bytes = 0;
uint32_t g_bytes_written = 0;
uint8_t g_sd_buf[512];

k_work_delayable g_ota_reboot_work;
bool g_reboot_work_inited = false;

void ScheduleOtaReboot() {
  if (!g_reboot_work_inited) {
    k_work_init_delayable(&g_ota_reboot_work, [](k_work*) {
      tdongle_usb_restore_jtag_phy();
      sys_reboot(SYS_REBOOT_COLD);
    });
    g_reboot_work_inited = true;
  }
  k_work_reschedule(&g_ota_reboot_work, K_MSEC(250));
}

uint32_t GetSlot1SizeBytes() {
#if PARTITION_EXISTS(slot1_partition)
  return static_cast<uint32_t>(PARTITION_SIZE(slot1_partition));
#else
  return 0;
#endif
}

bool ValidateMcubootMagic(const uint8_t* data, size_t len) {
  if (len < 4) {
    return false;
  }
  const uint32_t magic = static_cast<uint32_t>(data[0]) |
                         (static_cast<uint32_t>(data[1]) << 8) |
                         (static_cast<uint32_t>(data[2]) << 16) |
                         (static_cast<uint32_t>(data[3]) << 24);
  return magic == kMcubootMagic;
}

void DrawOtaProgress(Screen* screen, const char* title, uint32_t done, uint32_t total) {
  if (screen == nullptr || !screen->IsReady()) {
    return;
  }
  const uint32_t pct = (total > 0) ? std::min<uint32_t>(100u, (done * 100u) / total) : 0u;
  screen->Lock();
  screen->Clear(color::kBlack);
  const uint16_t hdr_bg = Rgb(0, 95, 160);
  screen->FillRect(0, 0, Screen::kWidth, 18, hdr_bg);
  screen->DrawText(4, 1, title, Font::kSmall, color::kWhite, hdr_bg);

  char line[24];
  std::snprintf(line, sizeof(line), "%u%% (%u KB)", unsigned(pct), unsigned(done / 1024u));
  screen->DrawText(8, 26, line, Font::kSmall, color::kCyan);

  constexpr int kBarX = 8;
  constexpr int kBarY = 50;
  constexpr int kBarW = 144;
  constexpr int kBarH = 14;
  screen->FillRect(kBarX, kBarY, kBarW, kBarH, Rgb(30, 40, 52));
  const int fill_w = static_cast<int>((kBarW * pct) / 100u);
  if (fill_w > 0) {
    screen->FillRect(kBarX, kBarY, fill_w, kBarH, color::kGreen);
  }
  screen->Flush();
  screen->Unlock();
}

}  // namespace

void InitOtaUpdater() {
  if (!IS_ENABLED(CONFIG_BOOTLOADER_MCUBOOT)) {
    PW_LOG_INFO("MCUboot not enabled in this build");
    return;
  }
  if (!boot_is_img_confirmed()) {
    const int rc = boot_write_img_confirmed();
    if (rc == 0) {
      PW_LOG_INFO("MCUboot: confirmed newly swapped firmware image (%s)", kFwVersion);
    } else {
      PW_LOG_ERROR("MCUboot: boot_write_img_confirmed failed (%d)", rc);
    }
  } else {
    PW_LOG_INFO("MCUboot: running confirmed firmware (%s, slot1=%u KB)",
                kFwVersion, unsigned(GetSlot1SizeBytes() / 1024u));
  }
}

OtaStatus GetOtaStatus() {
  k_mutex_lock(&g_ota_mutex, K_FOREVER);
  OtaStatus st{};
  st.mcuboot_enabled = IS_ENABLED(CONFIG_BOOTLOADER_MCUBOOT);
  st.confirmed = st.mcuboot_enabled ? boot_is_img_confirmed() : true;
  st.slot1_max_bytes = GetSlot1SizeBytes();
  st.in_progress = g_in_progress;
  st.bytes_written = g_bytes_written;
  st.total_bytes = g_total_bytes;
  std::strncpy(st.fw_version, kFwVersion, sizeof(st.fw_version) - 1);
  k_mutex_unlock(&g_ota_mutex);
  return st;
}

bool CheckAndApplyBootSdUpdate(Screen& screen) {
  if (!IsSdMounted()) {
    return false;
  }
  fs_dirent entry{};
  if (fs_stat("/SD:/update.bin", &entry) != 0 || entry.type != FS_DIR_ENTRY_FILE) {
    return false;
  }
  PW_LOG_WARN("Found /SD:/update.bin (%u B) on boot — starting MCUboot update!",
              unsigned(entry.size));
  const OtaResult res = ApplySdFirmwareUpdate("update.bin", &screen);
  if (!res.ok) {
    PW_LOG_ERROR("Boot SD update failed: %s", res.message);
    return false;
  }
  return true;
}

OtaResult ApplySdFirmwareUpdate(std::string_view rel_path, Screen* screen) {
  OtaResult res{};
  if (!IS_ENABLED(CONFIG_BOOTLOADER_MCUBOOT)) {
    std::snprintf(res.message, sizeof(res.message), "MCUboot disabled");
    return res;
  }
  if (!IsSdMounted()) {
    std::snprintf(res.message, sizeof(res.message), "microSD not mounted");
    return res;
  }

  std::string_view clean = rel_path.empty() ? std::string_view("update.bin") : rel_path;
  while (!clean.empty() && clean.front() == '/') {
    clean.remove_prefix(1);
  }
  if (clean.find("..") != std::string_view::npos || clean.find(':') != std::string_view::npos) {
    std::snprintf(res.message, sizeof(res.message), "Invalid SD path");
    return res;
  }

  char full_path[80];
  std::snprintf(full_path, sizeof(full_path), "/SD:/%.*s",
                static_cast<int>(clean.size()), clean.data());

  fs_dirent entry{};
  if (fs_stat(full_path, &entry) != 0 || entry.type != FS_DIR_ENTRY_FILE) {
    std::snprintf(res.message, sizeof(res.message), "File not found: %.*s",
                  static_cast<int>(std::min<size_t>(clean.size(), 36)), clean.data());
    return res;
  }

  const uint32_t max_bytes = GetSlot1SizeBytes();
  if (entry.size < 64 || entry.size > max_bytes) {
    std::snprintf(res.message, sizeof(res.message), "Bad size (%u B, max %u B)",
                  unsigned(entry.size), unsigned(max_bytes));
    return res;
  }

  k_mutex_lock(&g_ota_mutex, K_FOREVER);

  fs_file_t file;
  fs_file_t_init(&file);
  int rc = fs_open(&file, full_path, FS_O_READ);
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "fs_open failed (%d)", rc);
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  // Peek first chunk and verify MCUboot image magic before erasing slot1!
  ssize_t n = fs_read(&file, g_sd_buf, sizeof(g_sd_buf));
  if (n < 4 || !ValidateMcubootMagic(g_sd_buf, static_cast<size_t>(n))) {
    fs_close(&file);
    std::snprintf(res.message, sizeof(res.message),
                  "Not a signed MCUboot image (bad magic)");
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  rc = flash_img_init(&g_flash_img);
  if (rc != 0) {
    fs_close(&file);
    std::snprintf(res.message, sizeof(res.message), "flash_img_init failed (%d)", rc);
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  g_in_progress = true;
  g_total_bytes = static_cast<uint32_t>(entry.size);
  g_bytes_written = 0;
  DrawOtaProgress(screen, "SD FW UPDATE", 0, g_total_bytes);

  uint32_t last_pct_drawn = 0;
  while (n > 0) {
    const bool is_last = (g_bytes_written + static_cast<uint32_t>(n)) >= g_total_bytes;
    rc = flash_img_buffered_write(&g_flash_img, g_sd_buf, static_cast<size_t>(n), is_last);
    if (rc != 0) {
      std::snprintf(res.message, sizeof(res.message), "Flash write failed (%d)", rc);
      g_in_progress = false;
      fs_close(&file);
      k_mutex_unlock(&g_ota_mutex);
      return res;
    }
    g_bytes_written += static_cast<uint32_t>(n);
    const uint32_t pct = (g_bytes_written * 100u) / g_total_bytes;
    if (pct >= last_pct_drawn + 5u || pct == 100u) {
      last_pct_drawn = pct;
      DrawOtaProgress(screen, "SD FW UPDATE", g_bytes_written, g_total_bytes);
    }
    if (is_last) {
      break;
    }
    n = fs_read(&file, g_sd_buf, sizeof(g_sd_buf));
  }
  fs_close(&file);

  if (n < 0) {
    std::snprintf(res.message, sizeof(res.message), "SD read failed (%d)", int(n));
    g_in_progress = false;
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  rc = boot_request_upgrade(BOOT_UPGRADE_TEST);
  g_in_progress = false;
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "boot_request_upgrade failed (%d)", rc);
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  // Rename /SD:/update.bin -> /SD:/update.bak so we don't re-flash on reboot!
  if (clean == "update.bin") {
    fs_unlink("/SD:/update.bak");
    fs_rename("/SD:/update.bin", "/SD:/update.bak");
  }

  res.ok = true;
  res.bytes_written = g_bytes_written;
  std::snprintf(res.message, sizeof(res.message),
                "Flashed %u B to slot1; rebooting...", unsigned(g_bytes_written));
  PW_LOG_WARN("%s", res.message);
  k_mutex_unlock(&g_ota_mutex);

  ScheduleOtaReboot();
  return res;
}

OtaResult OtaStreamBegin(uint32_t total_bytes) {
  OtaResult res{};
  if (!IS_ENABLED(CONFIG_BOOTLOADER_MCUBOOT)) {
    std::snprintf(res.message, sizeof(res.message), "MCUboot disabled");
    return res;
  }
  const uint32_t max_bytes = GetSlot1SizeBytes();
  if (total_bytes < 64 || total_bytes > max_bytes) {
    std::snprintf(res.message, sizeof(res.message),
                  "Invalid image size %u B (max %u B)",
                  unsigned(total_bytes), unsigned(max_bytes));
    return res;
  }

  k_mutex_lock(&g_ota_mutex, K_FOREVER);
  const int rc = flash_img_init(&g_flash_img);
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "flash_img_init failed (%d)", rc);
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }
  g_in_progress = true;
  g_total_bytes = total_bytes;
  g_bytes_written = 0;
  res.ok = true;
  std::snprintf(res.message, sizeof(res.message),
                "OTA ready (%u B -> slot1)", unsigned(total_bytes));
  PW_LOG_INFO("%s", res.message);
  k_mutex_unlock(&g_ota_mutex);
  return res;
}

OtaResult OtaStreamWriteChunk(uint32_t offset, const uint8_t* data, size_t len) {
  OtaResult res{};
  k_mutex_lock(&g_ota_mutex, K_FOREVER);
  if (!g_in_progress) {
    std::snprintf(res.message, sizeof(res.message), "No active OTA session");
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }
  if (offset != g_bytes_written) {
    std::snprintf(res.message, sizeof(res.message),
                  "Offset mismatch (got %u, want %u)",
                  unsigned(offset), unsigned(g_bytes_written));
    res.bytes_written = g_bytes_written;
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }
  if (offset == 0 && !ValidateMcubootMagic(data, len)) {
    g_in_progress = false;
    std::snprintf(res.message, sizeof(res.message),
                  "Not a signed MCUboot image (bad magic)");
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }
  if (g_bytes_written + len > g_total_bytes) {
    std::snprintf(res.message, sizeof(res.message), "Write exceeds declared total_bytes");
    res.bytes_written = g_bytes_written;
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  const int rc = flash_img_buffered_write(&g_flash_img, data, len, false);
  if (rc != 0) {
    g_in_progress = false;
    std::snprintf(res.message, sizeof(res.message), "Flash write failed (%d)", rc);
    res.bytes_written = g_bytes_written;
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }
  g_bytes_written += static_cast<uint32_t>(len);
  res.ok = true;
  res.bytes_written = g_bytes_written;
  k_mutex_unlock(&g_ota_mutex);
  return res;
}

OtaResult OtaStreamFinish(bool reboot_now) {
  OtaResult res{};
  k_mutex_lock(&g_ota_mutex, K_FOREVER);
  if (!g_in_progress) {
    std::snprintf(res.message, sizeof(res.message), "No active OTA session");
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }
  if (g_bytes_written != g_total_bytes) {
    std::snprintf(res.message, sizeof(res.message),
                  "Incomplete image (%u / %u B)",
                  unsigned(g_bytes_written), unsigned(g_total_bytes));
    res.bytes_written = g_bytes_written;
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  int rc = flash_img_buffered_write(&g_flash_img, nullptr, 0, true);
  if (rc != 0) {
    g_in_progress = false;
    std::snprintf(res.message, sizeof(res.message), "Final flush failed (%d)", rc);
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  rc = boot_request_upgrade(BOOT_UPGRADE_TEST);
  g_in_progress = false;
  if (rc != 0) {
    std::snprintf(res.message, sizeof(res.message), "boot_request_upgrade failed (%d)", rc);
    k_mutex_unlock(&g_ota_mutex);
    return res;
  }

  res.ok = true;
  res.bytes_written = g_bytes_written;
  std::snprintf(res.message, sizeof(res.message),
                "OTA complete (%u B); %s",
                unsigned(g_bytes_written),
                reboot_now ? "rebooting..." : "reboot to apply");
  PW_LOG_WARN("%s", res.message);
  k_mutex_unlock(&g_ota_mutex);

  if (reboot_now) {
    ScheduleOtaReboot();
  }
  return res;
}

OtaResult OtaStreamAbort() {
  OtaResult res{};
  k_mutex_lock(&g_ota_mutex, K_FOREVER);
  g_in_progress = false;
  g_bytes_written = 0;
  g_total_bytes = 0;
  res.ok = true;
  std::snprintf(res.message, sizeof(res.message), "OTA aborted");
  k_mutex_unlock(&g_ota_mutex);
  return res;
}

}  // namespace tdongle
