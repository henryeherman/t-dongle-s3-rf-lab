/*
 * LilyGO T-Dongle S3 — Standalone 2.4 GHz Hardware RF Spectrum / SDR App
 *
 * Clean-room Zephyr application using Espressif's official libphy.a / esp_phy
 * interface. Built as a lightweight companion firmware that swaps cleanly with
 * T-Dongle S3 RF Lab via MCUboot A/B slots (/SD:/apps/rflab.bin <-> sdr.bin).
 */

#include <stdint.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

#include <zephyr/device.h>
#include <zephyr/dfu/flash_img.h>
#include <zephyr/dfu/mcuboot.h>
#include <zephyr/drivers/display.h>
#include <zephyr/drivers/gpio.h>
#include <zephyr/drivers/led_strip.h>
#include <zephyr/drivers/uart.h>
#include <zephyr/fs/fs.h>
#include <zephyr/kernel.h>
#include <zephyr/logging/log.h>
#include <zephyr/storage/disk_access.h>
#include <zephyr/storage/flash_map.h>
#include <zephyr/sys/reboot.h>

#include <ff.h>
#include "esp_phy_init.h"
#include "esp_private/periph_ctrl.h"
#include "esp_private/phy.h"
#include "esp_timer.h"

LOG_MODULE_REGISTER(sdr, LOG_LEVEL_INF);

/* Official Espressif libphy.a symbols present in modules/hal/espressif/zephyr/blobs/lib/esp32s3/libphy.a */
extern int RFChannelSel(int8_t chan, int8_t second);
extern void force_txrx_off(uint8_t off);
extern void ram_iq_est_enable(int dummy, uint16_t num_samples);
extern void phy_set_freq(uint16_t freq_mhz, int16_t offset);
extern void phy_force_rx_gain(int force_en, int force_value);

#define LCD_W 160
#define LCD_H 80
#define WF_ROWS 38
#define NUM_BINS 80 /* 2402 MHz .. 2481 MHz (1 MHz/bin, 2 px/bin on 160 px LCD) */
#define FREQ_START_MHZ 2402
#define MCUBOOT_MAGIC 0x96f3b83du

static const struct device *const disp_dev = DEVICE_DT_GET(DT_CHOSEN(zephyr_display));
static const struct device *const led_dev = DEVICE_DT_GET(DT_ALIAS(led_strip));
static const struct device *const console_dev = DEVICE_DT_GET(DT_CHOSEN(zephyr_console));
static const struct gpio_dt_spec boot_btn = GPIO_DT_SPEC_GET(DT_ALIAS(sw0), gpios);

static uint16_t fb[LCD_W * LCD_H];

