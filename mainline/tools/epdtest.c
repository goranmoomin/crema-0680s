// SPDX-License-Identifier: GPL-2.0-only
/*
 * Push raw EPD frames through DRM on the Onyx Boox Poke 3 (panel-onyx-epd).
 *
 * usage:
 *   epdtest [--pmic] idle <frames>              template only, no drive
 *   epdtest [--pmic] lut <file> <new> <old>     play a 4-bit LUT file
 *                                               (wbf_export.py) with every
 *                                               pixel going old -> new
 *   epdtest [--pmic] image <raw> <lut> <old>    play a LUT with every pixel
 *                                               going to its level in a
 *                                               1072x1448 4-bit image
 *                                               (img2epd.py), from level
 *                                               <old> or from the pixels of
 *                                               the image file <old>
 *
 * --pmic powers the TPS65185 panel rails around the frames through the
 * tps65185 regulator driver, in stock's order. Without it the panel is never
 * driven.
 *
 * Each DRM page flip sends one 417x1083 RGB565 frame over DSI, which the
 * TC358762 turns into one EPD frame.
 */

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#include <linux/gpio.h>
#include <linux/i2c-dev.h>
#include <linux/i2c.h>
#include <sys/ioctl.h>

#include <drm_fourcc.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

/* Panel timing from the stock device tree, see notes/epdc.md */
#define LSL	17	/* source latch pulse clocks */
#define LBL	11	/* line begin clocks */
#define LEL	27	/* line end clocks */
#define LDL	362	/* data clocks: 1448 pixels / 4 */
#define YRES	1072
#define FSL	2	/* frame sync lines */
#define FBL	5	/* frame begin lines */
#define FEL	4	/* frame end lines */
#define SDSHR	0

#define LT	(LSL + LBL + LEL + LDL)		/* 417 */
#define LINES	(FSL + FBL + YRES + FEL)	/* 1083 */
#define XRES	(LDL * 4)
#define DATA_POS (LSL + LBL + (LBL - LBL / 2) + LT * (FSL + FBL))

struct buf {
	uint32_t handle, pitch, fb;
	uint64_t size;
	uint16_t *map;
};

/* Literal transcription of the stock ebc_set_timing_buf (8-bit panels) */
static void set_timing_buf(uint16_t *b)
{
	unsigned int lt = LT, q = lt >> 3, rest = lt - q;
	unsigned int i, j, row;
	uint16_t *p = b;
	unsigned int off, n;

	/* gate clock: low for the first eighth of each line, rows before FEL */
	for (row = 0; row < FBL + FSL + YRES; row++) {
		for (j = 0; j < q; j++)
			p[j] = 0;
		for (j = 0; j < rest; j++)
			p[q + j] = 0x200;
		p += lt;
	}
	for (i = 0; i < lt * FEL; i++)
		p[i] = 0;

	/* gate start pulse, active low for FSL lines starting mid-line */
	off = (rest >> 1) + q;
	for (i = 0; i < off; i++)
		b[i] |= 0x400;
	for (i = 0; i < lt * FSL; i++)
		b[off + i] |= 0x400;
	n = (rest + ((FEL - 1 + YRES + FBL) - FSL) * lt) - (rest >> 1) - 1;
	for (i = 0; i < n; i++)
		b[lt * FSL * 2 + off + i] |= 0x400;

	/* bits 13 and 12: always high */
	for (i = 0; i < lt * LINES; i++)
		b[i] |= 0x3000;

	/* source shift direction over the active lines */
	for (i = 0; i < lt * (FBL + YRES); i++)
		b[lt * FSL + i] |= (SDSHR & 1) << 15;

	/* source latch pulse at the start of each data line */
	off = lt * (FSL + FBL) + (LBL - (LBL >> 1));
	for (row = 0; row < YRES; row++)
		for (j = 0; j < LSL; j++)
			b[off + row * lt + j] |= 0x4000;

	/* source chip enable, active low during the LDL data clocks */
	for (i = 0; i < LBL - (LBL >> 1); i++)
		b[i] |= 0x800;
	for (i = 0; i < lt * (FSL + FBL); i++)
		b[LBL - (LBL >> 1) + i] |= 0x800;
	for (row = 0; row < YRES; row++) {
		uint16_t *l = b + off + row * lt;

		for (j = 0; j < LSL + LBL; j++)
			l[j] |= 0x800;
		for (j = 0; j < LEL; j++)
			l[LSL + LBL + LDL + j] |= 0x800;
	}
	n = ((LBL >> 1) - LBL) + lt + lt * (FEL - 1) - 1;
	for (i = 0; i < n; i++)
		b[off + YRES * lt + i] |= 0x800;
}

