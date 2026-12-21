// Switchable Composite USB Mass Storage (8 GB microSD flash drive) + CDC-ACM
// Pigweed RPC mode on ESP32-S3 USB-OTG.
#pragma once

#include <cstdint>

#include "dongle_state.h"
#include "screen.h"

extern "C" void tdongle_usb_restore_jtag_phy(void);

namespace tdongle {

// Checks (and immediately clears) the RTC retention cookie requesting USB Drive
// Mode across a software reboot. Safe on power-cycle (defaults to false).
bool ConsumeUsbDriveBootRequest();

// Returns true when this boot is running in USB Drive Mode.
bool IsUsbDriveModeActive();

// Sets the RTC cookie and schedules a clean reboot into USB Drive Mode.
void ScheduleEnterUsbDriveMode();

// Disables USB-OTG cleanly, syncs the SD card, clears the RTC cookie, and
// schedules a reboot back into normal RF Lab mode.
void ScheduleExitUsbDriveMode();

// Enters the USB Drive Mode main loop (never returns; exits via reboot).
[[noreturn]] void RunUsbDriveMode(DongleState& state, Screen& screen);

}  // namespace tdongle