/* Tiny 5x7 uppercase/digit bitmap font for crisp 160x80 HUD overlays. */
static const uint8_t font5x7[][5] = {
    [' ' - 32] = {0x00, 0x00, 0x00, 0x00, 0x00},
    ['-' - 32] = {0x08, 0x08, 0x08, 0x08, 0x08},
    ['.' - 32] = {0x00, 0x60, 0x60, 0x00, 0x00},
    ['/' - 32] = {0x20, 0x10, 0x08, 0x04, 0x02},
    [':' - 32] = {0x00, 0x36, 0x36, 0x00, 0x00},
    ['%' - 32] = {0x23, 0x13, 0x08, 0x64, 0x62},
    ['0' - 32] = {0x3E, 0x51, 0x49, 0x45, 0x3E},
    ['1' - 32] = {0x00, 0x42, 0x7F, 0x40, 0x00},
    ['2' - 32] = {0x42, 0x61, 0x51, 0x49, 0x46},
    ['3' - 32] = {0x21, 0x41, 0x45, 0x4B, 0x31},
    ['4' - 32] = {0x18, 0x14, 0x12, 0x7F, 0x10},
    ['5' - 32] = {0x27, 0x45, 0x45, 0x45, 0x39},
    ['6' - 32] = {0x3C, 0x4A, 0x49, 0x49, 0x30},
    ['7' - 32] = {0x01, 0x71, 0x09, 0x05, 0x03},
    ['8' - 32] = {0x36, 0x49, 0x49, 0x49, 0x36},
    ['9' - 32] = {0x06, 0x49, 0x49, 0x29, 0x1E},
    ['A' - 32] = {0x7E, 0x11, 0x11, 0x11, 0x7E},
    ['B' - 32] = {0x7F, 0x49, 0x49, 0x49, 0x36},
    ['C' - 32] = {0x3E, 0x41, 0x41, 0x41, 0x22},
    ['D' - 32] = {0x7F, 0x41, 0x41, 0x22, 0x1C},
    ['E' - 32] = {0x7F, 0x49, 0x49, 0x49, 0x41},
    ['F' - 32] = {0x7F, 0x09, 0x09, 0x09, 0x01},
    ['G' - 32] = {0x3E, 0x41, 0x49, 0x49, 0x7A},
    ['H' - 32] = {0x7F, 0x08, 0x08, 0x08, 0x7F},
    ['I' - 32] = {0x00, 0x41, 0x7F, 0x41, 0x00},
    ['J' - 32] = {0x20, 0x40, 0x41, 0x3F, 0x01},
    ['K' - 32] = {0x7F, 0x08, 0x14, 0x22, 0x41},
    ['L' - 32] = {0x7F, 0x40, 0x40, 0x40, 0x40},
    ['M' - 32] = {0x7F, 0x02, 0x0C, 0x02, 0x7F},
    ['N' - 32] = {0x7F, 0x04, 0x08, 0x10, 0x7F},
    ['O' - 32] = {0x3E, 0x41, 0x41, 0x41, 0x3E},
    ['P' - 32] = {0x7F, 0x09, 0x09, 0x09, 0x06},
    ['Q' - 32] = {0x3E, 0x41, 0x51, 0x21, 0x5E},
    ['R' - 32] = {0x7F, 0x09, 0x19, 0x29, 0x46},
    ['S' - 32] = {0x46, 0x49, 0x49, 0x49, 0x31},
    ['T' - 32] = {0x01, 0x01, 0x7F, 0x01, 0x01},
    ['U' - 32] = {0x3F, 0x40, 0x40, 0x40, 0x3F},
    ['V' - 32] = {0x1F, 0x20, 0x40, 0x20, 0x1F},
    ['W' - 32] = {0x3F, 0x40, 0x38, 0x40, 0x3F},
    ['X' - 32] = {0x63, 0x14, 0x08, 0x14, 0x63},
    ['Y' - 32] = {0x07, 0x08, 0x70, 0x08, 0x07},
    ['Z' - 32] = {0x61, 0x51, 0x49, 0x45, 0x43},
};

static inline uint16_t rgb565(uint8_t r, uint8_t g, uint8_t b)
{
    uint16_t v = (uint16_t)(((r & 0xF8) << 8) | ((g & 0xFC) << 3) | (b >> 3));
    return (uint16_t)((v >> 8) | (v << 8)); /* big-endian for ST7735R SPI */
}

static void fb_fill_rect(int x, int y, int w, int h, uint16_t c)
{
    for (int yy = y; yy < y + h; yy++) {
        if (yy < 0 || yy >= LCD_H) {
            continue;
        }
        uint16_t *row = &fb[yy * LCD_W];
        for (int xx = x; xx < x + w; xx++) {
            if (xx >= 0 && xx < LCD_W) {
                row[xx] = c;
            }
        }
    }
}

static void fb_draw_char(int x, int y, char ch, uint16_t fg, uint16_t bg)
{
    if (ch >= 'a' && ch <= 'z') {
        ch = (char)(ch - 'a' + 'A');
    }
    int idx = (int)ch - 32;
    if (idx < 0 || idx >= (int)ARRAY_SIZE(font5x7)) {
        idx = 0;
    }
    for (int col = 0; col < 5; col++) {
        uint8_t bits = font5x7[idx][col];
        for (int row = 0; row < 7; row++) {
            int px = x + col;
            int py = y + row;
            if (px >= 0 && px < LCD_W && py >= 0 && py < LCD_H) {
                fb[py * LCD_W + px] = (bits & (1u << row)) ? fg : bg;
            }
        }
    }
}

