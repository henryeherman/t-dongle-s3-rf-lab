cmake_minimum_required(VERSION 3.20.0)
find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
project(tdongle_s3_sdr LANGUAGES C)

set(ESP_HAL_DIR "${ZEPHYR_HAL_ESPRESSIF_MODULE_DIR}")

target_sources(app PRIVATE
  src/main.c
  "${ESP_HAL_DIR}/components/esp_phy/src/phy_init.c"
  "${ESP_HAL_DIR}/components/esp_phy/src/phy_common.c"
  "${ESP_HAL_DIR}/components/esp_phy/src/phy_override.c"
  "${ESP_HAL_DIR}/components/esp_phy/src/lib_printf.c"
  "${ESP_HAL_DIR}/components/esp_phy/esp32s3/phy_init_data.c"
)

target_include_directories(app PRIVATE
  "${ESP_HAL_DIR}/components/esp_phy/include"
  "${ESP_HAL_DIR}/components/esp_phy/include/esp_private"
  "${ESP_HAL_DIR}/components/esp_phy/esp32s3/include"
)

target_compile_definitions(app PRIVATE
  CONFIG_ESP_PHY_ENABLE_USB=1
  CONFIG_ESP_PHY_MAX_TX_POWER=20
  CONFIG_ESP_PHY_CALIBRATION_MODE=0
)

target_link_libraries(app PRIVATE
  "${ESP_HAL_DIR}/zephyr/blobs/lib/esp32s3/libphy.a"
  "${ESP_HAL_DIR}/zephyr/blobs/lib/esp32s3/libcore.a"
  gcc
)
