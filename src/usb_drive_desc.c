/* Composite USB Mass Storage (microSD "SD") + CDC-ACM descriptors for T-Dongle S3. */

#include <stdbool.h>
#include <stdint.h>

#include <hal/usb_serial_jtag_ll.h>
#include <soc/rtc_cntl_struct.h>
#include <zephyr/device.h>
#include <zephyr/kernel.h>
#include <zephyr/logging/log.h>
#include <zephyr/storage/disk_access.h>
#include <zephyr/sys/atomic.h>
#include <zephyr/usb/class/usbd_msc.h>
#include <zephyr/usb/usbd.h>

LOG_MODULE_REGISTER(usb_drive_desc, LOG_LEVEL_INF);

/* Expose the microSD SDMMC disk ("SD") as a standard USB Mass Storage LUN. */
USBD_DEFINE_MSC_LUN(sd, "SD", "LilyGO", "T-Dongle S3", "1.0");

/* Distinct PID (0x4005) from ESP32-S3 USB-Serial/JTAG (0x1001). */
USBD_DEVICE_DEFINE(tdongle_usbd,
		   DEVICE_DT_GET(DT_NODELABEL(zephyr_udc0)),
		   0x303A,
		   0x4005);

USBD_DESC_LANG_DEFINE(tdongle_lang);
USBD_DESC_MANUFACTURER_DEFINE(tdongle_mfr, "LilyGO");
USBD_DESC_PRODUCT_DEFINE(tdongle_product, "T-Dongle S3 USB Drive");
USBD_DESC_STRING_DEFINE(tdongle_sn, "TDONGLE-S3-RF", USBD_DUT_STRING_SERIAL_NUMBER);
USBD_DESC_CONFIG_DEFINE(tdongle_fs_cfg_desc, "USB Drive + RPC");

USBD_CONFIGURATION_DEFINE(tdongle_fs_config,
			  0,
			  250, /* 500 mA max bus power */
			  &tdongle_fs_cfg_desc);

static const char *const tdongle_blocklist[] = {
	"dfu_dfu",
	NULL,
};

static atomic_t g_usb_configured = ATOMIC_INIT(0);
static atomic_t g_usb_suspended = ATOMIC_INIT(0);
static bool g_usbd_started = false;

static void tdongle_usbd_msg_cb(struct usbd_context *const ctx,
				const struct usbd_msg *const msg)
{
	ARG_UNUSED(ctx);

	switch (msg->type) {
	case USBD_MSG_CONFIGURATION:
		atomic_set(&g_usb_configured, 1);
		atomic_set(&g_usb_suspended, 0);
		LOG_INF("USB Drive Mode configured by host");
		break;
	case USBD_MSG_RESET:
		atomic_set(&g_usb_configured, 0);
		atomic_set(&g_usb_suspended, 0);
		break;
	case USBD_MSG_SUSPEND:
		atomic_set(&g_usb_suspended, 1);
		break;
	case USBD_MSG_RESUME:
		atomic_set(&g_usb_suspended, 0);
		break;
	default:
		break;
	}
}

int tdongle_usbd_start(void)
{
	int err;

	if (g_usbd_started) {
		return 0;
	}

	err = usbd_add_descriptor(&tdongle_usbd, &tdongle_lang);
	if (err != 0) {
		return err;
	}
	err = usbd_add_descriptor(&tdongle_usbd, &tdongle_mfr);
	if (err != 0) {
		return err;
	}
	err = usbd_add_descriptor(&tdongle_usbd, &tdongle_product);
	if (err != 0) {
		return err;
	}
	err = usbd_add_descriptor(&tdongle_usbd, &tdongle_sn);
	if (err != 0) {
		return err;
	}

	err = usbd_add_configuration(&tdongle_usbd, USBD_SPEED_FS,
				     &tdongle_fs_config);
	if (err != 0) {
		return err;
	}

	err = usbd_register_all_classes(&tdongle_usbd, USBD_SPEED_FS, 1,
					tdongle_blocklist);
	if (err != 0) {
		return err;
	}

	usbd_device_set_code_triple(&tdongle_usbd, USBD_SPEED_FS,
				    USB_BCC_MISCELLANEOUS, 0x02, 0x01);

	err = usbd_msg_register_cb(&tdongle_usbd, tdongle_usbd_msg_cb);
	if (err != 0) {
		return err;
	}

	err = usbd_init(&tdongle_usbd);
	if (err != 0) {
		return err;
	}

	err = usbd_enable(&tdongle_usbd);
	if (err != 0) {
		return err;
	}

	g_usbd_started = true;
	return 0;
}

void tdongle_usb_restore_jtag_phy(void)
{
	/* Hand the ESP32-S3 internal FSLS USB PHY back to USB-Serial/JTAG.
	 * RTCCNTL.usb_conf lives in the RTC domain and survives esp_restart(),
	 * so we must explicitly undo usb_wrap_ll_phy_enable_external(false).
	 */
	usb_serial_jtag_ll_phy_enable_external(false);
	RTCCNTL.usb_conf.sw_hw_usb_phy_sel = 0;
	usb_serial_jtag_ll_phy_enable_pad(true);
}

void tdongle_usbd_stop(void)
{
	if (!g_usbd_started) {
		return;
	}
	usbd_disable(&tdongle_usbd);
	g_usbd_started = false;
	atomic_set(&g_usb_configured, 0);
	disk_access_ioctl("SD", DISK_IOCTL_CTRL_SYNC, NULL);
	tdongle_usb_restore_jtag_phy();
}

bool tdongle_usbd_is_configured(void)
{
	return atomic_get(&g_usb_configured) != 0;
}

bool tdongle_usbd_is_suspended(void)
{
	return atomic_get(&g_usb_suspended) != 0;
}