static void fb_draw_str(int x, int y, const char *s, uint16_t fg, uint16_t bg)
{
    while (*s) {
        fb_draw_char(x, y, *s++, fg, bg);
        x += 6;
    }
}

static void fb_flush(void)
{
    if (!device_is_ready(disp_dev)) {
        return;
    }
    struct display_buffer_descriptor desc = {
        .buf_size = sizeof(fb),
        .width = LCD_W,
        .height = LCD_H,
        .pitch = LCD_W,
    };
    display_write(disp_dev, 0, 0, &desc, fb);
}

/* Thermal heat-map: -100 dBm (deep navy) -> -80 (cyan) -> -60 (yellow) -> -40 (red/white). */
static uint16_t heat_color(int dbm)
{
    int norm = (dbm + 100) * 255 / 60;
    if (norm < 0) norm = 0;
    if (norm > 255) norm = 255;
    uint8_t r, g, b;
    if (norm < 64) {
        r = 0;
        g = (uint8_t)(norm * 2);
        b = (uint8_t)(30 + norm * 3);
    } else if (norm < 128) {
        int t = norm - 64;
        r = 0;
        g = (uint8_t)(128 + t * 2);
        b = (uint8_t)(220 - t * 3);
    } else if (norm < 192) {
        int t = norm - 128;
        r = (uint8_t)(t * 4);
        g = 255;
        b = 0;
    } else {
        int t = norm - 192;
        r = 255;
        g = (uint8_t)(255 - t * 3);
        b = (uint8_t)(t * 2);
    }
    return rgb565(r, g, b);
}

/* FatFS mount for /SD: so we can swap back to /SD:/apps/rflab.bin via MCUboot. */
static FATFS fat_fs;
static struct fs_mount_t sd_mnt = {
    .type = FS_FATFS,
    .fs_data = &fat_fs,
    .mnt_point = "/SD:",
};
static bool sd_mounted;

static bool mount_sd(void)
{
    if (sd_mounted) {
        return true;
    }
    if (disk_access_ioctl("SD", DISK_IOCTL_CTRL_INIT, NULL) != 0) {
        return false;
    }
    if (fs_mount(&sd_mnt) != 0) {
        return false;
    }
    sd_mounted = true;
    return true;
}

