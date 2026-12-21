#include "shell_mux.h"

#include <string.h>

#include <zephyr/init.h>
#include <zephyr/kernel.h>
#include <zephyr/shell/shell.h>
#include <zephyr/sys/atomic.h>
#include <zephyr/sys/ring_buffer.h>

struct shell_mux_ctx {
	bool initialized;
	shell_transport_handler_t handler;
	void *context;
	struct k_spinlock rx_lock;
	struct ring_buf rx_ringbuf;
	uint8_t rx_buf[256];
};

static struct shell_mux_ctx g_mux_ctx;
static atomic_t g_shell_active = ATOMIC_INIT(0);

static int mux_init(const struct shell_transport *transport,
		    const void *config,
		    shell_transport_handler_t evt_handler,
		    void *context)
{
	ARG_UNUSED(config);
	struct shell_mux_ctx *ctx = (struct shell_mux_ctx *)transport->ctx;

	ring_buf_init(&ctx->rx_ringbuf, sizeof(ctx->rx_buf), ctx->rx_buf);
	ctx->handler = evt_handler;
	ctx->context = context;
	ctx->initialized = true;
	return 0;
}

static int mux_uninit(const struct shell_transport *transport)
{
	struct shell_mux_ctx *ctx = (struct shell_mux_ctx *)transport->ctx;

	ctx->initialized = false;
	return 0;
}

static int mux_enable(const struct shell_transport *transport, bool blocking)
{
	ARG_UNUSED(blocking);
	struct shell_mux_ctx *ctx = (struct shell_mux_ctx *)transport->ctx;

	return ctx->initialized ? 0 : -ENODEV;
}

static int mux_write(const struct shell_transport *transport,
		     const void *data, size_t length, size_t *cnt)
{
	struct shell_mux_ctx *ctx = (struct shell_mux_ctx *)transport->ctx;

	if (!ctx->initialized) {
		*cnt = 0;
		return -ENODEV;
	}

	if (atomic_get(&g_shell_active) != 0 && length > 0) {
		tdongle_uart_write_raw((const uint8_t *)data, length);
	}

	*cnt = length;
	if (ctx->handler != NULL) {
		ctx->handler(SHELL_TRANSPORT_EVT_TX_RDY, ctx->context);
	}
	return 0;
}

static int mux_read(const struct shell_transport *transport,
		    void *data, size_t length, size_t *cnt)
{
	struct shell_mux_ctx *ctx = (struct shell_mux_ctx *)transport->ctx;

	if (!ctx->initialized) {
		*cnt = 0;
		return -ENODEV;
	}

	k_spinlock_key_t key = k_spin_lock(&ctx->rx_lock);
	*cnt = ring_buf_get(&ctx->rx_ringbuf, (uint8_t *)data, (uint32_t)length);
	k_spin_unlock(&ctx->rx_lock, key);
	return 0;
}

static const struct shell_transport_api g_mux_transport_api = {
	.init = mux_init,
	.uninit = mux_uninit,
	.enable = mux_enable,
	.write = mux_write,
	.read = mux_read,
};

static struct shell_transport g_mux_transport = {
	.api = &g_mux_transport_api,
	.ctx = &g_mux_ctx,
};

SHELL_DEFINE(tdongle_shell, "uart:~$ ", &g_mux_transport, 256, 0, SHELL_FLAG_OLF_CRLF);

static int enable_shell_mux(void)
{
	static const struct shell_backend_config_flags cfg_flags =
		SHELL_DEFAULT_BACKEND_CONFIG_FLAGS;

	/* Logs are emitted by our unified hdlc_log backend in both modes. */
	shell_init(&tdongle_shell, NULL, cfg_flags, false, 0);
	return 0;
}
SYS_INIT(enable_shell_mux, POST_KERNEL, 1);

bool shell_mux_is_active(void)
{
	return atomic_get(&g_shell_active) != 0;
}

void shell_mux_push_rx(const uint8_t *data, size_t len)
{
	if (!g_mux_ctx.initialized || len == 0) {
		return;
	}
	k_spinlock_key_t key = k_spin_lock(&g_mux_ctx.rx_lock);
	ring_buf_put(&g_mux_ctx.rx_ringbuf, data, (uint32_t)len);
	k_spin_unlock(&g_mux_ctx.rx_lock, key);
	if (g_mux_ctx.handler != NULL) {
		g_mux_ctx.handler(SHELL_TRANSPORT_EVT_RX_RDY, g_mux_ctx.context);
	}
}

void shell_mux_enter_shell(void)
{
	if (atomic_cas(&g_shell_active, 0, 1)) {
		k_spinlock_key_t key = k_spin_lock(&g_mux_ctx.rx_lock);
		ring_buf_reset(&g_mux_ctx.rx_ringbuf);
		k_spin_unlock(&g_mux_ctx.rx_lock, key);
		static const char kBanner[] =
			"\r\n[Zephyr shell — type 'rpc' or press Ctrl+] to return to Pigweed RPC]\r\n";
		tdongle_uart_write_raw((const uint8_t *)kBanner, sizeof(kBanner) - 1);
		tdongle_on_mode_changed(true);
		const uint8_t cr = '\r';
		shell_mux_push_rx(&cr, 1);
	}
}

void shell_mux_enter_rpc(void)
{
	if (atomic_cas(&g_shell_active, 1, 0)) {
		static const char kBanner[] =
			"\r\n[Pigweed HDLC RPC — press Ctrl+] x3 to return to Zephyr shell]\r\n";
		tdongle_uart_write_raw((const uint8_t *)kBanner, sizeof(kBanner) - 1);
		k_spinlock_key_t key = k_spin_lock(&g_mux_ctx.rx_lock);
		ring_buf_reset(&g_mux_ctx.rx_ringbuf);
		k_spin_unlock(&g_mux_ctx.rx_lock, key);
		tdongle_on_mode_changed(false);
	}
}

static int cmd_rpc(const struct shell *sh, size_t argc, char **argv)
{
	ARG_UNUSED(argc);
	ARG_UNUSED(argv);

	if (!shell_mux_is_active()) {
		shell_print(sh, "Already in Pigweed HDLC RPC mode.");
		return 0;
	}
	shell_mux_enter_rpc();
	return 0;
}

static int cmd_bootrom(const struct shell *sh, size_t argc, char **argv)
{
	ARG_UNUSED(argc);
	ARG_UNUSED(argv);

	shell_print(sh, "Rebooting into ESP32-S3 USB ROM download mode...");
	tdongle_schedule_bootrom_reboot();
	return 0;
}

SHELL_CMD_REGISTER(rpc, NULL, "Switch console back to Pigweed HDLC RPC mode", cmd_rpc);
SHELL_CMD_REGISTER(bootrom, NULL, "Reboot into ESP32-S3 USB ROM download mode", cmd_bootrom);
