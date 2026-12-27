/*
 * ebctest: drive the stock Onyx /dev/ebc update engine and read back its
 * capture buffers. Commands are chained with "," as a separate argument:
 *
 *   ebctest load img.rgba , upd 0 0 1448 1072 2 1 0x20000 100 , wait 100
 *
 * load FILE              copy FILE (1448x1072 RGBA) into the extbuf
 * fill R G B             fill the extbuf with one colour
 * rect T L W H R G B     fill a rectangle of the extbuf
 * upd T L W H MODE UMODE FLAGS MARKER   SET_EBC_SEND_UPDATE (0x700c)
 * wait MARKER            wait for update marker (0x700d)
 * waitall                wait for all updates (0x7010)
 * sleep MS
 * info                   buffer info (0x7003), REAGL support (0x7009), SN
 * reagl N                enable REAGL (0x700a)
 * gamma FILE|off         load a 256-byte gamma table (0x7014) and enable (0x7015)
 * clear RGB              clear colour (0x700e), e.g. 0xffffff
 * capstart MASK COUNT    capture-all start (0x7118) for the types in MASK
 * capcfg                 print the capture-all config (0x711a)
 * capget TYPE N PREFIX   read N buffers of TYPE to PREFIX-<i>-<marker>.bin
 * capstop                capture-all stop and free (0x7119, 0x711d)
 * debug N                write N to /sys/devices/sepdc/debug_level
 * fstart                 legacy capture of scanned-out frames (0x7018, type 2)
 * fget MAX PREFIX        read up to MAX frames (0x7019 + 0x701a) to PREFIX-<i>-<name>.bin
 * fstop                  stop the legacy capture (0x701b)
 *
 * Frame capture buffers hold only the first 1448*1072/4 bytes of each frame, but
 * 0x701a copies 1448*1072*2 bytes. fget therefore places the user buffer so that
 * the copy faults on the user side right after the valid part (the ioctl then
 * returns EFAULT) instead of reading past the end of the kernel buffer.
 */
#include <errno.h>
#include <signal.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define W 1448
#define H 1072
#define EXTBUF_SIZE 0x5ec000

struct upd {
	uint32_t top, left, width, height;
	uint32_t waveform_mode, update_mode, update_marker, temp, flags, reserved;
};

static int fd;
static uint8_t *ext;

static unsigned long num(const char *s)
{
	return strtoul(s, NULL, 0);
}

static int xioctl(unsigned long req, void *arg, const char *name)
{
	int r = ioctl(fd, req, arg);
	if (r < 0)
		fprintf(stderr, "%s (0x%lx): %s\n", name, req, strerror(errno));
	return r;
}

static volatile int alarmed;

static void noop(int sig)
{
	(void)sig;
	alarmed = 1;
}

static double now(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec + ts.tv_nsec / 1e9;
}

static void wsys(const char *path, const char *val)
{
	FILE *f = fopen(path, "w");
	if (!f) {
		perror(path);
		return;
	}
	fputs(val, f);
	fclose(f);
}