static bool swap_to_sd_image(const char *rel_path)
{
    if (!mount_sd()) {
        LOG_ERR("Cannot swap to %s: microSD not mounted", rel_path);
        return false;
    }
    char full_path[80];
    snprintf(full_path, sizeof(full_path), "/SD:/%s", rel_path);

    struct fs_dirent entry;
    if (fs_stat(full_path, &entry) != 0 || entry.type != FS_DIR_ENTRY_FILE) {
        LOG_ERR("App image not found: %s", full_path);
        return false;
    }

    struct fs_file_t f;
    fs_file_t_init(&f);
    if (fs_open(&f, full_path, FS_O_READ) != 0) {
        return false;
    }

    static uint8_t buf[512];
    ssize_t n = fs_read(&f, buf, sizeof(buf));
    uint32_t magic = (n >= 4) ? ((uint32_t)buf[0] | ((uint32_t)buf[1] << 8) |
                                 ((uint32_t)buf[2] << 16) | ((uint32_t)buf[3] << 24))
                              : 0;
    if (magic != MCUBOOT_MAGIC) {
        LOG_ERR("%s is not a signed MCUboot image", full_path);
        fs_close(&f);
        return false;
    }

    static struct flash_img_context img_ctx;
    if (flash_img_init(&img_ctx) != 0) {
        fs_close(&f);
        return false;
    }

    uint32_t total = (uint32_t)entry.size;
    uint32_t written = 0;
    uint32_t last_pct = 999;

    while (n > 0) {
        bool is_last = (written + (uint32_t)n) >= total;
        if (flash_img_buffered_write(&img_ctx, buf, (size_t)n, is_last) != 0) {
            fs_close(&f);
            return false;
        }
        written += (uint32_t)n;
        uint32_t pct = (written * 100u) / total;
        if (pct != last_pct && (pct % 5u == 0u || is_last)) {
            last_pct = pct;
            fb_fill_rect(0, 0, LCD_W, LCD_H, rgb565(0, 0, 0));
            fb_fill_rect(0, 0, LCD_W, 14, rgb565(0, 90, 160));
            fb_draw_str(4, 4, "SWITCH -> RF LAB", rgb565(255, 255, 255), rgb565(0, 90, 160));
            char msg[24];
            snprintf(msg, sizeof(msg), "%u%% (%u KB)", pct, written / 1024u);
            fb_draw_str(8, 28, msg, rgb565(0, 230, 255), rgb565(0, 0, 0));
            fb_fill_rect(8, 48, 144, 14, rgb565(30, 40, 52));
            fb_fill_rect(8, 48, (int)(144u * pct / 100u), 14, rgb565(60, 230, 110));
            fb_flush();
        }
        if (is_last) {
            break;
        }
        n = fs_read(&f, buf, sizeof(buf));
    }
    fs_close(&f);

    if (boot_request_upgrade(BOOT_UPGRADE_TEST) != 0) {
        return false;
    }
    LOG_INF("Swapping to %s (%u B) via MCUboot...", full_path, written);
    k_msleep(200);
    sys_reboot(SYS_REBOOT_COLD);
    return true;
}

static int8_t cur_dbm[NUM_BINS];
static int8_t peak_dbm[NUM_BINS];
static int8_t wf_ring[WF_ROWS][NUM_BINS];
static int wf_head;

static uint16_t crc16_ccitt(const uint8_t *data, size_t len)
{
    uint16_t crc = 0xFFFFu;
    for (size_t i = 0; i < len; i++) {
        crc ^= (uint16_t)data[i] << 8;
        for (int b = 0; b < 8; b++) {
            crc = (crc & 0x8000u) ? (uint16_t)((crc << 1) ^ 0x1021u) : (uint16_t)(crc << 1);
        }
    }
    return crc;
}

static void write_uart_bulk(const uint8_t *data, size_t len)
{
    if (!device_is_ready(console_dev) || len == 0) {
        return;
    }
    size_t off = 0;
    int64_t deadline = k_uptime_get() + 20;
    while (off < len) {
        int wrote = uart_fifo_fill(console_dev, data + off, (int)(len - off));
        if (wrote > 0) {
            off += (size_t)wrote;
            deadline = k_uptime_get() + 20;
        } else if (wrote < 0) {
            /* Driver doesn't implement fifo_fill; fall back to uart_poll_out. */
            while (off < len) {
                uart_poll_out(console_dev, data[off++]);
            }
            break;
        } else if (k_uptime_get() >= deadline) {
            break; /* Host not reading: drop rather than stall sweep loop */
        } else {
            k_busy_wait(50);
        }
    }
}

/* Compact 96-byte binary spectrum frame ("SDR1") for high-FPS host streaming:
 *   [0..3]   magic "SDR1"
 *   [4..5]   uint16 LE start_mhz (2402)
 *   [6]      uint8  num_bins (80)
 *   [7]      uint8  rx_gain (20..76)
 *   [8..11]  uint32 LE seq
 *   [12..91] int8   dbm[80]
 *   [92]     uint8  lcd_mode (0..2)
 *   [93]     int8   peak_dbm
 *   [94..95] uint16 LE crc16-ccitt over [0..93]
 */
