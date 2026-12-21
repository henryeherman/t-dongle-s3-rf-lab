// Read-only passive Bluetooth 5 LE advertisement scanner for the T-Dongle S3.
#pragma once

#include <cstddef>
#include <cstdint>

namespace tdongle {

inline constexpr size_t kMaxBleDevices = 48;

struct BleDeviceEntry {
  uint8_t addr[6] = {};
  uint8_t addr_type = 0;  // BT_ADDR_LE_PUBLIC / RANDOM / etc.
  char addr_str[18] = {};
  char addr_type_str[8] = {};
  char name[32] = {};
  char vendor[20] = {};
  uint16_t company_id = 0;
  uint16_t service_uuid16 = 0;
  int8_t rssi = -100;
  int8_t tx_power = 127;  // 127 = not advertised
  uint16_t packets = 0;
  bool connectable = false;
  bool has_tx_power = false;
};

// Initializes the ESP32-S3 Bluetooth LE controller in observer-only mode.
int InitBleScanner();

// Runs a passive BLE scan for `duration_ms` (receive-only, no scan requests)
// and updates the cached snapshot sorted by strongest RSSI.
int RunBleScan(int32_t duration_ms = 3500);

size_t GetCachedBleDevices(BleDeviceEntry* out, size_t max_entries);
bool HasBleScanCompleted();
bool IsBleScanActive();
uint32_t GetLastBleCount();
uint32_t GetUniqueBleSeen();

}  // namespace tdongle