static int cmd(int argc, char **argv)
{
	const char *c = argv[0];
	double t0 = now();

	if (!strcmp(c, "load") && argc >= 2) {
		FILE *f = fopen(argv[1], "rb");
		if (!f) {
			perror(argv[1]);
			return -1;
		}
		size_t n = fread(ext, 1, W * H * 4, f);
		fclose(f);
		if (n != W * H * 4)
			fprintf(stderr, "load: short file (%zu)\n", n);
	} else if (!strcmp(c, "fill") && argc >= 4) {
		for (int i = 0; i < W * H; i++) {
			ext[4 * i] = num(argv[1]);
			ext[4 * i + 1] = num(argv[2]);
			ext[4 * i + 2] = num(argv[3]);
			ext[4 * i + 3] = 0xff;
		}
	} else if (!strcmp(c, "rect") && argc >= 8) {
		int t = num(argv[1]), l = num(argv[2]), w = num(argv[3]), h = num(argv[4]);
		int y0 = t < 0 ? 0 : t, y1 = t + h > H ? H : t + h;
		int x0 = l < 0 ? 0 : l, x1 = l + w > W ? W : l + w;
		for (int y = y0; y < y1; y++)
			for (int x = x0; x < x1; x++) {
				uint8_t *p = ext + 4 * (y * W + x);
				p[0] = num(argv[5]);
				p[1] = num(argv[6]);
				p[2] = num(argv[7]);
				p[3] = 0xff;
			}
	} else if (!strcmp(c, "upd") && argc >= 9) {
		struct upd u = {
			.top = num(argv[1]), .left = num(argv[2]),
			.width = num(argv[3]), .height = num(argv[4]),
			.waveform_mode = num(argv[5]), .update_mode = num(argv[6]),
			.flags = num(argv[7]), .update_marker = num(argv[8]),
			.temp = 0x18,
		};
		xioctl(0x700c, &u, "SEND_UPDATE");
	} else if (!strcmp(c, "wait") && argc >= 2) {
		uint32_t m[2] = { num(argv[1]), 0 };
		xioctl(0x700d, m, "WAIT_MARKER");
		printf("wait %s: %.1f ms\n", argv[1], (now() - t0) * 1e3);
	} else if (!strcmp(c, "waitall")) {
		xioctl(0x7010, NULL, "WAIT_ALL");
		printf("waitall: %.1f ms\n", (now() - t0) * 1e3);
	} else if (!strcmp(c, "sleep") && argc >= 2) {
		usleep(num(argv[1]) * 1000);
	} else if (!strcmp(c, "info")) {
		uint32_t b[14] = { 0 };
		char sn[64] = { 0 };
		int r = 0;
		xioctl(0x7003, b, "BUFFER_INFO");
		for (int i = 0; i < 14; i++)
			printf("info[%d] = %u (0x%x)\n", i, b[i], b[i]);
		xioctl(0x7009, &r, "REAGL_SUPPORT");
		printf("reagl support %d\n", r);
		xioctl(0x7002, sn, "DRIVER_SN");
		printf("sn %s\n", sn);
	} else if (!strcmp(c, "reagl") && argc >= 2) {
		int v = num(argv[1]);
		xioctl(0x700a, &v, "ENABLE_REAGL");
	} else if (!strcmp(c, "gamma") && argc >= 2) {
		uint8_t tab[256];
		int en = strcmp(argv[1], "off") != 0;
		if (en) {
			FILE *f = fopen(argv[1], "rb");
			if (!f || fread(tab, 1, 256, f) != 256) {
				perror(argv[1]);
				if (f)
					fclose(f);
				return -1;
			}
			fclose(f);
			xioctl(0x7014, tab, "GAMMA_TAB");
		}
		xioctl(0x7015, &en, "GAMMA_ENABLE");
	} else if (!strcmp(c, "clear") && argc >= 2) {
		uint32_t v = num(argv[1]);
		xioctl(0x700e, &v, "CLEAR_COLOR");
	} else if (!strcmp(c, "capstart") && argc >= 3) {
		uint32_t cfg[15] = { 0 };
		cfg[0] = num(argv[1]);
		for (int i = 0; i < 7; i++)
			cfg[1 + i] = num(argv[2]);
		xioctl(0x7118, cfg, "CAPTURE_ALL_START");
	} else if (!strcmp(c, "capcfg")) {
		uint32_t cfg[15] = { 0 };
		xioctl(0x711a, cfg, "CAPTURE_ALL_CFG");
		printf("mask 0x%x counts", cfg[0]);
		for (int i = 0; i < 7; i++)
			printf(" %u", cfg[1 + i]);
		printf(" saved");
		for (int i = 0; i < 7; i++)
			printf(" %u", cfg[8 + i]);
		printf("\n");
	} else if (!strcmp(c, "capget") && argc >= 4) {
		int type = num(argv[1]), n = num(argv[2]);
		size_t sz = W * H;
		if (type == 3 || type == 4)
			sz *= 4;
		else if (type == 1)
			sz *= 2;
		else if (type != 0 && type != 5)
			sz /= 4;
		uint8_t *buf = malloc(W * H * 4);
		if (!buf) {
			perror("malloc");
			return -1;
		}
		for (int i = 0; i < n; i++) {
			uint32_t nm[4] = { type, 0, 0, 0 };
			if (xioctl(0x711b, nm, "CAPTURE_ALL_NAME") < 0)
				break;
			memset(buf, 0, 4);
			*(uint32_t *)buf = type;
			if (xioctl(0x711c, buf, "CAPTURE_ALL_BUFFER") < 0)
				break;
			char path[256];
			snprintf(path, sizeof(path), "%s-%d-%u.bin", argv[3], i, nm[1]);
			FILE *f = fopen(path, "wb");
			if (!f) {
				perror(path);
				break;
			}
			fwrite(buf, 1, sz, f);
			fclose(f);
			printf("%s time %llu\n", path, (unsigned long long)nm[2] | (unsigned long long)nm[3] << 32);
		}
		free(buf);
	} else if (!strcmp(c, "capstop")) {
		xioctl(0x7119, NULL, "CAPTURE_ALL_STOP");
		xioctl(0x711d, NULL, "CAPTURE_ALL_FREE");
	} else if (!strcmp(c, "fstart")) {
		uint32_t type = 2;
		xioctl(0x7018, &type, "CAPTURE_START");
	} else if (!strcmp(c, "fstop")) {
		xioctl(0x701b, NULL, "CAPTURE_STOP");
	} else if (!strcmp(c, "fget") && argc >= 3) {
		/* fault at a 64-byte multiple so that every store before it completed */
		const size_t len = W * H / 4, lenf = (len + 63) / 64 * 64, pg = 4096;
		size_t span = (lenf + pg - 1) / pg * pg + pg;
		uint8_t *m = mmap(NULL, span, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
		if (m == MAP_FAILED) {
			perror("mmap");
			return -1;
		}
		munmap(m + span - pg, pg);
		uint8_t *u = m + span - pg - lenf;
		struct sigaction sa = { .sa_handler = noop };
		sigaction(SIGALRM, &sa, NULL);
		for (int i = 0; i < (int)num(argv[1]); i++) {
			uint32_t name = 0;
			/* 0x7019 returns 0 with a stale name when interrupted */
			alarmed = 0;
			alarm(1);
			int r = ioctl(fd, 0x7019, &name);
			alarm(0);
			if (r < 0 || alarmed)
				break;
			r = ioctl(fd, 0x701a, u);
			if (r < 0 && errno != EFAULT)
				break;
			char path[256];
			snprintf(path, sizeof(path), "%s-%d-%u.bin", argv[2], i, name);
			FILE *f = fopen(path, "wb");
			if (!f) {
				perror(path);
				break;
			}
			fwrite(u, 1, len, f);
			fclose(f);
		}
		munmap(m, span - pg);
	} else if (!strcmp(c, "debug") && argc >= 2) {
		wsys("/sys/devices/sepdc/debug_level", argv[1]);
	} else {
		fprintf(stderr, "bad command %s (%d args)\n", c, argc - 1);
		return -1;
	}
	return 0;
}

int main(int argc, char **argv)
{
	fd = open("/dev/ebc", O_RDWR);
	if (fd < 0) {
		perror("/dev/ebc");
		return 1;
	}
	ext = mmap(NULL, EXTBUF_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (ext == MAP_FAILED) {
		perror("mmap");
		return 1;
	}
	for (int i = 1; i < argc;) {
		int j = i;
		while (j < argc && strcmp(argv[j], ","))
			j++;
		if (j > i && cmd(j - i, argv + i) < 0)
			return 1;
		i = j + 1;
	}
	return 0;
}