/* Data clocks and rows that get the code (EPD_COLS / EPD_ROWS=first:end), default all */
static unsigned int col_first, col_end = LDL, row_first, row_end = YRES;


/*
 * Stock's frames have the control signals in the high byte and the source
 * data in the low byte, but through mainline's DSI path the panel only works
 * with the bytes the other way round (as XBL lays them out). So stock's DSI
 * path sends the bytes of each RGB565 word in the opposite order.
 */
static void swap_words(uint16_t *b)
{
	unsigned int i;

	for (i = 0; i < LT * LINES; i++)
		b[i] = __builtin_bswap16(b[i]);
}

/* Image mode: per pixel (new << 4) | old, in panel order */
static uint8_t *img_idx;

static void fill_image(struct buf *b, const uint16_t *tmpl, const uint8_t *lut_frame)
{
	unsigned int row, j;

	for (row = 0; row < YRES; row++) {
		unsigned int w = DATA_POS + row * LT;
		uint16_t *dst = (uint16_t *)((uint8_t *)b->map + w / LT * b->pitch) + w % LT;
		const uint16_t *src = tmpl + w;
		const uint8_t *p = img_idx + row * XRES;

		for (j = 0; j < LDL; j++, p += 4) {
			unsigned int v = (lut_frame[p[0]] & 3) << 6 | (lut_frame[p[1]] & 3) << 4 |
					 (lut_frame[p[2]] & 3) << 2 | (lut_frame[p[3]] & 3);

			dst[j] = (src[j] & 0x00ff) | v << 8;
		}
	}
}

static int create_buf(int fd, struct buf *b)
{
	struct drm_mode_create_dumb creq = { .width = LT, .height = LINES, .bpp = 16 };
	struct drm_mode_map_dumb mreq = { 0 };
	uint32_t handles[4] = { 0 }, pitches[4] = { 0 }, offsets[4] = { 0 };

	if (drmIoctl(fd, DRM_IOCTL_MODE_CREATE_DUMB, &creq))
		return -errno;
	b->handle = creq.handle;
	b->pitch = creq.pitch;
	b->size = creq.size;
	handles[0] = b->handle;
	pitches[0] = b->pitch;
	if (drmModeAddFB2(fd, LT, LINES, DRM_FORMAT_RGB565, handles, pitches, offsets, &b->fb, 0))
		return -errno;
	mreq.handle = b->handle;
	if (drmIoctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &mreq))
		return -errno;
	b->map = mmap(NULL, b->size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, mreq.offset);
	if (b->map == MAP_FAILED)
		return -errno;
	return 0;
}

/* Keep the output enable high between frames instead of gating it */
static int oe_const;

/* The dumb buffer pitch may be padded; copy row by row */
static void upload(struct buf *b, const uint16_t *frame)
{
	unsigned int row;

	for (row = 0; row < LINES; row++)
		memcpy((uint8_t *)b->map + row * b->pitch, frame + row * LT, LT * 2);
}

/*
 * Every pixel gets the same 2-bit code, in the high byte (see swap_words).
 * Only the data words are written; the buffer already holds the template.
 */
static void fill_data(struct buf *b, const uint16_t *tmpl, unsigned int code)
{
	uint16_t v = (code << 6 | code << 4 | code << 2 | code) << 8;
	unsigned int row, j;

	for (row = row_first; row < row_end && row < YRES; row++) {
		unsigned int w = DATA_POS + row * LT;
		uint16_t *dst = (uint16_t *)((uint8_t *)b->map + w / LT * b->pitch) + w % LT;
		const uint16_t *src = tmpl + w;

		for (j = col_first; j < col_end && j < LDL; j++)
			dst[j] = (src[j] & 0x00ff) | v;
	}
}

/* Write the data of waveform frame f into b */
static void prepare_frame(struct buf *b, const uint16_t *tmpl, const uint8_t *lut, unsigned int f,
			  unsigned int newg, unsigned int oldg)
{
	if (img_idx)
		fill_image(b, tmpl, lut + f * 256);
	else if (lut)
		fill_data(b, tmpl, lut[f * 256 + (newg << 4 | oldg)] & 3);
}

