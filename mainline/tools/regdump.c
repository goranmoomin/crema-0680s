// SPDX-License-Identifier: GPL-2.0-only
/*
 * Dump 32-bit registers through /dev/mem, in the same format as the stock
 * side's "pm r".
 * usage: regdump <ranges file>   (lines: "<addr> <bytes> <name>")
 */

#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>

int main(int argc, char **argv)
{
	FILE *f = argc > 1 ? fopen(argv[1], "r") : NULL;
	int fd = open("/dev/mem", O_RDWR | O_SYNC);
	unsigned long long addr, len;
	char name[64];

	if (!f || fd < 0) {
		fprintf(stderr, "usage: regdump <ranges>\n");
		return 1;
	}
	while (fscanf(f, "%lli %lli %63s", &addr, &len, name) == 3) {
		unsigned long long page = addr & ~0xfffULL, i;
		size_t maplen = (addr - page + len + 0xfff) & ~0xfffULL;
		volatile uint32_t *m = mmap(NULL, maplen, PROT_READ, MAP_SHARED, fd, page);

		printf("== %s %#llx %#llx\n", name, addr, len);
		if (m == MAP_FAILED) {
			perror("mmap");
			continue;
		}
		for (i = 0; i < len / 4; i++) {
			if (i % 4 == 0)
				printf("%s0x%08llx:", i ? "\n" : "", addr + i * 4);
			printf(" %08x", m[(addr - page) / 4 + i]);
		}
		printf("\n");
		munmap((void *)m, maplen);
	}
	return 0;
}