static void send_sdr_binary_frame(uint32_t seq, uint8_t rx_gain, uint8_t lcd_mode, int8_t peak_val)
{
    uint8_t pkt[96];
    pkt[0] = 'S';
    pkt[1] = 'D';
    pkt[2] = 'R';
    pkt[3] = '1';
    pkt[4] = (uint8_t)(FREQ_START_MHZ & 0xFFu);
    pkt[5] = (uint8_t)((FREQ_START_MHZ >> 8) & 0xFFu);
    pkt[6] = NUM_BINS;
    pkt[7] = rx_gain;
    pkt[8] = (uint8_t)(seq & 0xFFu);
    pkt[9] = (uint8_t)((seq >> 8) & 0xFFu);
    pkt[10] = (uint8_t)((seq >> 16) & 0xFFu);
    pkt[11] = (uint8_t)((seq >> 24) & 0xFFu);
    memcpy(&pkt[12], cur_dbm, NUM_BINS);
    pkt[92] = lcd_mode;
    pkt[93] = (uint8_t)peak_val;
    uint16_t crc = crc16_ccitt(pkt, 94);
    pkt[94] = (uint8_t)(crc & 0xFFu);
    pkt[95] = (uint8_t)((crc >> 8) & 0xFFu);
    write_uart_bulk(pkt, sizeof(pkt));
}

static int32_t measure_iq_power_dbm(uint16_t freq_mhz)
{
    phy_set_freq(freq_mhz, 0);
    k_busy_wait(120);

    /* Peak-detect across 8 back-to-back 512-sample IQ power bursts per bin
     * (~8x longer dwell than a single shot) so intermittent Wi-Fi / BLE
     * packets light up clearly on the spectrum and waterfall. */
    uint32_t max_pwr = 1u;
    for (int rep = 0; rep < 8; rep++) {
        /* Reset IQ estimator enable/start bits (0x60006144[1:0]) so hardware re-arms cleanly. */
        *(volatile uint32_t *)0x60006144u &= ~3u;
        k_busy_wait(8);
        ram_iq_est_enable(0, 512);
        /* Read accumulated I^2 (0x60006164) + Q^2 (0x60006168) from ESP32-S3 FE IQ estimator. */
        uint32_t i2 = *(volatile uint32_t *)0x60006164u;
        uint32_t q2 = *(volatile uint32_t *)0x60006168u;
        uint32_t pwr = (i2 >> 4) + (q2 >> 4);
        if (pwr > max_pwr) {
            max_pwr = pwr;
        }
    }

    /* 0.25 dB-resolution integer 10*log10(max_pwr) using MSB + 4-bit mantissa LUT
     * (zero floating-point/libm overhead), calibrated to ~-93 dBm floor at gain=60. */
    static const uint8_t kMantDbx4[16] = {
        0, 1, 2, 3, 4, 5, 5, 6, 7, 8, 8, 9, 10, 10, 11, 12
    };
    int msb = 31 - __builtin_clz(max_pwr);
    uint32_t mant = (msb >= 4) ? ((max_pwr >> (msb - 4)) & 0xFu) : 0u;
    int db_x4 = (msb * 1204) / 100 + kMantDbx4[mant]; /* 3.0103 * 4 = 12.04 */
    int dbm = -124 + (db_x4 / 4);
    if (dbm < -100) dbm = -100;
    if (dbm > -20) dbm = -20;
    return dbm;
}

static void sweep_24ghz_phy(void)
{
    /* Visit the 80 bins in a coprime-stride order (gcd(29, 80) = 1) with a
     * per-sweep phase shift so periodic beacons (e.g. 102.4 ms Wi-Fi beacons
     * beating against the ~95 ms sweep) cannot alias into diagonal stripes. */
    static int sweep_phase = 0;
    for (int step = 0; step < NUM_BINS; step++) {
        int i = (step * 29 + sweep_phase) % NUM_BINS;
        uint16_t freq_mhz = (uint16_t)(FREQ_START_MHZ + i);
        int dbm = (int)measure_iq_power_dbm(freq_mhz);

        cur_dbm[i] = (int8_t)dbm;
        if (dbm > peak_dbm[i]) {
            peak_dbm[i] = (int8_t)dbm;
        } else if (peak_dbm[i] > -100) {
            peak_dbm[i]--; /* gentle peak decay */
        }
        wf_ring[wf_head][i] = (int8_t)dbm;
    }
    sweep_phase = (sweep_phase + 17) % NUM_BINS;
    wf_head = (wf_head + 1) % WF_ROWS;
}