/* TC358762 on i2c-2 (blsp_i2c8) at 0x0b */
#define BRIDGE_BUS	"/dev/i2c-2"
/* Per frame, as stock: TC358762 output enable, and the DSI "panel reset" line */
#define GPIO_OUTPUT_EN	43
#define GPIO_FRAME	53

static int frame_fd = -1;

/* Leave GPIO 53 alone (experiments on the TE net) */
static int no53;

/* TC358762 SYSPMCTRL: 0x80 sleep, 0 wake. Stock wakes it after the PMIC is up. */
static void bridge_sleep(int sleep)
{
	uint8_t buf[6] = { 0x04, 0x7c, sleep ? 0x80 : 0, 0, 0, 0 };
	int fd = open(BRIDGE_BUS, O_RDWR);

	if (fd < 0 || ioctl(fd, I2C_SLAVE_FORCE, 0x0b) || write(fd, buf, 6) != 6)
		perror("bridge sleep");
	if (fd >= 0)
		close(fd);
}

/* Line 0 is the output enable, line 1 is GPIO 53 */
static void frame_gpio(int output, int frame)
{
	struct gpio_v2_line_values v = {
		.bits = (output ? 1 : 0) | (frame ? 2 : 0),
		.mask = no53 ? 1 : 3,
	};

	if (frame_fd >= 0)
		ioctl(frame_fd, GPIO_V2_LINE_SET_VALUES_IOCTL, &v);
}

static int frame_gpio_open(void)
{
	struct gpio_v2_line_request req = {
		.offsets = { GPIO_OUTPUT_EN, GPIO_FRAME },
		.num_lines = no53 ? 1 : 2,
		.consumer = "epdtest-frame",
		.config.flags = GPIO_V2_LINE_FLAG_OUTPUT,
	};
	int chip = open("/dev/gpiochip0", O_RDWR);

	if (chip < 0 || ioctl(chip, GPIO_V2_GET_LINE_IOCTL, &req)) {
		perror("frame gpio");
		if (chip >= 0)
			close(chip);
		return -1;
	}
	frame_fd = req.fd;
	close(chip);

	/* Stock qcom,mdss-dsi-reset-sequence on GPIO 53: 1, 0, 1 with 10 ms steps */
	frame_gpio(0, 1);
	usleep(10000);
	frame_gpio(0, 0);
	usleep(10000);
	frame_gpio(0, 1);
	usleep(10000);
	return 0;
}

/* PINGPONG_0 line counter, to see where in the transfer the flip event lands */
static volatile uint32_t *pp_regs;

static uint32_t pp_line(void)
{
	return pp_regs ? pp_regs[0x2c / 4] : 0;
}

static void msleep(int ms)
{
	usleep(ms * 1000);
}

static double now(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec + ts.tv_nsec / 1e9;
}

/* Switch a TPS65185 output (v3p3, vposneg, vcom) through its regulator-output node */
static int pmic_set(const char *out, int on)
{
	char path[64], state[16] = "";
	FILE *f;

	snprintf(path, sizeof(path), "/sys/devices/platform/epd-%s-output/state", out);
	f = fopen(path, "w");
	if (f) {
		fputs(on ? "1" : "0", f);
		fclose(f);
	}
	/* The write succeeds even when the regulator fails, so read the state back */
	f = fopen(path, "r");
	if (f) {
		if (!fgets(state, sizeof(state), f))
			state[0] = 0;
		fclose(f);
	}
	if (strcmp(state, on ? "enabled\n" : "disabled\n")) {
		fprintf(stderr, "cannot switch %s %s\n", out, on ? "on" : "off");
		return -1;
	}
	return 0;
}

static void pmic_off(void)
{
	pmic_set("vcom", 0);
	pmic_set("vposneg", 0);
	/*
	 * STANDBY starts the power-down sequence. With the chip's default
	 * DWNSEQ1 the last rail goes down 81 ms later (stock sets shorter
	 * delays and waits 27 ms).
	 */
	msleep(100);
	pmic_set("v3p3", 0);
	printf("pmic off\n");
}

/* Stock's order: V3P3, 3 ms, ACTIVE and wait for power good, then VCOM */
static int pmic_on(void)
{
	double t0 = now();

	if (pmic_set("v3p3", 1))
		goto fail;
	msleep(3);
	if (pmic_set("vposneg", 1) || pmic_set("vcom", 1))
		goto fail;
	printf("pmic on after %.0f ms\n", (now() - t0) * 1000);
	return 0;

fail:
	pmic_off();
	return -1;
}

