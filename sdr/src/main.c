/*
 * LilyGO T-Dongle S3 — Standalone 2.4 GHz Hardware RF Spectrum / SDR App (SDR2)
 *
 * Clean-room Zephyr application using Espressif's official libphy.a / esp_phy
 * interface. Built as a lightweight companion firmware that swaps cleanly with
 * T-Dongle S3 RF Lab via MCUboot A/B slots (/SD:/apps/rflab.bin <-> sdr.bin).
 *
 * High-resolution narrowband sweep engine ("SDR2"):
 *   - 160 sub-MHz bins via phy_set_freq(freq_mhz, offset_khz) fractional PLL
 *   - Selectable analog baseband LPF bandwidth via phy_rx_band_set (Narrow/Med/Wide)
 *   - 0.25 dB quarter-dB power resolution (zero 1 dB noise-floor stair-stepping)
 *   - Per-sweep Fisher-Yates randomized anti-aliasing sweep (hardware RNG seeded)
 *   - Dynamic span/center tuning (80 MHz / 40 MHz / 20 MHz / 5 MHz)
 *   - Backward-compatible "SDR1" (96 B) + high-res "SDR2" (186 B) binary frames
 */

#include <stdint.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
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
#include <zephyr/random/random.h>
#include <zephyr/storage/disk_access.h>
#include <zephyr/storage/flash_map.h>
#include <zephyr/sys/reboot.h>

#include <ff.h>
#include "esp_phy_init.h"
#include "esp_private/periph_ctrl.h"
#include "esp_private/phy.h"
#include "esp_timer.h"

LOG_MODULE_REGISTER(sdr, LOG_LEVEL_INF);

/* Official Espressif libphy.a symbols in modules/hal/espressif/zephyr/blobs/lib/esp32s3/libphy.a */
extern int RFChannelSel(int8_t chan, int8_t second);
extern void force_txrx_off(uint8_t off);
extern void ram_iq_est_enable(int dummy, uint16_t num_samples);
extern void phy_set_freq(uint16_t freq_mhz, int16_t offset_khz);
extern void phy_force_rx_gain(int force_en, int force_value);
extern void phy_rx_band_set(uint8_t enable, uint8_t bw_mhz);

#define LCD_W 160
#define LCD_H 80
#define WF_ROWS 38
#define NUM_BINS 160        /* 160 high-res bins (1:1 with 160-px LCD, 2x legacy SDR1) */
#define LEGACY_BINS 80      /* 80 bins for legacy SDR1 protocol */
#define DEFAULT_START_KHZ 2402000u
#define DEFAULT_STEP_KHZ  500u      /* 160 * 500 kHz = 80 MHz (2402..2481.5 MHz) */
#define MIN_FREQ_KHZ      2360000u
#define MAX_FREQ_KHZ      2520000u
#define QDB_BASE_DBM      (-100)    /* u8=0 -> -100.00 dBm, u8=255 -> -36.25 dBm */
#define MCUBOOT_MAGIC     0x96f3b83du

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

/* SDR++ Classic palette: deep midnight blue -> royal blue -> electric cyan -> yellow -> red -> white.
 * Anchored dynamically to floor_qdb (34 dB = 136 quarter-dB window) for vivid contrast. */