static void render_lcd(int mode, int peak_freq, int peak_val)
{
    uint16_t bg = rgb565(6, 10, 18);
    uint16_t hdr = rgb565(18, 42, 78);
    fb_fill_rect(0, 0, LCD_W, LCD_H, bg);
    fb_fill_rect(0, 0, LCD_W, 11, hdr);

    char title[28];
    snprintf(title, sizeof(title), "SDR %dM %ddBm", peak_freq, peak_val);
    fb_draw_str(2, 2, title, rgb565(100, 230, 255), hdr);

    if (mode == 0 || mode == 2) {
        /* Top spectrum graph: y = 12..41 (30 px tall) */
        const int spec_top = 12;
        const int spec_h = (mode == 2) ? 66 : 29;
        /* Ch 1 (2412), Ch 6 (2437), Ch 11 (2462) vertical guide lines */
        const int ch_x[3] = {(2412 - FREQ_START_MHZ) * 2,
                             (2437 - FREQ_START_MHZ) * 2,
                             (2462 - FREQ_START_MHZ) * 2};
        uint16_t grid = rgb565(24, 34, 50);
        for (int c = 0; c < 3; c++) {
            fb_fill_rect(ch_x[c], spec_top, 1, spec_h, grid);
        }

        for (int i = 0; i < NUM_BINS; i++) {
            int h = (cur_dbm[i] + 100) * spec_h / 60;
            if (h < 1) h = 1;
            if (h > spec_h) h = spec_h;
            uint16_t col = heat_color(cur_dbm[i]);
            fb_fill_rect(i * 2, spec_top + spec_h - h, 2, h, col);

            int ph = (peak_dbm[i] + 100) * spec_h / 60;
            if (ph >= 1 && ph <= spec_h) {
                fb_fill_rect(i * 2, spec_top + spec_h - ph, 2, 1, rgb565(255, 255, 255));
            }
        }
    }

    if (mode == 0 || mode == 1) {
        int wf_top = (mode == 1) ? 12 : 42;
        int wf_h = LCD_H - wf_top;
        int rows = (wf_h < WF_ROWS) ? wf_h : WF_ROWS;
        for (int r = 0; r < rows; r++) {
            int idx = (wf_head - 1 - r + WF_ROWS) % WF_ROWS;
            uint16_t *dst = &fb[(wf_top + r) * LCD_W];
            for (int i = 0; i < NUM_BINS; i++) {
                uint16_t col = heat_color(wf_ring[idx][i]);
                dst[i * 2] = col;
                dst[i * 2 + 1] = col;
            }
        }
    }

    fb_flush();
}