static volatile sig_atomic_t interrupted;

static void on_signal(int sig)
{
	(void)sig;
	interrupted = 1;
}

static void flip_handler(int fd, unsigned int seq, unsigned int sec, unsigned int usec, void *data)
{
	(void)fd;
	(void)seq;
	(void)sec;
	(void)usec;
	*(int *)data = 1;
}

static uint8_t *load_lut(const char *path, unsigned int *nframes)
{
	FILE *f = fopen(path, "rb");
	long len;
	uint8_t *buf;

	if (!f) {
		perror(path);
		return NULL;
	}
	if (fseek(f, 0, SEEK_END) != 0) {
		perror(path);
		fclose(f);
		return NULL;
	}
	len = ftell(f);
	if (len <= 0 || (len % 256) != 0) {
		fprintf(stderr, "%s: invalid LUT size %ld\n", path, len);
		fclose(f);
		return NULL;
	}
	rewind(f);
	buf = malloc((size_t)len);
	if (!buf || fread(buf, 1, (size_t)len, f) != (size_t)len) {
		fprintf(stderr, "%s: read failed\n", path);
		free(buf);
		fclose(f);
		return NULL;
	}
	fclose(f);
	*nframes = (unsigned int)(len / 256);
	return buf;
}

static int wait_flip(int fd, drmEventContext *ev, int *done)
{
	while (!*done) {
		struct pollfd p = { .fd = fd, .events = POLLIN };
		int pr = poll(&p, 1, 2000);

		if (pr < 0) {
			if (errno == EINTR) {
				if (interrupted)
					return -1;
				continue;
			}
			perror("poll");
			return -1;
		}
		if (pr == 0) {
			fprintf(stderr, "epdtest: flip event timed out\n");
			return -1;
		}
		if (drmHandleEvent(fd, ev) < 0) {
			perror("drmHandleEvent");
			return -1;
		}
	}
	return 0;
}

/*
 * The TE edge (GPIO 53 to GPIO 59) starts each transfer. It must come after
 * the kickoff reaches the hardware, or the MDP waits about 33 ms for its own
 * fallback vsync. At the kickoff the PINGPONG_0 line counter drops from 1083
 * (the last transfer) to 0 and waits there for TE. Without /dev/mem, or with
 * EPD_TE_US, raise it a fixed time after the page flip instead.
 *
 * TE edges are paced at the waveform's frame rate (85 Hz in the file, stock
 * runs frames back to back at about 82 Hz); a transfer takes 11.4 ms.
 */
static int te_us = -1;
static double frame_hz = 85, next_te;

static void send_te(void)
{
	double t0 = now();

	if (te_us >= 0 || !pp_regs)
		usleep(te_us >= 0 ? te_us : 1000);
	else
		while (pp_line() == LINES && now() - t0 < 0.005)
			;
	while (now() < next_te)
		;
	frame_gpio(1, 1);
	t0 = now();
	next_te = next_te + 1 / frame_hz > t0 ? next_te + 1 / frame_hz : t0 + 1 / frame_hz;
}

