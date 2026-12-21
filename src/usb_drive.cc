// Switchable Composite USB Mass Storage + CDC-ACM Pigweed RPC mode.
#define PW_LOG_MODULE_NAME "usbdrv"

#include "usb_drive.h"

#include <atomic>
#include <cstdio>

#include <zephyr/device.h>
#include <zephyr/drivers/gpio.h>
#include <zephyr/drivers/led_strip.h>
#include <zephyr/kernel.h>
#include <zephyr/storage/disk_access.h>
#include <zephyr/sys/reboot.h>

#include "pw_log/log.h"
#include "rpc_server.h"
#include "sd_storage.h"

extern "C" {
int tdongle_usbd_start(void);
void tdongle_usbd_stop(void);
bool tdongle_usbd_is_configured(void);
bool tdongle_usbd_is_suspended(void);
}

namespace tdongle {
namespace {

constexpr uint32_t kUsbDriveMagic = 0x55534244u;  // "USBD"
constexpr uint32_t kUsbDriveMagicInv = ~kUsbDriveMagic;

// Retained across esp_restart() in ESP32-S3 RTC Slow RAM (not zeroed on reboot).
__attribute__((section(".rtc_noinit"))) volatile uint32_t g_rtc_usb_magic;
__attribute__((section(".rtc_noinit"))) volatile uint32_t g_rtc_usb_magic_inv;

std::atomic<bool> g_usb_drive_active{false};
std::atomic<bool> g_exit_requested{false};

k_work_delayable g_enter_work;
k_work_delayable g_exit_work;
bool g_works_inited = false;

void EnsureWorksInited() {
  if (g_works_inited) {
    return;
  }
  k_work_init_delayable(&g_enter_work, [](k_work*) {
    UnmountSdStorage();
    g_rtc_usb_magic = kUsbDriveMagic;
    g_rtc_usb_magic_inv = kUsbDriveMagicInv;
    sys_reboot(SYS_REBOOT_COLD);
  });
  k_work_init_delayable(&g_exit_work, [](k_work*) {
    g_rtc_usb_magic = 0u;
    g_rtc_usb_magic_inv = 0u;
    tdongle_usbd_stop();
    k_msleep(80);
    sys_reboot(SYS_REBOOT_COLD);
  });
  g_works_inited = true;
}

uint32_t ProbeSdCapacityMb(bool* sd_ready) {
  *sd_ready = false;
  if (disk_access_ioctl("SD", DISK_IOCTL_CTRL_INIT, nullptr) != 0) {
    return 0;
  }
  uint32_t sector_count = 0;
  uint32_t sector_size = 512;
  if (disk_access_ioctl("SD", DISK_IOCTL_GET_SECTOR_COUNT, &sector_count) != 0) {
    return 0;
  }
  disk_access_ioctl("SD", DISK_IOCTL_GET_SECTOR_SIZE, &sector_size);
  *sd_ready = true;
  const uint64_t bytes =
      static_cast<uint64_t>(sector_count) * static_cast<uint64_t>(sector_size);
  return static_cast<uint32_t>(bytes >> 20);
}

void DrawUsbDriveScreen(Screen& screen,
                        bool sd_ready,
                        uint32_t cap_mb,
                        bool usb_ok,
                        bool configured,
                        bool suspended,
                        int64_t uptime_s,
                        bool exiting) {
  screen.Lock();
  screen.Clear(color::kBlack);

  const uint16_t hdr_bg = exiting ? color::kYellow
                                  : (configured ? Rgb(0, 120, 180) : Rgb(0, 70, 130));
  const uint16_t hdr_fg = exiting ? color::kBlack : color::kWhite;
  screen.FillRect(0, 0, Screen::kWidth, 18, hdr_bg);
  screen.DrawText(8, 1, exiting ? "EXITING USB..." : "USB DRIVE MODE",
                  Font::kSmall, hdr_fg, hdr_bg);

  char line1[24];
  if (sd_ready) {
    std::snprintf(line1, sizeof(line1), "SD: %u MB", unsigned(cap_mb));
  } else {
    std::snprintf(line1, sizeof(line1), "SD: NO CARD");
  }
  screen.DrawText(4, 22, line1, Font::kSmall,
                  sd_ready ? color::kGreen : color::kRed);

  char line2[32];
  if (!usb_ok) {
    std::snprintf(line2, sizeof(line2), "USB INIT ERR");
  } else if (configured && !suspended) {
    std::snprintf(line2, sizeof(line2), "HOST MOUNTED");
  } else if (suspended) {
    std::snprintf(line2, sizeof(line2), "USB SUSPENDED");
  } else {
    std::snprintf(line2, sizeof(line2), "WAIT HOST %us",
                  unsigned(uptime_s));
  }
  screen.DrawText(4, 40, line2, Font::kSmall,
                  (configured && !suspended) ? color::kCyan : color::kYellow);

  screen.FillRect(0, 62, Screen::kWidth, 18, Rgb(22, 30, 46));
  screen.DrawText(4, 63, "BOOT/RPC: EXIT", Font::kSmall, color::kWhite,
                  Rgb(22, 30, 46));

  screen.Flush();
  screen.Unlock();
}

}  // namespace

bool ConsumeUsbDriveBootRequest() {
  const bool requested =
      (g_rtc_usb_magic == kUsbDriveMagic) &&
      (g_rtc_usb_magic_inv == kUsbDriveMagicInv);
  g_rtc_usb_magic = 0u;
  g_rtc_usb_magic_inv = 0u;
  return requested;
}

bool IsUsbDriveModeActive() {
  return g_usb_drive_active.load(std::memory_order_acquire);
}

void ScheduleEnterUsbDriveMode() {
  EnsureWorksInited();
  k_work_reschedule(&g_enter_work, K_MSEC(180));
}

void ScheduleExitUsbDriveMode() {
  EnsureWorksInited();
  g_exit_requested.store(true, std::memory_order_release);
  k_work_reschedule(&g_exit_work, K_MSEC(180));
}

[[noreturn]] void RunUsbDriveMode(DongleState& state, Screen& screen) {
  EnsureWorksInited();
  g_usb_drive_active.store(true, std::memory_order_release);

  bool sd_ready = false;
  const uint32_t cap_mb = ProbeSdCapacityMb(&sd_ready);

  const int usb_rc = tdongle_usbd_start();
  const bool usb_ok = (usb_rc == 0);

  // Start Pigweed RPC over the USB CDC-ACM interface so the host can still
  // inspect status, call ExitUsbDriveMode, or RebootToBootloader over USB!
  const device* cdc_uart = DEVICE_DT_GET(DT_NODELABEL(cdc_acm_uart0));
  StartRpcServer(state, screen, cdc_uart);

  const device* led_strip = DEVICE_DT_GET(DT_ALIAS(led_strip));
  const bool led_ok = device_is_ready(led_strip);
  const gpio_dt_spec button = GPIO_DT_SPEC_GET(DT_ALIAS(sw0), gpios);
  const bool btn_ok =
      gpio_is_ready_dt(&button) &&
      (gpio_pin_configure_dt(&button, GPIO_INPUT) == 0);

  // Wait for BOOT release if user entered USB Drive Mode by holding BOOT at plug-in.
  if (btn_ok) {
    while (gpio_pin_get_dt(&button) > 0) {
      k_msleep(20);
    }
  }

  const int64_t start_ms = k_uptime_get();
  uint32_t tick = 0;
  bool btn_was_down = false;

  while (true) {
    const int64_t uptime_s = (k_uptime_get() - start_ms) / 1000;
    const bool configured = tdongle_usbd_is_configured();
    const bool suspended = tdongle_usbd_is_suspended();
    const bool exiting = g_exit_requested.load(std::memory_order_acquire);

    if (btn_ok && !exiting) {
      const bool down = (gpio_pin_get_dt(&button) > 0);
      if (down) {
        btn_was_down = true;
      } else if (btn_was_down) {
        // Short press released -> cleanly disconnect USB drive and reboot to RF Lab!
        ScheduleExitUsbDriveMode();
      }
    }

    if (screen.IsReady() && ((tick % 5u) == 0u || exiting)) {
      DrawUsbDriveScreen(screen, sd_ready, cap_mb, usb_ok, configured,
                         suspended, uptime_s, exiting);
    }

    if (led_ok) {
      // Gentle breathing cyan (waiting) or teal-green (host connected).
      const uint8_t phase = static_cast<uint8_t>(tick & 0x3fu);
      const uint8_t tri = (phase < 32u) ? phase : static_cast<uint8_t>(63u - phase);
      const uint8_t level = static_cast<uint8_t>(4u + tri);
      led_rgb px{};
      if (exiting) {
        px = led_rgb{.r = 36, .g = 28, .b = 0};
      } else if (!sd_ready || !usb_ok) {
        px = led_rgb{.r = level, .g = 0, .b = 0};
      } else if (configured) {
        px = led_rgb{.r = 0, .g = level, .b = static_cast<uint8_t>(level / 2)};
      } else {
        px = led_rgb{.r = 0, .g = static_cast<uint8_t>(level / 2), .b = level};
      }
      led_strip_update_rgb(led_strip, &px, 1);
    }

    ++tick;
    k_msleep(50);
  }
}

}  // namespace tdongle