int main(void)
{
    k_msleep(400);
    printk("\n=== T-Dongle S3 SDR booting ===\n");
    if (IS_ENABLED(CONFIG_BOOTLOADER_MCUBOOT) && !boot_is_img_confirmed()) {
        boot_write_img_confirmed();
        printk("MCUboot: confirmed app-sdr image\n");
    }

    if (device_is_ready(disp_dev)) {
        display_blanking_off(disp_dev);
        fb_fill_rect(0, 0, LCD_W, LCD_H, rgb565(0, 0, 0));
        fb_draw_str(14, 24, "T-DONGLE S3 SDR", rgb565(0, 220, 255), rgb565(0, 0, 0));
        fb_draw_str(14, 42, "INIT 2.4GHZ PHY", rgb565(180, 200, 220), rgb565(0, 0, 0));
        fb_flush();
    }

    if (gpio_is_ready_dt(&boot_btn)) {
        gpio_pin_configure_dt(&boot_btn, GPIO_INPUT);
    }

    memset(peak_dbm, -100, sizeof(peak_dbm));
    memset(wf_ring, -100, sizeof(wf_ring));

    /* Enable ESP32-S3 2.4 GHz PHY in receive-only mode (no Wi-Fi/BLE stack). */
    printk("SDR: powering on Wi-Fi/BT RF domain + clocks + esp_timer...\n");
    esp_timer_init();
    esp_wifi_bt_power_domain_on();
    wifi_bt_common_module_enable();
    periph_module_enable(PERIPH_WIFI_MODULE);
    printk("SDR: calling esp_phy_enable(PHY_MODEM_WIFI)...\n");
    esp_phy_enable(PHY_MODEM_WIFI);
    printk("SDR: esp_phy_enable OK! Starting RX chain (gain=60)...\n");
    RFChannelSel(6, 0);
    force_txrx_off(0);
    /* Force RX enable on FE register 0x60006110 (clear TX/RX force-off, assert RX force-on). */
    *(volatile uint32_t *)0x60006110u =
        (*(volatile uint32_t *)0x60006110u & ~0xF00u) | 0x300u;
    phy_force_rx_gain(1, 60);
    for (uint16_t f = 2412; f <= 2462; f += 25) {
        phy_set_freq(f, 0);
        k_busy_wait(200);
        *(volatile uint32_t *)0x60006144u &= ~3u;
        k_busy_wait(10);
        ram_iq_est_enable(0, 512);
        printk("SDR %uM: i2=%08x q2=%08x 6c=%08x 70=%08x\n",
               f,
               *(volatile uint32_t *)0x60006164u,
               *(volatile uint32_t *)0x60006168u,
               *(volatile uint32_t *)0x6000616cu,
               *(volatile uint32_t *)0x60006170u);
    }
    printk("SDR: ready (2402..2481 MHz sweep). Commands: b=bin q=stop p=ping +/-=gain c=clr m=mode RFLAB=rflab\n");
    bool phy_ready = true;

    int view_mode = 0; /* 0=split, 1=waterfall, 2=full spectrum */
    int rx_gain = 60;
    uint32_t frame_seq = 0;
    bool stream_serial = false;
    bool stream_binary = false;
    bool btn_held = false;
    int64_t btn_down_ms = 0;
    static const char kSwapSeq[] = "RFLAB";
    int swap_match = 0;

    while (true) {
        /* Poll serial console for commands (b/q/p/s/m/+/-/c/h and "RFLAB" to return). */
        if (device_is_ready(console_dev)) {
            unsigned char ch;
            while (uart_poll_in(console_dev, &ch) == 0) {
                if (ch == (unsigned char)kSwapSeq[swap_match]) {
                    swap_match++;
                    if (swap_match == 5) {
                        swap_match = 0;
                        stream_binary = false;
                        stream_serial = false;
                        printk("# Switching back to /SD:/apps/rflab.bin...\n");
                        if (!swap_to_sd_image("apps/rflab.bin")) {
                            printk("# Failed: /SD:/apps/rflab.bin not found!\n");
                        }
                        continue;
                    }
                } else {
                    swap_match = (ch == (unsigned char)kSwapSeq[0]) ? 1 : 0;
                }

                if (ch == 'b' || ch == 'B') {
                    stream_binary = true;
                    stream_serial = false;
                } else if (ch == 'q' || ch == 'Q') {
                    stream_binary = false;
                    stream_serial = false;
                } else if (ch == 'p' || ch == 'P') {
                    if (!stream_binary) {
                        printk("# T-DONGLE-SDR v1 %d %d gain=%d mode=%d\n",
                               FREQ_START_MHZ, NUM_BINS, rx_gain, view_mode);
                    }
                } else if (ch == 's' || ch == 'S') {
                    stream_binary = false;
                    stream_serial = !stream_serial;
                    printk("# stream=%d\n", stream_serial ? 1 : 0);
                } else if (ch == 'm' || ch == 'M') {
                    view_mode = (view_mode + 1) % 3;
                    if (!stream_binary) {
                        printk("# mode=%d\n", view_mode);
                    }
                } else if (ch == '+' || ch == '=') {
                    if (rx_gain < 76) {
                        rx_gain += 4;
                        phy_force_rx_gain(1, rx_gain);
                    }
                    if (!stream_binary) {
                        printk("# gain=%d\n", rx_gain);
                    }
                } else if (ch == '-' || ch == '_') {
                    if (rx_gain > 20) {
                        rx_gain -= 4;
                        phy_force_rx_gain(1, rx_gain);
                    }
                    if (!stream_binary) {
                        printk("# gain=%d\n", rx_gain);
                    }
                } else if (ch == 'c' || ch == 'C') {
                    memset(peak_dbm, -100, sizeof(peak_dbm));
                } else if (ch == 'h' || ch == '?') {
                    if (!stream_binary) {
                        printk("# T-Dongle S3 SDR: b=bin q=stop p=ping s=csv +/-=gain c=clr m=mode RFLAB=rflab\n");
                    }
                }
            }
        }

        /* Poll BOOT button: short press cycles mode, long press (>=1.5s) returns to RF Lab. */
        if (gpio_is_ready_dt(&boot_btn)) {
            bool down = gpio_pin_get_dt(&boot_btn) > 0;
            int64_t now = k_uptime_get();
            if (down && !btn_held) {
                btn_held = true;
                btn_down_ms = now;
            } else if (down && btn_held && (now - btn_down_ms) >= 1500) {
                btn_held = false;
                if (!swap_to_sd_image("apps/rflab.bin")) {
                    fb_fill_rect(0, 0, LCD_W, LCD_H, rgb565(0, 0, 0));
                    fb_fill_rect(0, 0, LCD_W, 14, rgb565(180, 30, 30));
                    fb_draw_str(4, 4, "SWAP FAILED", rgb565(255, 255, 255), rgb565(180, 30, 30));
                    fb_draw_str(4, 28, "MISSING ON SD:", rgb565(255, 210, 80), rgb565(0, 0, 0));
                    fb_draw_str(4, 44, "/SD:/apps/rflab.bin", rgb565(200, 220, 240), rgb565(0, 0, 0));
                    fb_flush();
                    k_msleep(1800);
                }
            } else if (!down && btn_held) {
                btn_held = false;
                if ((now - btn_down_ms) >= 40) {
                    view_mode = (view_mode + 1) % 3;
                }
            }
        }

        if (phy_ready) {
            sweep_24ghz_phy();
        } else {
            for (int i = 0; i < NUM_BINS; i++) {
                cur_dbm[i] = -92;
                wf_ring[wf_head][i] = -92;
            }
            wf_head = (wf_head + 1) % WF_ROWS;
        }

        int peak_idx = 0;
        for (int i = 1; i < NUM_BINS; i++) {
            if (cur_dbm[i] > cur_dbm[peak_idx]) {
                peak_idx = i;
            }
        }
        int peak_freq = FREQ_START_MHZ + peak_idx;
        int peak_val = cur_dbm[peak_idx];

        render_lcd(view_mode, peak_freq, peak_val);

        if (device_is_ready(led_dev)) {
            int intensity = (peak_val + 95) * 40 / 45;
            if (intensity < 2) intensity = 2;
            if (intensity > 40) intensity = 40;
            struct led_rgb px = {
                .r = (uint8_t)(peak_val > -65 ? intensity : 0),
                .g = (uint8_t)(peak_val <= -65 ? intensity / 2 : intensity / 3),
                .b = (uint8_t)(peak_val < -78 ? intensity : 0),
            };
            led_strip_update_rgb(led_dev, &px, 1);
        }

        if (stream_binary) {
            send_sdr_binary_frame(++frame_seq, (uint8_t)rx_gain, (uint8_t)view_mode, (int8_t)peak_val);
            k_msleep(4);
        } else {
            if (stream_serial) {
                printk("SDR,%d", FREQ_START_MHZ);
                for (int i = 0; i < NUM_BINS; i++) {
                    printk(",%d", cur_dbm[i]);
                }
                printk("\n");
            }
            k_msleep(20);
        }
    }
    return 0;
}