int main(int argc, char **argv)
{
	drmEventContext ev = { .version = 2, .page_flip_handler = flip_handler };
	static uint16_t tmpl[LT * LINES];
	drmModeConnector *conn = NULL;
	drmModeModeInfo *mode = NULL;
	drmModeRes *res;
	drmModeEncoder *enc;
	uint8_t *lut = NULL;
	unsigned int nframes, newg = 0, oldg = 0, i;
	uint32_t crtc;
	struct buf bufs[2];
	double t0, tprev, tmax = 0, tprep = 0, tprepmax = 0;
	int trace = getenv("EPD_TRACE") != NULL;
	int fd, ret, use_pmic = 0, noflip;

	oe_const = getenv("EPD_OE") != NULL;
	no53 = getenv("EPD_NO53") != NULL;
	if (getenv("EPD_TE_US"))
		te_us = atoi(getenv("EPD_TE_US"));
	if (getenv("EPD_HZ")) {
		frame_hz = atof(getenv("EPD_HZ"));
		if (!(frame_hz > 0.0)) {
			fprintf(stderr, "invalid EPD_HZ\n");
			return 1;
		}
	}
	if (getenv("EPD_COLS"))
		sscanf(getenv("EPD_COLS"), "%u:%u", &col_first, &col_end);
	if (getenv("EPD_ROWS"))
		sscanf(getenv("EPD_ROWS"), "%u:%u", &row_first, &row_end);
	noflip = getenv("EPD_NOFLIP") != NULL;
	if (argc > 1 && !strcmp(argv[1], "--pmic")) {
		use_pmic = 1;
		argc--;
		argv++;
	}

	if (argc == 3 && !strcmp(argv[1], "idle")) {
		nframes = (unsigned int)atoi(argv[2]);
	} else if (argc == 5 && !strcmp(argv[1], "lut")) {
		lut = load_lut(argv[2], &nframes);
		if (!lut)
			return 1;
		newg = (unsigned int)atoi(argv[3]) & 15;
		oldg = (unsigned int)atoi(argv[4]) & 15;
	} else if (argc == 5 && !strcmp(argv[1], "image")) {
		static uint8_t px[YRES * XRES], old[YRES * XRES];
		FILE *f = fopen(argv[2], "rb"), *o;

		if (!f || fread(px, 1, sizeof(px), f) != sizeof(px)) {
			fprintf(stderr, "cannot read %s\n", argv[2]);
			if (f)
				fclose(f);
			return 1;
		}
		fclose(f);
		/* The old state is a level for every pixel, or another image */
		o = fopen(argv[4], "rb");
		if (o) {
			if (fread(old, 1, sizeof(old), o) != sizeof(old)) {
				fprintf(stderr, "cannot read %s\n", argv[4]);
				fclose(o);
				return 1;
			}
			fclose(o);
		} else {
			char *endp = NULL;
			long v = strtol(argv[4], &endp, 0);

			if (!endp || *endp != '\0' || v < 0 || v > 15) {
				fprintf(stderr, "cannot open %s and not a 0..15 level\n", argv[4]);
				return 1;
			}
			memset(old, (int)v, sizeof(old));
		}
		lut = load_lut(argv[3], &nframes);
		if (!lut)
			return 1;
		img_idx = malloc(sizeof(px));
		if (!img_idx) {
			perror("malloc");
			return 1;
		}
		for (i = 0; i < sizeof(px); i++)
			img_idx[i] = (px[i] & 15) << 4 | (old[i] & 15);
	} else {
		fprintf(stderr, "usage: epdtest [--pmic] idle <frames> | lut <file> <new> <old> | image <raw> <lut> <old>\n");
		return 1;
	}

	fd = open("/dev/dri/card0", O_RDWR | O_CLOEXEC);
	if (fd < 0) {
		perror("card0");
		return 1;
	}
	res = drmModeGetResources(fd);
	for (i = 0; res && i < (unsigned int)res->count_connectors; i++) {
		conn = drmModeGetConnector(fd, res->connectors[i]);
		if (conn && conn->connection == DRM_MODE_CONNECTED && conn->count_modes)
			break;
		drmModeFreeConnector(conn);
		conn = NULL;
	}
	if (!conn || conn->count_encoders < 1 || res->count_crtcs < 1) {
		fprintf(stderr, "no connected connector/crtc\n");
		return 1;
	}
	mode = &conn->modes[0];
	enc = drmModeGetEncoder(fd, conn->encoders[0]);
	crtc = enc && enc->crtc_id ? enc->crtc_id : 0;
	if (!crtc) {
		for (i = 0; i < (unsigned int)res->count_crtcs; i++) {
			if (!enc || (enc->possible_crtcs & (1u << i))) {
				crtc = res->crtcs[i];
				break;
			}
		}
	}
	if (!crtc) {
		fprintf(stderr, "no compatible crtc\n");
		return 1;
	}
	printf("mode %s %dx%d@%d, crtc %u\n", mode->name, mode->hdisplay, mode->vdisplay,
	       mode->vrefresh, crtc);

	for (i = 0; i < 2; i++) {
		ret = create_buf(fd, &bufs[i]);
		if (ret) {
			fprintf(stderr, "buffer: %s\n", strerror(-ret));
			return 1;
		}
	}

	set_timing_buf(tmpl);
	/* Experiments: EPD_CLEAR / EPD_SET force control bits low / high in every word */
	if (getenv("EPD_CLEAR") || getenv("EPD_SET")) {
		uint16_t clr = getenv("EPD_CLEAR") ? strtoul(getenv("EPD_CLEAR"), NULL, 0) : 0;
		uint16_t set = getenv("EPD_SET") ? strtoul(getenv("EPD_SET"), NULL, 0) : 0;

		for (i = 0; i < LT * LINES; i++)
			tmpl[i] = (tmpl[i] & ~clr) | set;
	}
	swap_words(tmpl);
	upload(&bufs[0], tmpl);
	upload(&bufs[1], tmpl);

	if (frame_gpio_open())
		return 1;

	/* First frame is idle (no drive) and powers up the bridge */
	if (drmModeSetCrtc(fd, crtc, bufs[0].fb, 0, 0, &conn->connector_id, 1, mode)) {
		perror("setcrtc");
		return 1;
	}

	/* Time to poke display registers from the shell after the modeset */
	if (getenv("EPD_PAUSE"))
		msleep(atoi(getenv("EPD_PAUSE")));

	{
		struct sigaction sa = { .sa_handler = on_signal };

		sigaction(SIGINT, &sa, NULL);
		sigaction(SIGTERM, &sa, NULL);
		sigaction(SIGHUP, &sa, NULL);
	}

	if (use_pmic) {
		int nosleep = getenv("EPD_NOSLEEP") != NULL;

		if (!nosleep)
			bridge_sleep(1);
		if (pmic_on())
			return 1;
		if (!nosleep)
			bridge_sleep(0);
		usleep(30000);
	}

	{
		int mem = open("/dev/mem", O_RDONLY | O_SYNC);
		void *m = mem < 0 ? MAP_FAILED : mmap(NULL, 4096, PROT_READ, MAP_SHARED, mem, 0xc971000);

		if (mem >= 0)
			close(mem);
		if (m != MAP_FAILED)
			pp_regs = m;
		else
			printf("no PINGPONG registers, TE %d us after the flip\n", te_us >= 0 ? te_us : 1000);
	}

	/*
	 * Frame i goes out of bufs[(i + 1) & 1]. The next frame is prepared while
	 * the current one is sent: its buffer held frame i - 1, which is done.
	 */
	if (nframes)
		prepare_frame(&bufs[1], tmpl, lut, 0, newg, oldg);
	t0 = tprev = now();
	for (i = 0; i < nframes && !interrupted; i++) {
		struct buf *b = &bufs[(i + 1) & 1];
		int done = 0;
		double t;

		/*
		 * Like stock: output enable, kickoff, then the TE edge (GPIO 53 to
		 * GPIO 59) once the kickoff has reached the hardware.
		 */
		frame_gpio(1, 0);
		if (noflip) {
			usleep(13000);
		} else if (drmModePageFlip(fd, crtc, b->fb, DRM_MODE_PAGE_FLIP_EVENT, &done)) {
			perror("pageflip");
			break;
		}
		send_te();
		if (i + 1 < nframes) {
			double tp = now();

			prepare_frame(&bufs[i & 1], tmpl, lut, i + 1, newg, oldg);
			tp = now() - tp;
			tprep += tp;
			if (tp > tprepmax)
				tprepmax = tp;
		}
		if (!noflip && wait_flip(fd, &ev, &done) < 0)
			break;
		if (trace && i < 12) {
			uint32_t l0 = pp_line();

			usleep(2000);
			printf("frame %u: line %u at flip event, %u 2 ms later\n", i, l0, pp_line());
		}
		frame_gpio(oe_const, 0);
		t = now();
		if (t - tprev > 0.02)
			printf("frame %u took %.1f ms\n", i, (t - tprev) * 1000);
		if (t - tprev > tmax)
			tmax = t - tprev;
		tprev = t;
	}
	printf("%u frames in %.3f s (%.1f Hz), longest frame %.1f ms\n", i, tprev - t0,
	       (i > 0 && tprev > t0) ? i / (tprev - t0) : 0.0, tmax * 1000);
	if (i > 1)
		printf("prepare_frame: mean %.2f ms, max %.2f ms\n", tprep * 1000 / (i - 1), tprepmax * 1000);

	/* One more idle frame so the source drivers end on no drive */
	upload(&bufs[i & 1], tmpl);
	frame_gpio(1, 0);
	if (drmModeSetCrtc(fd, crtc, bufs[i & 1].fb, 0, 0, &conn->connector_id, 1, mode))
		perror("idle setcrtc");
	frame_gpio(0, 0);

	if (use_pmic) {
		pmic_off();
		bridge_sleep(1);
	}
	return interrupted ? 1 : 0;
}
