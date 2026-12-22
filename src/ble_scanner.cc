#define PW_LOG_MODULE_NAME "ble"

#include "ble_scanner.h"

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cstdio>
#include <cstring>

#include <zephyr/bluetooth/bluetooth.h>
#include <zephyr/bluetooth/hci.h>
#include <zephyr/kernel.h>
#include <zephyr/sys/byteorder.h>

#include "pw_log/log.h"

namespace tdongle {
namespace {

K_MUTEX_DEFINE(g_ble_data_mutex);
K_MUTEX_DEFINE(g_ble_op_mutex);

bool g_ble_ready = false;
std::atomic<bool> g_ble_scanning{false};
std::atomic<uint32_t> g_last_ble_count{0};

BleDeviceEntry g_stage[kMaxBleDevices];
size_t g_stage_count = 0;

BleDeviceEntry g_cached[kMaxBleDevices];
size_t g_cached_count = 0;
bool g_has_scanned = false;

constexpr size_t kMaxSeenBle = 128;
uint8_t g_seen_ble[kMaxSeenBle][7];  // 1-byte type + 6-byte addr
size_t g_seen_ble_count = 0;

void CopyStr(char* dst, size_t dst_size, const char* src) {
  if (dst_size == 0) {
    return;
  }
  if (src == nullptr) {
    dst[0] = '\0';
    return;
  }
  std::strncpy(dst, src, dst_size - 1);
  dst[dst_size - 1] = '\0';
}

const char* LookupVendor(uint16_t company_id, uint16_t uuid16) {
  switch (company_id) {
    case 0x004C: return "Apple";
    case 0x00E0: return "Google";
    case 0x0075: return "Samsung";
    case 0x0006: return "Microsoft";
    case 0x0059: return "Nordic";
    case 0x0171: return "Amazon";
    case 0x0087: return "Garmin";
    case 0x0157: return "Xiaomi";
    case 0x038F: return "Xiaomi";
    case 0x00D2: return "Bose";
    case 0x012D: return "Sony";
    case 0x000F: return "Broadcom";
    case 0x000A: return "Qualcomm";
    case 0x00E1: return "Fitbit";
    case 0x02E5: return "Espressif";
    case 0x0310: return "Espressif";
    case 0x0002: return "Intel";
    case 0x000D: return "TI";
    case 0x009E: return "Bose";
    case 0x0499: return "Ruuvi";
    case 0x067C: return "Tile";
    case 0x0822: return "Shenzhen";
    default: break;
  }
  switch (uuid16) {
    case 0xFEAA: return "Eddystone";
    case 0xFE2C: return "FastPair";
    case 0xFCF1: return "Google";
    case 0xFEED: return "Tile";
    case 0xFD6F: return "Exposure";
    case 0xFD5A: return "Samsung";
    case 0xFE9F: return "Google";
    case 0x180D: return "HeartRate";
    case 0x180F: return "Battery";
    default: return "";
  }
}

void RecordSeenBleLocked(uint8_t type, const uint8_t addr[6]) {
  for (size_t i = 0; i < g_seen_ble_count; ++i) {
    if (g_seen_ble[i][0] == type &&
        std::memcmp(&g_seen_ble[i][1], addr, 6) == 0) {
      return;
    }
  }
  if (g_seen_ble_count < kMaxSeenBle) {
    g_seen_ble[g_seen_ble_count][0] = type;
    std::memcpy(&g_seen_ble[g_seen_ble_count][1], addr, 6);
    ++g_seen_ble_count;
  }
}

struct ParsedAd {
  char name[32] = {};
  uint16_t company_id = 0;
  uint16_t service_uuid16 = 0;
  int8_t tx_power = 127;
  bool has_tx_power = false;
};

bool ParseAdField(bt_data* data, void* user_data) {
  auto* out = static_cast<ParsedAd*>(user_data);
  if (data == nullptr || out == nullptr) {
    return false;
  }
  switch (data->type) {
    case BT_DATA_NAME_COMPLETE:
    case BT_DATA_NAME_SHORTENED:
      if (out->name[0] == '\0' && data->data_len > 0) {
        const size_t n = std::min<size_t>(data->data_len, sizeof(out->name) - 1);
        std::memcpy(out->name, data->data, n);
        out->name[n] = '\0';
      }
      break;
    case BT_DATA_MANUFACTURER_DATA:
      if (out->company_id == 0 && data->data_len >= 2) {
        out->company_id = sys_get_le16(data->data);
      }
      // Native Apple iBeacon decoding:
      // [0..1]=0x004C (LE), [2]=0x02 (iBeacon), [3]=0x15 (21B),
      // [4..19]=UUID, [20..21]=Major (BE), [22..23]=Minor (BE), [24]=1m RSSI.
      if (data->data_len >= 25 &&
          sys_get_le16(data->data) == 0x004C &&
          data->data[2] == 0x02 &&
          data->data[3] == 0x15) {
        const uint16_t major = sys_get_be16(&data->data[20]);
        const uint16_t minor = sys_get_be16(&data->data[22]);
        const int8_t rssi_1m = static_cast<int8_t>(data->data[24]);
        if (out->name[0] == '\0') {
          std::snprintf(out->name, sizeof(out->name), "iBeacon %u:%u",
                        unsigned(major), unsigned(minor));
        }
        if (!out->has_tx_power && rssi_1m >= -95 && rssi_1m <= -20) {
          // Convert calibrated 1 m RSSI to 0 m TX power (+41 dB FSPL @ 2.4 GHz)
          // so DistanceEstimator's (tx_power - 41) recovers exact rssi_1m.
          out->tx_power =
              static_cast<int8_t>(std::clamp<int>(int(rssi_1m) + 41, -40, 20));
          out->has_tx_power = true;
        }
      }
      break;
    case BT_DATA_UUID16_SOME:
    case BT_DATA_UUID16_ALL:
    case BT_DATA_SVC_DATA16:
      if (out->service_uuid16 == 0 && data->data_len >= 2) {
        out->service_uuid16 = sys_get_le16(data->data);
      }
      break;
    case BT_DATA_TX_POWER:
      if (data->data_len >= 1) {
        out->tx_power = static_cast<int8_t>(data->data[0]);
        out->has_tx_power = true;
      }
      break;
    default:
      break;
  }
  return true;
}

void FormatBleAddr(const bt_addr_le_t* addr, char out[18]) {
  // BLE addresses are stored LSB-first in addr->a.val[0..5].
  std::snprintf(out,
                18,
                "%02X:%02X:%02X:%02X:%02X:%02X",
                addr->a.val[5],
                addr->a.val[4],
                addr->a.val[3],
                addr->a.val[2],
                addr->a.val[1],
                addr->a.val[0]);
}

void OnBleAdv(const bt_addr_le_t* addr,
              int8_t rssi,
              uint8_t adv_type,
              net_buf_simple* ad) {
  if (addr == nullptr || !g_ble_scanning.load(std::memory_order_acquire)) {
    return;
  }

  ParsedAd parsed{};
  if (ad != nullptr && ad->len > 0) {
    bt_data_parse(ad, ParseAdField, &parsed);
  }

  const bool connectable =
      (adv_type == BT_GAP_ADV_TYPE_ADV_IND ||
       adv_type == BT_GAP_ADV_TYPE_ADV_DIRECT_IND);

  k_mutex_lock(&g_ble_data_mutex, K_FOREVER);
  RecordSeenBleLocked(addr->type, addr->a.val);

  BleDeviceEntry* slot = nullptr;
  for (size_t i = 0; i < g_stage_count; ++i) {
    if (g_stage[i].addr_type == addr->type &&
        std::memcmp(g_stage[i].addr, addr->a.val, 6) == 0) {
      slot = &g_stage[i];
      break;
    }
  }

  if (slot == nullptr) {
    if (g_stage_count < kMaxBleDevices) {
      slot = &g_stage[g_stage_count++];
      *slot = BleDeviceEntry{};
      slot->addr_type = addr->type;
      std::memcpy(slot->addr, addr->a.val, 6);
      FormatBleAddr(addr, slot->addr_str);
      CopyStr(slot->addr_type_str, sizeof(slot->addr_type_str),
              addr->type == BT_ADDR_LE_PUBLIC ? "public" : "random");
      slot->rssi = rssi;
    }
  } else {
    if (rssi > slot->rssi) {
      slot->rssi = rssi;
    }
  }

  if (slot != nullptr) {
    ++slot->packets;
    slot->connectable = slot->connectable || connectable;
    if (slot->name[0] == '\0' && parsed.name[0] != '\0') {
      CopyStr(slot->name, sizeof(slot->name), parsed.name);
    }
    if (slot->company_id == 0 && parsed.company_id != 0) {
      slot->company_id = parsed.company_id;
    }
    if (slot->service_uuid16 == 0 && parsed.service_uuid16 != 0) {
      slot->service_uuid16 = parsed.service_uuid16;
    }
    if (!slot->has_tx_power && parsed.has_tx_power) {
      slot->tx_power = parsed.tx_power;
      slot->has_tx_power = true;
    }
    if (slot->vendor[0] == '\0') {
      const char* v = LookupVendor(slot->company_id, slot->service_uuid16);
      if (v[0] != '\0') {
        CopyStr(slot->vendor, sizeof(slot->vendor), v);
      }
    }
  }

  k_mutex_unlock(&g_ble_data_mutex);
}

}  // namespace

int InitBleScanner() {
  if (g_ble_ready) {
    return 0;
  }
  const int rc = bt_enable(nullptr);
  if (rc != 0) {
    PW_LOG_ERROR("bt_enable failed: %d", rc);
    return rc;
  }
  g_ble_ready = true;
  PW_LOG_INFO("BLE 5 passive observer initialized");
  return 0;
}

int RunBleScan(int32_t duration_ms) {
  if (!g_ble_ready) {
    return -ENODEV;
  }

  k_mutex_lock(&g_ble_op_mutex, K_FOREVER);

  k_mutex_lock(&g_ble_data_mutex, K_FOREVER);
  g_stage_count = 0;
  k_mutex_unlock(&g_ble_data_mutex);

  // 100% passive scan (no scan requests transmitted) with Wi-Fi-friendly 50% duty.
  const bt_le_scan_param param = {
      .type = BT_LE_SCAN_TYPE_PASSIVE,
      .options = BT_LE_SCAN_OPT_NONE,
      .interval = 0x0060,  // 60 ms
      .window = 0x0030,    // 30 ms
      .timeout = 0,
      .interval_coded = 0,
      .window_coded = 0,
  };

  g_ble_scanning.store(true, std::memory_order_release);
  int rc = bt_le_scan_start(&param, OnBleAdv);
  if (rc != 0) {
    g_ble_scanning.store(false, std::memory_order_release);
    k_mutex_unlock(&g_ble_op_mutex);
    PW_LOG_WARN("bt_le_scan_start failed: %d", rc);
    return rc;
  }

  k_msleep(duration_ms);
  bt_le_scan_stop();
  g_ble_scanning.store(false, std::memory_order_release);

  k_mutex_lock(&g_ble_data_mutex, K_FOREVER);
  g_cached_count = g_stage_count;
  if (g_cached_count > 0) {
    std::memcpy(g_cached, g_stage, g_cached_count * sizeof(BleDeviceEntry));
    std::sort(g_cached, g_cached + g_cached_count,
              [](const BleDeviceEntry& a, const BleDeviceEntry& b) {
                return a.rssi > b.rssi;
              });
  }
  g_has_scanned = true;
  g_last_ble_count.store(static_cast<uint32_t>(g_cached_count),
                         std::memory_order_relaxed);
  k_mutex_unlock(&g_ble_data_mutex);

  k_mutex_unlock(&g_ble_op_mutex);
  PW_LOG_INFO("BLE scan done: %u devices (%u unique this session)",
              unsigned(g_cached_count),
              unsigned(GetUniqueBleSeen()));
  return 0;
}

size_t GetCachedBleDevices(BleDeviceEntry* out, size_t max_entries) {
  if (out == nullptr || max_entries == 0) {
    return 0;
  }
  k_mutex_lock(&g_ble_data_mutex, K_FOREVER);
  const size_t n = std::min(g_cached_count, max_entries);
  if (n > 0) {
    std::memcpy(out, g_cached, n * sizeof(BleDeviceEntry));
  }
  k_mutex_unlock(&g_ble_data_mutex);
  return n;
}

bool HasBleScanCompleted() {
  k_mutex_lock(&g_ble_data_mutex, K_FOREVER);
  const bool done = g_has_scanned;
  k_mutex_unlock(&g_ble_data_mutex);
  return done;
}

bool IsBleScanActive() {
  return g_ble_scanning.load(std::memory_order_acquire);
}

uint32_t GetLastBleCount() {
  return g_last_ble_count.load(std::memory_order_relaxed);
}

uint32_t GetUniqueBleSeen() {
  k_mutex_lock(&g_ble_data_mutex, K_FOREVER);
  const uint32_t n = static_cast<uint32_t>(g_seen_ble_count);
  k_mutex_unlock(&g_ble_data_mutex);
  return n;
}

}  // namespace tdongle
