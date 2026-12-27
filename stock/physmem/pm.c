// SPDX-License-Identifier: GPL-2.0-only
/*
 * Userspace side of /dev/physmem.
 * usage: pm r <addr> [words]        print 32-bit MMIO words
 *        pm w <addr> <value>        write one 32-bit MMIO word
 *        pm dump <addr> <bytes>     RAM to stdout
 *        pm load <addr> <file>      file to RAM
 *        pm k <va> [words]          print 32-bit words at a kernel virtual address
 *        pm watch <s> <addr>...     poll MMIO words for s seconds, print changes
 */

#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define RAM (1ULL << 40)
#define KVA (1ULL << 41)
#define CHUNK (1 << 20)

int main(int argc, char **argv)
{
	int fd = open("/dev/physmem", O_RDWR);
	uint64_t addr;

	if (fd < 0 || argc < 3) {
		fprintf(stderr, "usage: pm r|w|dump|load <addr> ...\n");
		return 1;
	}
	addr = strtoull(argv[2], NULL, 0);
	if (!strcmp(argv[1], "k")) {
		argv[1] = "r";
		addr = (addr & ((1ULL << 39) - 1)) | KVA;
	}
	if (!strcmp(argv[1], "r")) {
		size_t n = argc > 3 ? strtoul(argv[3], NULL, 0) : 1, i;
		uint32_t *b;

		if (n == 0 || n > CHUNK / 4) {
			fprintf(stderr, "invalid word count %zu\n", n);
			return 1;
		}
		b = malloc(n * 4);
		if (!b) {
			perror("malloc");
			return 1;
		}
		if (pread(fd, b, n * 4, (off_t)addr) != (ssize_t)(n * 4)) {
			perror("read");
			free(b);
			return 1;
		}
		for (i = 0; i < n; i++) {
			if (i % 4 == 0)
				printf("%s0x%08llx:", i ? "\n" : "", (unsigned long long)(addr & ~KVA) + (unsigned long long)i * 4);
			printf(" %08x", b[i]);
		}
		printf("\n");
		free(b);
		return 0;
	}
	if (!strcmp(argv[1], "w") && argc > 3) {
		uint32_t v = strtoul(argv[3], NULL, 0);

		if (pwrite(fd, &v, 4, addr) != 4) {
			perror("write");
			return 1;
		}
		return 0;
	}
	if (!strcmp(argv[1], "dump") && argc > 3) {
		uint64_t len = strtoull(argv[3], NULL, 0), off;
		char *b = malloc(CHUNK);

		if (!b) {
			perror("malloc");
			return 1;
		}
		for (off = 0; off < len; off += CHUNK) {
			size_t n = len - off < CHUNK ? len - off : CHUNK;

			if (pread(fd, b, n, (off_t)((addr + off) | RAM)) != (ssize_t)n) {
				perror("read");
				free(b);
				return 1;
			}
			fwrite(b, 1, n, stdout);
		}
		free(b);
		return 0;
	}
	if (!strcmp(argv[1], "watch") && argc > 3) {
		unsigned int n = argc - 3, i, changed, first = 1;
		uint32_t v[16], last[16];
		struct timespec t0, t;
		double s;

		if (n > 16)
			n = 16;
		clock_gettime(CLOCK_MONOTONIC, &t0);
		do {
			changed = 0;
			for (i = 0; i < n; i++) {
				if (pread(fd, &v[i], 4, strtoull(argv[3 + i], NULL, 0)) != 4) {
					perror("read");
					return 1;
				}
				changed |= first || v[i] != last[i];
			}
			clock_gettime(CLOCK_MONOTONIC, &t);
			s = t.tv_sec - t0.tv_sec + (t.tv_nsec - t0.tv_nsec) / 1e9;
			if (changed) {
				printf("%10.6f", s);
				for (i = 0; i < n; i++)
					printf(" %08x", v[i]);
				printf("\n");
				memcpy(last, v, sizeof(v));
				first = 0;
			}
		} while (s < strtod(argv[2], NULL));
		return 0;
	}
	if (!strcmp(argv[1], "load") && argc > 3) {
		FILE *f = fopen(argv[3], "rb");
		char *b = malloc(CHUNK);
		uint64_t off = 0;
		size_t n;

		if (!f) {
			perror(argv[3]);
			free(b);
			return 1;
		}
		if (!b) {
			perror("malloc");
			fclose(f);
			return 1;
		}
		while ((n = fread(b, 1, CHUNK, f)) > 0) {
			if (pwrite(fd, b, n, (off_t)((addr + off) | RAM)) != (ssize_t)n) {
				perror("write");
				fclose(f);
				free(b);
				return 1;
			}
			off += n;
		}
		fclose(f);
		free(b);
		return 0;
	}
	fprintf(stderr, "bad command\n");
	return 1;
}