static uint16_t sdrpp_color(uint8_t qdb, int floor_qdb_u8)
{
    int lo = floor_qdb_u8 - 8; /* floor - 2 dB */
    if (lo < 0) lo = 0;
    int norm = ((int)qdb - lo) * 255 / 136; /* 34 dB span */
    if (norm < 0) norm = 0;
    if (norm > 255) norm = 255;

    uint8_t r, g, b;
    if (norm < 52) {
        /* Deep midnight -> rich royal blue */
        r = 0;
        g = (uint8_t)(norm / 3);
        b = (uint8_t)(24 + norm * 3);
    } else if (norm < 112) {
        /* Royal blue -> electric cyan */
        int t = norm - 52;
        r = 0;
        g = (uint8_t)(17 + (t * 215) / 60);
        b = (uint8_t)(180 + (t * 75) / 60);
    } else if (norm < 176) {
        /* Cyan -> vivid yellow */
        int t = norm - 112;
        r = (uint8_t)((t * 255) / 64);
        g = (uint8_t)(232 + (t * 23) / 64);
        b = (uint8_t)(255 - (t * 255) / 64);
    } else if (norm < 228) {
        /* Yellow -> hot red */
        int t = norm - 176;
        r = 255;
        g = (uint8_t)(255 - (t * 220) / 52);
        b = 0;
    } else {
        /* Hot red -> white core */
        int t = norm - 228;
        r = 255;
        g = (uint8_t)(35 + (t * 220) / 27);
        b = (uint8_t)((t * 255) / 27);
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

/* High-res 320-bin spectrum state (quarter-dB above -100.00 dBm). */
static uint8_t cur_qdb[NUM_BINS];
static uint8_t peak_qdb[NUM_BINS];
static uint8_t wf_ring[WF_ROWS][LCD_W]; /* 160 crisp 1-px columns for LCD waterfall */
static int wf_head;

static uint32_t g_start_khz = DEFAULT_START_KHZ;
static uint32_t g_step_khz = DEFAULT_STEP_KHZ;
static uint8_t g_rbw_mode = 0; /* 0=Narrow (~2 MHz), 1=Med (~5 MHz), 2=Wide (20 MHz) */

static void apply_rbw_mode(uint8_t mode)
{
    g_rbw_mode = (mode <= 2u) ? mode : 0u;
    if (g_rbw_mode == 0u) {
        phy_rx_band_set(1, 3); /* Narrowest analog LPF (~3 MHz RBW) */
    } else if (g_rbw_mode == 1u) {
        phy_rx_band_set(1, 6); /* Medium analog LPF (~6 MHz RBW) */
    } else {
        phy_rx_band_set(0, 0); /* Default 20 MHz Wi-Fi LPF */
    }
}

static void set_span_khz(uint32_t start_khz, uint32_t step_khz)
{
    if (step_khz < 8u) step_khz = 8u;
    if (step_khz > 500u) step_khz = 500u;
    uint32_t span = step_khz * (NUM_BINS - 1u);
    if (start_khz < MIN_FREQ_KHZ) start_khz = MIN_FREQ_KHZ;
    if (start_khz + span > MAX_FREQ_KHZ) {
        start_khz = (MAX_FREQ_KHZ > span) ? (MAX_FREQ_KHZ - span) : MIN_FREQ_KHZ;
    }
    g_start_khz = start_khz;
    g_step_khz = step_khz;
    memset(peak_qdb, 0, sizeof(peak_qdb));
    memset(wf_ring, 0, sizeof(wf_ring));
}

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
    int64_t deadline = k_uptime_get() + 25;
    while (off < len) {
        int wrote = uart_fifo_fill(console_dev, data + off, (int)(len - off));
        if (wrote > 0) {
            off += (size_t)wrote;
            deadline = k_uptime_get() + 25;
        } else if (wrote < 0) {
            while (off < len) {
                uart_poll_out(console_dev, data[off++]);
            }
            break;
        } else if (k_uptime_get() >= deadline) {
            break;
        } else {
            k_busy_wait(40);
        }
    }
}

/* Legacy 96-byte binary spectrum frame ("SDR1", 80 x 1 dB bins) for backwards compat. */
static void send_sdr1_frame(uint32_t seq, uint8_t rx_gain, uint8_t lcd_mode, int8_t peak_val)
{
    uint8_t pkt[96];
    uint16_t start_mhz = (uint16_t)(g_start_khz / 1000u);
    pkt[0] = 'S';
    pkt[1] = 'D';
    pkt[2] = 'R';
    pkt[3] = '1';
    pkt[4] = (uint8_t)(start_mhz & 0xFFu);
    pkt[5] = (uint8_t)((start_mhz >> 8) & 0xFFu);
    pkt[6] = LEGACY_BINS;
    pkt[7] = rx_gain;
    pkt[8] = (uint8_t)(seq & 0xFFu);
    pkt[9] = (uint8_t)((seq >> 8) & 0xFFu);
    pkt[10] = (uint8_t)((seq >> 16) & 0xFFu);
    pkt[11] = (uint8_t)((seq >> 24) & 0xFFu);
    for (int i = 0; i < LEGACY_BINS; i++) {
        uint8_t a = cur_qdb[i * 2];
        uint8_t b = cur_qdb[i * 2 + 1];
        uint8_t mx = (a > b) ? a : b;
        int dbm = QDB_BASE_DBM + ((int)mx + 2) / 4;
        if (dbm < -100) dbm = -100;
        if (dbm > -20) dbm = -20;
        pkt[12 + i] = (uint8_t)(int8_t)dbm;
    }
    pkt[92] = lcd_mode;
    pkt[93] = (uint8_t)peak_val;
    uint16_t crc = crc16_ccitt(pkt, 94);
    pkt[94] = (uint8_t)(crc & 0xFFu);
    pkt[95] = (uint8_t)((crc >> 8) & 0xFFu);
    write_uart_bulk(pkt, sizeof(pkt));
}

/* High-resolution 186-byte binary spectrum frame ("SDR2", 160 x 0.25 dB bins):
 *   [0..3]     magic "SDR2"
 *   [4..7]     uint32 LE start_khz   (e.g. 2402000)
 *   [8..11]    uint32 LE step_khz    (e.g. 500)
 *   [12..13]   uint16 LE num_bins    (160)
 *   [14]       uint8     rx_gain     (20..76)
 *   [15]       uint8     flags       (bits 0..1 = lcd_mode, bits 2..3 = rbw_mode)
 *   [16..19]   uint32 LE seq
 *   [20..21]   int16  LE floor_qdb   (signed quarter-dBm, e.g. -372 = -93.00 dBm)
 *   [22..23]   int16  LE peak_qdb    (signed quarter-dBm)
 *   [24..183]  uint8     bins_qdb[160] (0.25 dB steps above -100.00 dBm)
 *   [184..185] uint16 LE crc16-ccitt over [0..183]
 */
static void send_sdr2_frame(uint32_t seq, uint8_t rx_gain, uint8_t lcd_mode,
                            int16_t floor_qdb, int16_t peak_qdb_val)
{
    static uint8_t pkt[24 + NUM_BINS + 2];
    pkt[0] = 'S';
    pkt[1] = 'D';
    pkt[2] = 'R';
    pkt[3] = '2';
    pkt[4] = (uint8_t)(g_start_khz & 0xFFu);
    pkt[5] = (uint8_t)((g_start_khz >> 8) & 0xFFu);
    pkt[6] = (uint8_t)((g_start_khz >> 16) & 0xFFu);
    pkt[7] = (uint8_t)((g_start_khz >> 24) & 0xFFu);
    pkt[8] = (uint8_t)(g_step_khz & 0xFFu);
    pkt[9] = (uint8_t)((g_step_khz >> 8) & 0xFFu);
    pkt[10] = (uint8_t)((g_step_khz >> 16) & 0xFFu);
    pkt[11] = (uint8_t)((g_step_khz >> 24) & 0xFFu);
    pkt[12] = (uint8_t)(NUM_BINS & 0xFFu);
    pkt[13] = (uint8_t)((NUM_BINS >> 8) & 0xFFu);
    pkt[14] = rx_gain;
    pkt[15] = (uint8_t)((lcd_mode & 0x03u) | ((g_rbw_mode & 0x03u) << 2));
    pkt[16] = (uint8_t)(seq & 0xFFu);
    pkt[17] = (uint8_t)((seq >> 8) & 0xFFu);
    pkt[18] = (uint8_t)((seq >> 16) & 0xFFu);
    pkt[19] = (uint8_t)((seq >> 24) & 0xFFu);
    pkt[20] = (uint8_t)(floor_qdb & 0xFFu);
    pkt[21] = (uint8_t)(((uint16_t)floor_qdb >> 8) & 0xFFu);
    pkt[22] = (uint8_t)(peak_qdb_val & 0xFFu);
    pkt[23] = (uint8_t)(((uint16_t)peak_qdb_val >> 8) & 0xFFu);
    memcpy(&pkt[24], cur_qdb, NUM_BINS);
    uint16_t crc = crc16_ccitt(pkt, 24 + NUM_BINS);
    pkt[24 + NUM_BINS] = (uint8_t)(crc & 0xFFu);
    pkt[24 + NUM_BINS + 1] = (uint8_t)((crc >> 8) & 0xFFu);
    write_uart_bulk(pkt, sizeof(pkt));
}

/* Returns quarter-dB offset above -100.00 dBm (0..255 -> -100.00..-36.25 dBm). */
static uint8_t measure_iq_power_qdb(uint32_t freq_khz)
{
    uint16_t mhz = (uint16_t)(freq_khz / 1000u);
    int16_t off_khz = (int16_t)(freq_khz % 1000u);
    phy_set_freq(mhz, off_khz);
    k_busy_wait(75);

    /* 3x back-to-back 256-sample peak-detect bursts keep ~9-10 FPS across 160 bins
     * while catching intermittent Wi-Fi beacons & BLE advertising bursts. */
    uint32_t max_pwr = 1u;
    for (int rep = 0; rep < 3; rep++) {
        *(volatile uint32_t *)0x60006144u &= ~3u;
        k_busy_wait(6);
        ram_iq_est_enable(0, 256);
        uint32_t i2 = *(volatile uint32_t *)0x60006164u;
        uint32_t q2 = *(volatile uint32_t *)0x60006168u;
        uint32_t pwr = (i2 >> 4) + (q2 >> 4);
        if (pwr > max_pwr) {
            max_pwr = pwr;
        }
    }

    /* 0.25 dB-resolution integer 10*log10(max_pwr), compensated +3 dB (+12 qdB) for 256 vs 512 samples. */
    static const uint8_t kMantDbx4[16] = {
        0, 1, 2, 3, 4, 5, 5, 6, 7, 8, 8, 9, 10, 10, 11, 12
    };
    int msb = 31 - __builtin_clz(max_pwr);
    uint32_t mant = (msb >= 4) ? ((max_pwr >> (msb - 4)) & 0xFu) : 0u;
    int db_x4 = (msb * 1204) / 100 + kMantDbx4[mant];
    /* qdb relative to -100.00 dBm: (-124 + 3) - (-100) = -21 dB = -84 qdB */
    int qdb = db_x4 - 84;
    if (qdb < 0) qdb = 0;
    if (qdb > 255) qdb = 255;
    return (uint8_t)qdb;
}

static uint8_t estimate_floor_qdb(void)
{
    /* Fast histogram 20th-percentile noise floor over all 320 quarter-dB bins. */
    uint16_t hist[64] = {0};
    for (int i = 0; i < NUM_BINS; i++) {
        hist[cur_qdb[i] >> 2]++;
    }
    int acc = 0;
    const int target = NUM_BINS / 5; /* 20th percentile */
    for (int b = 0; b < 64; b++) {
        acc += hist[b];
        if (acc >= target) {
            return (uint8_t)(b << 2);
        }
    }
    return 24u; /* -94 dBm fallback */
}

static void sweep_24ghz_phy(void)
{
    /* Per-sweep Fisher-Yates shuffle seeded from ESP32-S3 hardware RNG breaks all
     * phase coherence with periodic transmitters (102.4 ms Wi-Fi beacons, BLE
     * advertising, 60 Hz sources) so they never alias into diagonal stripes. */
    static uint8_t order[NUM_BINS];
    static bool order_init;
    if (!order_init) {
        for (int k = 0; k < NUM_BINS; k++) {
            order[k] = (uint8_t)k;
        }
        order_init = true;
    }

    uint32_t rng = sys_rand32_get() ^ (uint32_t)k_cycle_get_32() ^ 0x9e3779b9u;
    if (rng == 0u) {
        rng = 0x13579bdfu;
    }
    for (int k = NUM_BINS - 1; k > 0; k--) {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        int j = (int)(rng % (uint32_t)(k + 1));
        uint8_t tmp = order[k];
        order[k] = order[j];
        order[j] = tmp;
    }

    for (int step = 0; step < NUM_BINS; step++) {
        int i = order[step];
        uint32_t freq_khz = g_start_khz + (uint32_t)i * g_step_khz;
        uint8_t qdb = measure_iq_power_qdb(freq_khz);

        cur_qdb[i] = qdb;
        if (qdb > peak_qdb[i]) {
            peak_qdb[i] = qdb;
        } else if (peak_qdb[i] >= 2u) {
            peak_qdb[i] -= 2u; /* gentle 0.5 dB/sweep peak decay */
        } else {
            peak_qdb[i] = 0u;
        }
    }

    /* Direct 1:1 mapping of 160 bins -> 160 crisp 1-px LCD waterfall columns. */
    memcpy(wf_ring[wf_head], cur_qdb, LCD_W);
    wf_head = (wf_head + 1) % WF_ROWS;
}

static void render_lcd(int mode, uint32_t peak_khz, int peak_dbm, uint8_t floor_u8)
{
    uint16_t bg = rgb565(3, 6, 16);
    uint16_t hdr = rgb565(12, 28, 64);
    fb_fill_rect(0, 0, LCD_W, LCD_H, bg);
    fb_fill_rect(0, 0, LCD_W, 11, hdr);

    static const char kRbwChar[3] = {'N', 'M', 'W'};
    uint32_t span_mhz = (g_step_khz * (NUM_BINS - 1u) + 500u) / 1000u;
    char title[28];
    snprintf(title, sizeof(title), "%uM %ddB %uM/%c",
             (unsigned)(peak_khz / 1000u), peak_dbm,
             (unsigned)span_mhz, kRbwChar[g_rbw_mode % 3u]);
    fb_draw_str(2, 2, title, rgb565(90, 230, 255), hdr);

    int lo = (int)floor_u8 - 8;
    if (lo < 0) lo = 0;

    if (mode == 0 || mode == 2) {
        const int spec_top = 12;
        const int spec_h = (mode == 2) ? 66 : 29;
        uint32_t end_khz = g_start_khz + g_step_khz * (NUM_BINS - 1u);
        uint16_t grid = rgb565(18, 28, 52);
        const uint32_t guides[3] = {2412000u, 2437000u, 2462000u};
        for (int c = 0; c < 3; c++) {
            if (guides[c] >= g_start_khz && guides[c] <= end_khz && end_khz > g_start_khz) {
                int gx = (int)(((uint64_t)(guides[c] - g_start_khz) * (LCD_W - 1u)) /
                               (end_khz - g_start_khz));
                fb_fill_rect(gx, spec_top, 1, spec_h, grid);
            }
        }

        for (int x = 0; x < LCD_W; x++) {
            uint8_t cur = cur_qdb[x];
            uint8_t pk = peak_qdb[x];
            int h = ((int)cur - lo) * spec_h / 136;
            if (h < 1) h = 1;
            if (h > spec_h) h = spec_h;
            uint16_t col = sdrpp_color(cur, floor_u8);
            fb_fill_rect(x, spec_top + spec_h - h, 1, h, col);
            /* Crisp bright cyan crest pixel */
            fb[(spec_top + spec_h - h) * LCD_W + x] = rgb565(160, 245, 255);

            int ph = ((int)pk - lo) * spec_h / 136;
            if (ph >= 1 && ph <= spec_h) {
                fb[(spec_top + spec_h - ph) * LCD_W + x] = rgb565(255, 220, 80);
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
            for (int x = 0; x < LCD_W; x++) {
                dst[x] = sdrpp_color(wf_ring[idx][x], floor_u8);
            }
        }
    }

    fb_flush();
}

int main(void)
{
    k_msleep(400);
    printk("\n=== T-Dongle S3 SDR2 booting ===\n");
    if (IS_ENABLED(CONFIG_BOOTLOADER_MCUBOOT) && !boot_is_img_confirmed()) {
        boot_write_img_confirmed();
        printk("MCUboot: confirmed app-sdr image\n");
    }

    if (device_is_ready(disp_dev)) {
        display_blanking_off(disp_dev);
        fb_fill_rect(0, 0, LCD_W, LCD_H, rgb565(3, 6, 16));
        fb_draw_str(10, 24, "T-DONGLE S3 SDR2", rgb565(90, 230, 255), rgb565(3, 6, 16));
        fb_draw_str(14, 42, "160-BIN NARROW", rgb565(255, 210, 80), rgb565(3, 6, 16));
        fb_flush();
    }

    if (gpio_is_ready_dt(&boot_btn)) {
        gpio_pin_configure_dt(&boot_btn, GPIO_INPUT);
    }

    memset(cur_qdb, 0, sizeof(cur_qdb));
    memset(peak_qdb, 0, sizeof(peak_qdb));
    memset(wf_ring, 0, sizeof(wf_ring));

    /* Enable ESP32-S3 2.4 GHz PHY in receive-only mode (no Wi-Fi/BLE stack). */
    printk("SDR2: powering on Wi-Fi/BT RF domain + clocks + esp_timer...\n");
    esp_timer_init();
    esp_wifi_bt_power_domain_on();
    wifi_bt_common_module_enable();
    periph_module_enable(PERIPH_WIFI_MODULE);
    esp_phy_enable(PHY_MODEM_WIFI);
    RFChannelSel(6, 0);
    force_txrx_off(0);
    *(volatile uint32_t *)0x60006110u =
        (*(volatile uint32_t *)0x60006110u & ~0xF00u) | 0x300u;
    phy_force_rx_gain(1, 60);
    apply_rbw_mode(0); /* Start in Narrow (~2 MHz) analog LPF for crisp resolution */

    printk("SDR2: ready (320 bins, 0.25 dB, narrow LPF). Cmds: B=SDR2 b=SDR1 q=stop p=ping +/-=gain c=clr m=mode r=rbw z=span T<khz>,<step> W<0..2> RFLAB\n");

    int view_mode = 0;   /* 0=split, 1=waterfall, 2=full spectrum */
    int rx_gain = 60;
    int span_preset = 0; /* 0=80M, 1=40M, 2=20M(Ch6), 3=5M(BLE38) */
    uint32_t frame_seq = 0;
    int stream_mode = 0; /* 0=off, 1=SDR1, 2=SDR2, 3=CSV */
    bool btn_held = false;
    int64_t btn_down_ms = 0;
    static const char kSwapSeq[] = "RFLAB";
    int swap_match = 0;

    /* Line command accumulator for T<start_khz>,<step_khz>\n and W<0..2> */
    char cmd_buf[32];
    int cmd_len = 0;
    bool in_tune_cmd = false;
    bool wait_rbw_digit = false;

    while (true) {
        if (device_is_ready(console_dev)) {
            unsigned char ch;
            while (uart_poll_in(console_dev, &ch) == 0) {
                if (ch == (unsigned char)kSwapSeq[swap_match]) {
                    swap_match++;
                    if (swap_match == 5) {
                        swap_match = 0;
                        stream_mode = 0;
                        printk("# Switching back to /SD:/apps/rflab.bin...\n");
                        if (!swap_to_sd_image("apps/rflab.bin")) {
                            printk("# Failed: /SD:/apps/rflab.bin not found!\n");
                        }
                        continue;
                    }
                } else {
                    swap_match = (ch == (unsigned char)kSwapSeq[0]) ? 1 : 0;
                }

                if (wait_rbw_digit) {
                    wait_rbw_digit = false;
                    if (ch >= '0' && ch <= '2') {
                        apply_rbw_mode((uint8_t)(ch - '0'));
                        if (stream_mode == 0) {
                            printk("# rbw=%u\n", (unsigned)g_rbw_mode);
                        }
                    }
                    continue;
                }

                if (in_tune_cmd) {
                    if (ch == '\n' || ch == '\r') {
                        cmd_buf[cmd_len] = '\0';
                        in_tune_cmd = false;
                        char *comma = strchr(cmd_buf, ',');
                        if (comma != NULL) {
                            *comma = '\0';
                            uint32_t sk = (uint32_t)strtoul(cmd_buf, NULL, 10);
                            uint32_t st = (uint32_t)strtoul(comma + 1, NULL, 10);
                            if (sk >= 2300000u && st >= 8u) {
                                set_span_khz(sk, st);
                                if (stream_mode == 0) {
                                    printk("# tune start=%u step=%u\n",
                                           (unsigned)g_start_khz, (unsigned)g_step_khz);
                                }
                            }
                        }
                        cmd_len = 0;
                    } else if (cmd_len < (int)sizeof(cmd_buf) - 1 &&
                               ((ch >= '0' && ch <= '9') || ch == ',')) {
                        cmd_buf[cmd_len++] = (char)ch;
                    } else {
                        in_tune_cmd = false;
                        cmd_len = 0;
                    }
                    continue;
                }

                if (ch == 'T') {
                    in_tune_cmd = true;
                    cmd_len = 0;
                } else if (ch == 'W') {
                    wait_rbw_digit = true;
                } else if (ch == 'B') {
                    stream_mode = 2; /* SDR2 160-bin high-res */
                } else if (ch == 'b') {
                    stream_mode = 1; /* Legacy SDR1 80-bin */
                } else if (ch == 'q' || ch == 'Q') {
                    stream_mode = 0;
                } else if (ch == 'p' || ch == 'P') {
                    if (stream_mode == 0) {
                        printk("# T-DONGLE-SDR2 v2 %u %u %d gain=%d mode=%d rbw=%u\n",
                               (unsigned)g_start_khz, (unsigned)g_step_khz, NUM_BINS,
                               rx_gain, view_mode, (unsigned)g_rbw_mode);
                    }
                } else if (ch == 's' || ch == 'S') {
                    stream_mode = (stream_mode == 3) ? 0 : 3;
                    printk("# stream=%d\n", stream_mode == 3 ? 1 : 0);
                } else if (ch == 'm' || ch == 'M') {
                    view_mode = (view_mode + 1) % 3;
                    if (stream_mode == 0) printk("# mode=%d\n", view_mode);
                } else if (ch == 'r') {
                    apply_rbw_mode((uint8_t)((g_rbw_mode + 1u) % 3u));
                    if (stream_mode == 0) printk("# rbw=%u\n", (unsigned)g_rbw_mode);
                } else if (ch == 'z' || ch == 'Z') {
                    span_preset = (span_preset + 1) % 4;
                    if (span_preset == 0) set_span_khz(2402000u, 500u);
                    else if (span_preset == 1) set_span_khz(2417000u, 250u);
                    else if (span_preset == 2) set_span_khz(2427000u, 125u);
                    else set_span_khz(2423500u, 32u);
                    if (stream_mode == 0) {
                        printk("# span start=%u step=%u\n",
                               (unsigned)g_start_khz, (unsigned)g_step_khz);
                    }
                } else if (ch == '+' || ch == '=') {
                    if (rx_gain < 76) {
                        rx_gain += 4;
                        phy_force_rx_gain(1, rx_gain);
                    }
                    if (stream_mode == 0) printk("# gain=%d\n", rx_gain);
                } else if (ch == '-' || ch == '_') {
                    if (rx_gain > 20) {
                        rx_gain -= 4;
                        phy_force_rx_gain(1, rx_gain);
                    }
                    if (stream_mode == 0) printk("# gain=%d\n", rx_gain);
                } else if (ch == 'c' || ch == 'C') {
                    memset(peak_qdb, 0, sizeof(peak_qdb));
                } else if (ch == 'h' || ch == '?') {
                    if (stream_mode == 0) {
                        printk("# SDR2: B=SDR2 b=SDR1 q=stop p=ping +/-=gain c=clr m=mode r=rbw z=span T<khz>,<step> W<0..2> RFLAB\n");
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

        sweep_24ghz_phy();

        int peak_idx = 0;
        for (int i = 1; i < NUM_BINS; i++) {
            if (cur_qdb[i] > cur_qdb[peak_idx]) {
                peak_idx = i;
            }
        }
        uint32_t peak_khz = g_start_khz + (uint32_t)peak_idx * g_step_khz;
        int16_t peak_qdb_signed = (int16_t)(QDB_BASE_DBM * 4 + (int)cur_qdb[peak_idx]);
        int peak_dbm = (peak_qdb_signed >= 0) ? (peak_qdb_signed / 4) : ((peak_qdb_signed - 2) / 4);
        uint8_t floor_u8 = estimate_floor_qdb();
        int16_t floor_qdb_signed = (int16_t)(QDB_BASE_DBM * 4 + (int)floor_u8);

        if (stream_mode == 0 || (frame_seq & 1u) == 0u) {
            render_lcd(view_mode, peak_khz, peak_dbm, floor_u8);
        }

        if (device_is_ready(led_dev)) {
            int intensity = (peak_dbm + 95) * 40 / 45;
            if (intensity < 2) intensity = 2;
            if (intensity > 40) intensity = 40;
            struct led_rgb px = {
                .r = (uint8_t)(peak_dbm > -65 ? intensity : 0),
                .g = (uint8_t)(peak_dbm <= -65 ? intensity / 2 : intensity / 3),
                .b = (uint8_t)(peak_dbm < -78 ? intensity : 0),
            };
            led_strip_update_rgb(led_dev, &px, 1);
        }

        if (stream_mode == 2) {
            send_sdr2_frame(++frame_seq, (uint8_t)rx_gain, (uint8_t)view_mode,
                            floor_qdb_signed, peak_qdb_signed);
            k_msleep(2);
        } else if (stream_mode == 1) {
            send_sdr1_frame(++frame_seq, (uint8_t)rx_gain, (uint8_t)view_mode, (int8_t)peak_dbm);
            k_msleep(4);
        } else if (stream_mode == 3) {
            printk("SDR,%u", (unsigned)(g_start_khz / 1000u));
            for (int i = 0; i < LEGACY_BINS; i++) {
                int dbm = QDB_BASE_DBM + ((int)cur_qdb[i * 2] + 2) / 4;
                printk(",%d", dbm);
            }
            printk("\n");
            k_msleep(20);
        } else {
            k_msleep(16);
        }
    }
    return 0;
}
